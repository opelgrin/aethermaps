//! Stage 1.3 — Seasonal surface air temperature and elevation lapse-rate downscaling.
//!
//! For each month `m in 0..12` on the simulation grid:
//! 1. Computes orbital radiative-equilibrium sea-level land temperature `T_rad(φ, m)` from exact
//!    daily-mean insolation (`axial_tilt_deg` + `global_temp_offset_c`).
//! 2. Solves the steady-state advection–diffusion–restoring PDE for near-surface air everywhere
//!    (`u · ∇T - K_T ∇²T + (T - T_target) / τ = 0`). Land air relaxes toward `T_rad` over
//!    `τ_land`; marine air relaxes faster (`τ_marine`) toward the ocean surface temperature: SST
//!    over open water, blended by sea-ice fraction toward cold polar radiative skin temperature
//!    so Arctic coastlines freeze realistically in winter.
//! 3. Applies the environmental lapse rate (`-6.5 °C/km`) over land for sim-grid surface
//!    temperature; edit-grid downscaling is evaluated on demand via
//!    [`TemperatureClimate::downscale_month_c`].

use rayon::prelude::*;

use crate::climate::{
    AtmosphereClimate, DAYS_PER_MONTH, MONTHS_PER_YEAR, MoistureClimate, OceanClimate,
    SECONDS_PER_DAY, STANDARD_LAPSE_RATE_C_PER_M, SimObserver, SimProgress, SimStage,
    TemperatureClimate, apply_lapse_rate_c, into_monthly,
};
use crate::climate_25d::lake_surface::LakeSurface;
use crate::climate_25d::land_equilibrium::{
    LandEquilibrium, LandRadiativeParams, surface_insolation_index,
};
use crate::climate_25d::ocean::SEAWATER_FREEZING_C;
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::params::PlanetParams;
use crate::solar::solar_declination_rad;
use crate::spherical_pde::{
    AdvectionForm, CellKind, PdeSolverConfig, SphericalGeometry, SphericalPdeSpec,
    solve_spherical_pde_sequential,
};
use crate::water_balance::{
    LATENT_HEAT_MJ_M2_MM, SOLAR_CONST_MJ_M2_MIN, SoilBucketParams, step_soil_bucket_with_evap,
};

/// Average seconds per calendar month (`365 / 12` days).
const SECONDS_PER_MONTH: f64 = DAYS_PER_MONTH * SECONDS_PER_DAY;

/// Number of periodic warmup years for the sim-grid root-zone soil bucket before recording AET.
const SOIL_SPINUP_YEARS: usize = 2;

/// Universal Priestley–Taylor (1972) equilibrium evaporation coefficient for wet land surfaces.
const PRIESTLEY_TAYLOR_ALPHA: f64 = 1.26;

/// Sea-level psychrometric constant `γ = c_p P / (ε λ)` (`kPa / K`).
const PSYCHROMETRIC_CONST_KPA_K: f64 = 0.066;

/// Fraction of clear-sky absorbed surface shortwave converted to net surface radiation `R_net`
/// available for latent + sensible heat exchange (accounts for mean cloudiness and net longwave
/// cooling; yields `~110–125 W/m²` over wet equatorial forest and `~60–85 W/m²` in boreal/temperate
/// summer).
const NET_RADIATION_SW_FRACTION: f64 = 0.27;

/// Bisection steps for the monotone surface energy balance `T_s + k · AET(T_s) = T_dry`.
/// A `<= 15 °C` bracket shrinks below `2.5e-4 °C` in 16 steps with no thaw-ramp oscillation.
const EVAP_BALANCE_BISECTION_STEPS: usize = 16;

