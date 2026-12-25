//! Stage 1.2 — Seasonal surface pressure and geostrophic + Ekman surface winds.
//!
//! For each month `m in 0..12` on the simulation grid:
//! 1. Computes baseline zonal sea-level pressure belts `P_zonal(φ, m)` migrating seasonally with
//!    solar declination × `axial_tilt_deg` (equatorial ITCZ trough, subtropical highs, subpolar
//!    lows, and polar highs).
//! 2. Computes land–sea thermal contrast relative to Stage 1.1 ocean SST, smooths it over a
//!    physical synoptic length scale `L_smooth` via a spherical Helmholtz PDE, and converts it
//!    into seasonal continental lows (summer monsoons) and highs (winter anticyclones) plus
//!    compensating oceanic subtropical highs / subpolar lows.
//! 3. Solves the exact per-cell 2×2 algebraic Coriolis + Ekman friction wind balance
//!    `f k×u + κ u = -(1/ρ) ∇P` with higher drag `κ` over land and mountains—smoothly yielding
//!    trade winds, westerlies, anticyclones, and cross-equatorial monsoon flow without any
//!    equatorial singularity.

use rayon::prelude::*;

use crate::climate::{
    AtmosphereClimate, MONTHS_PER_YEAR, OceanClimate, STANDARD_LAPSE_RATE_C_PER_M, SimObserver,
    SimProgress, SimStage, into_monthly,
};
use crate::climate_25d::{saturate_speed, zonal_ocean_mean};
use crate::error::EngineError;
use crate::grid::{EARTH_OMEGA_RAD_PER_S, Grid, to_f32};
use crate::math::smoothstep;
use crate::params::PlanetParams;
use crate::solar::{
    LandRadiativeParams, land_insolation_climatology, radiative_land_equilibrium_c,
    solar_declination_rad,
};
use crate::spherical_pde::{
    AdvectionForm, CellKind, PdeSolverConfig, PreparedSphericalPde, SphericalGeometry,
};

/// Standard mean sea-level atmospheric pressure (`Pa`).
pub const STANDARD_SEA_LEVEL_PRESSURE_PA: f64 = 101_325.0;

/// Reference near-surface air density (`kg/m³`).
const AIR_DENSITY_KG_M3: f64 = 1.225;

/// Subgrid convective/turbulent gustiness velocity (`m/s`, Beljaars 1995) in the bulk aerodynamic
/// drag law `κ_aero = c_d √(|u|² + U_gust²)`. Keeps wind smooth (`C∞`) across calm pressure troughs
/// (`f → 0`, `∇P → 0`) with no zero-wind divergence cusp.
const SURFACE_GUSTINESS_MPS: f64 = 1.8;

/// Elevation-lapsed annual-mean surface temperature ramp (`°C`, relative to
/// `global_temp_offset_c`) isolating perennial tropical lowlands (`22.5–28.0 °C`) for
/// tropical canopy and deep-convection boundary-layer momentum damping. Zero everywhere poleward
/// of ~30° and on high plateaus across `axial_tilt_deg ∈ [10°, 35°]`.
const TROPICAL_CANOPY_TEMP_MIN_C: f64 = 22.5;
const TROPICAL_CANOPY_TEMP_FULL_C: f64 = 28.0;

/// Internal physical tuning parameters for Stage 1.2 (kept separate from [`PlanetParams`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Atmosphere25dConfig {
    /// Seasonal lag of atmospheric pressure belts and continental heating behind solstice (`days`).
    pub seasonal_lag_days: f64,
    /// Fraction of solar declination migrated by the equatorial ITCZ pressure trough.
    pub itcz_migration_factor: f64,
    /// Fraction of solar declination migrated by subtropical & subpolar zonal belts.
    pub belt_migration_factor: f64,
    /// Equatorial ITCZ trough amplitude (`Pa`, negative).
    pub itcz_trough_pa: f64,
    /// Subtropical high belt amplitude (`Pa`, positive).
    pub subtropical_high_pa: f64,
    /// Subpolar low belt amplitude (`Pa`, negative).
    pub subpolar_low_pa: f64,
    /// Polar high cap amplitude (`Pa`, positive).
    pub polar_high_pa: f64,
    /// Synoptic Helmholtz smoothing length scale for thermal pressure anomalies (`m`).
    pub thermal_smooth_length_m: f64,
    /// Pressure sensitivity to smoothed land–sea thermal contrast (`Pa / °C`).
    pub thermal_pressure_pa_per_c: f64,
    /// Weight (`[0, 1]`) on the zonal-anomaly component vs. raw thermal contrast so continents
    /// and adjacent ocean basins develop compensating highs and lows.
    pub zonal_contrast_weight: f64,
    /// Bulk aerodynamic surface drag `C_D / H` over open ocean (`m⁻¹`).
    pub bulk_drag_ocean_inv_m: f64,
    /// Base bulk aerodynamic surface drag `C_D / H` over flat land (`m⁻¹`).
    pub bulk_drag_land_inv_m: f64,
    /// Additional orographic bulk drag `C_D / H` per `2500 m` of terrain elevation (`m⁻¹`).
    pub bulk_drag_orog_inv_m: f64,
    /// Deep-convective & canopy boundary-layer momentum damping (`s⁻¹`) over perennial tropical
    /// lowlands (elevation-lapsed annual-mean `T_sfc >= 28 °C`, ramped from `22.5 °C`).
    pub convective_drag_inv_s: f64,
    /// Maximum near-surface wind speed (`m/s`) via smooth `tanh` saturation.
    pub max_wind_speed_mps: f64,
}

