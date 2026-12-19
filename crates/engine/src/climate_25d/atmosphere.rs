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

use std::f64::consts::PI;

use rayon::prelude::*;

use crate::climate::{
    AtmosphereClimate, MONTHS_PER_YEAR, OceanClimate, SimObserver, SimProgress, SimStage,
};
use crate::error::EngineError;
use crate::grid::Grid;
use crate::params::PlanetParams;
use crate::spherical_pde::{
    AdvectionForm, CellKind, PdeSolverConfig, PreparedSphericalPde, SphericalGeometry,
};

/// Earth's sidereal angular rotation rate (`rad/s`).
const EARTH_OMEGA_RAD_PER_S: f64 = 7.292_115e-5;

/// Standard mean sea-level atmospheric pressure (`Pa`).
pub const STANDARD_SEA_LEVEL_PRESSURE_PA: f64 = 101_325.0;

/// Reference near-surface air density (`kg/m³`).
const AIR_DENSITY_KG_M3: f64 = 1.225;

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
    /// Peak continental radiative equilibrium temperature proxy at peak summer insolation (`°C`).
    pub land_thermal_peak_c: f64,
    /// Polar-night continental radiative equilibrium temperature proxy (`°C`).
    pub land_thermal_pole_c: f64,
    /// Ekman linear surface friction coefficient over open ocean (`s⁻¹`).
    pub ekman_drag_ocean_inv_s: f64,
    /// Base Ekman linear surface friction coefficient over flat land (`s⁻¹`).
    pub ekman_drag_land_inv_s: f64,
    /// Additional orographic Ekman drag per `2500 m` of terrain elevation (`s⁻¹`).
    pub ekman_drag_orog_inv_s: f64,
    /// Maximum near-surface wind speed (`m/s`) via smooth `tanh` saturation.
    pub max_wind_speed_mps: f64,
}

impl Default for Atmosphere25dConfig {
    fn default() -> Self {
        Self {
            seasonal_lag_days: 22.0,
            itcz_migration_factor: 0.48,
            belt_migration_factor: 0.30,
            itcz_trough_pa: -420.0,
            subtropical_high_pa: 650.0,
            subpolar_low_pa: -1_000.0,
            polar_high_pa: 300.0,
            thermal_smooth_length_m: 1_350_000.0,
            thermal_pressure_pa_per_c: 135.0,
            zonal_contrast_weight: 0.45,
            land_thermal_peak_c: 38.0,
            land_thermal_pole_c: -38.0,
            ekman_drag_ocean_inv_s: 2.2e-5,
            ekman_drag_land_inv_s: 5.0e-5,
            ekman_drag_orog_inv_s: 4.0e-5,
            max_wind_speed_mps: 22.0,
        }
    }
}

/// Evaluates atmospheric solar declination (`rad`) for month `m in 0..12`.
#[must_use]
pub(crate) fn atmospheric_declination_rad(month: usize, axial_tilt_deg: f32, lag_days: f64) -> f64 {
    let day_of_year = (month as f64 + 0.5) * (365.0 / MONTHS_PER_YEAR as f64);
    let phase = 2.0 * PI * (day_of_year - 172.0 - lag_days) / 365.0;
    f64::from(axial_tilt_deg).to_radians() * phase.cos()
}

/// Evaluates daily-mean absorbed orbital insolation index (normalized so equinox equator = `1.0`).
///
/// Uses the exact astronomical hour-angle integral `I = H_0 sin φ sin δ + cos φ cos δ sin H_0`
/// modulated by noon solar-zenith transmission and high-latitude surface albedo, so summer
/// continental heating naturally peaks around `30°–38°` (driving realistic monsoon thermal lows)
/// and drops cleanly to zero during polar night.
#[must_use]
pub(crate) fn daily_insolation_index(lat_rad: f64, dec_rad: f64) -> f64 {
    let cos_h0 = (-lat_rad.tan() * dec_rad.tan()).clamp(-1.0, 1.0);
    let h0 = cos_h0.acos();
    let raw_i =
        (h0 * lat_rad.sin() * dec_rad.sin() + lat_rad.cos() * dec_rad.cos() * h0.sin()).max(0.0);
    // Atmospheric optical-depth transmission (higher noon sun passes through less airmass)
    let cos_noon = (lat_rad - dec_rad).cos().max(0.0);
    let transmission = 0.55 + 0.45 * cos_noon;
    // Higher oblique reflection & snow/ice surface albedo at polar latitudes
    let sin_lat = lat_rad.sin();
    let albedo_retention = 1.0 - 0.30 * sin_lat.powi(4);
    raw_i * transmission * albedo_retention
}