/// Internal physical tuning parameters for Stage 1.3 (kept separate from
/// [`PlanetParams`](crate::PlanetParams)).
///
/// The land radiative-equilibrium fields (`seasonal_lag_days`, `t_rad_*`,
/// `seasonal_insol_buffering`) also set Stage 1.2's land–sea thermal contrast.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Temperature25dConfig {
    /// Seasonal lag of land surface radiative temperature behind solar solstice (`days`).
    pub seasonal_lag_days: f64,
    /// Radiative equilibrium land temperature at peak subtropical summer insolation (`°C`).
    pub t_rad_peak_c: f64,
    /// Radiative equilibrium land temperature during deep polar night (`°C`).
    pub t_rad_polar_night_c: f64,
    /// Concave Stefan–Boltzmann-like insolation exponent.
    pub t_rad_insol_power: f64,
    /// Fraction `[0, 1]` of annual-mean insolation blended into monthly land radiative equilibrium
    /// (models soil thermal capacitance and tropospheric meridional heat-transport buffering).
    pub seasonal_insol_buffering: f64,
    /// Horizontal synoptic eddy thermal diffusivity of near-surface air (`m²/s`).
    pub air_diffusivity_m2ps: f64,
    /// Radiative restoring timescale of continental boundary-layer air (`s`).
    pub land_restoring_time_s: f64,
    /// Bulk air–sea flux adjustment timescale of marine boundary-layer air (`s`).
    ///
    /// Shorter than [`Self::land_restoring_time_s`] because wind-stirred marine air equilibrates
    /// quickly with the surface; longer values carry more continental air offshore.
    pub marine_restoring_time_s: f64,
    /// Fraction `[0, 1]` by which the surface of fully ice-covered ocean decouples from `-1.8 °C`
    /// seawater toward cold polar radiative equilibrium (scaled by the local sea-ice fraction).
    pub sea_ice_insulation_factor: f64,
    /// Environmental elevation lapse rate (`°C / m`, default `0.0065` = `6.5 °C / km`).
    pub lapse_rate_c_per_m: f32,
    /// Surface sensible + longwave heat-loss sensitivity `λ_sfc` (`W / (m² · K)`) converting
    /// soil-bucket latent heat flux `LE` into radiative-equilibrium cooling `ΔT = LE / λ_sfc`.
    /// Non-positive values disable evaporative cooling.
    pub surface_heat_sensitivity_w_m2_k: f64,
}

impl Default for Temperature25dConfig {
    fn default() -> Self {
        Self {
            seasonal_lag_days: 22.0,
            t_rad_peak_c: 44.0,
            t_rad_polar_night_c: -47.0,
            t_rad_insol_power: 0.50,
            seasonal_insol_buffering: 0.28,
            air_diffusivity_m2ps: 4.0e5,
            land_restoring_time_s: 1.2 * 86_400.0,
            marine_restoring_time_s: 0.5 * 86_400.0,
            sea_ice_insulation_factor: 0.72,
            lapse_rate_c_per_m: STANDARD_LAPSE_RATE_C_PER_M,
            surface_heat_sensitivity_w_m2_k: 9.0,
        }
    }
}

impl Temperature25dConfig {
    /// Extracts the sea-level continental radiative parameters shared with Stage 2.
    #[must_use]
    pub(crate) const fn land_radiative_params(&self) -> LandRadiativeParams {
        LandRadiativeParams {
            seasonal_lag_days: self.seasonal_lag_days,
            t_rad_peak_c: self.t_rad_peak_c,
            t_rad_polar_night_c: self.t_rad_polar_night_c,
            t_rad_insol_power: self.t_rad_insol_power,
            seasonal_insol_buffering: self.seasonal_insol_buffering,
        }
    }
}

/// Evaluates the surface temperature (`°C`) that air over water relaxes toward: `water_c` over open
/// water, blended by `ice_fraction` toward an ice skin that `insulation_factor` decouples from the
/// `freezing_c` water below toward `cold_c`.
#[must_use]
pub(crate) fn ice_covered_surface_c(
    water_c: f64,
    ice_fraction: f64,
    cold_c: f64,
    freezing_c: f64,
    insulation_factor: f64,
) -> f64 {
    // Ice insulates winter air from liquid water, but never warms it above freezing.
    let ice_skin_c = freezing_c + insulation_factor * (cold_c - freezing_c).min(0.0);
    water_c + ice_fraction * (ice_skin_c - water_c)
}

