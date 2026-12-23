//! Lower-tropospheric (~850 hPa) steering pressure, moisture transport winds, and spherical
//! wind divergence for Stage 1.4.

use crate::climate_25d::atmosphere::{
    Atmosphere25dConfig, solve_ekman_winds_scaled, zonal_pressure_pa,
};
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::math::sigmoid_tanh;
use crate::spherical_pde::SphericalGeometry;

use super::config::{
    COLUMN_CROSS_ISOBAR_SCALE, EARTH_REF_TILT_DEG, EQUATORIAL_CUMULUS_DRAG_INV_S,
    FREE_TROP_DRAG_INV_S, FREE_TROP_MAX_WIND_MPS, Moisture25dConfig,
    THERMAL_EQUATOR_MIGRATION_FACTOR,
};

/// Circulation-belt regime weights for a single latitude row and month.
#[derive(Debug, Clone, Copy)]
pub(super) struct ZonalRegimeWeights {
    pub(super) cold_high_lat_w: f64,
    pub(super) warm_low_lat_w: f64,
    pub(super) thermal_wind_pa: f64,
    pub(super) storm_env: f64,
    pub(super) hadley_sub_weight: f64,
    pub(super) equator_taper: f64,
    pub(super) equat_conv_gate: f64,
    pub(super) equat_diff_env: f64,
    pub(super) thermal_lat_gate: f64,
    pub(super) subpolar_land_w: f64,
}

impl ZonalRegimeWeights {
    #[inline]
    #[must_use]
    pub(super) fn compute(lat_deg: f64, dec_deg: f64, cfg: &Moisture25dConfig) -> Self {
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

/// Borrowed inputs for deriving one month's lower-tropospheric moisture transport winds.
pub(super) struct TransportWindInputs<'a> {
    pub(super) geom: &'a SphericalGeometry,
    pub(super) p_sfc_pa: &'a [f32],
    pub(super) row_regimes: &'a [ZonalRegimeWeights],
    pub(super) free_trop_kappa: &'a [f64],
    pub(super) dec_rad: f64,
    pub(super) atm_cfg: &'a Atmosphere25dConfig,
    pub(super) cfg: &'a Moisture25dConfig,
}

/// Lower-tropospheric (~850 hPa) steering pressure, winds, divergence, and global mean baselines
/// for one calendar month.
pub(super) struct TransportWinds {
    pub(super) p_trop_no_tw_pa: Vec<f64>,
    pub(super) u_q: Grid<f32>,
    pub(super) v_q: Grid<f32>,
    pub(super) wind_div: Vec<f64>,
    pub(super) p_sfc_mean_pa: f64,
    pub(super) p_trop_mean_pa: f64,
}

/// Builds the zonally uniform lower-tropospheric Ekman drag field (`s⁻¹`) with added cumulus
/// momentum damping near the equator (`|lat| ≲ 12°`) where `f → 0`.
pub(super) fn build_free_trop_drag(geom: &SphericalGeometry) -> Vec<f64> {
    let w = geom.width();
    let h = geom.height();
    let mut kappa = Vec::with_capacity(w * h);
    for y in 0..h {
        let lat_deg = geom.lat_rad(y).to_degrees();
        let eq_drag = EQUATORIAL_CUMULUS_DRAG_INV_S * (-(lat_deg / 12.0).powi(2)).exp();
        let k_row = FREE_TROP_DRAG_INV_S + eq_drag;
        for _ in 0..w {
            kappa.push(k_row);
        }
    }
    kappa
}

/// Derives smooth lower-tropospheric (~850 hPa) steering pressure `P_trop`, column-moisture-weighted
/// transport winds `(u_q, v_q)`, spherical divergence `∇ · u_q`, and global mean pressure baselines.
///
/// Uses `C∞` sigmoids so `∇ · u_q ∝ ∇²P_trop` never develops grid-scale convergence spikes at high
/// simulation resolutions.
pub(super) fn compute_transport_winds(
    inputs: &TransportWindInputs<'_>,
) -> Result<TransportWinds, EngineError> {
    let w = inputs.geom.width();
    let h = inputs.geom.height();
    let n = w * h;

    let mut p_trop_data = Vec::with_capacity(n);
    let mut p_trop_no_tw_pa = Vec::with_capacity(n);
    for (y, regime) in inputs.row_regimes.iter().enumerate() {
        let lat_rad = inputs.geom.lat_rad(y);
        let p_zonal = zonal_pressure_pa(lat_rad, inputs.dec_rad, inputs.atm_cfg);
        let high_damp = inputs.cfg.cold_high_aloft_damping * regime.cold_high_lat_w;
        let low_damp = inputs.cfg.warm_low_aloft_damping * regime.warm_low_lat_w;

        let row_off = y * w;
        for x in 0..w {
            let p_sfc = f64::from(inputs.p_sfc_pa[row_off + x]);
            let dp_anom = p_sfc - p_zonal;
            let pos_weight = sigmoid_tanh(dp_anom, 0.0, 140.0);
            let damp_frac = low_damp + (high_damp - low_damp) * pos_weight;
            let p_no_tw = p_zonal + dp_anom * (1.0 - damp_frac);
            p_trop_no_tw_pa.push(p_no_tw);
            p_trop_data.push(to_f32(p_no_tw + regime.thermal_wind_pa));
        }
    }

    let p_trop_grid = Grid::from_vec(w, h, p_trop_data)?;
    let (u_q, v_q) = solve_ekman_winds_scaled(
        inputs.geom,
        &p_trop_grid,
        inputs.free_trop_kappa,
        COLUMN_CROSS_ISOBAR_SCALE,
        FREE_TROP_MAX_WIND_MPS,
    )?;

    let p_sfc_mean_pa = area_weighted_mean_f32(inputs.geom, inputs.p_sfc_pa);
    let p_trop_mean_pa = area_weighted_mean_f64(inputs.geom, &p_trop_no_tw_pa);
    let wind_div = compute_spherical_divergence(inputs.geom, u_q.as_slice(), v_q.as_slice());

    Ok(TransportWinds {
        p_trop_no_tw_pa,
        u_q,
        v_q,
        wind_div,
        p_sfc_mean_pa,
        p_trop_mean_pa,
    })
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