impl Default for Atmosphere25dConfig {
    fn default() -> Self {
        Self {
            seasonal_lag_days: 22.0,
            itcz_migration_factor: 0.48,
            belt_migration_factor: 0.30,
            itcz_trough_pa: -240.0,
            subtropical_high_pa: 680.0,
            subpolar_low_pa: -1_250.0,
            polar_high_pa: 300.0,
            thermal_smooth_length_m: 1_350_000.0,
            thermal_pressure_pa_per_c: 215.0,
            zonal_contrast_weight: 0.45,
            bulk_drag_ocean_inv_m: 2.6e-6,
            bulk_drag_land_inv_m: 7.5e-6,
            bulk_drag_orog_inv_m: 6.5e-6,
            convective_drag_inv_s: 8.0e-5,
            max_wind_speed_mps: 22.0,
        }
    }
}

/// Evaluates baseline zonal sea-level pressure `P_zonal(φ, m)` in Pascals.
///
/// Combines the migrating equatorial ITCZ trough, NH/SH subtropical high belts, NH/SH subpolar
/// low troughs (slightly deeper in the winter hemisphere), and polar high caps.
#[must_use]
pub(crate) fn zonal_pressure_pa(lat_rad: f64, dec_rad: f64, cfg: &Atmosphere25dConfig) -> f64 {
    let lat_deg = lat_rad.to_degrees();
    let dec_deg = dec_rad.to_degrees();

    let itcz_lat = cfg.itcz_migration_factor * dec_deg;
    let shift_belt = cfg.belt_migration_factor * dec_deg;

    // Equatorial ITCZ trough
    let itcz = cfg.itcz_trough_pa * (-((lat_deg - itcz_lat) / 13.0).powi(2)).exp();

    // NH & SH subtropical highs (slightly stronger in the summer hemisphere)
    let nh_summer = (dec_deg / 23.44).clamp(-1.5, 1.5);
    let st_nh_lat = 31.0 + shift_belt;
    let st_sh_lat = -31.0 + shift_belt;
    let st_nh = cfg.subtropical_high_pa
        * (1.0 + 0.12 * nh_summer)
        * (-((lat_deg - st_nh_lat) / 12.5).powi(2)).exp();
    let st_sh = cfg.subtropical_high_pa
        * (1.0 - 0.12 * nh_summer)
        * (-((lat_deg - st_sh_lat) / 12.5).powi(2)).exp();

    // NH & SH subpolar lows (deeper in the winter hemisphere)
    let sp_nh_lat = 61.0 + 0.18 * dec_deg;
    let sp_sh_lat = -61.0 + 0.18 * dec_deg;
    let sp_nh = cfg.subpolar_low_pa
        * (1.0 - 0.18 * nh_summer)
        * (-((lat_deg - sp_nh_lat) / 11.5).powi(2)).exp();
    let sp_sh = cfg.subpolar_low_pa
        * (1.0 + 0.18 * nh_summer)
        * (-((lat_deg - sp_sh_lat) / 11.5).powi(2)).exp();

    // Polar highs (smoothly centered at ±90°)
    let polar_nh = cfg.polar_high_pa * (-((90.0 - lat_deg) / 12.0).powi(2)).exp();
    let polar_sh = cfg.polar_high_pa * (-((90.0 + lat_deg) / 12.0).powi(2)).exp();

    STANDARD_SEA_LEVEL_PRESSURE_PA + itcz + st_nh + st_sh + sp_nh + sp_sh + polar_nh + polar_sh
}

struct AtmosphereMonthOutput {
    pressure: Grid<f32>,
    wind_u: Grid<f32>,
    wind_v: Grid<f32>,
}

/// Borrowed upstream fields and solver config for running Stage 1.2.
pub(crate) struct AtmosphereStageInputs<'a> {
    pub(crate) geom: &'a SphericalGeometry,
    pub(crate) sim_elevation_m: &'a Grid<f32>,
    pub(crate) ocean_mask: &'a Grid<u8>,
    pub(crate) ocean: &'a OceanClimate,
    pub(crate) params: &'a PlanetParams,
    pub(crate) cfg: &'a Atmosphere25dConfig,
    pub(crate) land_radiative: &'a LandRadiativeParams,
}