/// Priestley–Taylor (1972) radiation-limited monthly potential evapotranspiration (`mm/month`)
/// driven by net surface radiation `r_net_mj_m2_day` (`MJ / (m² · day)`) and surface air
/// temperature `temp_c` (`°C`).
///
/// Unlike linear empirical catchment PET formulas, `Δ(T) / (Δ(T) + γ)` saturates smoothly at
/// tropical temperatures so humid equatorial forests cannot exceed available net radiation.
#[inline]
#[must_use]
fn priestley_taylor_pet_month_mm(temp_c: f64, r_net_mj_m2_day: f64) -> f64 {
    if temp_c <= -2.0 || r_net_mj_m2_day <= 0.0 {
        return 0.0;
    }
    // Smooth freeze taper across `-2..+2 °C` so frozen ground does not transpire.
    let thaw = ((temp_c + 2.0) * 0.25).clamp(0.0, 1.0);
    let denom = temp_c + 237.3;
    let es_kpa = 0.6108 * (17.27 * temp_c / denom).exp();
    let delta_kpa_k = 4_098.0 * es_kpa / (denom * denom);
    let energy_fraction = delta_kpa_k / (delta_kpa_k + PSYCHROMETRIC_CONST_KPA_K);
    let le_mj_m2_day = PRIESTLEY_TAYLOR_ALPHA * energy_fraction * r_net_mj_m2_day;
    (thaw * (le_mj_m2_day / LATENT_HEAT_MJ_M2_MM) * DAYS_PER_MONTH).max(0.0)
}

