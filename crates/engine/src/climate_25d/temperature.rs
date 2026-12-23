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
    AtmosphereClimate, MONTHS_PER_YEAR, OceanClimate, STANDARD_LAPSE_RATE_C_PER_M, SimObserver,
    SimProgress, SimStage, TemperatureClimate, apply_lapse_rate_c, into_monthly,
};
use crate::climate_25d::lake_surface::LakeSurface;
use crate::climate_25d::ocean::SEAWATER_FREEZING_C;
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::params::PlanetParams;
use crate::solar::{daily_insolation_geom, solar_declination_rad};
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
}

impl Default for Temperature25dConfig {
    fn default() -> Self {
        Self {
            seasonal_lag_days: 22.0,
            t_rad_peak_c: 36.2,
            t_rad_polar_night_c: -44.0,
            t_rad_insol_power: 0.50,
            seasonal_insol_buffering: 0.28,
            air_diffusivity_m2ps: 4.0e5,
            land_restoring_time_s: 1.2 * 86_400.0,
            marine_restoring_time_s: 0.5 * 86_400.0,
            sea_ice_insulation_factor: 0.72,
            lapse_rate_c_per_m: STANDARD_LAPSE_RATE_C_PER_M,
        }
    }
}

/// Evaluates daily-mean absorbed orbital insolation index weighted for surface air equilibrium
/// (combines exact hour-angle solar integral, noon zenith transmission, and polar albedo).
#[must_use]
fn surface_insolation_index(lat_rad: f64, dec_rad: f64) -> f64 {
    let raw_i = daily_insolation_geom(lat_rad, dec_rad);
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

/// Borrowed upstream fields and solver config for running Stage 1.3.
pub(crate) struct TemperatureStageInputs<'a> {
    pub(crate) geom: &'a SphericalGeometry,
    pub(crate) sim_elevation_m: &'a Grid<f32>,
    pub(crate) ocean_mask: &'a Grid<u8>,
    pub(crate) ocean: &'a OceanClimate,
    pub(crate) atmosphere: &'a AtmosphereClimate,
    pub(crate) params: &'a PlanetParams,
    pub(crate) cfg: &'a Temperature25dConfig,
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
    annual_insol_by_row: &'a [f64],
    dec_months: [f64; MONTHS_PER_YEAR],
    temp_offset_c: f64,
    inv_tau_land: f64,
    inv_tau_marine: f64,
    cfg: &'a Temperature25dConfig,
    solver_cfg: PdeSolverConfig,
    lakes: Option<&'a LakeSurface>,
}

fn solve_temperature_month(
    month: usize,
    ctx: &TemperatureMonthCtx<'_>,
) -> Result<(Grid<f32>, Grid<f32>), EngineError> {
    let (w, h) = (ctx.geom.width(), ctx.geom.height());
    let n = w * h;
    let dec_rad = ctx.dec_months[month];
    let sst_s = ctx.ocean.sst_monthly_c[month].as_slice();
    let ice_s = ctx.ocean.sea_ice_fraction_monthly[month].as_slice();

    let mut source_data = Vec::with_capacity(n);
    let mut guess_data = Vec::with_capacity(n);

    for (y, &ann_insol) in ctx.annual_insol_by_row.iter().enumerate() {
        let lat_rad = ctx.geom.lat_rad(y);
        let t_rad =
            radiative_land_equilibrium_c(lat_rad, dec_rad, ann_insol, ctx.temp_offset_c, ctx.cfg);
        let row_off = y * w;
        for x in 0..w {
            let idx = row_off + x;
            let (target_c, inv_tau) = if ctx.mask_s[idx] == 0 {
                (t_rad, ctx.inv_tau_land)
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
        params,
        cfg,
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

    let dec_months: [f64; MONTHS_PER_YEAR] = std::array::from_fn(|m| {
        solar_declination_rad(m, params.axial_tilt_deg, cfg.seasonal_lag_days)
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

    let ctx = TemperatureMonthCtx {
        geom,
        cells: &cells,
        k_air: &k_air,
        restoring_inv_s: &restoring_inv_s,
        mask_s: ocean_mask.as_slice(),
        elev_s: sim_elevation_m.as_slice(),
        ocean,
        atmosphere,
        annual_insol_by_row: &annual_insol_by_row,
        dec_months,
        temp_offset_c: f64::from(params.global_temp_offset_c),
        inv_tau_land,
        inv_tau_marine,
        cfg,
        solver_cfg,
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
    })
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
}
