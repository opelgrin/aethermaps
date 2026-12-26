//! Monthly moisture forcing assembly: ocean evaporation, eddy diffusivity, condensation rates,
//! relative-humidity efficiency, and Budyko evapotranspiration recycling.

use crate::climate_25d::zonal_ocean_mean;
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::math::{sigmoid_tanh, smoothstep, softplus_pos};
use crate::spherical_pde::SphericalGeometry;
use crate::water_balance::{extraterrestrial_radiation_mj_m2_day, oudin_pet_month_mm};

use super::config::{
    BAROCLINIC_DTDY_REF_C_PER_M, BUDYKO_SHAPE_OMEGA, COARSE_OROG_UPSLOPE_THRESHOLD_MPS,
    CONVERGENCE_MMATRIX_FLOOR_FACTOR, DIV_SMOOTH_EPS_INV_S, EQ_CONV_LAND_BOOST,
    EQ_CONV_TEMP_FULL_C, EQ_CONV_TEMP_MIN_C, EQUATORIAL_CONV_DIFF_M2PS, INIT_RECYCLE_PET_HALF_MM,
    MARINE_COLD_STAB_PER_C, MAX_PRESSURE_COND_BOOST, MIN_NET_COND_RATE_INV_S,
    MIN_PRESSURE_COND_FACTOR, MIN_Q_SAT_MM, Moisture25dConfig, OCEAN_EVAP_ENERGY_CAP_MM,
    OCEAN_WIND_EVAP_BASE, OCEAN_WIND_EVAP_MAX_RATIO, OCEAN_WIND_EVAP_REF_MPS,
    OCEAN_WIND_EVAP_SLOPE, RH_COND_EXPONENT, RH_COND_MAX_FACTOR, RH_COND_MIN_FACTOR,
    RH_COND_REF_FRAC, SST_ANOM_MAX_C, SST_ANOM_MIN_C,
};
use super::orography::sample_land_height_diffs;
use super::transport::{TransportWinds, ZonalRegimeWeights};

/// Minimum physical slope baseline (`m`) for resolution-invariant coarse sim-grid orographic rainout.
const COARSE_SLOPE_MIN_STEP_M: f64 = 180_000.0;
/// Surface-low smoothing scale (`hPa`) blending `dp_sfc` and `dp_trop` in pressure condensation.
const SFC_LOW_BLEND_SCALE_HPA: f64 = 1.5;

/// Precomputed sim-grid terrain barrier attenuation and resolution-invariant elevation slopes.
pub(super) struct SimTerrainForcing {
    pub(super) barrier_atten: Vec<f64>,
    pub(super) dh_dx: Vec<f64>,
    pub(super) dh_dy_north: Vec<f64>,
}

impl SimTerrainForcing {
    /// Rainout rate (`s⁻¹`) of saturated air that `(u, v)` (`m/s`) pushes up the coarse slope at
    /// cell `idx`.
    #[inline]
    fn upslope_rainout_rate(
        &self,
        idx: usize,
        (u_mps, v_mps): (f64, f64),
        f_land: f64,
        cfg: &Moisture25dConfig,
    ) -> f64 {
        let w_orog_mps = u_mps * self.dh_dx[idx] + v_mps * self.dh_dy_north[idx];
        let steep_up_mps = (w_orog_mps - COARSE_OROG_UPSLOPE_THRESHOLD_MPS).max(0.0);
        f_land * steep_up_mps / cfg.coarse_orog_scale_height_m
    }
}

/// Precomputes elevation barrier attenuation `exp(-max(h, 0) / H_barrier)` for eddy diffusivity
/// and resolution-invariant sim-grid terrain gradients (`dh/dx`, `dh/dy_north`) over a fixed
/// physical baseline (`>= 180 km`) so coarse mountain rainout stays consistent from `180×90` to
/// `720×360`.
pub(super) fn build_sim_terrain_forcing(
    geom: &SphericalGeometry,
    sim_elevation_m: &Grid<f32>,
    cfg: &Moisture25dConfig,
) -> SimTerrainForcing {
    let w = geom.width();
    let h = geom.height();
    let n = w * h;
    let elev_s = sim_elevation_m.as_slice();

    let mut barrier_atten = Vec::with_capacity(n);
    let mut dh_dx = Vec::with_capacity(n);
    let mut dh_dy_north = Vec::with_capacity(n);
    let slope_step_m = geom.dy_m().max(COARSE_SLOPE_MIN_STEP_M);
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

    SimTerrainForcing {
        barrier_atten,
        dh_dx,
        dh_dy_north,
    }
}