/// Solves the monotone monthly surface energy balance `T_s + k · AET(T_s) = T_dry` via bracketed
/// bisection, returning the equilibrium monthly PET (`mm/month`).
///
/// Because `AET(T_s)` is monotonically non-decreasing everywhere—including across the steep
/// `-2..+2 °C` thaw ramp where un-damped fixed-point iteration oscillates—`T_s + k · AET(T_s)`
/// has slope `>= 1` and a unique root in `[max(T_dry - k · AET(T_dry), -2), T_dry]`.
#[inline]
#[must_use]
fn equilibrium_pet_month_mm(
    t_dry_c: f64,
    r_net_mj_m2_day: f64,
    precip_mm: f64,
    storage_mm: f64,
    soil_params: SoilBucketParams,
    mm_to_cooling_c: f64,
) -> f64 {
    if t_dry_c <= -2.0 || r_net_mj_m2_day <= 0.0 || mm_to_cooling_c <= 0.0 {
        return priestley_taylor_pet_month_mm(t_dry_c, r_net_mj_m2_day);
    }
    let aet_at = |t_c: f64| {
        let pet = priestley_taylor_pet_month_mm(t_c, r_net_mj_m2_day);
        let mut trial_storage = storage_mm;
        step_soil_bucket_with_evap(&mut trial_storage, precip_mm, pet, soil_params).1
    };
    let aet_hi = aet_at(t_dry_c);
    if aet_hi <= 0.0 {
        return priestley_taylor_pet_month_mm(t_dry_c, r_net_mj_m2_day);
    }
    let mut lo = (t_dry_c - mm_to_cooling_c * aet_hi).max(-2.0);
    let mut hi = t_dry_c;
    for _ in 0..EVAP_BALANCE_BISECTION_STEPS {
        let mid = f64::midpoint(lo, hi);
        if mid + mm_to_cooling_c * aet_at(mid) < t_dry_c {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    priestley_taylor_pet_month_mm(f64::midpoint(lo, hi), r_net_mj_m2_day)
}

/// Computes monthly land evaporative cooling `ΔT_evap = LE / λ_sfc` (`°C >= 0`) on the sim
/// grid from a periodic root-zone soil-moisture bucket driven by uncooled Pass-1 `temperature`
/// and `moisture`.
///
/// Uses elevation-lapsed surface temperatures and Beer–Lambert surface absorbed insolation so
/// cold high plateaus, high-latitude summers, and frozen winters remain radiation-limited;
/// returns `None` when `cfg.surface_heat_sensitivity_w_m2_k <= 0`.
pub(crate) fn compute_land_evap_cooling_c(
    geom: &SphericalGeometry,
    ocean_mask: &Grid<u8>,
    temperature: &TemperatureClimate,
    moisture: &MoistureClimate,
    params: &PlanetParams,
    cfg: &Temperature25dConfig,
) -> Result<Option<[Grid<f32>; MONTHS_PER_YEAR]>, EngineError> {
    if cfg.surface_heat_sensitivity_w_m2_k <= 0.0 {
        return Ok(None);
    }

    let w = geom.width();
    let h = geom.height();
    let n = w * h;
    let mask_s = ocean_mask.as_slice();
    let soil_params = SoilBucketParams::default();
    let dec_months: [f64; MONTHS_PER_YEAR] = std::array::from_fn(|m| {
        solar_declination_rad(m, params.axial_tilt_deg, cfg.seasonal_lag_days)
    });
    let toa_scale = (24.0 * 60.0 / std::f64::consts::PI) * SOLAR_CONST_MJ_M2_MIN;
    let r_net_by_row: Vec<[f64; MONTHS_PER_YEAR]> = (0..h)
        .map(|y| {
            let lat_rad = geom.lat_rad(y);
            dec_months.map(|dec| {
                NET_RADIATION_SW_FRACTION * toa_scale * surface_insolation_index(lat_rad, dec)
            })
        })
        .collect();
    // `1 mm/month` of evapotranspiration = `(λ ρ_w · 10⁶ J/(m²·mm)) / SECONDS_PER_MONTH` W/m².
    let mm_to_cooling_c =
        (LATENT_HEAT_MJ_M2_MM * 1.0e6 / SECONDS_PER_MONTH) / cfg.surface_heat_sensitivity_w_m2_k;

    let mut cooling_by_month: [Vec<f32>; MONTHS_PER_YEAR] =
        std::array::from_fn(|_| vec![0.0_f32; n]);
    let t_months: [&[f32]; MONTHS_PER_YEAR] =
        std::array::from_fn(|m| temperature.surface_temp_monthly_c[m].as_slice());
    let p_months: [&[f32]; MONTHS_PER_YEAR] =
        std::array::from_fn(|m| moisture.precip_synoptic_monthly_mm[m].as_slice());

    for (y, r_net_row) in r_net_by_row.iter().enumerate() {
        let row_off = y * w;
        for x in 0..w {
            let idx = row_off + x;
            if mask_s[idx] != 0 {
                continue;
            }
            let t_m: [f64; MONTHS_PER_YEAR] = std::array::from_fn(|m| f64::from(t_months[m][idx]));
            let p_m: [f64; MONTHS_PER_YEAR] =
                std::array::from_fn(|m| f64::from(p_months[m][idx]).max(0.0));

            let mut storage_mm = soil_params.soil_capacity_mm * 0.5;
            for _ in 0..SOIL_SPINUP_YEARS {
                for m in 0..MONTHS_PER_YEAR {
                    let pet = equilibrium_pet_month_mm(
                        t_m[m],
                        r_net_row[m],
                        p_m[m],
                        storage_mm,
                        soil_params,
                        mm_to_cooling_c,
                    );
                    let _ = step_soil_bucket_with_evap(&mut storage_mm, p_m[m], pet, soil_params);
                }
            }
            for m in 0..MONTHS_PER_YEAR {
                let pet = equilibrium_pet_month_mm(
                    t_m[m],
                    r_net_row[m],
                    p_m[m],
                    storage_mm,
                    soil_params,
                    mm_to_cooling_c,
                );
                let (_, aet_mm) =
                    step_soil_bucket_with_evap(&mut storage_mm, p_m[m], pet, soil_params);
                cooling_by_month[m][idx] = to_f32((aet_mm * mm_to_cooling_c).max(0.0));
            }
        }
    }

    let grids: Vec<Grid<f32>> = cooling_by_month
        .into_iter()
        .map(|buf| Grid::from_vec(w, h, buf))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(into_monthly(grids)?))
}

/// Borrowed upstream fields and solver config for running Stage 1.3.
pub(crate) struct TemperatureStageInputs<'a> {
    pub(crate) geom: &'a SphericalGeometry,
    pub(crate) sim_elevation_m: &'a Grid<f32>,
    pub(crate) ocean_mask: &'a Grid<u8>,
    pub(crate) ocean: &'a OceanClimate,
    pub(crate) atmosphere: &'a AtmosphereClimate,
    pub(crate) land_equilibrium: &'a LandEquilibrium,
    pub(crate) cfg: &'a Temperature25dConfig,
    /// Optional per-month land evaporative cooling (`°C >= 0`) from soil-bucket latent heat flux.
    pub(crate) evap_cooling_c: Option<&'a [Grid<f32>; MONTHS_PER_YEAR]>,
    /// Lakes from a previous lake-free solution, if any.
    pub(crate) lakes: Option<&'a LakeSurface>,
}

