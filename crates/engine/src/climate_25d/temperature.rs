//! Stage 1.3 — Seasonal surface air temperature and elevation lapse-rate downscaling.
//!
//! For each month `m in 0..12` on the simulation grid:
//! 1. Computes orbital radiative-equilibrium sea-level land temperature `T_rad(φ, m)` from exact
//!    daily-mean insolation (`axial_tilt_deg` + `global_temp_offset_c`).
//! 2. Solves the steady-state maritime advection–diffusion–restoring PDE on land cells
//!    (`u · ∇T - K_T ∇²T + (T - T_rad) / τ_land = 0`), with ocean cells pinned as Dirichlet
//!    boundaries (open ocean = Stage 1.1 SST; sea-ice-covered ocean blended toward cold polar
//!    radiative skin temperature so Arctic coastlines freeze realistically in winter).
//! 3. Applies the environmental lapse rate (`-6.5 °C/km`) over land for sim-grid surface
//!    temperature; edit-grid downscaling is evaluated on demand via
//!    [`TemperatureClimate::downscale_month_c`].

use rayon::prelude::*;

use crate::climate::{
    AtmosphereClimate, MONTHS_PER_YEAR, OceanClimate, STANDARD_LAPSE_RATE_C_PER_M, SimObserver,
    SimProgress, SimStage, TemperatureClimate,
};
use crate::climate_25d::atmosphere::atmospheric_declination_rad;
use crate::climate_25d::ocean::SEAWATER_FREEZING_C;
use crate::error::EngineError;
use crate::grid::Grid;
use crate::params::PlanetParams;
use crate::spherical_pde::{
    AdvectionForm, CellKind, PdeSolverConfig, SphericalGeometry, SphericalPdeSpec,
    solve_spherical_pde_sequential,
};

/// Internal physical tuning parameters for Stage 1.3 (kept separate from [`PlanetParams`]).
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
    /// Horizontal synoptic eddy thermal diffusivity over land (`m²/s`).
    pub land_diffusivity_m2ps: f64,
    /// Radiative restoring timescale of continental boundary-layer air (`s`).
    pub land_restoring_time_s: f64,
    /// Fraction `[0, 1]` by which air over sea-ice-covered ocean (`SST <= -1.75 °C`) decouples
    /// from `-1.8 °C` seawater toward cold polar radiative equilibrium.
    pub sea_ice_insulation_factor: f64,
    /// Environmental elevation lapse rate (`°C / m`, default `0.0065` = `6.5 °C / km`).
    pub lapse_rate_c_per_m: f32,
}

impl Default for Temperature25dConfig {
    fn default() -> Self {
        Self {
            seasonal_lag_days: 22.0,
            t_rad_peak_c: 36.2,
            t_rad_polar_night_c: -44.0,
            t_rad_insol_power: 0.50,
            seasonal_insol_buffering: 0.28,
            land_diffusivity_m2ps: 4.0e5,
            land_restoring_time_s: 1.2 * 86_400.0,
            sea_ice_insulation_factor: 0.72,
            lapse_rate_c_per_m: STANDARD_LAPSE_RATE_C_PER_M,
        }
    }
}

/// Evaluates daily-mean absorbed orbital insolation index weighted for surface air equilibrium
/// (combines exact hour-angle solar integral, noon zenith transmission, and polar albedo).
#[must_use]
fn surface_insolation_index(lat_rad: f64, dec_rad: f64) -> f64 {
    let cos_h0 = (-lat_rad.tan() * dec_rad.tan()).clamp(-1.0, 1.0);
    let h0 = cos_h0.acos();
    let raw_i =
        (h0 * lat_rad.sin() * dec_rad.sin() + lat_rad.cos() * dec_rad.cos() * h0.sin()).max(0.0);
    let cos_noon = (lat_rad - dec_rad).cos().max(0.0);
    let transmission = 0.40 + 0.60 * cos_noon;
    let sin_lat = lat_rad.sin();
    let albedo_retention = 1.0 - 0.35 * sin_lat * sin_lat;
    raw_i * transmission * albedo_retention
}