/// Evaluates sea-level-equivalent continental radiative equilibrium temperature proxy (`°C`).
#[must_use]
pub(crate) fn radiative_land_temp_proxy_c(
    lat_rad: f64,
    dec_rad: f64,
    global_temp_offset_c: f64,
    cfg: &Atmosphere25dConfig,
) -> f64 {
    // At Earth obliquity, peak subtropical summer `daily_insolation_index` is ~1.10.
    let insol_norm = (daily_insolation_index(lat_rad, dec_rad) / 1.10).clamp(0.0, 1.25);
    let span = cfg.land_thermal_peak_c - cfg.land_thermal_pole_c;
    cfg.land_thermal_pole_c + span * insol_norm + global_temp_offset_c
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

/// Runs Stage 1.2: computes 12 monthly surface pressure and near-surface wind grids on `geom`.
pub(crate) fn solve_atmosphere_stage(
    geom: &SphericalGeometry,
    sim_elevation_m: &Grid<f32>,
    ocean_mask: &Grid<u8>,
    ocean: &OceanClimate,
    params: &PlanetParams,
    cfg: &Atmosphere25dConfig,
    observer: &mut dyn SimObserver,
) -> Result<AtmosphereClimate, EngineError> {
    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    let w = geom.width();
    let h = geom.height();
    let n = w * h;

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

    // Precompute per-cell Ekman friction coefficient `κ(x, y)` (higher over land and mountains).
    let kappa_grid = build_ekman_drag_field(sim_elevation_m, ocean_mask, cfg);
    let temp_offset_c = f64::from(params.global_temp_offset_c);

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

    let mask_s = ocean_mask.as_slice();
    let monthly_results: Vec<AtmosphereMonthOutput> = (0..MONTHS_PER_YEAR)
        .into_par_iter()
        .map(|month| -> Result<AtmosphereMonthOutput, EngineError> {
            let sst = &ocean.sst_monthly_c[month];
            let dec_rad =
                atmospheric_declination_rad(month, params.axial_tilt_deg, cfg.seasonal_lag_days);

            // 1. Compute zonal-mean SST baseline for each latitude row (falling back to radiative
            //    land proxy on all-land latitude bands such as Antarctica).
            let zonal_ocean_sst =
                compute_zonal_ocean_sst_c(geom, ocean_mask, sst, dec_rad, temp_offset_c, cfg);

            // 2. Build raw land–sea thermal contrast `ΔT_raw` (`> 0` warm land/ocean -> thermal low).
            let mut raw_source = Vec::with_capacity(n);
            let mut raw_guess = Vec::with_capacity(n);
            let sst_s = sst.as_slice();
            for (y, &t_base) in zonal_ocean_sst.iter().enumerate() {
                let lat_rad = geom.lat_rad(y);
                let t_land = radiative_land_temp_proxy_c(lat_rad, dec_rad, temp_offset_c, cfg);
                let row_off = y * w;
                for x in 0..w {
                    let idx = row_off + x;
                    let dt_raw = if mask_s[idx] == 0 {
                        t_land - t_base
                    } else {
                        // Mild ocean SST anomaly feedback (warm currents slightly lower pressure;
                        // cold eastern-boundary currents slightly strengthen coastal highs).
                        0.35 * (f64::from(sst_s[idx]) - t_base)
                    };
                    raw_source.push(to_f32(dt_raw * scale_inv_s));
                    raw_guess.push(to_f32(dt_raw * 0.5));
                }
            }
            let source_grid = Grid::from_vec(w, h, raw_source)?;
            let guess_grid = Grid::from_vec(w, h, raw_guess)?;

            // 3. Smooth thermal forcing over synoptic length scale `L_smooth` on the sphere.
            let smooth_dt = prepared_helmholtz
                .solve_rhs_sequential(&source_grid, Some(&guess_grid), smooth_solver_cfg)?
                .field;

            // 4. Combine zonal pressure belts with smoothed thermal anomaly (blending zonal-contrast
            //    and raw components so adjacent continents and oceans form compensating highs/lows).
            let mut pressure_data = Vec::with_capacity(n);
            let dt_s = smooth_dt.as_slice();
            let z_weight = cfg.zonal_contrast_weight;
            for y in 0..h {
                let lat_rad = geom.lat_rad(y);
                let p_zonal = zonal_pressure_pa(lat_rad, dec_rad, cfg);
                let row_off = y * w;
                let row_mean: f64 = dt_s[row_off..row_off + w]
                    .iter()
                    .map(|&v| f64::from(v))
                    .sum::<f64>()
                    / w as f64;
                for x in 0..w {
                    let dt_val = f64::from(dt_s[row_off + x]);
                    let dt_eff = z_weight * (dt_val - row_mean) + (1.0 - z_weight) * dt_val;
                    // Warm anomaly (`dt_eff > 0`) lowers surface pressure (`ΔP < 0`).
                    let p_pa = p_zonal - cfg.thermal_pressure_pa_per_c * dt_eff;
                    pressure_data.push(to_f32(p_pa));
                }
            }
            let pressure_grid = Grid::from_vec(w, h, pressure_data)?;

            // 5. Solve algebraic 2×2 Coriolis + Ekman friction wind balance per cell.
            let (u_grid, v_grid) = solve_ekman_winds(geom, &pressure_grid, &kappa_grid, cfg)?;
            Ok(AtmosphereMonthOutput {
                pressure: pressure_grid,
                wind_u: u_grid,
                wind_v: v_grid,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut pressure_months: Vec<Grid<f32>> = Vec::with_capacity(MONTHS_PER_YEAR);
    let mut wind_u_months: Vec<Grid<f32>> = Vec::with_capacity(MONTHS_PER_YEAR);
    let mut wind_v_months: Vec<Grid<f32>> = Vec::with_capacity(MONTHS_PER_YEAR);
    for m in monthly_results {
        pressure_months.push(m.pressure);
        wind_u_months.push(m.wind_u);
        wind_v_months.push(m.wind_v);
    }

    let pressure_monthly_pa: [Grid<f32>; MONTHS_PER_YEAR] =
        pressure_months
            .try_into()
            .map_err(|_| EngineError::BufferLengthMismatch {
                expected: MONTHS_PER_YEAR,
                actual: 0,
            })?;
    let wind_u_monthly_mps: [Grid<f32>; MONTHS_PER_YEAR] =
        wind_u_months
            .try_into()
            .map_err(|_| EngineError::BufferLengthMismatch {
                expected: MONTHS_PER_YEAR,
                actual: 0,
            })?;
    let wind_v_monthly_mps: [Grid<f32>; MONTHS_PER_YEAR] =
        wind_v_months
            .try_into()
            .map_err(|_| EngineError::BufferLengthMismatch {
                expected: MONTHS_PER_YEAR,
                actual: 0,
            })?;

    Ok(AtmosphereClimate {
        pressure_monthly_pa,
        wind_u_monthly_mps,
        wind_v_monthly_mps,
    })
}

/// Computes zonal-mean ocean SST for each latitude row, falling back smoothly to the nearest
/// ocean row (or radiative proxy) on all-land latitude rings such as Antarctica.
fn compute_zonal_ocean_sst_c(
    geom: &SphericalGeometry,
    ocean_mask: &Grid<u8>,
    sst: &Grid<f32>,
    dec_rad: f64,
    temp_offset_c: f64,
    cfg: &Atmosphere25dConfig,
) -> Vec<f64> {
    let w = geom.width();
    let h = geom.height();
    let mask_s = ocean_mask.as_slice();
    let sst_s = sst.as_slice();

    let mut zonal = vec![None; h];
    for (y, slot) in zonal.iter_mut().enumerate() {
        let row_off = y * w;
        let mut sum = 0.0_f64;
        let mut count = 0_usize;
        for x in 0..w {
            let idx = row_off + x;
            if mask_s[idx] != 0 {
                sum += f64::from(sst_s[idx]);
                count += 1;
            }
        }
        if count > 0 {
            *slot = Some(sum / count as f64);
        }
    }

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
            radiative_land_temp_proxy_c(geom.lat_rad(y), dec_rad, temp_offset_c, cfg)
        }));
    }
    filled
}

/// Builds per-cell Ekman surface friction coefficient `κ(x, y)` (`s⁻¹`).
fn build_ekman_drag_field(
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
                cfg.ekman_drag_ocean_inv_s
            } else {
                let elev_factor = (f64::from(elev_m.max(0.0)) / 2_500.0).min(2.0);
                cfg.ekman_drag_land_inv_s + cfg.ekman_drag_orog_inv_s * elev_factor
            }
        })
        .collect()
}