/// Runs Stage 1.2: computes 12 monthly surface pressure and near-surface wind grids on `geom`.
pub(crate) fn solve_atmosphere_stage(
    inputs: &AtmosphereStageInputs<'_>,
    observer: &mut dyn SimObserver,
) -> Result<AtmosphereClimate, EngineError> {
    let &AtmosphereStageInputs {
        geom,
        sim_elevation_m,
        ocean_mask,
        ocean,
        params,
        cfg,
        land_radiative,
    } = inputs;
    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    let w = geom.width();
    let h = geom.height();

    // Precompute Helmholtz smoothing inputs (shared across all 12 months).
    // Solves `(1 - L² ∇²) q = ΔT_raw` scaled by `1e-6 s⁻¹` so coefficients stay well-conditioned.
    let scale_inv_s = 1.0e-6_f64;
    let smooth_cells = Grid::new(w, h, CellKind::Active)?;
    let zero_vel = Grid::new(w, h, 0.0_f32)?;
    let smooth_k = Grid::new(
        w,
        h,
        to_f32(cfg.thermal_smooth_length_m * cfg.thermal_smooth_length_m * scale_inv_s),
    )?;
    let smooth_r = Grid::new(w, h, to_f32(scale_inv_s))?;
    let smooth_solver_cfg = PdeSolverConfig {
        relative_tolerance: 1.0e-4,
        absolute_tolerance: 1.0e-9,
        max_iterations: 200,
    };

    // Precompute per-cell bulk aerodynamic drag `c_d(x, y) = C_D / H` (higher over land/mountains)
    // and perennial tropical lowland convective/canopy damping (elevation-lapsed coldest-month T).
    let bulk_drag_grid = build_bulk_drag_field(sim_elevation_m, ocean_mask, cfg);
    let (land_dec_months, annual_insol_by_row) = land_insolation_climatology(
        geom,
        params.axial_tilt_deg,
        land_radiative.seasonal_lag_days,
    );
    let temp_offset_c = f64::from(params.global_temp_offset_c);
    let baselines = build_annual_thermal_baselines(
        geom,
        ocean_mask,
        ocean,
        &land_dec_months,
        &annual_insol_by_row,
        temp_offset_c,
        land_radiative,
    );
    let conv_drag_grid = build_convective_drag_field(
        sim_elevation_m,
        ocean_mask,
        &baselines.annual_land_temp_rel_by_row,
        cfg,
    );

    observer.on_progress(SimProgress {
        stage: SimStage::SurfacePressureAndWinds,
        fraction: 0.24,
        message: "Solving seasonal surface pressure & Ekman winds",
    });

    // All 12 months share the identical symmetric Helmholtz operator `(1 - L² ∇²)`: assemble and
    // factor once, then solve all 12 months in parallel.
    let prepared_helmholtz = PreparedSphericalPde::prepare(
        geom,
        AdvectionForm::Advective,
        &smooth_cells,
        &zero_vel,
        &zero_vel,
        &smooth_k,
        &smooth_r,
    )?;

    let ctx = AtmosphereMonthCtx {
        geom,
        mask_s: ocean_mask.as_slice(),
        ocean,
        params,
        cfg,
        land_radiative,
        land_dec_months,
        annual_insol_by_row: &annual_insol_by_row,
        zonal_sst_by_month: &baselines.zonal_sst_by_month,
        warm_baseline_offset_by_row: &baselines.warm_baseline_offset_by_row,
        prepared_helmholtz: &prepared_helmholtz,
        bulk_drag_grid: &bulk_drag_grid,
        conv_drag_grid: &conv_drag_grid,
        scale_inv_s,
        smooth_solver_cfg,
    };
    let monthly_results: Vec<AtmosphereMonthOutput> = (0..MONTHS_PER_YEAR)
        .into_par_iter()
        .map(|month| solve_atmosphere_month(month, &ctx))
        .collect::<Result<Vec<_>, _>>()?;

    let mut pressure_months: Vec<Grid<f32>> = Vec::with_capacity(MONTHS_PER_YEAR);
    let mut wind_u_months: Vec<Grid<f32>> = Vec::with_capacity(MONTHS_PER_YEAR);
    let mut wind_v_months: Vec<Grid<f32>> = Vec::with_capacity(MONTHS_PER_YEAR);
    for m in monthly_results {
        pressure_months.push(m.pressure);
        wind_u_months.push(m.wind_u);
        wind_v_months.push(m.wind_v);
    }

    Ok(AtmosphereClimate {
        pressure_monthly_pa: into_monthly(pressure_months)?,
        wind_u_monthly_mps: into_monthly(wind_u_months)?,
        wind_v_monthly_mps: into_monthly(wind_v_months)?,
    })
}

struct AtmosphereMonthCtx<'a> {
    geom: &'a SphericalGeometry,
    mask_s: &'a [u8],
    ocean: &'a OceanClimate,
    params: &'a PlanetParams,
    cfg: &'a Atmosphere25dConfig,
    land_radiative: &'a LandRadiativeParams,
    land_dec_months: [f64; MONTHS_PER_YEAR],
    annual_insol_by_row: &'a [f64],
    zonal_sst_by_month: &'a [Vec<f64>; MONTHS_PER_YEAR],
    warm_baseline_offset_by_row: &'a [f64],
    prepared_helmholtz: &'a PreparedSphericalPde,
    bulk_drag_grid: &'a [f64],
    conv_drag_grid: &'a [f64],
    scale_inv_s: f64,
    smooth_solver_cfg: PdeSolverConfig,
}