/// Evaluates sea-level radiative equilibrium land temperature `T_rad(φ, m)` (`°C`), blending
/// monthly orbital insolation with annual-mean insolation (`seasonal_insol_buffering`) to
/// represent soil heat capacity and atmospheric meridional heat buffering.
#[must_use]
fn radiative_land_equilibrium_c(
    lat_rad: f64,
    dec_rad: f64,
    annual_mean_insol: f64,
    global_temp_offset_c: f64,
    cfg: &Temperature25dConfig,
) -> f64 {
    let monthly_insol = surface_insolation_index(lat_rad, dec_rad);
    let buf = cfg.seasonal_insol_buffering.clamp(0.0, 0.75);
    let eff_insol = (1.0 - buf) * monthly_insol + buf * annual_mean_insol;
    // Keep Earth-obliquity normalization anchored at 1.02 so seasonal buffering preserves
    // realistic global mean surface temperature (~15 °C).
    let norm = (eff_insol / 1.02).clamp(0.0, 1.35);
    let span = cfg.t_rad_peak_c - cfg.t_rad_polar_night_c;
    cfg.t_rad_polar_night_c + span * norm.powf(cfg.t_rad_insol_power) + global_temp_offset_c
}

/// Runs Stage 1.3: computes 12 monthly sea-level and surface air temperature grids on `geom`.
#[expect(
    clippy::too_many_arguments,
    reason = "stage solver takes explicit immutable upstream climate fields"
)]
pub(crate) fn solve_temperature_stage(
    geom: &SphericalGeometry,
    sim_elevation_m: &Grid<f32>,
    ocean_mask: &Grid<u8>,
    ocean: &OceanClimate,
    atmosphere: &AtmosphereClimate,
    params: &PlanetParams,
    cfg: &Temperature25dConfig,
    observer: &mut dyn SimObserver,
) -> Result<TemperatureClimate, EngineError> {
    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    let w = geom.width();
    let h = geom.height();
    let n = w * h;

    let k_land = Grid::new(w, h, to_f32(cfg.land_diffusivity_m2ps))?;
    let inv_tau = 1.0 / cfg.land_restoring_time_s;
    let r_land = Grid::new(w, h, to_f32(inv_tau))?;
    let solver_cfg = PdeSolverConfig {
        relative_tolerance: 1.0e-5,
        absolute_tolerance: 1.0e-10,
        max_iterations: 300,
    };

    let temp_offset_c = f64::from(params.global_temp_offset_c);
    let mask_s = ocean_mask.as_slice();
    let elev_s = sim_elevation_m.as_slice();
    let lapse = cfg.lapse_rate_c_per_m;
    let freeze_threshold = SEAWATER_FREEZING_C + 0.05;

    // Precompute annual-mean absorbed insolation per latitude row for thermal buffering.
    let dec_months: [f64; MONTHS_PER_YEAR] = std::array::from_fn(|m| {
        atmospheric_declination_rad(m, params.axial_tilt_deg, cfg.seasonal_lag_days)
    });
    let annual_insol_by_row: Vec<f64> = (0..h)
        .map(|y| {
            let lat_rad = geom.lat_rad(y);
            dec_months
                .iter()
                .map(|&d| surface_insolation_index(lat_rad, d))
                .sum::<f64>()
                / MONTHS_PER_YEAR as f64
        })
        .collect();

    observer.on_progress(SimProgress {
        stage: SimStage::SurfaceTemperature,
        fraction: 0.42,
        message: "Solving seasonal surface temperature & maritime advection",
    });

    // All 12 months are physically independent; solve concurrently across CPU cores using
    // sequential inner loops (eliminating fine-grained rayon synchronization overhead).
    let monthly_results: Vec<(Grid<f32>, Grid<f32>)> = (0..MONTHS_PER_YEAR)
        .into_par_iter()
        .map(|month| -> Result<(Grid<f32>, Grid<f32>), EngineError> {
            let dec_rad = dec_months[month];
            let sst_s = ocean.sst_monthly_c[month].as_slice();

            let mut cell_kinds = Vec::with_capacity(n);
            let mut source_data = Vec::with_capacity(n);
            let mut guess_data = Vec::with_capacity(n);

            for (y, &ann_insol) in annual_insol_by_row.iter().enumerate() {
                let lat_rad = geom.lat_rad(y);
                let t_rad =
                    radiative_land_equilibrium_c(lat_rad, dec_rad, ann_insol, temp_offset_c, cfg);
                let row_off = y * w;
                for x in 0..w {
                    let idx = row_off + x;
                    if mask_s[idx] == 0 {
                        cell_kinds.push(CellKind::Active);
                        source_data.push(to_f32(t_rad * inv_tau));
                        guess_data.push(to_f32(t_rad));
                    } else {
                        let sst_val = sst_s[idx];
                        let ocean_air_c = if sst_val <= freeze_threshold {
                            // Sea ice insulates winter polar air from liquid seawater.
                            let freeze_f64 = f64::from(SEAWATER_FREEZING_C);
                            let cold_delta = (t_rad - freeze_f64).min(0.0);
                            freeze_f64 + cfg.sea_ice_insulation_factor * cold_delta
                        } else {
                            f64::from(sst_val)
                        };
                        cell_kinds.push(CellKind::Dirichlet(ocean_air_c));
                        source_data.push(0.0);
                        guess_data.push(to_f32(ocean_air_c));
                    }
                }
            }

            let cells = Grid::from_vec(w, h, cell_kinds)?;
            let source = Grid::from_vec(w, h, source_data)?;
            let guess = Grid::from_vec(w, h, guess_data)?;

            let sol = solve_spherical_pde_sequential(
                geom,
                &SphericalPdeSpec {
                    advection_form: AdvectionForm::Advective,
                    cells: &cells,
                    u_mps: &atmosphere.wind_u_monthly_mps[month],
                    v_mps: &atmosphere.wind_v_monthly_mps[month],
                    diffusivity_m2ps: &k_land,
                    reaction_inv_s: &r_land,
                    source_per_s: &source,
                    initial_guess: Some(&guess),
                },
                solver_cfg,
            )?;

            let sealevel_grid = sol.field;
            let mut surface_data = Vec::with_capacity(n);
            for (&t_sl, &elev_m) in sealevel_grid.as_slice().iter().zip(elev_s.iter()) {
                let t_surf = if elev_m > 0.0 {
                    t_sl - lapse * elev_m
                } else {
                    t_sl
                };
                surface_data.push(t_surf);
            }
            let surface_grid = Grid::from_vec(w, h, surface_data)?;
            Ok((sealevel_grid, surface_grid))
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut sealevel_months: Vec<Grid<f32>> = Vec::with_capacity(MONTHS_PER_YEAR);
    let mut surface_months: Vec<Grid<f32>> = Vec::with_capacity(MONTHS_PER_YEAR);
    for (sealevel_grid, surface_grid) in monthly_results {
        sealevel_months.push(sealevel_grid);
        surface_months.push(surface_grid);
    }

    let sealevel_temp_monthly_c: [Grid<f32>; MONTHS_PER_YEAR] = sealevel_months
        .try_into()
        .map_err(|_| EngineError::BufferLengthMismatch {
            expected: MONTHS_PER_YEAR,
            actual: 0,
        })?;
    let surface_temp_monthly_c: [Grid<f32>; MONTHS_PER_YEAR] =
        surface_months
            .try_into()
            .map_err(|_| EngineError::BufferLengthMismatch {
                expected: MONTHS_PER_YEAR,
                actual: 0,
            })?;

    Ok(TemperatureClimate {
        sealevel_temp_monthly_c,
        surface_temp_monthly_c,
        lapse_rate_c_per_m: lapse,
    })
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "temperature solver fields convert from f64 precision to f32 grid storage"
)]
const fn to_f32(v: f64) -> f32 {
    v as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::climate::{NoopObserver, SimConfig};
    use crate::climate_25d::simulate_climate;
    use crate::elevation::WorldElevation;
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
}
