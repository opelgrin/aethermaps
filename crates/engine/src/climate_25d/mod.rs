//! Built-in 2.5D climate simulation backend (`aether-2.5d`).
//!
//! Stages 1–4 remain tightly integrated inside this module and emit a solver-agnostic
//! [`SimClimate`] output contract consumed by Stage 5, `aether-cli`, and the editor UI.

pub mod atmosphere;
pub mod lake_surface;
mod land_equilibrium;
pub mod moisture;
pub mod ocean;
pub mod temperature;

use crate::climate::{
    AtmosphereClimate, CLIMATE_ENGINE_25D_ID, CLIMATE_ENGINE_25D_VERSION, MONTHS_PER_YEAR,
    MoistureClimate, OceanClimate, ProgressRange, SimClimate, SimConfig, SimMetadata, SimObserver,
    SimStage, TemperatureClimate,
};
use crate::elevation::WorldElevation;
use crate::error::EngineError;
use crate::grid::Grid;
use crate::lakes::SimLakes;
use crate::params::PlanetParams;
use crate::spherical_pde::SphericalGeometry;

use lake_surface::LakeSurface;
use land_equilibrium::LandEquilibrium;

pub use atmosphere::{Atmosphere25dConfig, STANDARD_SEA_LEVEL_PRESSURE_PA};
pub use lake_surface::Lake25dConfig;
pub use moisture::{Moisture25dConfig, OrographicBudget};
pub use ocean::{Ocean25dConfig, SEA_ICE_THRESHOLD_C, SEAWATER_FREEZING_C};
pub use temperature::Temperature25dConfig;

/// Smoothly saturates a velocity vector to at most `max_speed_mps` while preserving direction
/// (`max · tanh(|u| / max)`); a non-positive `max_speed_mps` disables the cap.
#[inline]
#[must_use]
pub(crate) fn saturate_speed(u: f64, v: f64, max_speed_mps: f64) -> (f64, f64) {
    let speed = u.hypot(v);
    if speed > 1.0e-12 && max_speed_mps > 0.0 {
        let scale = max_speed_mps * (speed / max_speed_mps).tanh() / speed;
        (u * scale, v * scale)
    } else {
        (u, v)
    }
}

/// Mean of `field` over ocean cells (`mask != 0`) for each latitude row of a width-`w` grid;
/// `None` on all-land rows so each caller picks its own fallback.
pub(crate) fn zonal_ocean_mean(w: usize, mask: &[u8], field: &[f32]) -> Vec<Option<f64>> {
    mask.chunks_exact(w)
        .zip(field.chunks_exact(w))
        .map(|(mask_row, field_row)| {
            let (sum, count) = mask_row
                .iter()
                .zip(field_row)
                .filter(|&(&is_ocean, _)| is_ocean != 0)
                .fold((0.0_f64, 0_usize), |(sum, count), (_, &v)| {
                    (sum + f64::from(v), count + 1)
                });
            (count > 0).then_some(sum / count as f64)
        })
        .collect()
}

/// Internal tuning parameters for the built-in 2.5D climate solver.
///
/// Kept separate from [`PlanetParams`] and `.aether` user parameters so future solver updates
/// or alternative physics backends remain decoupled from user world files.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Climate25dConfig {
    /// Stage 1.1 ocean gyres and monthly SST parameters.
    pub ocean: Ocean25dConfig,
    /// Stage 1.2 seasonal surface pressure and Ekman wind parameters.
    pub atmosphere: Atmosphere25dConfig,
    /// Stage 1.3 seasonal surface temperature and lapse-rate parameters.
    pub temperature: Temperature25dConfig,
    /// Stage 1.4 synoptic moisture and Smith–Barstad orography parameters.
    pub moisture: Moisture25dConfig,
    /// Lake surface parameters for lake–climate feedback.
    pub lakes: Lake25dConfig,
}

/// Runs the built-in 2.5D climate engine with default solver tuning.
pub fn simulate_climate(
    elevation: &WorldElevation,
    params: &PlanetParams,
    sim_config: &SimConfig,
    observer: &mut dyn SimObserver,
) -> Result<SimClimate, EngineError> {
    simulate_climate_with_config(
        elevation,
        params,
        sim_config,
        &Climate25dConfig::default(),
        observer,
    )
}