/// Solves one calendar month's surface pressure and near-surface Ekman winds on `ctx.geom`.
fn solve_atmosphere_month(
    month: usize,
    ctx: &AtmosphereMonthCtx<'_>,
) -> Result<AtmosphereMonthOutput, EngineError> {
    let (w, h) = (ctx.geom.width(), ctx.geom.height());
    let n = w * h;
    let sst = &ctx.ocean.sst_monthly_c[month];
    let temp_offset_c = f64::from(ctx.params.global_temp_offset_c);
    let dec_rad =
        solar_declination_rad(month, ctx.params.axial_tilt_deg, ctx.cfg.seasonal_lag_days);
    let land_dec_rad = ctx.land_dec_months[month];
    let zonal_ocean_sst = &ctx.zonal_sst_by_month[month];

    // 1. Raw land–sea thermal contrast `ΔT_raw` (`> 0` warm summer land / warm current ->
    //    thermal low). Subtract only the positive annual-mean warm bias (`(T_land_ann - SST_ann)+`,
    //    the dry-vs-wet equilibrium gap in the tropics before evaporative cooling), preserving
    //    negative polar offsets so cold polar continents retain lasting polar highs.
    let mut raw_source = Vec::with_capacity(n);
    let mut raw_guess = Vec::with_capacity(n);
    let sst_s = sst.as_slice();
    for y in 0..h {
        let t_base = zonal_ocean_sst[y];
        let lat_rad = ctx.geom.lat_rad(y);
        let t_land = radiative_land_equilibrium_c(
            lat_rad,
            land_dec_rad,
            ctx.annual_insol_by_row[y],
            temp_offset_c,
            ctx.land_radiative,
        );
        let dt_land = (t_land - t_base) - ctx.warm_baseline_offset_by_row[y];
        let row_off = y * w;
        for x in 0..w {
            let idx = row_off + x;
            let dt_raw = if ctx.mask_s[idx] == 0 {
                dt_land
            } else {
                0.35 * (f64::from(sst_s[idx]) - t_base)
            };
            raw_source.push(to_f32(dt_raw * ctx.scale_inv_s));
            raw_guess.push(to_f32(dt_raw * 0.5));
        }
    }
    let source_grid = Grid::from_vec(w, h, raw_source)?;
    let guess_grid = Grid::from_vec(w, h, raw_guess)?;

    // 3. Smooth thermal forcing over synoptic length scale `L_smooth` on the sphere.
    let smooth_dt = ctx
        .prepared_helmholtz
        .solve_rhs_sequential(&source_grid, Some(&guess_grid), ctx.smooth_solver_cfg)?
        .into_converged_field("atmosphere.thermal_smoothing")?;

    // 4. Combine zonal pressure belts with smoothed thermal anomaly.
    let mut pressure_data = Vec::with_capacity(n);
    let dt_s = smooth_dt.as_slice();
    let z_weight = ctx.cfg.zonal_contrast_weight;
    for y in 0..h {
        let lat_rad = ctx.geom.lat_rad(y);
        let p_zonal = zonal_pressure_pa(lat_rad, dec_rad, ctx.cfg);
        let row_off = y * w;
        let row_mean: f64 = dt_s[row_off..row_off + w]
            .iter()
            .map(|&v| f64::from(v))
            .sum::<f64>()
            / w as f64;
        for x in 0..w {
            let dt_val = f64::from(dt_s[row_off + x]);
            let dt_eff = z_weight * (dt_val - row_mean) + (1.0 - z_weight) * dt_val;
            pressure_data.push(to_f32(p_zonal - ctx.cfg.thermal_pressure_pa_per_c * dt_eff));
        }
    }
    let pressure = Grid::from_vec(w, h, pressure_data)?;
    let (wind_u, wind_v) = solve_ekman_winds_quadratic(
        ctx.geom,
        &pressure,
        ctx.bulk_drag_grid,
        ctx.conv_drag_grid,
        ctx.cfg.max_wind_speed_mps,
    )?;
    Ok(AtmosphereMonthOutput {
        pressure,
        wind_u,
        wind_v,
    })
}

struct AnnualThermalBaselines {
    zonal_sst_by_month: [Vec<f64>; MONTHS_PER_YEAR],
    /// Non-negative `(annual_land_temp - annual_zonal_sst).max(0.0)` per row.
    warm_baseline_offset_by_row: Vec<f64>,
    /// Annual-mean sea-level radiative land temperature relative to `global_temp_offset_c`.
    annual_land_temp_rel_by_row: Vec<f64>,
}

