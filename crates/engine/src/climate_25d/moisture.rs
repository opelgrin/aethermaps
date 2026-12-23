//! Stage 1.4 — Synoptic moisture transport, storm tracks, and Smith–Barstad (2004) orography.
//!
//! 1. On the simulation grid (`180×90` default), solves the steady-state flux-conservative
//!    moisture balance per month `m in 0..12`:
//!    `∇ · (u q) - ∇ · (K_eddy(φ, h) ∇q) + γ_net q = E_ocean + E_soil`
//!    - Clausius–Clapeyron ocean evaporation with radiative-energy cap, cold-current stability,
//!      continuous sea-ice suppression, and fractional coastal land/ocean blending `f_land ∈ [0, 1]`.
//!    - Mid-latitude baroclinic storm-track eddy diffusivity `K_eddy(φ)` carrying rain deep into
//!      continental interiors, exponentially attenuated over high mountain barriers (`H_q ≈ 1.5 km`)
//!      so plateaus block moisture realistically.
//!    - Smooth ITCZ & monsoon convergence uplift, subtropical anticyclone subsidence suppression,
//!      coarse orographic windward rainout, mass-conserving Budyko land evapotranspiration recycling,
//!      and spun-up seasonal soil-moisture carryover.
//! 2. On the edit grid, applies Smith & Barstad (2004) linear orographic precipitation downscaling
//!    (`u · ∇h` with advective cloud conversion/fallout smoothing, alias-free distance-tapered
//!    upwind barrier shadows, and smooth weak-wind attenuation across calm ITCZ troughs).

use std::f64::consts::PI;

use rayon::prelude::*;

use crate::climate::{
    AtmosphereClimate, DAYS_PER_MONTH, MONTHS_PER_YEAR, MoistureClimate, OceanClimate,
    OrographicDownscaleParams, SECONDS_PER_DAY, SimObserver, SimProgress, SimStage,
    TemperatureClimate, into_monthly,
};
use crate::climate_25d::atmosphere::{
    Atmosphere25dConfig, solve_ekman_winds_scaled, zonal_pressure_pa,
};
use crate::climate_25d::zonal_ocean_mean;
use crate::error::EngineError;
use crate::grid::{BilinearStencil, EARTH_RADIUS_M, Grid, to_f32};
use crate::hydrology::{
    HydrologyConfig, extraterrestrial_radiation_mj_m2_day, oudin_pet_month_mm, step_soil_bucket,
};
use crate::params::PlanetParams;
use crate::solar::solar_declination_rad;
use crate::spherical_pde::{
    AdvectionForm, CellKind, PdeSolverConfig, SphericalGeometry, SphericalPdeSpec,
    solve_spherical_pde_sequential,
};

/// Degrees of latitude per meter of meridional arc on the sphere.
const DEG_LAT_PER_M: f64 = 180.0 / (PI * EARTH_RADIUS_M);
/// Reference Earth obliquity (`deg`) used to normalize seasonal amplitude scalings.
const EARTH_REF_TILT_DEG: f64 = 23.44;
/// Ocean-buffered seasonal migration factor for the equatorial convective & Hadley-edge regime.
///
/// Smaller than `Atmosphere25dConfig::itcz_migration_factor` (`0.48`, which tracks the continental
/// pressure trough) because high ocean heat capacity anchors the equatorial warm pool and tropical
/// rainforest belt closer to the geographic equator, keeping `~20°–25°` subtropical deserts
/// (Atacama, Namib, Sahara) inside the subsidence belt during summer solstice.
const THERMAL_EQUATOR_MIGRATION_FACTOR: f64 = 0.22;
/// Uniform lower-tropospheric Ekman drag (`s⁻¹`) for mid-latitude moisture transport winds.
const FREE_TROP_DRAG_INV_S: f64 = 3.6e-5;
/// Additional equatorial convective momentum damping (`s⁻¹`, cumulus friction near `f → 0`)
/// preventing continental cross-equatorial pressure gradients from driving unphysical `7+ m/s`
/// dry-hemisphere gales across equatorial rainforests.
const EQUATORIAL_CUMULUS_DRAG_INV_S: f64 = 3.2e-5;
/// Cross-isobar frictional fraction for column-moisture-weighted transport winds (`H_E / H_q`).
///
/// Water vapor extends over a deeper scale height (`~2.2 km`) than the frictional Ekman layer
/// (`~0.9 km`), so column-integrated flow turns less strongly across isobars into the ITCZ than
/// surface winds, preserving subtropical precipitable water for poleward eddy export.
const COLUMN_CROSS_ISOBAR_SCALE: f64 = 0.45;
/// Speed cap (`m/s`) for the ~850 hPa moisture transport wind.
const FREE_TROP_MAX_WIND_MPS: f64 = 14.0;
/// Number of Picard fixed-point passes in Pass 1 (before seasonal soil-moisture carryover).
const PASS1_PICARD_ITERS: usize = 3;
/// Number of Picard fixed-point passes in Pass 2 (after seasonal soil-moisture carryover).
const PASS2_PICARD_ITERS: usize = 2;
/// Annual spin-up cycles for the sim-grid root-zone soil bucket (starting from `0 mm` so
/// permanently arid cold deserts never emit phantom initial-storage moisture).
const SOIL_CARRYOVER_SPINUP_CYCLES: usize = 3;
/// Fraction of soil-bucket storage drawdown (`(W_before - W_after)+`) injected as seasonal
/// carryover moisture source in Pass 2 (snowmelt & root-zone soil evaporation in dry/summer months).
const SOIL_CARRYOVER_WEIGHT: f64 = 0.65;
/// Relaxation factor for Picard updates (`new = alpha * target + (1 - alpha) * prev`).
const PICARD_RELAXATION: f64 = 0.60;
/// Equatorial tropical convective eddy moisture diffusivity (`m²/s`, e.g. easterly waves / MJO),
/// confined around the seasonal ITCZ so subtropical deserts stay insulated.
const EQUATORIAL_CONV_DIFF_M2PS: f64 = 2.2e6;
/// Turc–Pike / Budyko shape exponent controlling energy- vs. water-limited land evapotranspiration.
const BUDYKO_SHAPE_OMEGA: f64 = 2.4;
/// Softplus smoothing scale (`s⁻¹`) for separating convergence and divergence smoothly across `div = 0`.
const DIV_SMOOTH_EPS_INV_S: f64 = 2.5e-7;
/// Gentle-plain vertical velocity deadzone (`m/s`) below which coarse sim-grid slopes do not
/// trigger extra orographic rainout (prevents lowland hills and coastlines from draining vapor).
const COARSE_OROG_UPSLOPE_THRESHOLD_MPS: f64 = 0.008;
/// Gentle-plain vertical velocity deadzone (`m/s`) on the edit grid (symmetric for windward/leeward).
const EDIT_OROG_SLOPE_DEADZONE_MPS: f64 = 0.008;
/// Wind speed (`m/s`) at and below which edit-grid directional orographic modulation smoothly
/// reaches `1.0` (eliminates calm-trough step cliffs and 180° upwind-ray flips).
const OROG_MIN_WIND_MPS: f64 = 0.25;
/// Wind speed (`m/s`) at which edit-grid directional orographic modulation reaches full strength.
const OROG_FULL_WIND_MPS: f64 = 2.50;
/// Upwind rain-shadow distance (`m`) where downwind moisture recovery taper begins.
const OROG_SHADOW_TAPER_START_M: f64 = 140_000.0;
/// Upwind rain-shadow distance (`m`) where downwind moisture recovery taper reaches zero.
const OROG_SHADOW_TAPER_END_M: f64 = 310_000.0;
/// Radiative-energy saturation scale (`mm`) tempering pure Clausius–Clapeyron ocean evaporation
/// at warm tropical SSTs (surface Bowen-ratio / energy limit).
const OCEAN_EVAP_ENERGY_CAP_MM: f64 = 110.0;

/// Average seconds per calendar month (`365 / 12` days).
const SECONDS_PER_MONTH: f64 = DAYS_PER_MONTH * SECONDS_PER_DAY;

/// Internal physical tuning parameters for Stage 1.4 (kept separate from [`PlanetParams`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moisture25dConfig {
    /// Attenuation fraction (`[0, 1]`) of shallow mid-latitude cold-core surface highs at ~850 hPa.
    pub cold_high_aloft_damping: f64,
    /// Attenuation fraction (`[0, 1]`) of shallow mid-latitude summer thermal lows at ~850 hPa.
    pub warm_low_aloft_damping: f64,
    /// Additional winter-hemisphere subpolar trough deepening at ~850 hPa (`Pa`) via thermal wind.
    pub winter_westerly_trough_pa: f64,
    /// Column precipitable water saturation scale per hPa of saturation vapor pressure (`mm / hPa`).
    pub q_sat_mm_per_hpa: f64,
    /// Ocean evaporation restoring timescale (`s`, controls global mean precipitation).
    pub ocean_evap_time_s: f64,
    /// Sensitivity of ocean evaporation to local SST anomaly relative to zonal mean (`°C⁻¹`).
    pub cold_current_evap_sensitivity: f64,
    /// Fraction (`[0, 1]`) of ocean evaporation shut off by complete sea-ice cover.
    pub sea_ice_evap_suppression: f64,
    /// Base tropical eddy moisture diffusivity (`m²/s`).
    pub eddy_diff_base_m2ps: f64,
    /// Peak mid-latitude baroclinic storm-track eddy diffusivity (`m²/s`).
    pub eddy_diff_storm_peak_m2ps: f64,
    /// Elevation scale height (`m`) over which mountain barriers attenuate low-level eddy moisture transport.
    pub barrier_scale_height_m: f64,
    /// Baseline synoptic moisture condensation timescale (`s`).
    pub base_condensation_time_s: f64,
    /// Convergence-driven convective rainout multiplier (`>= 1.05` for M-matrix stability).
    pub convergence_rainout_gain: f64,
    /// Pressure-anomaly sensitivity of condensation (`hPa⁻¹`; high pressure suppresses rain).
    pub pressure_subsidence_per_hpa: f64,
    /// Coarse sim-grid orographic upslope rainout scale height (`m`).
    pub coarse_orog_scale_height_m: f64,
    /// Maximum Budyko land evapotranspiration recycling fraction (`[0, 0.8]`).
    pub max_evap_recycle_fraction: f64,
    /// High-res edit-grid Smith & Barstad (2004) downscaling parameters.
    pub orographic: OrographicDownscaleParams,
}