/// Smooth relative-humidity condensation efficiency `f(q / q_sat(T))`.
///
/// Hot, subsaturated desert air (`q << q_sat(T)`) condenses far less efficiently than cool,
/// near-saturated mid-latitude or moist tropical air, preventing realistic subtropical `PW`
/// reservoirs from raining out over deserts like the Sahara, Atacama, or Gobi.
#[inline]
#[must_use]
pub(super) fn relative_humidity_condensation_factor(q_mm: f64, q_sat_mm: f64) -> f64 {
    let rh = (q_mm / q_sat_mm.max(MIN_Q_SAT_MM)).clamp(0.0, 2.0);
    (rh / RH_COND_REF_FRAC)
        .powf(RH_COND_EXPONENT)
        .clamp(RH_COND_MIN_FACTOR, RH_COND_MAX_FACTOR)
}

/// Turc–Pike / Budyko evapotranspiration fraction `E / P`, bounded by energy (`PET`), water (`P`),
/// and `max_recycle_fraction` (preventing hyper-arid deserts from becoming lossless moisture pipes).
#[inline]
#[must_use]
pub(super) fn budyko_recycle_fraction(
    precip_mm: f64,
    pet_mm: f64,
    max_recycle_fraction: f64,
) -> f64 {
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
pub(crate) fn saturation_vapor_pressure_hpa(temp_c: f64) -> f64 {
    let t = temp_c.clamp(-65.0, 55.0);
    6.1094 * ((17.625 * t) / (t + 243.04)).exp()
}

/// Local (non-convergent) condensation rate (`s⁻¹`) at relative-humidity efficiency `rh_factor`.
///
/// `gamma_orog = w / H_q` is already the rate at which saturated ascent condenses the whole column
/// flux, so humid air cannot exceed it; subsaturated air must first be lifted to saturation and
/// condenses less.
#[inline]
#[must_use]
pub(super) fn local_condensation_rate(gamma_base: f64, gamma_orog: f64, rh_factor: f64) -> f64 {
    gamma_base * rh_factor + gamma_orog * rh_factor.min(1.0)
}

/// Splits total condensation rate into net atmospheric sink `γ_net` (entering the PDE diagonal)
/// and recycled land evapotranspiration `γ_rec` (`P = (γ_net + γ_rec) q`, `E_rec = γ_rec q`).
///
/// Enforces the M-matrix positivity floor `γ_net >= 1.05 * conv_hard + 1e-7` while keeping total
/// condensation `γ_tot = γ_net + γ_rec` free of `1 / (1 - r)` convergence amplification across
/// land/ocean boundaries.
#[inline]
#[must_use]
pub(super) fn split_recycling_rates(
    gamma_local: f64,
    conv_smooth: f64,
    conv_hard: f64,
    recycle_frac: f64,
    conv_gain: f64,
) -> (f64, f64) {
    let floor = conv_hard * CONVERGENCE_MMATRIX_FLOOR_FACTOR + MIN_NET_COND_RATE_INV_S;
    let g_tot = (gamma_local + conv_gain * conv_smooth).max(floor);
    let g_net = ((1.0 - recycle_frac) * g_tot).max(floor);
    let g_rec = (g_tot - g_net).max(0.0);
    (g_net, g_rec)
}

/// Borrowed monthly ocean SST/ice fields for coastal neighbor fallback.
#[derive(Clone, Copy)]
struct CoastalOceanFields<'a> {
    w: usize,
    h: usize,
    mask_s: &'a [u8],
    sst_s: &'a [f32],
    ice_s: &'a [f32],
}