/// Precomputes monthly zonal-mean ocean SST, non-negative tropical warm-baseline offsets, and
/// annual-mean relative land equilibrium temperatures per latitude row.
fn build_annual_thermal_baselines(
    geom: &SphericalGeometry,
    ocean_mask: &Grid<u8>,
    ocean: &OceanClimate,
    land_dec_months: &[f64; MONTHS_PER_YEAR],
    annual_insol_by_row: &[f64],
    temp_offset_c: f64,
    land_radiative: &LandRadiativeParams,
) -> AnnualThermalBaselines {
    let h = geom.height();
    let zonal_sst_by_month: [Vec<f64>; MONTHS_PER_YEAR] = std::array::from_fn(|m| {
        compute_zonal_ocean_sst_c(
            geom,
            ocean_mask,
            &ocean.sst_monthly_c[m],
            land_dec_months[m],
            annual_insol_by_row,
            temp_offset_c,
            land_radiative,
        )
    });
    let inv_months = 1.0 / MONTHS_PER_YEAR as f64;
    let mut warm_baseline_offset_by_row = Vec::with_capacity(h);
    let mut annual_land_temp_rel_by_row = Vec::with_capacity(h);
    for (y, &ann_insol) in annual_insol_by_row.iter().enumerate() {
        let lat_rad = geom.lat_rad(y);
        let sst_ann = zonal_sst_by_month.iter().map(|row| row[y]).sum::<f64>() * inv_months;
        let land_ann: f64 = land_dec_months
            .iter()
            .map(|&d| {
                radiative_land_equilibrium_c(lat_rad, d, ann_insol, temp_offset_c, land_radiative)
            })
            .sum::<f64>()
            * inv_months;
        warm_baseline_offset_by_row.push((land_ann - sst_ann).max(0.0));
        annual_land_temp_rel_by_row.push(land_ann - temp_offset_c);
    }
    AnnualThermalBaselines {
        zonal_sst_by_month,
        warm_baseline_offset_by_row,
        annual_land_temp_rel_by_row,
    }
}

/// Builds per-cell perennial tropical lowland convective/canopy momentum damping (`s⁻¹`).
///
/// Uses elevation-lapsed annual-mean equilibrium temperature (`22.5–28.0 °C`) relative to
/// `global_temp_offset_c`, so neither seasonal mid-latitude summers (even at `35°` tilt) nor
/// cold high plateaus receive tropical lowland drag.
fn build_convective_drag_field(
    sim_elevation_m: &Grid<f32>,
    ocean_mask: &Grid<u8>,
    annual_land_temp_rel_by_row: &[f64],
    cfg: &Atmosphere25dConfig,
) -> Vec<f64> {
    let w = sim_elevation_m.width();
    let h = sim_elevation_m.height();
    let elev_s = sim_elevation_m.as_slice();
    let mask_s = ocean_mask.as_slice();
    let lapse = f64::from(STANDARD_LAPSE_RATE_C_PER_M);
    let mut conv_drag = Vec::with_capacity(w * h);
    for (y, &t_ann_sl_rel) in annual_land_temp_rel_by_row.iter().enumerate() {
        let row_off = y * w;
        for x in 0..w {
            let idx = row_off + x;
            let k_conv = if mask_s[idx] == 0 {
                let t_sfc_ann_rel = t_ann_sl_rel - lapse * f64::from(elev_s[idx].max(0.0));
                cfg.convective_drag_inv_s
                    * smoothstep(
                        TROPICAL_CANOPY_TEMP_MIN_C,
                        TROPICAL_CANOPY_TEMP_FULL_C,
                        t_sfc_ann_rel,
                    )
            } else {
                0.0
            };
            conv_drag.push(k_conv);
        }
    }
    conv_drag
}

/// Computes zonal-mean ocean SST for each latitude row, falling back smoothly to the nearest
/// ocean row (or radiative proxy) on all-land latitude rings such as Antarctica.
fn compute_zonal_ocean_sst_c(
    geom: &SphericalGeometry,
    ocean_mask: &Grid<u8>,
    sst: &Grid<f32>,
    dec_rad: f64,
    annual_insol_by_row: &[f64],
    temp_offset_c: f64,
    land_radiative: &LandRadiativeParams,
) -> Vec<f64> {
    let h = geom.height();
    let zonal = zonal_ocean_mean(geom.width(), ocean_mask.as_slice(), sst.as_slice());

    let mut filled = Vec::with_capacity(h);
    for y in 0..h {
        if let Some(val) = zonal[y] {
            filled.push(val);
            continue;
        }
        // On all-land rows (e.g. Antarctic cap), anchor to nearest ocean latitude band so
        // cold polar continents still produce realistic polar high anomalies.
        let mut nearest = None;
        for d in 1..h {
            if y >= d
                && let Some(val) = zonal[y - d]
            {
                nearest = Some(val);
                break;
            }
            if y + d < h
                && let Some(val) = zonal[y + d]
            {
                nearest = Some(val);
                break;
            }
        }
        filled.push(nearest.unwrap_or_else(|| {
            radiative_land_equilibrium_c(
                geom.lat_rad(y),
                dec_rad,
                annual_insol_by_row[y],
                temp_offset_c,
                land_radiative,
            )
        }));
    }
    filled
}

/// Builds per-cell bulk aerodynamic drag coefficient `c_d(x, y) = C_D / H` (`m⁻¹`).
fn build_bulk_drag_field(
    sim_elevation_m: &Grid<f32>,
    ocean_mask: &Grid<u8>,
    cfg: &Atmosphere25dConfig,
) -> Vec<f64> {
    sim_elevation_m
        .as_slice()
        .iter()
        .zip(ocean_mask.as_slice().iter())
        .map(|(&elev_m, &is_ocean)| {
            if is_ocean != 0 {
                cfg.bulk_drag_ocean_inv_m
            } else {
                let elev_factor = (f64::from(elev_m.max(0.0)) / 2_500.0).min(2.0);
                cfg.bulk_drag_land_inv_m + cfg.bulk_drag_orog_inv_m * elev_factor
            }
        })
        .collect()
}