impl Default for Moisture25dConfig {
    fn default() -> Self {
        Self {
            cold_high_aloft_damping: 0.80,
            warm_low_aloft_damping: 0.42,
            winter_westerly_trough_pa: 600.0,
            q_sat_mm_per_hpa: 1.45,
            ocean_evap_time_s: 5.95 * 86_400.0,
            cold_current_evap_sensitivity: 0.09,
            sea_ice_evap_suppression: 0.88,
            eddy_diff_base_m2ps: 4.0e5,
            eddy_diff_storm_peak_m2ps: 1.30e7,
            barrier_scale_height_m: 1_500.0,
            base_condensation_time_s: 11.5 * 86_400.0,
            convergence_rainout_gain: 1.07,
            pressure_subsidence_per_hpa: 0.12,
            coarse_orog_scale_height_m: 2_000.0,
            max_evap_recycle_fraction: 0.72,
            orographic: OrographicDownscaleParams::default(),
        }
    }
}

/// `C¹` Hermite smoothstep transitioning from `0.0` at `edge0` to `1.0` at `edge1`.
#[inline]
#[must_use]
fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `C∞` sigmoid transitioning smoothly from `0.0` below `center` to `1.0` above `center`.
#[inline]
#[must_use]
fn sigmoid_tanh(x: f64, center: f64, width: f64) -> f64 {
    f64::midpoint(1.0, ((x - center) / width).tanh())
}

/// Smooth positive part `0.5 * (sqrt(x² + eps²) + x)` eliminating `C⁰` kinks across `x = 0`.
#[inline]
#[must_use]
fn softplus_pos(x: f64, eps: f64) -> f64 {
    f64::midpoint(x.hypot(eps), x)
}

/// Smooth relative-humidity condensation efficiency `f(q / q_sat(T))`.
///
/// Hot, subsaturated desert air (`q << q_sat(T)`) condenses far less efficiently than cool,
/// near-saturated mid-latitude or moist tropical air, preventing realistic subtropical `PW`
/// reservoirs from raining out over deserts like the Sahara, Atacama, or Gobi.
#[inline]
#[must_use]
fn relative_humidity_condensation_factor(q_mm: f64, q_sat_mm: f64) -> f64 {
    let rh = (q_mm / q_sat_mm.max(2.5)).clamp(0.0, 2.0);
    (rh / 0.55).powf(1.35).clamp(0.12, 2.4)
}

/// Turc–Pike / Budyko evapotranspiration fraction `E / P`, bounded by energy (`PET`), water (`P`),
/// and `max_recycle_fraction` (preventing hyper-arid deserts from becoming lossless moisture pipes).
#[inline]
#[must_use]
fn budyko_recycle_fraction(precip_mm: f64, pet_mm: f64, max_recycle_fraction: f64) -> f64 {
    if pet_mm <= 1.0e-6 || max_recycle_fraction <= 0.0 {
        return 0.0;
    }
    if precip_mm <= 1.0e-6 {
        return max_recycle_fraction;
    }
    let ratio = (precip_mm / pet_mm).min(1.0e4);
    let frac = (1.0 + ratio.powf(BUDYKO_SHAPE_OMEGA)).powf(-1.0 / BUDYKO_SHAPE_OMEGA);
    frac.clamp(0.0, max_recycle_fraction)
}

/// Magnus–Tetens saturation vapor pressure `e_s(T)` in hPa.
#[inline]
#[must_use]
fn saturation_vapor_pressure_hpa(temp_c: f64) -> f64 {
    let t = temp_c.clamp(-65.0, 55.0);
    6.1094 * ((17.625 * t) / (t + 243.04)).exp()
}

/// Splits total condensation rate into net atmospheric sink `γ_net` (entering the PDE diagonal)
/// and recycled land evapotranspiration `γ_rec` (`P = (γ_net + γ_rec) q`, `E_rec = γ_rec q`).
///
/// Enforces the M-matrix positivity floor `γ_net >= 1.05 * conv_hard + 1e-7` while keeping total
/// condensation `γ_tot = γ_net + γ_rec` free of `1 / (1 - r)` convergence amplification across
/// land/ocean boundaries.
#[inline]
#[must_use]
fn split_recycling_rates(
    gamma_base: f64,
    rh_factor: f64,
    conv_smooth: f64,
    conv_hard: f64,
    recycle_frac: f64,
    conv_gain: f64,
) -> (f64, f64) {
    let floor = conv_hard * 1.05 + 1.0e-7;
    let g_tot = (gamma_base * rh_factor + conv_gain * conv_smooth).max(floor);
    let g_net = ((1.0 - recycle_frac) * g_tot).max(floor);
    let g_rec = (g_tot - g_net).max(0.0);
    (g_net, g_rec)
}

/// Circulation-belt regime weights for a single latitude row and month, anchored directly to the
/// seasonal migration factors in [`Atmosphere25dConfig`] so moisture belts track the simulated
/// ITCZ trough and subtropical highs across the full `axial_tilt_deg` range.
#[derive(Debug, Clone, Copy)]
struct ZonalRegimeWeights {
    cold_high_lat_w: f64,
    warm_low_lat_w: f64,
    thermal_wind_pa: f64,
    storm_env: f64,
    hadley_sub_weight: f64,
    equator_taper: f64,
    equat_conv_gate: f64,
    equat_diff_env: f64,
    thermal_lat_gate: f64,
    subpolar_land_w: f64,
}

impl ZonalRegimeWeights {
    #[inline]
    #[must_use]
    fn compute(lat_deg: f64, dec_deg: f64, cfg: &Moisture25dConfig) -> Self {
        let nh_summer = (dec_deg / EARTH_REF_TILT_DEG).clamp(-1.5, 1.5);
        // Ocean-buffered seasonal migration shared by tropical and mid-latitude moisture belts
        // (scales cleanly with `axial_tilt_deg` without pushing subsidence onto 40°N summer
        // continents or pushing equatorial convection onto 22°S subtropical deserts).
        let seasonal_shift = THERMAL_EQUATOR_MIGRATION_FACTOR * dec_deg;
        let abs_lat = lat_deg.abs();
        let abs_lat_eff = (lat_deg - seasonal_shift).abs();

        // Aloft damping of shallow mid-latitude continental thermal systems stays anchored to
        // mid-latitude `|lat|` so winter subtropical highs (~22°–28°) are not eroded.
        let cold_high_lat_w = sigmoid_tanh(abs_lat, 28.0, 5.5);
        let warm_low_lat_w = sigmoid_tanh(abs_lat, 32.0, 5.5);

        let nh_winter_trough = -cfg.winter_westerly_trough_pa
            * (-nh_summer)
            * (-((lat_deg - 58.0) / 13.0).powi(2)).exp();
        let sh_winter_trough =
            -cfg.winter_westerly_trough_pa * nh_summer * (-((lat_deg + 58.0) / 13.0).powi(2)).exp();
        let thermal_wind_pa = nh_winter_trough + sh_winter_trough;

        let nh_winter_boost = 1.0 - 0.30 * nh_summer;
        let sh_winter_boost = 1.0 + 0.30 * nh_summer;
        let nh_track =
            nh_winter_boost * (-((lat_deg - (42.0 + seasonal_shift)) / 16.5).powi(2)).exp();
        let sh_track =
            sh_winter_boost * (-((lat_deg - (-42.0 + seasonal_shift)) / 16.5).powi(2)).exp();
        let storm_env = nh_track + sh_track;

        let poleward_taper = 1.0 - sigmoid_tanh(abs_lat_eff, 37.0, 5.5);
        let equator_taper = sigmoid_tanh(abs_lat_eff, 14.0, 4.5);
        let hadley_sub_weight = 0.12 + 0.88 * poleward_taper * equator_taper;
        let equat_conv_gate = 1.0 - sigmoid_tanh(abs_lat_eff, 12.0, 4.5);
        let equat_diff_env = (-(abs_lat_eff / 10.5).powi(2)).exp();
        let thermal_lat_gate = sigmoid_tanh(abs_lat_eff, 26.0, 3.5);
        let subpolar_land_w = sigmoid_tanh(abs_lat, 48.0, 6.0);

        Self {
            cold_high_lat_w,
            warm_low_lat_w,
            thermal_wind_pa,
            storm_env,
            hadley_sub_weight,
            equator_taper,
            equat_conv_gate,
            equat_diff_env,
            thermal_lat_gate,
            subpolar_land_w,
        }
    }
}

/// Computes spherical area-weighted global mean of a row-major `f64` slice on `geom`.
fn area_weighted_mean_f64(geom: &SphericalGeometry, values: &[f64]) -> f64 {
    let w = geom.width();
    let mut sum = 0.0_f64;
    let mut total_area = 0.0_f64;
    for y in 0..geom.height() {
        let area = geom.cell_area_m2(y);
        let row_sum: f64 = values[y * w..(y + 1) * w].iter().sum();
        sum += row_sum * area;
        total_area += area * w as f64;
    }
    sum / total_area
}

/// Computes spherical area-weighted global mean of a row-major `f32` slice on `geom`.
fn area_weighted_mean_f32(geom: &SphericalGeometry, values: &[f32]) -> f64 {
    let w = geom.width();
    let mut sum = 0.0_f64;
    let mut total_area = 0.0_f64;
    for y in 0..geom.height() {
        let area = geom.cell_area_m2(y);
        let row_sum: f64 = values[y * w..(y + 1) * w]
            .iter()
            .map(|&v| f64::from(v))
            .sum();
        sum += row_sum * area;
        total_area += area * w as f64;
    }
    sum / total_area
}

/// Samples ocean SST and sea-ice fraction for a cell with `f_ocean > 0`, falling back to adjacent
/// ocean cells (or the zonal ocean mean) on majority-land coastal cells where `ocean_mask == 0`.
#[expect(
    clippy::too_many_arguments,
    reason = "coastal fallback helper borrows immutable sim slices without extra allocations"
)]
#[inline]
fn sample_coastal_ocean_sst_and_ice(
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    mask_s: &[u8],
    sst_s: &[f32],
    ice_s: &[f32],
    row_sst_mean: f64,
) -> (f64, f64) {
    let idx = y * w + x;
    if mask_s[idx] != 0 {
        return (f64::from(sst_s[idx]), f64::from(ice_s[idx]));
    }
    let mut sst_sum = 0.0_f64;
    let mut ice_sum = 0.0_f64;
    let mut count = 0_usize;
    let x_e = if x + 1 == w { 0 } else { x + 1 };
    let x_w = if x == 0 { w - 1 } else { x - 1 };
    for nb in [
        Some(y * w + x_e),
        Some(y * w + x_w),
        (y > 0).then(|| (y - 1) * w + x),
        (y + 1 < h).then(|| (y + 1) * w + x),
    ]
    .into_iter()
    .flatten()
    {
        if mask_s[nb] != 0 {
            sst_sum += f64::from(sst_s[nb]);
            ice_sum += f64::from(ice_s[nb]);
            count += 1;
        }
    }
    if count > 0 {
        let inv = 1.0 / count as f64;
        (sst_sum * inv, ice_sum * inv)
    } else {
        (row_sst_mean, 0.0)
    }
}