struct TemperatureMonthCtx<'a> {
    geom: &'a SphericalGeometry,
    cells: &'a Grid<CellKind>,
    k_air: &'a Grid<f32>,
    restoring_inv_s: &'a Grid<f32>,
    mask_s: &'a [u8],
    elev_s: &'a [f32],
    ocean: &'a OceanClimate,
    atmosphere: &'a AtmosphereClimate,
    land_equilibrium: &'a LandEquilibrium,
    inv_tau_land: f64,
    inv_tau_marine: f64,
    cfg: &'a Temperature25dConfig,
    solver_cfg: PdeSolverConfig,
    evap_cooling_c: Option<&'a [Grid<f32>; MONTHS_PER_YEAR]>,
    lakes: Option<&'a LakeSurface>,
}

fn solve_temperature_month(
    month: usize,
    ctx: &TemperatureMonthCtx<'_>,
) -> Result<(Grid<f32>, Grid<f32>), EngineError> {
    let (w, h) = (ctx.geom.width(), ctx.geom.height());
    let n = w * h;
    let sst_s = ctx.ocean.sst_monthly_c[month].as_slice();
    let ice_s = ctx.ocean.sea_ice_fraction_monthly[month].as_slice();
    let evap_cool_s = ctx.evap_cooling_c.map(|g| g[month].as_slice());

    let mut source_data = Vec::with_capacity(n);
    let mut guess_data = Vec::with_capacity(n);

    for (y, &t_rad) in ctx.land_equilibrium.month_c(month).iter().enumerate() {
        let row_off = y * w;
        for x in 0..w {
            let idx = row_off + x;
            let (target_c, inv_tau) = if ctx.mask_s[idx] == 0 {
                let cool_c = evap_cool_s.map_or(0.0, |s| f64::from(s[idx]));
                (t_rad - cool_c, ctx.inv_tau_land)
            } else {
                (
                    ice_covered_surface_c(
                        f64::from(sst_s[idx]),
                        f64::from(ice_s[idx]),
                        t_rad,
                        f64::from(SEAWATER_FREEZING_C),
                        ctx.cfg.sea_ice_insulation_factor,
                    ),
                    ctx.inv_tau_marine,
                )
            };
            let (target_c, inv_tau) = match ctx.lakes {
                Some(lakes) if lakes.fraction[idx] > 0.0 => blend_lake_restoring(
                    (target_c, inv_tau),
                    (
                        f64::from(lakes.sealevel_temp_c[month][idx]),
                        ctx.inv_tau_marine,
                    ),
                    f64::from(lakes.fraction[idx]),
                ),
                _ => (target_c, inv_tau),
            };
            source_data.push(to_f32(target_c * inv_tau));
            guess_data.push(to_f32(target_c));
        }
    }

    let source = Grid::from_vec(w, h, source_data)?;
    let guess = Grid::from_vec(w, h, guess_data)?;

    let sol = solve_spherical_pde_sequential(
        ctx.geom,
        &SphericalPdeSpec {
            advection_form: AdvectionForm::Advective,
            cells: ctx.cells,
            u_mps: &ctx.atmosphere.wind_u_monthly_mps[month],
            v_mps: &ctx.atmosphere.wind_v_monthly_mps[month],
            diffusivity_m2ps: ctx.k_air,
            reaction_inv_s: ctx.restoring_inv_s,
            source_per_s: &source,
            initial_guess: Some(&guess),
        },
        ctx.solver_cfg,
    )?;

    let sealevel_grid = sol.into_converged_field("temperature.air_advection")?;
    let lapse = ctx.cfg.lapse_rate_c_per_m;
    let surface_data: Vec<f32> = sealevel_grid
        .as_slice()
        .iter()
        .zip(ctx.elev_s)
        .map(|(&t_sl, &elev_m)| apply_lapse_rate_c(t_sl, elev_m, lapse))
        .collect();
    let surface_grid = Grid::from_vec(w, h, surface_data)?;
    Ok((sealevel_grid, surface_grid))
}

/// Combined `(target °C, 1/τ)` of air exchanging heat with a surface that is `lake_fraction` lake:
/// the two heat fluxes add, so the target is weighted by each surface's exchange rate.
fn blend_lake_restoring(ground: (f64, f64), lake: (f64, f64), lake_fraction: f64) -> (f64, f64) {
    let ground_rate = (1.0 - lake_fraction) * ground.1;
    let lake_rate = lake_fraction * lake.1;
    let rate = ground_rate + lake_rate;
    ((ground_rate * ground.0 + lake_rate * lake.0) / rate, rate)
}