/// Solves `f k×u + c_d √(|u|² + U_gust²) u = -(1/ρ) ∇P` in exact closed form at every cell on
/// the sphere, smoothly capping the resulting wind speed at `max_wind_speed_mps`.
///
/// Squaring the vector norm gives the quadratic `c_d² X² + (f² + c_d² U_gust²) X - |g|² = 0`
/// in `X = |u|²`, yielding a branchless, `C∞`-smooth effective friction `κ_eff = c_d √(X + U_gust²)`
/// that self-limits strong cross-equatorial pressure gradients (`f → 0`) without penalizing
/// moderate mid-latitude westerlies or introducing latitude gates.
fn solve_ekman_winds_quadratic(
    geom: &SphericalGeometry,
    pressure_pa: &Grid<f32>,
    bulk_drag_inv_m: &[f64],
    conv_drag_inv_s: &[f64],
    max_wind_speed_mps: f64,
) -> Result<(Grid<f32>, Grid<f32>), EngineError> {
    let w = geom.width();
    let h = geom.height();
    let n = w * h;
    let p_s = pressure_pa.as_slice();
    let gust_sq = SURFACE_GUSTINESS_MPS * SURFACE_GUSTINESS_MPS;

    let mut u_out = vec![0.0_f32; n];
    let mut v_out = vec![0.0_f32; n];

    for y in 0..h {
        let row_off = y * w;
        let f = 2.0 * EARTH_OMEGA_RAD_PER_S * geom.lat_rad(y).sin();
        let f_sq = f * f;
        // Taper zonal gradient very close to the poles where `1 / dx` shrinks rapidly.
        let polar_taper = (geom.cos_lat(y) / 0.08).min(1.0);

        for x in 0..w {
            let idx = row_off + x;
            let gx = -(geom.d_dx_east(p_s, x, y) / AIR_DENSITY_KG_M3) * polar_taper;
            let gy = geom.d_dy_south(p_s, x, y) / AIR_DENSITY_KG_M3;
            let g_sq = gx * gx + gy * gy;

            let cd = bulk_drag_inv_m[idx].max(1.0e-9);
            let cd_sq = cd * cd;
            let k_conv_sq = conv_drag_inv_s[idx] * conv_drag_inv_s[idx];
            let b = f_sq + k_conv_sq + cd_sq * gust_sq;
            let u_sq = (2.0 * g_sq) / (b + (b * b + 4.0 * cd_sq * g_sq).sqrt());
            let kappa = (k_conv_sq + cd_sq * (u_sq + gust_sq)).sqrt();

            let inv_det = 1.0 / (kappa * kappa + f_sq);
            let u_raw = (kappa * gx + f * gy) * inv_det;
            let v_raw = (-f * gx + kappa * gy) * inv_det;

            let (u_val, v_val) = saturate_speed(u_raw, v_raw, max_wind_speed_mps);
            u_out[idx] = to_f32(u_val);
            v_out[idx] = to_f32(v_val);
        }
    }

    Ok((Grid::from_vec(w, h, u_out)?, Grid::from_vec(w, h, v_out)?))
}