/// Updates relaxed relative-humidity condensation efficiency and Budyko land recycling fraction
/// after a Picard PDE solve.
#[expect(
    clippy::too_many_arguments,
    reason = "shared Picard feedback step avoids duplicating Pass 1 and Pass 2 update logic"
)]
fn update_picard_feedback(
    q_s: &[f32],
    land_frac_s: &[f32],
    q_sat_air: &[f64],
    rh_suppress_weight: &[f64],
    pet_land_mm: &[f64],
    gamma_net: &[f64],
    gamma_rec: &[f64],
    max_evap_recycle_fraction: f64,
    rh_factor: &mut [f64],
    recycle_frac: &mut [f64],
) {
    for i in 0..q_s.len() {
        let q_mm = f64::from(q_s[i]).max(0.0);
        let raw_rh = relative_humidity_condensation_factor(q_mm, q_sat_air[i]);
        let target_rh = if raw_rh < 1.0 {
            1.0 - rh_suppress_weight[i] * (1.0 - raw_rh)
        } else {
            raw_rh
        };
        rh_factor[i] += PICARD_RELAXATION * (target_rh - rh_factor[i]);

        let f_land = f64::from(land_frac_s[i]).clamp(0.0, 1.0);
        if f_land > 0.0 {
            let p_mm = q_mm * (gamma_net[i] + gamma_rec[i]) * SECONDS_PER_MONTH;
            let max_r = f_land * max_evap_recycle_fraction;
            let target_r = budyko_recycle_fraction(p_mm, pet_land_mm[i], max_r);
            recycle_frac[i] += PICARD_RELAXATION * (target_r - recycle_frac[i]);
        }
    }
}

struct MoistureMonthOutput {
    q: Grid<f32>,
    evap: Grid<f32>,
    precip: Grid<f32>,
    u_q: Grid<f32>,
    v_q: Grid<f32>,
}

struct MonthPass1 {
    u_q: Grid<f32>,
    v_q: Grid<f32>,
    k_grid: Grid<f32>,
    gamma_base: Vec<f64>,
    conv_smooth: Vec<f64>,
    conv_hard: Vec<f64>,
    q_sat_air: Vec<f64>,
    rh_suppress_weight: Vec<f64>,
    pet_land_mm: Vec<f64>,
    e_ocean: Vec<f64>,
    q_sol: Grid<f32>,
    rh_factor: Vec<f64>,
    recycle_frac: Vec<f64>,
    precip_mm: Vec<f64>,
}