/// Solves `f k×u + κ u = -(1/ρ) ∇P` algebraically at every cell on the sphere.
pub(crate) fn solve_ekman_winds(
    geom: &SphericalGeometry,
    pressure_pa: &Grid<f32>,
    kappa_inv_s: &[f64],
    cfg: &Atmosphere25dConfig,
) -> Result<(Grid<f32>, Grid<f32>), EngineError> {
    let w = geom.width();
    let h = geom.height();
    let n = w * h;
    let p_s = pressure_pa.as_slice();
    let dy = geom.dy_m();
    let max_speed = cfg.max_wind_speed_mps;

    let mut u_out = vec![0.0_f32; n];
    let mut v_out = vec![0.0_f32; n];

    for y in 0..h {
        let row_off = y * w;
        let lat_rad = geom.lat_rad(y);
        let f = 2.0 * EARTH_OMEGA_RAD_PER_S * lat_rad.sin();
        let dx = geom.dx_m(y);
        // Taper zonal gradient very close to the poles where `1 / dx` shrinks rapidly.
        let polar_taper = (geom.cos_lat(y) / 0.08).min(1.0);

        for x in 0..w {
            let idx = row_off + x;
            let x_e = if x + 1 == w { 0 } else { x + 1 };
            let x_w = if x == 0 { w - 1 } else { x - 1 };

            // Zonal pressure gradient force `g_x = -(1/ρ) ∂P/∂x` (`+` Eastward).
            let dp_dx =
                (f64::from(p_s[row_off + x_e]) - f64::from(p_s[row_off + x_w])) / (2.0 * dx);
            let gx = -(dp_dx / AIR_DENSITY_KG_M3) * polar_taper;

            // Meridional pressure gradient force `g_y = -(1/ρ) ∂P/∂y_north` (`+` Northward).
            // Since grid row `y` increases southward, `∂P/∂y_north = (P_north - P_south) / span_y`,
            // so `g_y = +(P_south - P_north) / (ρ * span_y)`.
            let dp_dy_south = if y == 0 {
                (f64::from(p_s[w + x]) - f64::from(p_s[idx])) / dy
            } else if y + 1 == h {
                (f64::from(p_s[idx]) - f64::from(p_s[(y - 1) * w + x])) / dy
            } else {
                (f64::from(p_s[(y + 1) * w + x]) - f64::from(p_s[(y - 1) * w + x])) / (2.0 * dy)
            };
            let gy = dp_dy_south / AIR_DENSITY_KG_M3;

            // Exact 2×2 inverse of `[κ, -f; f, κ] [u; v] = [gx; gy]`.
            let kappa = kappa_inv_s[idx];
            let inv_det = 1.0 / (kappa * kappa + f * f);
            let u_raw = (kappa * gx + f * gy) * inv_det;
            let v_raw = (-f * gx + kappa * gy) * inv_det;

            let speed = u_raw.hypot(v_raw);
            let (u_val, v_val) = if speed > 1.0e-12 && max_speed > 0.0 {
                let capped = max_speed * (speed / max_speed).tanh();
                let scale = capped / speed;
                (u_raw * scale, v_raw * scale)
            } else {
                (u_raw, v_raw)
            };

            u_out[idx] = to_f32(u_val);
            v_out[idx] = to_f32(v_val);
        }
    }

    Ok((Grid::from_vec(w, h, u_out)?, Grid::from_vec(w, h, v_out)?))
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "atmosphere pressure/wind fields convert from f64 solver precision to f32 grid storage"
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
}