/// Runs Stage 1.3: computes 12 monthly sea-level and surface air temperature grids.
pub(crate) fn solve_temperature_stage(
    inputs: &TemperatureStageInputs<'_>,
    observer: &mut dyn SimObserver,
) -> Result<TemperatureClimate, EngineError> {
    let &TemperatureStageInputs {
        geom,
        sim_elevation_m,
        ocean_mask,
        ocean,
        atmosphere,
        land_equilibrium,
        cfg,
        evap_cooling_c,
        lakes,
    } = inputs;
    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    let (w, h) = (geom.width(), geom.height());
    let cells = Grid::new(w, h, CellKind::Active)?;
    let k_air = Grid::new(w, h, to_f32(cfg.air_diffusivity_m2ps))?;
    let inv_tau_land = 1.0 / cfg.land_restoring_time_s;
    let inv_tau_marine = 1.0 / cfg.marine_restoring_time_s;
    let restoring_inv_s = Grid::from_fn(w, h, |x, y| {
        let inv_tau = if *ocean_mask.get(x, y) == 0 {
            inv_tau_land
        } else {
            inv_tau_marine
        };
        let lake_fraction = lakes.map_or(0.0, |l| f64::from(l.fraction[y * w + x]));
        to_f32(inv_tau + lake_fraction * (inv_tau_marine - inv_tau))
    })?;
    let solver_cfg = PdeSolverConfig {
        relative_tolerance: 1.0e-5,
        absolute_tolerance: 1.0e-10,
        max_iterations: 300,
    };

    observer.on_progress(SimProgress {
        stage: SimStage::SurfaceTemperature,
        fraction: 0.42,
        message: "Solving seasonal surface temperature & maritime advection",
    });

    let ctx = TemperatureMonthCtx {
        geom,
        cells: &cells,
        k_air: &k_air,
        restoring_inv_s: &restoring_inv_s,
        mask_s: ocean_mask.as_slice(),
        elev_s: sim_elevation_m.as_slice(),
        ocean,
        atmosphere,
        land_equilibrium,
        inv_tau_land,
        inv_tau_marine,
        cfg,
        solver_cfg,
        evap_cooling_c,
        lakes,
    };

    let monthly_results: Vec<(Grid<f32>, Grid<f32>)> = (0..MONTHS_PER_YEAR)
        .into_par_iter()
        .map(|month| solve_temperature_month(month, &ctx))
        .collect::<Result<Vec<_>, _>>()?;
    let (sealevel_months, surface_months): (Vec<_>, Vec<_>) = monthly_results.into_iter().unzip();

    Ok(TemperatureClimate {
        sealevel_temp_monthly_c: into_monthly(sealevel_months)?,
        surface_temp_monthly_c: into_monthly(surface_months)?,
        lapse_rate_c_per_m: cfg.lapse_rate_c_per_m,
        evap_cooling_monthly_c: evap_cooling_c.cloned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::climate::{NoopObserver, SimConfig};
    use crate::climate_25d::simulate_climate;
    use crate::elevation::WorldElevation;
    use crate::params::PlanetParams;
    use crate::terrain::{SyntheticWorldKind, generate_synthetic_world};

    #[test]
    fn midlatitude_west_coast_is_warmer_in_winter_than_east_coast_and_interior_has_wider_swing() {
        // Large mid-latitude NH continent (`25°N..68°N`, `-40°..+80°`) flanked by oceans.
        let edit = Grid::from_fn(144, 72, |x, y| {
            let lat = crate::grid::lat_deg_for_row(y, 72);
            let lon = crate::grid::lon_deg_for_col(x, 144);
            if (25.0..=68.0).contains(&lat) && (-40.0..=80.0).contains(&lon) {
                200.0_f32
            } else {
                -3_000.0_f32
            }
        })
        .unwrap();
        let world = WorldElevation::new(edit).unwrap();
        let sim = simulate_climate(
            &world,
            &PlanetParams::default(),
            &SimConfig::new(72, 36),
            &mut NoopObserver,
        )
        .unwrap();

        assert!(sim.is_valid());

        // At 50°N in January, windward west coast (-32°) inherits maritime warmth vs leeward east coast (+72°).
        let t_west_jan = sim.temperature.sample_point_c(0, 50.0, -32.0, 200.0);
        let t_east_jan = sim.temperature.sample_point_c(0, 50.0, 72.0, 200.0);
        assert!(
            t_west_jan > t_east_jan + 6.0,
            "expected maritime west coast warmer in Jan: west={t_west_jan:.1}C, east={t_east_jan:.1}C"
        );

        // Deep continental interior at 58°N (+20°) has much larger seasonal swing than west coast.
        let interior_swing = sim.temperature.sample_point_c(6, 58.0, 20.0, 200.0)
            - sim.temperature.sample_point_c(0, 58.0, 20.0, 200.0);
        let coast_swing = sim.temperature.sample_point_c(6, 50.0, -32.0, 200.0)
            - sim.temperature.sample_point_c(0, 50.0, -32.0, 200.0);
        assert!(
            interior_swing > 32.0 && interior_swing > coast_swing + 8.0,
            "expected strong continental seasonality: interior={interior_swing:.1}C, coast={coast_swing:.1}C"
        );
    }

    #[test]
    fn lapse_rate_downscaling_cools_mountains_and_respects_global_temp_and_tilt() {
        let world = generate_synthetic_world(
            SyntheticWorldKind::Cordillera,
            128,
            64,
            SyntheticWorldKind::Cordillera.default_seed(),
        )
        .unwrap();
        let cfg = SimConfig::new(72, 36);

        let sim =
            simulate_climate(&world, &PlanetParams::default(), &cfg, &mut NoopObserver).unwrap();
        let edit_elev = world.effective_grid(0.0);
        let high_res_jul = sim.temperature.downscale_month_c(6, &edit_elev).unwrap();
        assert_eq!(high_res_jul.width(), 128);
        assert_eq!(high_res_jul.height(), 64);
        assert!(high_res_jul.is_all_finite());

        // Compare two exact same lat/lon points at sea level vs 4000m elevation:
        let t_low = sim.temperature.sample_point_c(6, 15.0, 0.0, 0.0);
        let t_high = sim.temperature.sample_point_c(6, 15.0, 0.0, 4_000.0);
        let expected_drop = 4_000.0 * STANDARD_LAPSE_RATE_C_PER_M;
        assert!(
            ((t_low - t_high) - expected_drop).abs() < 1.0e-3,
            "expected exact lapse drop {expected_drop}, got {}",
            t_low - t_high
        );

        // Global temperature offset shifts mean surface temperature monotonically.
        let cold = simulate_climate(
            &world,
            &PlanetParams {
                global_temp_offset_c: -6.0,
                ..PlanetParams::default()
            },
            &cfg,
            &mut NoopObserver,
        )
        .unwrap();
        let warm = simulate_climate(
            &world,
            &PlanetParams {
                global_temp_offset_c: 6.0,
                ..PlanetParams::default()
            },
            &cfg,
            &mut NoopObserver,
        )
        .unwrap();
        let m_cold = cold
            .temperature
            .annual_mean_surface_temp_c()
            .area_weighted_mean();
        let m_warm = warm
            .temperature
            .annual_mean_surface_temp_c()
            .area_weighted_mean();
        assert!(
            m_warm > m_cold + 9.0,
            "expected monotonic global warming: cold={m_cold:.2}C, warm={m_warm:.2}C"
        );
    }

    #[test]
    fn sea_ice_edge_has_no_air_temperature_cliff_at_any_sim_resolution() {
        let world = WorldElevation::new(Grid::new(64, 32, -4_000.0_f32).unwrap()).unwrap();
        for (w, h) in [(180, 90), (360, 180)] {
            let sim = simulate_climate(
                &world,
                &PlanetParams::default(),
                &SimConfig::new(w, h),
                &mut NoopObserver,
            )
            .unwrap();
            for month in [0, 3, 6, 9] {
                let ice = &sim.ocean.sea_ice_fraction_monthly[month];
                let air = &sim.temperature.sealevel_temp_monthly_c[month];
                assert!(ice.as_slice().iter().any(|&f| f > 0.9), "expected sea ice");

                // Per-distance bound: a hard ice switch steepens without limit as cells shrink.
                let row_spacing_100km = air.dy_m() / 1.0e5;
                let max_gradient_c = (0..h - 1)
                    .map(|y| f64::from((air.get(0, y) - air.get(0, y + 1)).abs()))
                    .fold(0.0, f64::max)
                    / row_spacing_100km;
                assert!(
                    max_gradient_c < 4.0,
                    "{w}x{h} month {month}: {max_gradient_c:.1} °C/100 km across the ice edge"
                );
            }
            // Winter pack ice still decouples polar air from -1.8 °C seawater.
            assert!(sim.temperature.sample_point_c(0, 85.0, 0.0, 0.0) < -12.0);
        }
    }

    #[test]
    fn winter_continental_air_cools_the_sea_downwind_of_an_east_coast() {
        // Mid-latitude NH continent (`35°N..60°N`, `-60°..+60°`) under winter westerlies.
        let edit = Grid::from_fn(144, 72, |x, y| {
            let lat = crate::grid::lat_deg_for_row(y, 72);
            let lon = crate::grid::lon_deg_for_col(x, 144);
            if (35.0..=60.0).contains(&lat) && (-60.0..=60.0).contains(&lon) {
                200.0_f32
            } else {
                -3_000.0_f32
            }
        })
        .unwrap();
        let sim = simulate_climate(
            &WorldElevation::new(edit).unwrap(),
            &PlanetParams::default(),
            &SimConfig::new(72, 36),
            &mut NoopObserver,
        )
        .unwrap();

        // Air-minus-sea January temperature at 47.5°N, just offshore and far out to sea.
        let air_minus_sea_c = |lon: f64| {
            sim.temperature.sample_point_c(0, 47.5, lon, 0.0)
                - sim.ocean.sst_monthly_c[0].sample_bilinear(47.5, lon)
        };
        let offshore = air_minus_sea_c(67.5);
        let remote = air_minus_sea_c(150.0);
        assert!(
            offshore < -1.0 && offshore < remote - 1.0,
            "expected cold offshore outflow: offshore={offshore:.2}C, remote={remote:.2}C"
        );
        assert!(
            remote.abs() < 1.5,
            "expected remote marine air near SST, got {remote:.2}C"
        );
    }

    #[test]
    fn implicit_evap_equilibrium_satisfies_surface_energy_balance_across_regimes() {
        let soil = SoilBucketParams::default();
        let mm_to_c = (LATENT_HEAT_MJ_M2_MM * 1.0e6 / SECONDS_PER_MONTH) / 9.0;

        // Cover warm wet (P >= PET), water-limited (draw < W), bucket-exhausted (draw == W),
        // dry desert, frozen, and the steep `-2..+2 °C` thaw ramp where un-damped Picard
        // iteration oscillates into a frozen 2-cycle.
        let cases = [
            (38.0, 10.0, 260.0, 140.0),
            (36.0, 9.5, 40.0, 90.0),
            (40.0, 10.5, 5.0, 15.0),
            (25.0, 8.0, 0.0, 0.0),
            (-8.0, 4.0, 80.0, 100.0),
            (0.0, 8.0, 200.0, 150.0),
            (1.0, 8.0, 200.0, 150.0),
            (2.0, 8.0, 200.0, 150.0),
            (3.0, 8.0, 200.0, 150.0),
            (4.0, 8.0, 200.0, 150.0),
            (5.0, 8.0, 200.0, 150.0),
        ];
        for (t_dry, r_net, precip, init_w) in cases {
            let pet_eq = equilibrium_pet_month_mm(t_dry, r_net, precip, init_w, soil, mm_to_c);
            let mut w = init_w;
            let (runoff, aet) = step_soil_bucket_with_evap(&mut w, precip, pet_eq, soil);
            assert!(runoff >= 0.0 && aet >= 0.0);
            let t_eq = t_dry - mm_to_c * aet;
            let pet_check = priestley_taylor_pet_month_mm(t_eq, r_net);
            assert!(
                (pet_eq - pet_check).abs() < 1.0e-2,
                "fixed point violated for ({t_dry}, {r_net}, {precip}, {init_w}): t_eq={t_eq:.4}, pet_eq={pet_eq:.4}, pet_check={pet_check:.4}"
            );
            if t_dry > -2.0 {
                assert!(
                    t_eq > -2.0 && t_eq <= t_dry + 1.0e-9,
                    "equilibrium temperature out of physical bounds for T_dry={t_dry}: t_eq={t_eq:.4}"
                );
            }
        }
    }
}