/// Runs Stage 1.4: solves 12 monthly synoptic moisture & precipitation fields on `geom`.
#[expect(
    clippy::too_many_arguments,
    reason = "stage solver takes explicit immutable upstream climate fields"
)]
pub(crate) fn solve_moisture_stage(
    geom: &SphericalGeometry,
    sim_elevation_m: &Grid<f32>,
    ocean_mask: &Grid<u8>,
    sim_land_fraction: &Grid<f32>,
    ocean: &OceanClimate,
    atmosphere: &AtmosphereClimate,
    temperature: &TemperatureClimate,
    params: &PlanetParams,
    atm_cfg: &Atmosphere25dConfig,
    cfg: &Moisture25dConfig,
    observer: &mut dyn SimObserver,
) -> Result<MoistureClimate, EngineError> {
    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    let w = geom.width();
    let h = geom.height();
    let n = w * h;
    let all_active = Grid::new(w, h, CellKind::Active)?;
    let mask_s = ocean_mask.as_slice();
    let land_frac_s = sim_land_fraction.as_slice();
    let elev_s = sim_elevation_m.as_slice();

    // Precompute elevation barrier attenuation `exp(-max(h, 0) / H_barrier)` for eddy diffusivity
    // and resolution-invariant sim-grid terrain gradients (`dh/dx`, `dh/dy_north`) over a fixed
    // physical baseline (~180 km) so coarse mountain rainout stays consistent from 180×90 to 720×360.
    let mut barrier_atten = Vec::with_capacity(n);
    let mut dh_dx = Vec::with_capacity(n);
    let mut dh_dy_north = Vec::with_capacity(n);
    let slope_step_m = geom.dy_m().max(180_000.0);
    let inv_two_step = 1.0 / (2.0 * slope_step_m);

    for y in 0..h {
        let row_off = y * w;
        let lat_deg = sim_elevation_m.lat_deg(y);
        let polar_taper = (geom.cos_lat(y) / 0.10).min(1.0);
        for x in 0..w {
            let idx = row_off + x;
            let h_pos = f64::from(elev_s[idx].max(0.0));
            barrier_atten.push((-h_pos / cfg.barrier_scale_height_m).exp());

            let (dh_ew, dh_ns) = sample_land_height_diffs(
                sim_elevation_m,
                lat_deg,
                sim_elevation_m.lon_deg(x),
                slope_step_m,
            );
            dh_dx.push((dh_ew * inv_two_step) * polar_taper);
            dh_dy_north.push(dh_ns * inv_two_step);
        }
    }

    let moisture_factor = f64::from(params.moisture_factor);
    let inv_evap_tau = 1.0 / cfg.ocean_evap_time_s;
    let base_cond_rate = 1.0 / cfg.base_condensation_time_s;

    // Column-moisture-weighted lower-tropospheric transport wind uses zonally uniform drag
    // (avoiding a fake coastal-friction convergence wall), with added cumulus momentum damping
    // right near the equator (`|lat| ≲ 12°`) where `f → 0`.
    let mut free_trop_kappa = Vec::with_capacity(n);
    for y in 0..h {
        let lat_deg = geom.lat_rad(y).to_degrees();
        let eq_drag = EQUATORIAL_CUMULUS_DRAG_INV_S * (-(lat_deg / 12.0).powi(2)).exp();
        let k_row = FREE_TROP_DRAG_INV_S + eq_drag;
        for _ in 0..w {
            free_trop_kappa.push(k_row);
        }
    }

    let solver_cfg = PdeSolverConfig {
        relative_tolerance: 1.0e-5,
        absolute_tolerance: 1.0e-11,
        max_iterations: 400,
    };

    observer.on_progress(SimProgress {
        stage: SimStage::MoistureAndPrecipitation,
        fraction: 0.60,
        message: "Solving synoptic moisture transport & precipitation",
    });

    // Pass 1: build per-month transport/forcing setups and solve initial 12-month moisture
    // equilibrium concurrently across CPU cores (before seasonal soil-moisture carryover).
    let pass1_months: Vec<MonthPass1> = (0..MONTHS_PER_YEAR)
        .into_par_iter()
        .map(|month| -> Result<MonthPass1, EngineError> {
            let dec_rad =
                solar_declination_rad(month, params.axial_tilt_deg, atm_cfg.seasonal_lag_days);
            let dec_deg = dec_rad.to_degrees();
            let sst_s = ocean.sst_monthly_c[month].as_slice();
            let ice_s = ocean.sea_ice_fraction_monthly[month].as_slice();
            let p_s = atmosphere.pressure_monthly_pa[month].as_slice();
            let t_surf_s = temperature.surface_temp_monthly_c[month].as_slice();
            let t_sl_s = temperature.sealevel_temp_monthly_c[month].as_slice();
            let dec_insol_rad = solar_declination_rad(month, params.axial_tilt_deg, 0.0);

            let row_regimes: Vec<ZonalRegimeWeights> = (0..h)
                .map(|y| ZonalRegimeWeights::compute(geom.lat_rad(y).to_degrees(), dec_deg, cfg))
                .collect();

            // Smooth lower-tropospheric (~850 hPa) steering pressure `P_trop`:
            // Preserves tropical ITCZ, trade winds, and subtropical monsoons, while smoothly
            // damping shallow cold-core continental winter highs and mid-latitude summer heat lows
            // and deepening the winter baroclinic trough. Uses C∞ sigmoids so `∇·u_q ∝ ∇²P_trop`
            // never develops grid-scale convergence spikes at high sim resolutions.
            let mut p_trop_data = Vec::with_capacity(n);
            let mut p_trop_no_tw_data = Vec::with_capacity(n);
            for (y, regime) in row_regimes.iter().enumerate() {
                let lat_rad = geom.lat_rad(y);
                let p_zonal = zonal_pressure_pa(lat_rad, dec_rad, atm_cfg);
                let high_damp = cfg.cold_high_aloft_damping * regime.cold_high_lat_w;
                let low_damp = cfg.warm_low_aloft_damping * regime.warm_low_lat_w;

                let row_off = y * w;
                for x in 0..w {
                    let p_sfc = f64::from(p_s[row_off + x]);
                    let dp_anom = p_sfc - p_zonal;
                    let pos_weight = sigmoid_tanh(dp_anom, 0.0, 140.0);
                    let damp_frac = low_damp + (high_damp - low_damp) * pos_weight;
                    let p_no_tw = p_zonal + dp_anom * (1.0 - damp_frac);
                    p_trop_no_tw_data.push(p_no_tw);
                    p_trop_data.push(to_f32(p_no_tw + regime.thermal_wind_pa));
                }
            }
            let p_trop_grid = Grid::from_vec(w, h, p_trop_data)?;
            let (u_q_grid, v_q_grid) = solve_ekman_winds_scaled(
                geom,
                &p_trop_grid,
                &free_trop_kappa,
                COLUMN_CROSS_ISOBAR_SCALE,
                FREE_TROP_MAX_WIND_MPS,
            )?;
            let u_s = u_q_grid.as_slice();
            let v_s = v_q_grid.as_slice();

            // Reference monthly global mean pressures so extreme land-fraction or temperature-offset
            // worlds do not drift relative to a hardcoded 1013.25 hPa baseline.
            let p_sfc_mean_pa = area_weighted_mean_f32(geom, p_s);
            let p_trop_mean_pa = area_weighted_mean_f64(geom, &p_trop_no_tw_data);

            // 1. Zonal mean ocean SST per latitude row (for cold/warm boundary current anomaly).
            let zonal_sst: Vec<f64> = zonal_ocean_mean(w, mask_s, sst_s)
                .into_iter()
                .map(|mean| mean.unwrap_or(0.0))
                .collect();

            // 2. Exact finite-volume spherical wind divergence `∇ · u` (`s⁻¹`).
            let wind_div = compute_spherical_divergence(geom, u_s, v_s);

            // 3. Build monthly diffusivity `K_eddy(φ, |∂T/∂y|, h)`, base condensation rate
            //    `γ_base`, smooth/hard convergence rates, saturation column capacity `q_sat(T)`,
            //    monthly Oudin PET over land, and ocean evaporation `E_ocean`.
            let mut k_data = Vec::with_capacity(n);
            let mut gamma_base = Vec::with_capacity(n);
            let mut conv_smooth_vec = Vec::with_capacity(n);
            let mut conv_hard_vec = Vec::with_capacity(n);
            let mut q_sat_air = Vec::with_capacity(n);
            let mut rh_suppress_weight = Vec::with_capacity(n);
            let mut pet_land_mm = Vec::with_capacity(n);
            let mut e_ocean = Vec::with_capacity(n);

            for (y, (&row_sst_mean, regime)) in zonal_sst.iter().zip(&row_regimes).enumerate() {
                let lat_rad = geom.lat_rad(y);
                let re_mj_m2_day = extraterrestrial_radiation_mj_m2_day(lat_rad, dec_insol_rad);
                let row_off = y * w;

                for x in 0..w {
                    let idx = row_off + x;
                    let f_land = f64::from(land_frac_s[idx]).clamp(0.0, 1.0);
                    let f_ocean = 1.0 - f_land;

                    // Modulate storm-track eddy diffusivity by local baroclinicity (`|∂T/∂y|`) so
                    // moisture transport focuses naturally along strong thermal fronts & east-coast
                    // storm tracks while remaining resolution-independent.
                    let dtdy = geom.d_dy_south(t_sl_s, x, y).abs();
                    let baro_factor = (0.45 + 0.55 * (dtdy / 9.0e-6).clamp(0.0, 2.2)).min(1.8);
                    let k_cell = cfg.eddy_diff_base_m2ps
                        + EQUATORIAL_CONV_DIFF_M2PS * regime.equat_diff_env
                        + cfg.eddy_diff_storm_peak_m2ps * regime.storm_env * baro_factor;
                    k_data.push(to_f32(k_cell * barrier_atten[idx]));

                    let u_val = f64::from(u_s[idx]);
                    let v_val = f64::from(v_s[idx]);
                    let speed = u_val.hypot(v_val);

                    // Ocean evaporation (`mm/s`) and marine boundary-layer stability, blended
                    // smoothly by `f_ocean` across coastlines.
                    let (evap, marine_stab) = if f_ocean > 0.0 {
                        let (sst_f64, ice_f64) = sample_coastal_ocean_sst_and_ice(
                            w,
                            h,
                            x,
                            y,
                            mask_s,
                            sst_s,
                            ice_s,
                            row_sst_mean,
                        );
                        let q_sat = cfg.q_sat_mm_per_hpa * saturation_vapor_pressure_hpa(sst_f64);
                        let q_evap = q_sat / (1.0 + q_sat / OCEAN_EVAP_ENERGY_CAP_MM);
                        let wind_boost = 0.55 + 0.45 * (speed / 6.0).min(2.2);
                        let sst_anom = (sst_f64 - row_sst_mean).clamp(-8.0, 6.0);
                        let current_stab = (cfg.cold_current_evap_sensitivity * sst_anom).exp();
                        let ice_factor = 1.0 - cfg.sea_ice_evap_suppression * ice_f64;
                        let evap_open = q_evap
                            * inv_evap_tau
                            * wind_boost
                            * current_stab
                            * ice_factor
                            * moisture_factor;
                        let raw_marine_stab = if sst_anom < 0.0 {
                            (0.10 * sst_anom).exp()
                        } else {
                            1.0
                        };
                        (f_ocean * evap_open, 1.0 + f_ocean * (raw_marine_stab - 1.0))
                    } else {
                        (0.0, 1.0)
                    };
                    e_ocean.push(evap);

                    // Smoothly separated convergence and divergence across `div = 0`.
                    let div = wind_div[idx];
                    let conv_hard = (-div).max(0.0);
                    let conv_smooth = softplus_pos(-div, DIV_SMOOTH_EPS_INV_S);
                    let div_pos_smooth = softplus_pos(div, DIV_SMOOTH_EPS_INV_S);

                    let dp_sfc_hpa = (f64::from(p_s[idx]) - p_sfc_mean_pa) * 0.01;
                    let dp_trop_hpa = (p_trop_no_tw_data[idx] - p_trop_mean_pa) * 0.01;
                    let sfc_low_weight = 1.0 - sigmoid_tanh(dp_sfc_hpa, 0.0, 1.5);
                    let low_dp = dp_sfc_hpa.min(dp_trop_hpa);
                    let high_dp = dp_trop_hpa * regime.hadley_sub_weight;
                    let eff_dp = high_dp + (low_dp - high_dp) * sfc_low_weight;
                    let max_press_boost = 1.75 - f_land * 0.55 * regime.subpolar_land_w;
                    let pressure_factor = (-cfg.pressure_subsidence_per_hpa * eff_dp)
                        .exp()
                        .clamp(0.05, max_press_boost);
                    let div_suppress = 1.0
                        / (1.0
                            + (3.6e5 / COLUMN_CROSS_ISOBAR_SCALE)
                                * regime.hadley_sub_weight
                                * div_pos_smooth);

                    let (orog_rainout, lee_factor) = if f_land > 0.0 {
                        let w_orog = u_val * dh_dx[idx] + v_val * dh_dy_north[idx];
                        if w_orog >= 0.0 {
                            let steep_up = (w_orog - COARSE_OROG_UPSLOPE_THRESHOLD_MPS).max(0.0);
                            (f_land * (steep_up / cfg.coarse_orog_scale_height_m), 1.0)
                        } else {
                            let steep_desc = (-w_orog - 0.025).max(0.0);
                            let raw_lee = (-steep_desc / 0.06).exp().clamp(0.45, 1.0);
                            (0.0, 1.0 + f_land * (raw_lee - 1.0))
                        }
                    } else {
                        (0.0, 1.0)
                    };

                    // Thermodynamic deep-convection boost over warm land (absolute temperature
                    // thresholds reflect Clausius–Clapeyron CAPE onset, blended smoothly by f_land).
                    let t_air = f64::from(t_surf_s[idx]);
                    let thermal_conv = if f_land > 0.0 {
                        let warm = smoothstep(14.0, 30.0, t_air);
                        let press_gate = 1.0 - sigmoid_tanh(dp_sfc_hpa, 4.0, 2.0);
                        let midlat_conv = 0.85 * warm * warm * regime.thermal_lat_gate * press_gate;
                        let warm_eq = smoothstep(18.0, 26.0, t_air);
                        let eq_conv = 1.25 * warm_eq * regime.equat_conv_gate;
                        1.0 + f_land * (midlat_conv + eq_conv)
                    } else {
                        1.0
                    };

                    let gamma_nonconv = base_cond_rate
                        * pressure_factor
                        * div_suppress
                        * lee_factor
                        * marine_stab
                        * thermal_conv
                        + orog_rainout;

                    gamma_base.push(gamma_nonconv);
                    conv_smooth_vec.push(conv_smooth);
                    conv_hard_vec.push(conv_hard);
                    q_sat_air.push(
                        (cfg.q_sat_mm_per_hpa * saturation_vapor_pressure_hpa(t_air)).max(2.5),
                    );
                    rh_suppress_weight.push(regime.equator_taper);
                    pet_land_mm.push(if f_land > 0.0 {
                        oudin_pet_month_mm(t_air, re_mj_m2_day)
                    } else {
                        0.0
                    });
                }
            }

            let k_grid = Grid::from_vec(w, h, k_data)?;
            let e_ocean_grid = Grid::from_vec(w, h, e_ocean.iter().map(|&v| to_f32(v)).collect())?;

            let mut recycle_frac = vec![0.0_f64; n];
            let mut rh_factor = vec![1.0_f64; n];
            for i in 0..n {
                let f_land = f64::from(land_frac_s[i]).clamp(0.0, 1.0);
                if f_land > 0.0 && pet_land_mm[i] > 0.0 {
                    let pet = pet_land_mm[i];
                    let max_r = f_land * cfg.max_evap_recycle_fraction;
                    recycle_frac[i] = (max_r * (pet / (pet + 55.0))).min(max_r);
                }
            }

            let mut q_sol: Option<Grid<f32>> = None;
            let mut gamma_net_final = vec![0.0_f64; n];
            let mut gamma_rec_final = vec![0.0_f64; n];

            let pass1_solver_cfg = PdeSolverConfig {
                relative_tolerance: 2.0e-4,
                ..solver_cfg
            };

            for _pass in 0..PASS1_PICARD_ITERS {
                let mut gamma_net_data = Vec::with_capacity(n);
                let mut q_guess_init = if q_sol.is_none() {
                    Vec::with_capacity(n)
                } else {
                    Vec::new()
                };

                for i in 0..n {
                    let (g_net, g_rec) = split_recycling_rates(
                        gamma_base[i],
                        rh_factor[i],
                        conv_smooth_vec[i],
                        conv_hard_vec[i],
                        recycle_frac[i],
                        cfg.convergence_rainout_gain,
                    );
                    gamma_net_final[i] = g_net;
                    gamma_rec_final[i] = g_rec;
                    gamma_net_data.push(to_f32(g_net));
                    if q_sol.is_none() {
                        q_guess_init.push(to_f32((e_ocean[i] / g_net).min(80.0)));
                    }
                }

                let gamma_net_grid = Grid::from_vec(w, h, gamma_net_data)?;
                let init_grid = if q_sol.is_none() {
                    Some(Grid::from_vec(w, h, q_guess_init)?)
                } else {
                    None
                };
                let guess_ref = q_sol.as_ref().or(init_grid.as_ref());

                let sol = solve_spherical_pde_sequential(
                    geom,
                    &SphericalPdeSpec {
                        advection_form: AdvectionForm::Conservative,
                        cells: &all_active,
                        u_mps: &u_q_grid,
                        v_mps: &v_q_grid,
                        diffusivity_m2ps: &k_grid,
                        reaction_inv_s: &gamma_net_grid,
                        source_per_s: &e_ocean_grid,
                        initial_guess: guess_ref,
                    },
                    pass1_solver_cfg,
                )?
                .into_converged_field("moisture.transport.pass1")?;

                update_picard_feedback(
                    sol.as_slice(),
                    land_frac_s,
                    &q_sat_air,
                    &rh_suppress_weight,
                    &pet_land_mm,
                    &gamma_net_final,
                    &gamma_rec_final,
                    cfg.max_evap_recycle_fraction,
                    &mut rh_factor,
                    &mut recycle_frac,
                );
                q_sol = Some(sol);
            }

            let sol = q_sol.expect("PASS1_PICARD_ITERS >= 1");
            let q_s = sol.as_slice();
            let precip_mm: Vec<f64> = (0..n)
                .map(|i| {
                    f64::from(q_s[i]).max(0.0)
                        * (gamma_net_final[i] + gamma_rec_final[i])
                        * SECONDS_PER_MONTH
                })
                .collect();

            Ok(MonthPass1 {
                u_q: u_q_grid,
                v_q: v_q_grid,
                k_grid,
                gamma_base,
                conv_smooth: conv_smooth_vec,
                conv_hard: conv_hard_vec,
                q_sat_air,
                rh_suppress_weight,
                pet_land_mm,
                e_ocean,
                q_sol: sol,
                rh_factor,
                recycle_frac,
                precip_mm,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    // Seasonal soil-moisture carryover on the sim grid: spin up the root-zone soil bucket from
    // `0.0 mm` across multiple annual cycles so only genuine wet-season precipitation surplus can
    // evaporate back during dry/summer drawdown (permanently arid cold deserts contribute zero).
    let hydro_cfg = HydrologyConfig::default();
    let mut e_soil_carryover = vec![vec![0.0_f64; n]; MONTHS_PER_YEAR];
    for i in 0..n {
        let f_land = f64::from(land_frac_s[i]).clamp(0.0, 1.0);
        if f_land <= 0.0 {
            continue;
        }
        let mut storage_mm = 0.0_f64;
        for cycle in 0..SOIL_CARRYOVER_SPINUP_CYCLES {
            for m in 0..MONTHS_PER_YEAR {
                let p_mm = pass1_months[m].precip_mm[i];
                let pet_mm = pass1_months[m].pet_land_mm[i];
                let w_before = storage_mm;
                let _runoff = step_soil_bucket(&mut storage_mm, p_mm, pet_mm, &hydro_cfg);
                if cycle + 1 == SOIL_CARRYOVER_SPINUP_CYCLES {
                    let drawdown_mm = (w_before - storage_mm).max(0.0);
                    e_soil_carryover[m][i] =
                        (f_land * SOIL_CARRYOVER_WEIGHT * drawdown_mm) / SECONDS_PER_MONTH;
                }
            }
        }
    }

    // Pass 2: warm-started 12-month coupled solve including seasonal soil-moisture carryover.
    let monthly_results: Vec<MoistureMonthOutput> = pass1_months
        .into_par_iter()
        .zip(e_soil_carryover.into_par_iter())
        .map(
            |(m1, soil_src)| -> Result<MoistureMonthOutput, EngineError> {
                let MonthPass1 {
                    u_q: u_q_grid,
                    v_q: v_q_grid,
                    k_grid,
                    gamma_base,
                    conv_smooth,
                    conv_hard,
                    q_sat_air,
                    rh_suppress_weight,
                    pet_land_mm,
                    e_ocean,
                    mut q_sol,
                    mut rh_factor,
                    mut recycle_frac,
                    ..
                } = m1;

                let total_src: Vec<f64> = e_ocean
                    .iter()
                    .zip(&soil_src)
                    .map(|(&eo, &es)| eo + es)
                    .collect();
                let src_grid =
                    Grid::from_vec(w, h, total_src.iter().map(|&v| to_f32(v)).collect())?;

                let mut gamma_net_final = vec![0.0_f64; n];
                let mut gamma_rec_final = vec![0.0_f64; n];

                for pass in 0..PASS2_PICARD_ITERS {
                    let mut gamma_net_data = Vec::with_capacity(n);
                    for i in 0..n {
                        let (g_net, g_rec) = split_recycling_rates(
                            gamma_base[i],
                            rh_factor[i],
                            conv_smooth[i],
                            conv_hard[i],
                            recycle_frac[i],
                            cfg.convergence_rainout_gain,
                        );
                        gamma_net_final[i] = g_net;
                        gamma_rec_final[i] = g_rec;
                        gamma_net_data.push(to_f32(g_net));
                    }

                    let gamma_net_grid = Grid::from_vec(w, h, gamma_net_data)?;
                    let pass_solver_cfg = if pass + 1 < PASS2_PICARD_ITERS {
                        PdeSolverConfig {
                            relative_tolerance: 2.0e-4,
                            ..solver_cfg
                        }
                    } else {
                        solver_cfg
                    };

                    let sol = solve_spherical_pde_sequential(
                        geom,
                        &SphericalPdeSpec {
                            advection_form: AdvectionForm::Conservative,
                            cells: &all_active,
                            u_mps: &u_q_grid,
                            v_mps: &v_q_grid,
                            diffusivity_m2ps: &k_grid,
                            reaction_inv_s: &gamma_net_grid,
                            source_per_s: &src_grid,
                            initial_guess: Some(&q_sol),
                        },
                        pass_solver_cfg,
                    )?
                    .into_converged_field("moisture.transport")?;

                    if pass + 1 < PASS2_PICARD_ITERS {
                        update_picard_feedback(
                            sol.as_slice(),
                            land_frac_s,
                            &q_sat_air,
                            &rh_suppress_weight,
                            &pet_land_mm,
                            &gamma_net_final,
                            &gamma_rec_final,
                            cfg.max_evap_recycle_fraction,
                            &mut rh_factor,
                            &mut recycle_frac,
                        );
                    }
                    q_sol = sol;
                }

                // Convert to strictly non-negative monthly `q (mm)`, `E (mm/month)`, `P (mm/month)`.
                let mut q_out = Vec::with_capacity(n);
                let mut evap_out = Vec::with_capacity(n);
                let mut precip_out = Vec::with_capacity(n);
                let q_s = q_sol.as_slice();
                for i in 0..n {
                    let q_mm = f64::from(q_s[i]).max(0.0);
                    let g_net = gamma_net_final[i];
                    let g_rec = gamma_rec_final[i];
                    let p_mm = q_mm * (g_net + g_rec) * SECONDS_PER_MONTH;
                    let e_mm = (total_src[i] + q_mm * g_rec) * SECONDS_PER_MONTH;
                    q_out.push(to_f32(q_mm));
                    evap_out.push(to_f32(e_mm));
                    precip_out.push(to_f32(p_mm));
                }

                Ok(MoistureMonthOutput {
                    q: Grid::from_vec(w, h, q_out)?,
                    evap: Grid::from_vec(w, h, evap_out)?,
                    precip: Grid::from_vec(w, h, precip_out)?,
                    u_q: u_q_grid,
                    v_q: v_q_grid,
                })
            },
        )
        .collect::<Result<Vec<_>, _>>()?;

    let mut q_months: Vec<Grid<f32>> = Vec::with_capacity(MONTHS_PER_YEAR);
    let mut evap_months: Vec<Grid<f32>> = Vec::with_capacity(MONTHS_PER_YEAR);
    let mut precip_months: Vec<Grid<f32>> = Vec::with_capacity(MONTHS_PER_YEAR);
    let mut u_q_months: Vec<Grid<f32>> = Vec::with_capacity(MONTHS_PER_YEAR);
    let mut v_q_months: Vec<Grid<f32>> = Vec::with_capacity(MONTHS_PER_YEAR);
    for m in monthly_results {
        q_months.push(m.q);
        evap_months.push(m.evap);
        precip_months.push(m.precip);
        u_q_months.push(m.u_q);
        v_q_months.push(m.v_q);
    }

    let precipitable_water_monthly_mm: [Grid<f32>; MONTHS_PER_YEAR] = into_monthly(q_months)?;
    let evaporation_monthly_mm: [Grid<f32>; MONTHS_PER_YEAR] = into_monthly(evap_months)?;
    let precip_synoptic_monthly_mm: [Grid<f32>; MONTHS_PER_YEAR] = into_monthly(precip_months)?;
    let transport_wind_u_monthly_mps: [Grid<f32>; MONTHS_PER_YEAR] = into_monthly(u_q_months)?;
    let transport_wind_v_monthly_mps: [Grid<f32>; MONTHS_PER_YEAR] = into_monthly(v_q_months)?;

    Ok(MoistureClimate {
        precipitable_water_monthly_mm,
        evaporation_monthly_mm,
        precip_synoptic_monthly_mm,
        transport_wind_u_monthly_mps,
        transport_wind_v_monthly_mps,
        orographic_params: cfg.orographic,
    })
}

/// Precomputed constants shared across all cells of a Smith–Barstad orographic downscale pass.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OrographicContext {
    grad_dlat_deg: f64,
    inv_span_m: f64,
    conv_weights: [f64; 5],
    inv_wt_sum: f64,
    shadow_dist_weights: [f64; 8],
    params: OrographicDownscaleParams,
}

const OROG_CONV_FRACS: [f64; 5] = [0.0, 0.25, 0.55, 0.90, 1.35];
/// Dense upwind barrier march (~30–40 km spacing) avoiding discrete-ray aliasing behind narrow
/// sculpted mountain chains, tapered smoothly over `140–310 km` for organic downwind recovery.
const OROG_SHADOW_DISTS_M: [f64; 8] = [
    30_000.0, 60_000.0, 95_000.0, 130_000.0, 170_000.0, 210_000.0, 250_000.0, 290_000.0,
];

impl OrographicContext {
    /// Precomputes resolution-independent gradient steps, upwind convolution weights, and
    /// distance-tapered rain-shadow recovery weights once per pass.
    #[must_use]
    pub(crate) fn new(grad_step_m: f64, params: OrographicDownscaleParams) -> Self {
        let conv_weights = OROG_CONV_FRACS.map(|frac| (-frac).exp());
        let wt_sum: f64 = conv_weights.iter().sum();
        let shadow_dist_weights = OROG_SHADOW_DISTS_M.map(|dist_m| {
            1.0 - smoothstep(OROG_SHADOW_TAPER_START_M, OROG_SHADOW_TAPER_END_M, dist_m)
        });
        Self {
            grad_dlat_deg: grad_step_m * DEG_LAT_PER_M,
            inv_span_m: 1.0 / (2.0 * grad_step_m),
            conv_weights,
            inv_wt_sum: 1.0 / wt_sum,
            shadow_dist_weights,
            params,
        }
    }
}

/// Fast Smith–Barstad orographic precipitation evaluation (`mm/month`) for a single edit-grid
/// cell, reusing a precomputed sim-grid [`BilinearStencil`], row latitude geometry, and
/// [`OrographicContext`].
#[expect(
    clippy::too_many_arguments,
    reason = "hot kernel takes hoisted row geometry and shared sim-grid stencil"
)]
#[inline]
#[must_use]
pub(crate) fn sample_orographic_precip_stencil_mm(
    precip_synoptic_mm: &Grid<f32>,
    wind_u_mps: &Grid<f32>,
    wind_v_mps: &Grid<f32>,
    edit_effective_elev_m: &Grid<f32>,
    sim_stencil: BilinearStencil,
    lat: f64,
    lon: f64,
    cos_lat: f64,
    dlon_per_m: f64,
    elev_m: f64,
    ctx: &OrographicContext,
) -> f32 {
    let p_syn = f64::from(precip_synoptic_mm.sample_stencil(sim_stencil)).max(0.0);

    // Ocean cells receive pure synoptic precipitation without terrain modulation.
    if elev_m < 0.0 || p_syn <= 0.0 {
        return to_f32(p_syn);
    }

    let u = f64::from(wind_u_mps.sample_stencil(sim_stencil));
    let v = f64::from(wind_v_mps.sample_stencil(sim_stencil));
    let speed = u.hypot(v);
    // Smooth C¹ ramp vanishing identically at `OROG_MIN_WIND_MPS` so calm ITCZ troughs and wind
    // reversals never produce single-pixel step cliffs or 180° upwind-ray flips.
    if speed <= OROG_MIN_WIND_MPS {
        return to_f32(p_syn);
    }
    let wind_weight = smoothstep(OROG_MIN_WIND_MPS, OROG_FULL_WIND_MPS, speed);

    let inv_speed = 1.0 / speed;
    // Unit upwind direction `(-u / speed, -v / speed)` in `(lon_deg, lat_deg)` per meter.
    let upwind_dlon_per_m = -(u * inv_speed) * dlon_per_m;
    let upwind_dlat_per_m = -(v * inv_speed) * DEG_LAT_PER_M;

    // Smith–Barstad advective fallout scale `L_f = |u| * (τ_c + τ_f)` clamped to physical bounds.
    let fallout_m = (speed * ctx.params.fallout_time_s).clamp(25_000.0, 110_000.0);

    // Exponentially weighted upwind convolution of `u · ∇h` (models cloud formation + fallout drift).
    // Point 0 (`frac == 0.0`) reuses `(lat, lon, cos_lat)` directly without trig.
    let mut w_sum = ctx.conv_weights[0]
        * sample_orographic_vertical_vel_fast(
            edit_effective_elev_m,
            lat,
            lon,
            cos_lat,
            u,
            v,
            ctx.grad_dlat_deg,
            ctx.inv_span_m,
        );
    for i in 1..OROG_CONV_FRACS.len() {
        let s_m = OROG_CONV_FRACS[i] * fallout_m;
        let s_lat = (lat + upwind_dlat_per_m * s_m).clamp(-89.5, 89.5);
        let s_lon = lon + upwind_dlon_per_m * s_m;
        let s_cos = s_lat.to_radians().cos().max(0.08);
        let w_orog = sample_orographic_vertical_vel_fast(
            edit_effective_elev_m,
            s_lat,
            s_lon,
            s_cos,
            u,
            v,
            ctx.grad_dlat_deg,
            ctx.inv_span_m,
        );
        w_sum += ctx.conv_weights[i] * w_orog;
    }
    let w_eff = w_sum * ctx.inv_wt_sum;

    // Distance-tapered upwind ridge barrier height for rain-shadow moisture stripping (ignore
    // gentle < 300 m plains). Dense spacing prevents narrow ridges from aliasing between taps.
    let mut max_upwind_excess_m = 0.0_f64;
    for (&dist_m, &dist_wt) in OROG_SHADOW_DISTS_M.iter().zip(&ctx.shadow_dist_weights) {
        let s_lat = (lat + upwind_dlat_per_m * dist_m).clamp(-89.5, 89.5);
        let s_lon = lon + upwind_dlon_per_m * dist_m;
        let h_up = f64::from(edit_effective_elev_m.sample_bilinear(s_lat, s_lon).max(0.0));
        let excess_m = (h_up - elev_m - 300.0).max(0.0) * dist_wt;
        max_upwind_excess_m = max_upwind_excess_m.max(excess_m);
    }

    // Symmetric gentle-plain deadzone (`EDIT_OROG_SLOPE_DEADZONE_MPS`) so rolling lowlands and
    // flat coastlines are neither artificially boosted nor rain-shadowed.
    let up_excess = (w_eff - EDIT_OROG_SLOPE_DEADZONE_MPS).max(0.0);
    let lift = if up_excess > 0.0 {
        1.0 + ctx.params.windward_boost_gain * (up_excess / ctx.params.upslope_scale_mps).tanh()
    } else {
        1.0
    };
    let lee_excess = (-w_eff - EDIT_OROG_SLOPE_DEADZONE_MPS).max(0.0);
    let lee =
        (-ctx.params.leeward_suppress_gain * (lee_excess / ctx.params.upslope_scale_mps)).exp();
    let shadow = (-ctx.params.shadow_suppress_gain
        * (max_upwind_excess_m / ctx.params.shadow_height_scale_m))
        .exp();

    let raw_factor = (lift * lee * shadow).clamp(ctx.params.min_factor, ctx.params.max_factor);
    let factor = 1.0 + wind_weight * (raw_factor - 1.0);
    to_f32((p_syn * factor).max(0.0))
}

/// Pointwise Smith & Barstad (2004) orographic precipitation downscaling (`mm/month`) at a single
/// edit-grid cell `(x, y)` in `O(1)` time with zero heap allocations.
#[expect(
    clippy::too_many_arguments,
    reason = "pointwise kernel takes precomputed physical gradient step alongside immutable fields"
)]
#[must_use]
pub(crate) fn sample_orographic_precip_cell_mm(
    precip_synoptic_mm: &Grid<f32>,
    wind_u_mps: &Grid<f32>,
    wind_v_mps: &Grid<f32>,
    edit_effective_elev_m: &Grid<f32>,
    x: usize,
    y: usize,
    grad_step_m: f64,
    params: &OrographicDownscaleParams,
) -> f32 {
    let lat = edit_effective_elev_m.lat_deg(y);
    let lon = edit_effective_elev_m.lon_deg(x);
    let cos_lat = lat.to_radians().cos().max(0.08);
    let dlon_per_m = DEG_LAT_PER_M / cos_lat;
    let sim_stencil = precip_synoptic_mm.bilinear_stencil(lat, lon);
    let elev_m = f64::from(*edit_effective_elev_m.get(x, y));
    let ctx = OrographicContext::new(grad_step_m, *params);
    sample_orographic_precip_stencil_mm(
        precip_synoptic_mm,
        wind_u_mps,
        wind_v_mps,
        edit_effective_elev_m,
        sim_stencil,
        lat,
        lon,
        cos_lat,
        dlon_per_m,
        elev_m,
        &ctx,
    )
}