/// Borrowed fixed upstream fields shared across Stage 3 (temperature) and Stage 4 (moisture)
/// passes (initial dry solve, evaporative-cooling feedback pass, and lake-coupled re-solve).
struct ThermoMoistureContext<'a> {
    geom: &'a SphericalGeometry,
    sim_elevation_m: &'a Grid<f32>,
    ocean_mask: &'a Grid<u8>,
    sim_land_fraction: &'a Grid<f32>,
    ocean: &'a OceanClimate,
    atmosphere: &'a AtmosphereClimate,
    land_equilibrium: &'a LandEquilibrium,
    params: &'a PlanetParams,
    solver_config: &'a Climate25dConfig,
}

/// Solves Stage 3 (temperature) followed by Stage 4 (moisture) for one coupling pass.
fn solve_temp_and_moisture(
    ctx: &ThermoMoistureContext<'_>,
    evap_cooling_c: Option<&[Grid<f32>; MONTHS_PER_YEAR]>,
    lakes: Option<&LakeSurface>,
    observer: &mut dyn SimObserver,
) -> Result<(TemperatureClimate, MoistureClimate), EngineError> {
    let temperature = temperature::solve_temperature_stage(
        &temperature::TemperatureStageInputs {
            geom: ctx.geom,
            sim_elevation_m: ctx.sim_elevation_m,
            ocean_mask: ctx.ocean_mask,
            ocean: ctx.ocean,
            atmosphere: ctx.atmosphere,
            land_equilibrium: ctx.land_equilibrium,
            cfg: &ctx.solver_config.temperature,
            evap_cooling_c,
            lakes,
        },
        observer,
    )?;
    let moisture = moisture::solve_moisture_stage(
        &moisture::MoistureStageInputs {
            geom: ctx.geom,
            sim_elevation_m: ctx.sim_elevation_m,
            ocean_mask: ctx.ocean_mask,
            sim_land_fraction: ctx.sim_land_fraction,
            ocean: ctx.ocean,
            atmosphere: ctx.atmosphere,
            temperature: &temperature,
            params: ctx.params,
            atm_cfg: &ctx.solver_config.atmosphere,
            cfg: &ctx.solver_config.moisture,
            lakes,
        },
        observer,
    )?;
    Ok((temperature, moisture))
}

/// Runs the built-in 2.5D climate engine with explicit internal tuning parameters.
pub fn simulate_climate_with_config(
    elevation: &WorldElevation,
    params: &PlanetParams,
    sim_config: &SimConfig,
    solver_config: &Climate25dConfig,
    observer: &mut dyn SimObserver,
) -> Result<SimClimate, EngineError> {
    params.validate()?;
    sim_config.validate()?;
    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    let geom = SphericalGeometry::new(sim_config.sim_width, sim_config.sim_height)?;
    let (sim_elevation_m, sim_land_fraction) = elevation.downsample_for_sim_with_land_fraction(
        sim_config.sim_width,
        sim_config.sim_height,
        params.sea_level_offset_m,
    )?;
    let ocean_mask = sim_elevation_m.map(|&elev_m| u8::from(elev_m < 0.0));

    let ocean =
        ocean::solve_ocean_stage(&geom, &ocean_mask, params, &solver_config.ocean, observer)?;
    let land_equilibrium = LandEquilibrium::new(
        &geom,
        params,
        &solver_config.temperature.land_radiative_params(),
    );
    let atmosphere = atmosphere::solve_atmosphere_stage(
        &atmosphere::AtmosphereStageInputs {
            geom: &geom,
            sim_elevation_m: &sim_elevation_m,
            ocean_mask: &ocean_mask,
            ocean: &ocean,
            params,
            cfg: &solver_config.atmosphere,
            land_equilibrium: &land_equilibrium,
        },
        observer,
    )?;
    let ctx = ThermoMoistureContext {
        geom: &geom,
        sim_elevation_m: &sim_elevation_m,
        ocean_mask: &ocean_mask,
        sim_land_fraction: &sim_land_fraction,
        ocean: &ocean,
        atmosphere: &atmosphere,
        land_equilibrium: &land_equilibrium,
        params,
        solver_config,
    };
    let (mut temperature, mut moisture) = solve_temp_and_moisture(&ctx, None, None, observer)?;

    // Feed soil-bucket latent heat cooling back into land surface temperature once, then re-solve
    // Stage 4 so saturation capacity (`q_sat(T)`), RH, and synoptic rain stay consistent with the
    // cooled wet land and hot dry deserts.
    if let Some(evap_cooling_c) = temperature::compute_land_evap_cooling_c(
        &geom,
        &ocean_mask,
        &temperature,
        &moisture,
        params,
        &solver_config.temperature,
    )? {
        // Reported as Stage 4 so progress does not appear to step back to Stage 3 (matching how
        // `coupled.rs` reports the lake-feedback re-solve as Stage 5).
        let mut feedback_observer = ProgressRange::new(
            observer,
            0.70,
            0.95,
            Some((
                SimStage::MoistureAndPrecipitation,
                "Feeding land evaporation back into temperature & rainfall",
            )),
        );
        (temperature, moisture) =
            solve_temp_and_moisture(&ctx, Some(&evap_cooling_c), None, &mut feedback_observer)?;
    }

    Ok(SimClimate {
        meta: SimMetadata {
            engine_id: CLIMATE_ENGINE_25D_ID.to_string(),
            engine_version: CLIMATE_ENGINE_25D_VERSION.to_string(),
            sim_width: sim_config.sim_width,
            sim_height: sim_config.sim_height,
            params: *params,
        },
        sim_elevation_m,
        ocean_mask,
        ocean,
        atmosphere,
        temperature,
        moisture,
    })
}