/// Samples ocean SST and sea-ice fraction for a cell with `f_ocean > 0`, falling back to adjacent
/// ocean cells (or the zonal ocean mean) on majority-land coastal cells where `ocean_mask == 0`.
#[inline]
fn sample_coastal_ocean_sst_and_ice(
    ocean: CoastalOceanFields<'_>,
    x: usize,
    y: usize,
    row_sst_mean: f64,
) -> (f64, f64) {
    let idx = y * ocean.w + x;
    if ocean.mask_s[idx] != 0 {
        return (f64::from(ocean.sst_s[idx]), f64::from(ocean.ice_s[idx]));
    }
    let mut sst_sum = 0.0_f64;
    let mut ice_sum = 0.0_f64;
    let mut count = 0_usize;
    let x_e = if x + 1 == ocean.w { 0 } else { x + 1 };
    let x_w = if x == 0 { ocean.w - 1 } else { x - 1 };
    for nb in [
        Some(y * ocean.w + x_e),
        Some(y * ocean.w + x_w),
        (y > 0).then(|| (y - 1) * ocean.w + x),
        (y + 1 < ocean.h).then(|| (y + 1) * ocean.w + x),
    ]
    .into_iter()
    .flatten()
    {
        if ocean.mask_s[nb] != 0 {
            sst_sum += f64::from(ocean.sst_s[nb]);
            ice_sum += f64::from(ocean.ice_s[nb]);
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

/// Borrowed inputs for assembling one month's synoptic moisture forcing fields.
pub(super) struct MonthForcingInputs<'a> {
    pub(super) geom: &'a SphericalGeometry,
    pub(super) mask_s: &'a [u8],
    pub(super) land_frac_s: &'a [f32],
    pub(super) sst_s: &'a [f32],
    pub(super) ice_s: &'a [f32],
    pub(super) p_anom_s: &'a [f64],
    pub(super) t_surf_s: &'a [f32],
    pub(super) t_sl_s: &'a [f32],
    pub(super) dec_insol_rad: f64,
    pub(super) moisture_factor: f64,
    pub(super) row_regimes: &'a [ZonalRegimeWeights],
    pub(super) terrain: &'a SimTerrainForcing,
    pub(super) winds: &'a TransportWinds,
    pub(super) cfg: &'a Moisture25dConfig,
}

/// Precomputed per-month moisture diffusivity, condensation rates, saturation capacity, PET, and
/// ocean evaporation fields for the Picard solve.
pub(super) struct MonthForcing {
    pub(super) k_grid: Grid<f32>,
    /// Synoptic condensation rate (`s⁻¹`), scaled by relative-humidity efficiency.
    pub(super) gamma_base: Vec<f64>,
    /// Saturated upslope rainout rate (`s⁻¹`); see [`local_condensation_rate`].
    pub(super) gamma_orog: Vec<f64>,
    pub(super) conv_smooth: Vec<f64>,
    pub(super) conv_hard: Vec<f64>,
    pub(super) q_sat_air: Vec<f64>,
    pub(super) rh_suppress_weight: Vec<f64>,
    pub(super) pet_land_mm: Vec<f64>,
    /// Evaporation (`mm/s`) from open water: ocean, plus lakes once they are known.
    pub(super) e_water: Vec<f64>,
}

/// Per-cell scalars for computing blended coastal ocean evaporation and stability.
#[derive(Clone, Copy)]
struct CellOceanEvapInput {
    x: usize,
    y: usize,
    f_ocean: f64,
    row_sst_mean: f64,
    speed: f64,
    moisture_factor: f64,
}

/// Computes ocean evaporation (`mm/s`) and marine boundary-layer stability factor blended by
/// `f_ocean` across coastal cells.
#[inline]
fn compute_ocean_evap_and_stability(
    ocean: CoastalOceanFields<'_>,
    cell: CellOceanEvapInput,
    cfg: &Moisture25dConfig,
) -> (f64, f64) {
    if cell.f_ocean <= 0.0 {
        return (0.0, 1.0);
    }
    let (sst_f64, ice_f64) =
        sample_coastal_ocean_sst_and_ice(ocean, cell.x, cell.y, cell.row_sst_mean);
    let q_sat = cfg.q_sat_mm_per_hpa * saturation_vapor_pressure_hpa(sst_f64);
    let q_evap = q_sat / (1.0 + q_sat / OCEAN_EVAP_ENERGY_CAP_MM);
    let wind_boost = OCEAN_WIND_EVAP_BASE
        + OCEAN_WIND_EVAP_SLOPE
            * (cell.speed / OCEAN_WIND_EVAP_REF_MPS).min(OCEAN_WIND_EVAP_MAX_RATIO);
    let sst_anom = (sst_f64 - cell.row_sst_mean).clamp(SST_ANOM_MIN_C, SST_ANOM_MAX_C);
    let current_stab = (cfg.cold_current_evap_sensitivity * sst_anom).exp();
    let ice_factor = 1.0 - cfg.sea_ice_evap_suppression * ice_f64;
    let evap_open = q_evap
        * (1.0 / cfg.ocean_evap_time_s)
        * wind_boost
        * current_stab
        * ice_factor
        * cell.moisture_factor;
    let raw_marine_stab = if sst_anom < 0.0 {
        (MARINE_COLD_STAB_PER_C * sst_anom).exp()
    } else {
        1.0
    };
    (
        cell.f_ocean * evap_open,
        1.0 + cell.f_ocean * (raw_marine_stab - 1.0),
    )
}

/// Per-cell inputs for evaluating non-convective synoptic condensation rate `γ_base`.
#[derive(Clone, Copy)]
struct CellCondensationInput {
    f_land: f64,
    t_air: f64,
    dp_sfc_hpa: f64,
    dp_trop_hpa: f64,
    marine_stab: f64,
    regime: ZonalRegimeWeights,
}

/// Evaluates synoptic condensation rate `γ_base` (`s⁻¹`) combining pressure/subsidence modulation,
/// marine stability, and equatorial warm-land deep convection.
#[inline]
fn compute_cell_condensation_rate(
    cell: CellCondensationInput,
    base_cond_rate: f64,
    cfg: &Moisture25dConfig,
) -> f64 {
    let sfc_low_weight = 1.0 - sigmoid_tanh(cell.dp_sfc_hpa, 0.0, SFC_LOW_BLEND_SCALE_HPA);
    let low_dp = cell.dp_sfc_hpa.min(cell.dp_trop_hpa);
    let high_dp = cell.dp_trop_hpa * cell.regime.hadley_sub_weight;
    let eff_dp = high_dp + (low_dp - high_dp) * sfc_low_weight;
    let pressure_factor = (-cfg.pressure_subsidence_per_hpa * eff_dp)
        .exp()
        .clamp(MIN_PRESSURE_COND_FACTOR, MAX_PRESSURE_COND_BOOST);

    // Equatorial deep convection over warm land (unified with the ITCZ belt `1 - equator_taper`).
    let thermal_conv = if cell.f_land > 0.0 {
        let warm_eq = smoothstep(EQ_CONV_TEMP_MIN_C, EQ_CONV_TEMP_FULL_C, cell.t_air);
        let eq_conv = EQ_CONV_LAND_BOOST * warm_eq * (1.0 - cell.regime.equator_taper);
        1.0 + cell.f_land * eq_conv
    } else {
        1.0
    };

    base_cond_rate * pressure_factor * cell.marine_stab * thermal_conv
}

/// Eddy moisture diffusivity (`m²/s`) before terrain attenuation.
///
/// The storm track is modulated by local baroclinicity (`|∂T/∂y|`, `°C/m`) so moisture transport
/// focuses naturally along strong thermal fronts & east-coast storm tracks.
#[inline]
fn eddy_diffusivity_m2ps(regime: ZonalRegimeWeights, dtdy: f64, cfg: &Moisture25dConfig) -> f64 {
    let baro_factor = (0.45 + 0.55 * (dtdy / BAROCLINIC_DTDY_REF_C_PER_M).clamp(0.0, 2.2)).min(1.8);
    cfg.eddy_diff_base_m2ps
        + EQUATORIAL_CONV_DIFF_M2PS * regime.equat_diff_env
        + cfg.eddy_diff_storm_peak_m2ps * regime.storm_env * baro_factor
}

/// Assembles one month's diffusivity `K_eddy(φ, |∂T/∂y|, h)`, condensation rates `γ_base`/`γ_orog`,
/// smooth/hard convergence rates, saturation column capacity `q_sat(T)`, monthly Oudin PET over
/// land, and ocean evaporation `E_ocean`.
pub(super) fn build_month_forcing(
    inputs: &MonthForcingInputs<'_>,
) -> Result<MonthForcing, EngineError> {
    let w = inputs.geom.width();
    let h = inputs.geom.height();
    let n = w * h;
    let terrain = inputs.terrain;
    let base_cond_rate = 1.0 / inputs.cfg.base_condensation_time_s;
    let u_s = inputs.winds.u_q.as_slice();
    let v_s = inputs.winds.v_q.as_slice();

    let zonal_sst: Vec<f64> = zonal_ocean_mean(w, inputs.mask_s, inputs.sst_s)
        .into_iter()
        .map(|mean| mean.unwrap_or(0.0))
        .collect();

    let ocean_fields = CoastalOceanFields {
        w,
        h,
        mask_s: inputs.mask_s,
        sst_s: inputs.sst_s,
        ice_s: inputs.ice_s,
    };

    let mut k_data = Vec::with_capacity(n);
    let mut gamma_base = Vec::with_capacity(n);
    let mut gamma_orog = Vec::with_capacity(n);
    let mut conv_smooth = Vec::with_capacity(n);
    let mut conv_hard = Vec::with_capacity(n);
    let mut q_sat_air = Vec::with_capacity(n);
    let mut rh_suppress_weight = Vec::with_capacity(n);
    let mut pet_land_mm = Vec::with_capacity(n);
    let mut e_water = Vec::with_capacity(n);

    for (y, (&row_sst_mean, &regime)) in zonal_sst.iter().zip(inputs.row_regimes).enumerate() {
        let lat_rad = inputs.geom.lat_rad(y);
        let re_mj_m2_day = extraterrestrial_radiation_mj_m2_day(lat_rad, inputs.dec_insol_rad);
        let row_off = y * w;

        for x in 0..w {
            let idx = row_off + x;
            let f_land = f64::from(inputs.land_frac_s[idx]).clamp(0.0, 1.0);
            let f_ocean = 1.0 - f_land;

            let dtdy = inputs.geom.d_dy_south(inputs.t_sl_s, x, y).abs();
            let k_cell = eddy_diffusivity_m2ps(regime, dtdy, inputs.cfg);
            k_data.push(to_f32(k_cell * terrain.barrier_atten[idx]));

            let u_val = f64::from(u_s[idx]);
            let v_val = f64::from(v_s[idx]);
            let speed = u_val.hypot(v_val);

            let (evap, marine_stab) = compute_ocean_evap_and_stability(
                ocean_fields,
                CellOceanEvapInput {
                    x,
                    y,
                    f_ocean,
                    row_sst_mean,
                    speed,
                    moisture_factor: inputs.moisture_factor,
                },
                inputs.cfg,
            );
            e_water.push(evap);

            let div = inputs.winds.wind_div[idx];
            let c_hard = (-div).max(0.0);
            let c_smooth = softplus_pos(-div, DIV_SMOOTH_EPS_INV_S);
            let t_air = f64::from(inputs.t_surf_s[idx]);

            let cell_cond = CellCondensationInput {
                f_land,
                t_air,
                dp_sfc_hpa: (inputs.p_anom_s[idx] - inputs.winds.p_sfc_anom_mean_pa) * 0.01,
                dp_trop_hpa: (inputs.winds.p_trop_no_tw_anom_pa[idx]
                    - inputs.winds.p_trop_anom_mean_pa)
                    * 0.01,
                marine_stab,
                regime,
            };
            gamma_base.push(compute_cell_condensation_rate(
                cell_cond,
                base_cond_rate,
                inputs.cfg,
            ));
            gamma_orog.push(terrain.upslope_rainout_rate(idx, (u_val, v_val), f_land, inputs.cfg));
            conv_smooth.push(c_smooth);
            conv_hard.push(c_hard);
            q_sat_air.push(
                (inputs.cfg.q_sat_mm_per_hpa * saturation_vapor_pressure_hpa(t_air))
                    .max(MIN_Q_SAT_MM),
            );
            rh_suppress_weight.push(regime.equator_taper);
            pet_land_mm.push(if f_land > 0.0 {
                oudin_pet_month_mm(t_air, re_mj_m2_day)
            } else {
                0.0
            });
        }
    }

    Ok(MonthForcing {
        k_grid: Grid::from_vec(w, h, k_data)?,
        gamma_base,
        gamma_orog,
        conv_smooth,
        conv_hard,
        q_sat_air,
        rh_suppress_weight,
        pet_land_mm,
        e_water,
    })
}

/// Initializes per-cell land evapotranspiration recycling fractions from monthly Oudin PET.
pub(super) fn init_recycle_fraction(
    soil_frac_s: &[f32],
    pet_land_mm: &[f64],
    max_evap_recycle_fraction: f64,
) -> Vec<f64> {
    let n = soil_frac_s.len();
    let mut recycle_frac = vec![0.0_f64; n];
    for i in 0..n {
        let f_soil = f64::from(soil_frac_s[i]).clamp(0.0, 1.0);
        if f_soil > 0.0 && pet_land_mm[i] > 0.0 {
            let pet = pet_land_mm[i];
            let max_r = f_soil * max_evap_recycle_fraction;
            recycle_frac[i] = (max_r * (pet / (pet + INIT_RECYCLE_PET_HALF_MM))).min(max_r);
        }
    }
    recycle_frac
}