/// Downscales one month of synoptic precipitation (`mm/month`) onto `edit_effective_elev_m`
/// using Smith & Barstad (2004) linear orographic uplift (`u · ∇h`) with advective cloud
/// conversion/fallout smoothing and upwind barrier rain-shadow stripping.
pub(crate) fn downscale_orographic_precip_month_mm(
    precip_synoptic_mm: &Grid<f32>,
    wind_u_mps: &Grid<f32>,
    wind_v_mps: &Grid<f32>,
    edit_effective_elev_m: &Grid<f32>,
    params: &OrographicDownscaleParams,
) -> Result<Grid<f32>, EngineError> {
    let w = edit_effective_elev_m.width();
    let h = edit_effective_elev_m.height();
    let elev_s = edit_effective_elev_m.as_slice();

    // Physical gradient step size (`>= 25 km`) keeps slope forcing resolution-independent across
    // `512×256` .. `4096×2048` edit grids without amplifying single-pixel elevation noise.
    let grad_step_m = edit_effective_elev_m.dy_m().max(25_000.0);
    let ctx = OrographicContext::new(grad_step_m, *params);

    // Precompute horizontal sim-grid bilinear coordinates once per column (`x`) so inner loops
    // don't repeat longitude wrapping for every row.
    let sim_xs: Vec<_> = (0..w)
        .map(|x| {
            let lon = edit_effective_elev_m.lon_deg(x);
            (lon, precip_synoptic_mm.bilinear_x(lon))
        })
        .collect();

    Grid::from_par_rows(w, h, 0.0_f32, |y, row| {
        let lat = edit_effective_elev_m.lat_deg(y);
        let cos_lat = lat.to_radians().cos().max(0.08);
        let dlon_per_m = DEG_LAT_PER_M / cos_lat;
        let sim_y = precip_synoptic_mm.bilinear_y(lat);
        let elev_row = &elev_s[y * w..(y + 1) * w];
        for (x, (dst, &elev_f32)) in row.iter_mut().zip(elev_row).enumerate() {
            let (lon, sim_x) = sim_xs[x];
            let sim_stencil = BilinearStencil { x: sim_x, y: sim_y };
            *dst = sample_orographic_precip_stencil_mm(
                precip_synoptic_mm,
                wind_u_mps,
                wind_v_mps,
                edit_effective_elev_m,
                sim_stencil,
                lat,
                lon,
                cos_lat,
                dlon_per_m,
                f64::from(elev_f32),
                &ctx,
            );
        }
    })
}