/// Solves linear Ekman balance `f k×u + κ u = -(1/ρ) ∇P` with uniform drag `kappa_inv_s`,
/// scaling the cross-isobar frictional ageostrophic component by `cross_isobar_scale`
/// (`< 1.0` for column-moisture-weighted transport winds whose vapor scale height `H_q` exceeds
/// the frictional Ekman layer depth `H_E`).
pub(crate) fn solve_ekman_winds_scaled(
    geom: &SphericalGeometry,
    pressure_pa: &Grid<f32>,
    kappa_inv_s: f64,
    cross_isobar_scale: f64,
    max_wind_speed_mps: f64,
) -> Result<(Grid<f32>, Grid<f32>), EngineError> {
    let w = geom.width();
    let h = geom.height();
    let n = w * h;
    let p_s = pressure_pa.as_slice();
    let kappa_ageo = kappa_inv_s * cross_isobar_scale;
    let kappa_sq = kappa_inv_s * kappa_inv_s;

    let mut u_out = vec![0.0_f32; n];
    let mut v_out = vec![0.0_f32; n];

    for y in 0..h {
        let row_off = y * w;
        let f = 2.0 * EARTH_OMEGA_RAD_PER_S * geom.lat_rad(y).sin();
        let inv_det = 1.0 / (kappa_sq + f * f);
        // Taper zonal gradient very close to the poles where `1 / dx` shrinks rapidly.
        let polar_taper = (geom.cos_lat(y) / 0.08).min(1.0);

        for x in 0..w {
            let idx = row_off + x;
            // Zonal pressure gradient force `g_x = -(1/ρ) ∂P/∂x` (`+` Eastward).
            let gx = -(geom.d_dx_east(p_s, x, y) / AIR_DENSITY_KG_M3) * polar_taper;
            // Meridional pressure gradient force `g_y = -(1/ρ) ∂P/∂y_north` (`+` Northward);
            // grid rows increase southward, so `-∂P/∂y_north = +∂P/∂y_south`.
            let gy = geom.d_dy_south(p_s, x, y) / AIR_DENSITY_KG_M3;

            let u_raw = (kappa_ageo * gx + f * gy) * inv_det;
            let v_raw = (-f * gx + kappa_ageo * gy) * inv_det;

            let (u_val, v_val) = saturate_speed(u_raw, v_raw, max_wind_speed_mps);
            u_out[idx] = to_f32(u_val);
            v_out[idx] = to_f32(v_val);
        }
    }

    Ok((Grid::from_vec(w, h, u_out)?, Grid::from_vec(w, h, v_out)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::climate::{NoopObserver, SimConfig};
    use crate::climate_25d::simulate_climate;
    use crate::elevation::WorldElevation;

    fn zonal_mean_in_band(grid: &Grid<f32>, lat_min_deg: f64, lat_max_deg: f64) -> f64 {
        let mut sum = 0.0_f64;
        let mut count = 0_usize;
        for y in 0..grid.height() {
            let lat = grid.lat_deg(y);
            if lat >= lat_min_deg && lat <= lat_max_deg {
                for x in 0..grid.width() {
                    sum += f64::from(*grid.get(x, y));
                    count += 1;
                }
            }
        }
        sum / count as f64
    }

    #[test]
    fn aqua_planet_produces_trades_westerlies_and_polar_easterlies() {
        let edit = Grid::new(64, 32, -3_000.0_f32).unwrap();
        let world = WorldElevation::new(edit).unwrap();
        let sim = simulate_climate(
            &world,
            &PlanetParams::default(),
            &SimConfig::new(72, 36),
            &mut NoopObserver,
        )
        .unwrap();

        assert!(sim.is_valid());

        // Annual average zonal wind belts on an aqua-planet
        let mut nh_trade_u = 0.0;
        let mut sh_trade_u = 0.0;
        let mut nh_trade_v = 0.0;
        let mut sh_trade_v = 0.0;
        let mut nh_west_u = 0.0;
        let mut sh_west_u = 0.0;
        for m in 0..MONTHS_PER_YEAR {
            let u = &sim.atmosphere.wind_u_monthly_mps[m];
            let v = &sim.atmosphere.wind_v_monthly_mps[m];
            nh_trade_u += zonal_mean_in_band(u, 10.0, 22.0);
            sh_trade_u += zonal_mean_in_band(u, -22.0, -10.0);
            nh_trade_v += zonal_mean_in_band(v, 10.0, 22.0);
            sh_trade_v += zonal_mean_in_band(v, -22.0, -10.0);
            nh_west_u += zonal_mean_in_band(u, 38.0, 54.0);
            sh_west_u += zonal_mean_in_band(u, -54.0, -38.0);
        }
        let inv = 1.0 / MONTHS_PER_YEAR as f64;
        nh_trade_u *= inv;
        sh_trade_u *= inv;
        nh_trade_v *= inv;
        sh_trade_v *= inv;
        nh_west_u *= inv;
        sh_west_u *= inv;

        // Trade winds blow westward (`u < 0`) and converge toward equator (`v < 0` NH, `v > 0` SH)
        assert!(
            nh_trade_u < -2.0,
            "expected NH easterlies, got {nh_trade_u}"
        );
        assert!(
            sh_trade_u < -2.0,
            "expected SH easterlies, got {sh_trade_u}"
        );
        assert!(
            nh_trade_v < -0.5,
            "expected NH southward trades, got {nh_trade_v}"
        );
        assert!(
            sh_trade_v > 0.5,
            "expected SH northward trades, got {sh_trade_v}"
        );

        // Mid-latitude westerlies blow eastward (`u > 0`) in both hemispheres
        assert!(nh_west_u > 2.5, "expected NH westerlies, got {nh_west_u}");
        assert!(sh_west_u > 2.5, "expected SH westerlies, got {sh_west_u}");
    }

    #[test]
    fn northern_subtropical_continent_produces_seasonal_monsoon_reversal() {
        // Large Eurasian-like NH continent (`15°N..65°N`, `20°E..140°E`) surrounded by ocean.
        let edit = Grid::from_fn(144, 72, |x, y| {
            let lat = crate::grid::lat_deg_for_row(y, 72);
            let lon = crate::grid::lon_deg_for_col(x, 144);
            if (15.0..=65.0).contains(&lat) && (20.0..=140.0).contains(&lon) {
                400.0_f32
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

        // Sample southern monsoon margin (`12°N, 80°E`, just south of the continent):
        // July summer thermal low pulls onshore northward (`v_jul > 0`);
        // January winter continental high drives offshore southward (`v_jan < 0`).
        let (x, y) = sim.atmosphere.wind_v_monthly_mps[0].nearest_cell(12.0, 80.0);
        let v_jan = *sim.atmosphere.wind_v_monthly_mps[0].get(x, y);
        let v_jul = *sim.atmosphere.wind_v_monthly_mps[6].get(x, y);
        assert!(
            v_jan < -1.0 && v_jul > 1.0,
            "expected seasonal monsoon reversal at southern coast: v_jan={v_jan:.2}, v_jul={v_jul:.2}"
        );

        // Continental interior (`35°N, 80°E`) must have lower pressure in July than January.
        let (cx, cy) = sim.atmosphere.pressure_monthly_pa[0].nearest_cell(35.0, 80.0);
        let p_jan = *sim.atmosphere.pressure_monthly_pa[0].get(cx, cy);
        let p_jul = *sim.atmosphere.pressure_monthly_pa[6].get(cx, cy);
        assert!(
            p_jan - p_jul > 1_000.0,
            "expected strong winter high vs summer low: p_jan={p_jan:.0} Pa, p_jul={p_jul:.0} Pa"
        );
    }

    #[test]
    fn axial_tilt_controls_seasonal_pressure_migration_and_stays_bounded() {
        let edit = Grid::new(64, 32, -3_000.0_f32).unwrap();
        let world = WorldElevation::new(edit).unwrap();
        let cfg = SimConfig::new(72, 36);

        let low_tilt = simulate_climate(
            &world,
            &PlanetParams {
                axial_tilt_deg: 10.0,
                ..PlanetParams::default()
            },
            &cfg,
            &mut NoopObserver,
        )
        .unwrap();
        let high_tilt = simulate_climate(
            &world,
            &PlanetParams {
                axial_tilt_deg: 35.0,
                ..PlanetParams::default()
            },
            &cfg,
            &mut NoopObserver,
        )
        .unwrap();

        assert!(low_tilt.is_valid() && high_tilt.is_valid());

        // Jul - Jan pressure swing at 15°N should grow substantially with higher axial tilt.
        let swing = |sim: &crate::climate::SimClimate| {
            let p_jan = zonal_mean_in_band(&sim.atmosphere.pressure_monthly_pa[0], 10.0, 20.0);
            let p_jul = zonal_mean_in_band(&sim.atmosphere.pressure_monthly_pa[6], 10.0, 20.0);
            (p_jan - p_jul).abs()
        };
        assert!(
            swing(&high_tilt) > swing(&low_tilt) * 2.0,
            "expected larger seasonal pressure swing at higher tilt: low={:.1}, high={:.1}",
            swing(&low_tilt),
            swing(&high_tilt)
        );
    }

    #[test]
    fn quadratic_bulk_and_convective_balance_is_exact_and_self_limiting() {
        let solve = |gx: f64, gy: f64, f: f64, cd: f64, k_conv: f64| -> (f64, f64, f64) {
            let g_sq = gx * gx + gy * gy;
            let gust_sq = SURFACE_GUSTINESS_MPS * SURFACE_GUSTINESS_MPS;
            let cd_sq = cd * cd;
            let k_conv_sq = k_conv * k_conv;
            let b = f * f + k_conv_sq + cd_sq * gust_sq;
            let u_sq = (2.0 * g_sq) / (b + (b * b + 4.0 * cd_sq * g_sq).sqrt());
            let kappa = (k_conv_sq + cd_sq * (u_sq + gust_sq)).sqrt();
            let inv_det = 1.0 / (kappa * kappa + f * f);
            let u = (kappa * gx + f * gy) * inv_det;
            let v = (-f * gx + kappa * gy) * inv_det;
            (u, v, kappa)
        };

        // 1. Exact algebraic residual across equatorial (`f = 0`) and mid-latitude (`f > 0`) regimes.
        for &(gx, gy, f, cd, k_conv) in &[
            (0.0, 0.0, 0.0, 7.5e-6, 8.0e-5),
            (2.5e-4, -1.8e-4, 0.0, 7.5e-6, 8.0e-5),
            (4.0e-4, 3.0e-4, 1.03e-4, 7.5e-6, 0.0),
            (-3.0e-4, 5.0e-4, -1.03e-4, 2.6e-6, 0.0),
        ] {
            let (u, v, kappa) = solve(gx, gy, f, cd, k_conv);
            let res_x = -f * v + kappa * u - gx;
            let res_y = f * u + kappa * v - gy;
            assert!(
                res_x.hypot(res_y) < 1.0e-12,
                "momentum balance residual too large: ({res_x:.3e}, {res_y:.3e})"
            );
            let expected_kappa = (k_conv * k_conv
                + cd * cd * (u * u + v * v + SURFACE_GUSTINESS_MPS.powi(2)))
            .sqrt();
            assert!((kappa - expected_kappa).abs() < 1.0e-15);
        }

        // 2. At `f = 0`, doubling a strong pressure gradient increases wind sub-linearly (< 2×).
        let (u1, v1, _) = solve(0.0, 3.0e-4, 0.0, 7.5e-6, 0.0);
        let (u2, v2, _) = solve(0.0, 6.0e-4, 0.0, 7.5e-6, 0.0);
        let ratio = u2.hypot(v2) / u1.hypot(v1);
        assert!(
            ratio > 1.3 && ratio < 1.6,
            "expected ~sqrt(2) quadratic self-limiting at f=0, got ratio={ratio:.3}"
        );
    }
}