/// Re-solves Stages 3 and 4 of a lake-free `climate` with `lakes` (from
/// [`HydrologyMaps::sim_lakes`](crate::HydrologyMaps::sim_lakes) on that same climate) moderating
/// temperature and evaporating moisture. Ocean circulation and winds are kept as they are.
pub fn resolve_climate_with_lakes(
    climate: SimClimate,
    lakes: &SimLakes,
    elevation: &WorldElevation,
    solver_config: &Climate25dConfig,
    observer: &mut dyn SimObserver,
) -> Result<SimClimate, EngineError> {
    let SimClimate {
        meta,
        sim_elevation_m,
        ocean_mask,
        ocean,
        atmosphere,
        temperature: lake_free_temperature,
        moisture: _,
    } = climate;
    let params = &meta.params;
    let geom = SphericalGeometry::new(meta.sim_width, meta.sim_height)?;
    let (_, sim_land_fraction) = elevation.downsample_for_sim_with_land_fraction(
        meta.sim_width,
        meta.sim_height,
        params.sea_level_offset_m,
    )?;
    let lake_surface = LakeSurface::new(
        lakes,
        &lake_free_temperature,
        solver_config.temperature.sea_ice_insulation_factor,
        &solver_config.lakes,
    );
    let land_equilibrium = LandEquilibrium::new(
        &geom,
        params,
        &solver_config.temperature.land_radiative_params(),
    );
    // Reuse the lake-free evaporative cooling field so adding a lake does not perturb cooling
    // on distant land; lake cells themselves override land restoring via `blend_lake_restoring`.
    let evap_cooling_c = if solver_config.temperature.surface_heat_sensitivity_w_m2_k > 0.0 {
        lake_free_temperature.evap_cooling_monthly_c.as_ref()
    } else {
        None
    };
    let ctx = ThermoMoistureContext {
        geom: &geom,
        sim_elevation_m: &sim_elevation_m,
        ocean_mask: &ocean_mask,
        sim_land_fraction: &sim_land_fraction,
        ocean: &ocean,
        atmosphere: &atmosphere,
        land_equilibrium: &land_equilibrium,
        params,
        solver_config,
    };
    let (temperature, moisture) =
        solve_temp_and_moisture(&ctx, evap_cooling_c, Some(&lake_surface), observer)?;

    Ok(SimClimate {
        meta,
        sim_elevation_m,
        ocean_mask,
        ocean,
        atmosphere,
        temperature,
        moisture,
    })
}