/// Samples east-minus-west and north-minus-south land heights (`m`, ocean clamped to `0`)
/// around `(lat_deg, lon_deg)` at `±step_m` physical distance (a `2 step_m` baseline).
#[inline]
fn sample_land_height_diffs(
    elev: &Grid<f32>,
    lat_deg: f64,
    lon_deg: f64,
    step_m: f64,
) -> (f64, f64) {
    let dlat = step_m * DEG_LAT_PER_M;
    let cos_lat = lat_deg.to_radians().cos().max(0.08);
    sample_land_height_diffs_fast(elev, lat_deg, lon_deg, cos_lat, dlat)
}

/// Shared-axis bilinear gradient stencil: `h_e`/`h_w` share `bilinear_y(lat_deg)` and `h_n`/`h_s`
/// share `bilinear_x(lon_deg)`, halving coordinate math across the 4-point cross stencil.
#[inline]
fn sample_land_height_diffs_fast(
    elev: &Grid<f32>,
    lat_deg: f64,
    lon_deg: f64,
    cos_lat: f64,
    dlat: f64,
) -> (f64, f64) {
    let dlon = dlat / cos_lat;
    let y_mid = elev.bilinear_y(lat_deg);
    let x_mid = elev.bilinear_x(lon_deg);

    let h_e = f64::from(
        elev.sample_stencil(BilinearStencil {
            x: elev.bilinear_x(lon_deg + dlon),
            y: y_mid,
        })
        .max(0.0),
    );
    let h_w = f64::from(
        elev.sample_stencil(BilinearStencil {
            x: elev.bilinear_x(lon_deg - dlon),
            y: y_mid,
        })
        .max(0.0),
    );
    let h_n = f64::from(
        elev.sample_stencil(BilinearStencil {
            x: x_mid,
            y: elev.bilinear_y((lat_deg + dlat).min(89.5)),
        })
        .max(0.0),
    );
    let h_s = f64::from(
        elev.sample_stencil(BilinearStencil {
            x: x_mid,
            y: elev.bilinear_y((lat_deg - dlat).max(-89.5)),
        })
        .max(0.0),
    );
    (h_e - h_w, h_n - h_s)
}

/// Evaluates `u * dh/dx + v * dh/dy_north` (`m/s`) at `(lat_deg, lon_deg)` with precomputed
/// `cos_lat`, `dlat`, and `inv_span = 1 / (2 * step_m)`.
#[expect(
    clippy::too_many_arguments,
    reason = "hot gradient kernel takes hoisted constants"
)]
#[inline]
fn sample_orographic_vertical_vel_fast(
    elev: &Grid<f32>,
    lat_deg: f64,
    lon_deg: f64,
    cos_lat: f64,
    u_mps: f64,
    v_mps: f64,
    dlat: f64,
    inv_span: f64,
) -> f64 {
    let (dh_ew, dh_ns) = sample_land_height_diffs_fast(elev, lat_deg, lon_deg, cos_lat, dlat);
    (u_mps * dh_ew + v_mps * dh_ns) * inv_span
}

/// Computes exact finite-volume spherical divergence `∇ · u` (`s⁻¹`) matching `spherical_pde.rs`.
fn compute_spherical_divergence(geom: &SphericalGeometry, u_s: &[f32], v_s: &[f32]) -> Vec<f64> {
    let w = geom.width();
    let h = geom.height();
    let mut div = Vec::with_capacity(w * h);
    let ew_len = geom.dy_m();

    for y in 0..h {
        let row_off = y * w;
        let inv_area = 1.0 / geom.cell_area_m2(y);
        let n_len = geom.north_face_len_m(y);
        let s_len = geom.south_face_len_m(y);

        for x in 0..w {
            let i = row_off + x;
            let u_i = f64::from(u_s[i]);
            let v_i = f64::from(v_s[i]);

            let x_e = if x + 1 == w { 0 } else { x + 1 };
            let x_w = if x == 0 { w - 1 } else { x - 1 };
            let u_e = f64::midpoint(u_i, f64::from(u_s[row_off + x_e]));
            let u_w = f64::midpoint(u_i, f64::from(u_s[row_off + x_w]));

            let mut flux = ew_len * (u_e - u_w);
            if y > 0 {
                let v_n = f64::midpoint(v_i, f64::from(v_s[(y - 1) * w + x]));
                flux += n_len * v_n;
            }
            if y + 1 < h {
                let v_s_face = f64::midpoint(v_i, f64::from(v_s[(y + 1) * w + x]));
                flux -= s_len * v_s_face;
            }
            div.push(flux * inv_area);
        }
    }
    div
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::climate::{NoopObserver, SimConfig};
    use crate::climate_25d::simulate_climate;
    use crate::terrain::{SyntheticWorldKind, generate_synthetic_world};

    #[test]
    fn cordillera_exhibits_clear_orographic_rain_shadow_and_global_precip_in_bounds() {
        let world = generate_synthetic_world(
            SyntheticWorldKind::Cordillera,
            256,
            128,
            SyntheticWorldKind::Cordillera.default_seed(),
        )
        .unwrap();
        let sim = simulate_climate(
            &world,
            &PlanetParams::default(),
            &SimConfig::new(90, 45),
            &mut NoopObserver,
        )
        .unwrap();
        assert!(sim.is_valid());

        let annual_syn = sim.moisture.annual_precip_synoptic_mm();
        let global_mean_mm = annual_syn.area_weighted_mean();
        assert!(
            (650.0..=1_350.0).contains(&global_mean_mm),
            "expected realistic global mean precip, got {global_mean_mm:.1} mm/yr"
        );

        // Downscale onto edit grid and verify crisp mid-latitude westerly rain shadow across
        // the N-S cordillera spine (west flank wet >> east flank lee shadow at ~42°N).
        let edit_elev = world.effective_grid(0.0);
        let annual_edit = sim.moisture.downscale_annual_precip_mm(&edit_elev).unwrap();
        assert!(
            annual_edit
                .as_slice()
                .iter()
                .all(|&p| p.is_finite() && p >= 0.0)
        );

        // Find the peak ridge longitude at ~42°N on the cordillera continent
        let (_, ry) = edit_elev.nearest_cell(42.0, 0.0);
        let mut ridge_x = 0;
        let mut ridge_h = f32::NEG_INFINITY;
        for x in 0..edit_elev.width() {
            let h = *edit_elev.get(x, ry);
            if h > ridge_h {
                ridge_h = h;
                ridge_x = x;
            }
        }
        assert!(ridge_h > 2_500.0, "expected high cordillera ridge at 42°N");

        let ridge_lon = edit_elev.lon_deg(ridge_x);
        // Westerlies blow W -> E at 42°N: windward is west of ridge, lee rain shadow is east.
        let windward_mm = annual_edit.sample_bilinear(42.0, ridge_lon - 5.0);
        let leeward_mm = annual_edit.sample_bilinear(42.0, ridge_lon + 6.0);
        assert!(
            windward_mm > leeward_mm * 1.4,
            "expected crisp westerly rain shadow on cordillera: windward={windward_mm:.0} mm, leeward={leeward_mm:.0} mm"
        );
    }

    #[test]
    fn moisture_factor_scales_precipitation_monotonically() {
        let world = generate_synthetic_world(
            SyntheticWorldKind::Supercontinent,
            128,
            64,
            SyntheticWorldKind::Supercontinent.default_seed(),
        )
        .unwrap();
        let cfg = SimConfig::new(72, 36);

        let dry = simulate_climate(
            &world,
            &PlanetParams {
                moisture_factor: 0.5,
                ..PlanetParams::default()
            },
            &cfg,
            &mut NoopObserver,
        )
        .unwrap();
        let wet = simulate_climate(
            &world,
            &PlanetParams {
                moisture_factor: 1.5,
                ..PlanetParams::default()
            },
            &cfg,
            &mut NoopObserver,
        )
        .unwrap();

        let p_dry = dry
            .moisture
            .annual_precip_synoptic_mm()
            .area_weighted_mean();
        let p_wet = wet
            .moisture
            .annual_precip_synoptic_mm()
            .area_weighted_mean();
        assert!(
            p_wet > p_dry * 2.5,
            "expected monotonic moisture scaling: dry={p_dry:.1}, wet={p_wet:.1}"
        );
    }

    #[test]
    fn high_res_precipitation_is_smooth_across_subtropical_transition_latitudes() {
        // Flat rectangular continent spanning ±55° × ±45° so there are zero mountain slopes or
        // coastline edges inside ±20°..±44°; any spike there must come from atmospheric/moisture
        // latitude kinks rather than terrain.
        let edit = Grid::from_fn(256, 128, |x, y| {
            let lat = crate::grid::lat_deg_for_row(y, 128);
            let lon = crate::grid::lon_deg_for_col(x, 256);
            if lat.abs() <= 55.0 && lon.abs() <= 45.0 {
                200.0_f32
            } else {
                -3_000.0_f32
            }
        })
        .unwrap();
        let world = crate::elevation::WorldElevation::new(edit).unwrap();
        // High-res simulation grid (`360×180`, 1° spacing) where any C0 kink in P_trop would
        // differentiate into a sharp 1-row Dirac-delta precipitation spike at ±26° or ±38°.
        let sim = simulate_climate(
            &world,
            &PlanetParams::default(),
            &SimConfig::new(360, 180),
            &mut NoopObserver,
        )
        .unwrap();

        let ann = sim.moisture.annual_precip_synoptic_mm();
        let (w, h) = (ann.width(), ann.height());
        let mut max_rel_spike = 0.0_f64;
        let mut worst_info = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
        for lon_deg in [-25.0_f64, 0.0_f64, 25.0_f64] {
            let (x, _) = ann.nearest_cell(30.0, lon_deg);
            for y in 1..h - 1 {
                let lat = ann.lat_deg(y);
                let abs_lat = lat.abs();
                if !(20.0..=44.0).contains(&abs_lat) {
                    continue;
                }
                let p_prev = f64::from(*ann.get(x, y - 1));
                let p_cur = f64::from(*ann.get(x, y));
                let p_next = f64::from(*ann.get(x, y + 1));
                let neighbor_avg = f64::midpoint(p_prev, p_next);
                let rel_spike = (p_cur - neighbor_avg).abs() / neighbor_avg.max(150.0);
                if rel_spike > max_rel_spike {
                    max_rel_spike = rel_spike;
                    worst_info = (lat, lon_deg, p_prev, p_cur, p_next);
                }
            }
        }
        assert!(
            max_rel_spike < 0.15 && w == 360,
            "detected sharp meridional precipitation spike across ±20°..±44°: max_rel_spike={max_rel_spike:.3} at lat={:.2}, lon={:.1} ({:.1}, {:.1}, {:.1})",
            worst_info.0,
            worst_info.1,
            worst_info.2,
            worst_info.3,
            worst_info.4
        );
    }

    #[test]
    fn budyko_recycling_and_rh_gating_obey_physical_bounds() {
        let r_max = 0.72;
        assert_eq!(budyko_recycle_fraction(100.0, 0.0, r_max), 0.0);
        // Water-limited (arid) recycles more fractionally than energy-limited (very wet),
        // while staying capped at `r_max`.
        let r_arid = budyko_recycle_fraction(15.0, 150.0, r_max);
        let r_mid = budyko_recycle_fraction(150.0, 100.0, r_max);
        let r_wet = budyko_recycle_fraction(300.0, 60.0, r_max);
        assert!(r_arid <= r_max + 1.0e-12);
        assert!(r_arid > r_mid && r_mid > r_wet && r_wet > 0.0);

        // Condensation efficiency rises monotonically with relative humidity and stays bounded.
        let rh_dry = relative_humidity_condensation_factor(8.0, 50.0);
        let rh_mid = relative_humidity_condensation_factor(25.0, 50.0);
        let rh_wet = relative_humidity_condensation_factor(45.0, 50.0);
        assert!(rh_dry < rh_mid && rh_mid < rh_wet);
        assert!(rh_dry >= 0.12 && rh_wet <= 2.4);
    }

    #[test]
    fn gentle_coastal_slopes_do_not_inflate_edit_grid_precipitation() {
        // Gentle ramp rising from 0 m to 200 m over 30° longitude (~3000 km) should fall inside
        // the orographic deadzone so edit-grid downscaling matches synoptic precipitation closely.
        let edit = Grid::from_fn(256, 128, |x, y| {
            let lat = crate::grid::lat_deg_for_row(y, 128);
            let lon = crate::grid::lon_deg_for_col(x, 256);
            if (35.0..=60.0).contains(&lat) && (-30.0..=30.0).contains(&lon) {
                let frac = to_f32((lon + 30.0) / 60.0);
                20.0 + 180.0 * frac
            } else {
                -3_000.0_f32
            }
        })
        .unwrap();
        let world = crate::elevation::WorldElevation::new(edit).unwrap();
        let sim = simulate_climate(
            &world,
            &PlanetParams::default(),
            &SimConfig::new(90, 45),
            &mut NoopObserver,
        )
        .unwrap();
        let eff = world.effective_grid(0.0);
        let p_syn = sim.moisture.annual_precip_synoptic_mm();
        let p_edit = sim
            .moisture
            .downscale_annual_precip_mm(&eff)
            .unwrap()
            .downsample_area_weighted(90, 45)
            .unwrap();

        let (mut sum_syn, mut sum_edit) = (0.0_f64, 0.0_f64);
        for (i, &is_ocean) in sim.ocean_mask.as_slice().iter().enumerate() {
            if is_ocean == 0 {
                sum_syn += f64::from(p_syn.as_slice()[i]);
                sum_edit += f64::from(p_edit.as_slice()[i]);
            }
        }
        let ratio = sum_edit / sum_syn;
        assert!(
            (0.95..=1.05).contains(&ratio),
            "gentle coastal ramp should not distort land precip: P_edit/P_syn={ratio:.3}"
        );
    }

    #[test]
    fn equatorial_cordillera_east_flank_sustains_year_round_af_rainforest() {
        let world = generate_synthetic_world(
            SyntheticWorldKind::Cordillera,
            256,
            128,
            SyntheticWorldKind::Cordillera.default_seed(),
        )
        .unwrap();
        let sim = simulate_climate(
            &world,
            &PlanetParams::default(),
            &SimConfig::new(90, 45),
            &mut NoopObserver,
        )
        .unwrap();
        let eff = world.effective_grid(0.0);
        let cls = crate::classification::classify_edit_grid(&sim, &eff).unwrap();
        let mut land_area = 0.0_f64;
        let mut af_area = 0.0_f64;
        for y in 0..eff.height() {
            let a = eff.cell_area_m2(y);
            for x in 0..eff.width() {
                let k = *cls.koppen.get(x, y);
                if k != 0 {
                    land_area += a;
                    if k == crate::classification::KoppenClass::Af.id() {
                        af_area += a;
                    }
                }
            }
        }
        let af_pct = 100.0 * af_area / land_area;
        assert!(
            af_pct > 1.2,
            "expected meaningful equatorial Af rainforest band on Cordillera, got {af_pct:.2}%"
        );
    }

    #[test]
    fn split_recycling_rates_satisfies_m_matrix_floor_without_land_convergence_inflation() {
        let conv_gain = 1.07;
        for &gamma_base in &[2.0e-7, 1.5e-6, 5.0e-6] {
            for &conv in &[0.0, 5.0e-7, 3.0e-6, 1.0e-5] {
                let (net_ocean, rec_ocean) =
                    split_recycling_rates(gamma_base, 1.0, conv, conv, 0.0, conv_gain);
                assert_eq!(rec_ocean, 0.0);
                let tot_ocean = net_ocean + rec_ocean;

                for &r in &[0.2, 0.5, 0.72] {
                    let (net_land, rec_land) =
                        split_recycling_rates(gamma_base, 1.0, conv, conv, r, conv_gain);
                    let floor = conv * 1.05 + 1.0e-7;
                    assert!(
                        net_land >= floor - 1.0e-18,
                        "M-matrix floor violated: net={net_land} < floor={floor}"
                    );
                    assert!(rec_land >= 0.0);
                    let tot_land = net_land + rec_land;
                    assert!(
                        (tot_land - tot_ocean).abs() < 1.0e-15,
                        "total condensation must not inflate by 1/(1-r) over land: ocean={tot_ocean}, land={tot_land}"
                    );
                }
            }
        }
    }

    #[test]
    fn orographic_downscale_is_smooth_across_calm_itcz_wind_reversals() {
        // High mountain range centered at 17.5°N with flat basin south of ~15°N, and winds
        // reversing smoothly through (u, v) = (0, 0) right at 15°N (crossing `speed = 0.25 m/s`
        // and flipping upwind direction 180° from the mountain range to the flat basin).
        let edit_w = 1024;
        let edit_h = 512;
        let edit = Grid::from_fn(edit_w, edit_h, |_, y| {
            let lat = crate::grid::lat_deg_for_row(y, edit_h);
            let ridge = (-((lat - 17.5) / 1.1).powi(2)).exp();
            to_f32(400.0 + 3_200.0 * ridge)
        })
        .unwrap();

        let sim_w = 180;
        let sim_h = 90;
        let p_syn = Grid::new(sim_w, sim_h, 200.0_f32).unwrap();
        let u_q = Grid::from_fn(sim_w, sim_h, |_, y| {
            let lat = crate::grid::lat_deg_for_row(y, sim_h);
            to_f32(((15.0 - lat) * 0.35).clamp(-6.0, 6.0))
        })
        .unwrap();
        let v_q = Grid::from_fn(sim_w, sim_h, |_, y| {
            let lat = crate::grid::lat_deg_for_row(y, sim_h);
            to_f32(((15.0 - lat) * 0.45).clamp(-6.0, 6.0))
        })
        .unwrap();

        let p_edit = downscale_orographic_precip_month_mm(
            &p_syn,
            &u_q,
            &v_q,
            &edit,
            &OrographicDownscaleParams::default(),
        )
        .unwrap();

        let x = edit_w / 2;
        let mut max_weak_wind_df = 0.0_f64;
        for y in 0..edit_h - 1 {
            let lat0 = edit.lat_deg(y);
            let lat1 = edit.lat_deg(y + 1);
            if !(12.0..=16.5).contains(&lat0) {
                continue;
            }
            let s0 = f64::from(u_q.sample_bilinear(lat0, 0.0))
                .hypot(f64::from(v_q.sample_bilinear(lat0, 0.0)));
            let s1 = f64::from(u_q.sample_bilinear(lat1, 0.0))
                .hypot(f64::from(v_q.sample_bilinear(lat1, 0.0)));
            if s0.min(s1) < 1.2 {
                let f0 = f64::from(*p_edit.get(x, y)) / 200.0;
                let f1 = f64::from(*p_edit.get(x, y + 1)) / 200.0;
                max_weak_wind_df = max_weak_wind_df.max((f1 - f0).abs());
            }
        }
        assert!(
            max_weak_wind_df < 0.05,
            "detected sharp cliff across calm ITCZ wind reversal: max_df={max_weak_wind_df:.3}"
        );
    }

    #[test]
    fn narrow_sculpted_ridge_casts_smooth_non_striped_rain_shadow() {
        // Narrow ~35 km-wide (sigma = 0.16° ≈ 18 km), 3000 m N–S ridge at lon = 0° under steady
        // 8 m/s westerlies; downwind shadow must recover smoothly without sparse-ray echo stripes.
        let edit_w = 1024;
        let edit_h = 512;
        let edit = Grid::from_fn(edit_w, edit_h, |x, _| {
            let lon = crate::grid::lon_deg_for_col(x, edit_w);
            let ridge = (-((lon) / 0.16).powi(2)).exp();
            to_f32(200.0 + 3_000.0 * ridge)
        })
        .unwrap();

        let p_syn = Grid::new(90, 45, 150.0_f32).unwrap();
        let u_q = Grid::new(90, 45, 8.0_f32).unwrap();
        let v_q = Grid::new(90, 45, 0.0_f32).unwrap();
        let p_edit = downscale_orographic_precip_month_mm(
            &p_syn,
            &u_q,
            &v_q,
            &edit,
            &OrographicDownscaleParams::default(),
        )
        .unwrap();

        let (_, eq_y) = edit.nearest_cell(0.0, 0.0);
        // Sample downwind from +0.5° (~55 km) to +3.5° (~390 km) east of the ridge.
        let mut downwind = Vec::new();
        for x in 0..edit_w {
            let lon = edit.lon_deg(x);
            if (0.5..=3.5).contains(&lon) {
                downwind.push((lon, f64::from(*p_edit.get(x, eq_y))));
            }
        }
        let min_p = downwind
            .iter()
            .map(|&(_, p)| p)
            .fold(f64::INFINITY, f64::min);
        let far_p = downwind.last().unwrap().1;
        assert!(
            min_p < 150.0 * 0.65,
            "expected clear lee rain shadow behind narrow ridge, got min_p={min_p:.1}"
        );
        assert!(
            (far_p - 150.0).abs() < 5.0,
            "expected rain shadow to recover smoothly far downwind, got far_p={far_p:.1}"
        );

        // Once past the shadow minimum, recovery must not exhibit large secondary dips (echo stripes).
        let min_idx = downwind
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.1.partial_cmp(&b.1.1).unwrap())
            .unwrap()
            .0;
        let mut max_echo_dip = 0.0_f64;
        let mut running_peak = downwind[min_idx].1;
        for &(_, p) in &downwind[min_idx + 1..] {
            running_peak = running_peak.max(p);
            max_echo_dip = max_echo_dip.max(running_peak - p);
        }
        assert!(
            max_echo_dip < 150.0 * 0.04,
            "detected discrete-ray echo stripes in downwind rain shadow: max_echo_dip={max_echo_dip:.1} mm"
        );
    }

    #[test]
    fn moisture_stage_stays_valid_and_ordered_across_planet_param_extremes() {
        let world = generate_synthetic_world(
            SyntheticWorldKind::Cordillera,
            128,
            64,
            SyntheticWorldKind::Cordillera.default_seed(),
        )
        .unwrap();
        let cfg = SimConfig::new(72, 36);

        let cold = simulate_climate(
            &world,
            &PlanetParams {
                global_temp_offset_c: -8.0,
                ..PlanetParams::default()
            },
            &cfg,
            &mut NoopObserver,
        )
        .unwrap();
        let hot = simulate_climate(
            &world,
            &PlanetParams {
                global_temp_offset_c: 8.0,
                ..PlanetParams::default()
            },
            &cfg,
            &mut NoopObserver,
        )
        .unwrap();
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

        for sim in [&cold, &hot, &low_tilt, &high_tilt] {
            assert!(sim.is_valid());
            let p_mean = sim
                .moisture
                .annual_precip_synoptic_mm()
                .area_weighted_mean();
            assert!(
                (300.0..=2_200.0).contains(&p_mean),
                "global mean precip out of plausible range: {p_mean:.1}"
            );
        }

        let p_cold = cold
            .moisture
            .annual_precip_synoptic_mm()
            .area_weighted_mean();
        let p_hot = hot
            .moisture
            .annual_precip_synoptic_mm()
            .area_weighted_mean();
        assert!(
            p_hot > p_cold * 1.4,
            "warmer planet should have stronger hydrologic cycle: cold={p_cold:.1}, hot={p_hot:.1}"
        );
    }
}
