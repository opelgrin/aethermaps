//! Stage 1.4 — Synoptic moisture transport, storm tracks, and Smith–Barstad (2004) orography.
//!
//! 1. On the simulation grid (`180×90` default), solves the steady-state flux-conservative
//!    moisture balance per month `m in 0..12`:
//!    `∇ · (u q) - ∇ · (K_eddy(φ, h) ∇q) + γ_cond q = E_ocean + E_recycle`
//!    - Clausius–Clapeyron ocean evaporation suppressed over cold eastern-boundary currents and
//!      sea ice, scaled by `PlanetParams::moisture_factor`.
//!    - Mid-latitude baroclinic storm-track eddy diffusivity `K_eddy(φ)` carrying rain deep into
//!      continental interiors, exponentially attenuated over high mountain barriers (`H_q ≈ 1.8 km`)
//!      so plateaus block moisture realistically.
//!    - ITCZ & monsoon convergence uplift, subtropical anticyclone subsidence suppression, coarse
//!      orographic windward rainout, and exact implicit inland evapotranspiration recycling.
//! 2. On the edit grid, applies Smith & Barstad (2004) linear orographic precipitation downscaling
//!    (`u · ∇h` with advective cloud conversion/fallout smoothing and upwind barrier rain-shadow
//!    stripping) to produce crisp windward maxima and leeward rain shadows.

use std::f64::consts::PI;

use rayon::prelude::*;

use crate::climate::{
    AtmosphereClimate, DAYS_PER_MONTH, MONTHS_PER_YEAR, MoistureClimate, OceanClimate,
    OrographicDownscaleParams, SECONDS_PER_DAY, SimObserver, SimProgress, SimStage,
    TemperatureClimate, into_monthly,
};
use crate::climate_25d::atmosphere::{
    Atmosphere25dConfig, STANDARD_SEA_LEVEL_PRESSURE_PA, solve_ekman_winds, zonal_pressure_pa,
};
use crate::climate_25d::zonal_ocean_mean;
use crate::error::EngineError;
use crate::grid::{BilinearStencil, EARTH_RADIUS_M, Grid, to_f32};
use crate::params::PlanetParams;
use crate::solar::solar_declination_rad;
use crate::spherical_pde::{
    AdvectionForm, CellKind, PdeSolverConfig, SphericalGeometry, SphericalPdeSpec,
    solve_spherical_pde_sequential,
};

/// Degrees of latitude per meter of meridional arc on the sphere.
const DEG_LAT_PER_M: f64 = 180.0 / (PI * EARTH_RADIUS_M);
/// Uniform lower-tropospheric Ekman drag (`s⁻¹`) for the moisture transport wind.
const FREE_TROP_DRAG_INV_S: f64 = 3.6e-5;
/// Speed cap (`m/s`) for the ~850 hPa moisture transport wind.
const FREE_TROP_MAX_WIND_MPS: f64 = 14.0;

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
    /// Maximum warm-land evapotranspiration recycling fraction (`[0, 0.7]`).
    pub max_evap_recycle_fraction: f64,
    /// High-res edit-grid Smith & Barstad (2004) downscaling parameters.
    pub orographic: OrographicDownscaleParams,
}

impl Default for Moisture25dConfig {
    fn default() -> Self {
        Self {
            cold_high_aloft_damping: 0.78,
            warm_low_aloft_damping: 0.42,
            winter_westerly_trough_pa: 600.0,
            q_sat_mm_per_hpa: 1.45,
            ocean_evap_time_s: 8.5 * 86_400.0,
            cold_current_evap_sensitivity: 0.13,
            sea_ice_evap_suppression: 0.88,
            eddy_diff_base_m2ps: 7.5e5,
            eddy_diff_storm_peak_m2ps: 9.8e6,
            barrier_scale_height_m: 2_100.0,
            base_condensation_time_s: 8.4 * 86_400.0,
            convergence_rainout_gain: 1.12,
            pressure_subsidence_per_hpa: 0.085,
            coarse_orog_scale_height_m: 1_100.0,
            max_evap_recycle_fraction: 0.60,
            orographic: OrographicDownscaleParams::default(),
        }
    }
}

/// Magnus–Tetens saturation vapor pressure `e_s(T)` in hPa.
#[inline]
#[must_use]
fn saturation_vapor_pressure_hpa(temp_c: f64) -> f64 {
    let t = temp_c.clamp(-65.0, 55.0);
    6.1094 * ((17.625 * t) / (t + 243.04)).exp()
}

struct MoistureMonthOutput {
    q: Grid<f32>,
    evap: Grid<f32>,
    precip: Grid<f32>,
    u_q: Grid<f32>,
    v_q: Grid<f32>,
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

    // Column-moisture-weighted lower-tropospheric transport wind uses spatially uniform drag
    // (avoiding a fake coastal-friction convergence wall) at realistic lower-tropospheric speeds.
    let free_trop_kappa = vec![FREE_TROP_DRAG_INV_S; n];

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

    // Solve all 12 independent monthly moisture transport PDEs concurrently across CPU cores
    // with zero inner thread-pool contention.
    let monthly_results: Vec<MoistureMonthOutput> = (0..MONTHS_PER_YEAR)
        .into_par_iter()
        .map(|month| -> Result<MoistureMonthOutput, EngineError> {
            let dec_rad =
                solar_declination_rad(month, params.axial_tilt_deg, atm_cfg.seasonal_lag_days);
            let dec_deg = dec_rad.to_degrees();
            let nh_summer = (dec_deg / 23.44).clamp(-1.3, 1.3);
            let sst_s = ocean.sst_monthly_c[month].as_slice();
            let ice_s = ocean.sea_ice_fraction_monthly[month].as_slice();
            let p_s = atmosphere.pressure_monthly_pa[month].as_slice();
            let t_surf_s = temperature.surface_temp_monthly_c[month].as_slice();

            // Smooth lower-tropospheric (~850 hPa) steering pressure `P_trop`:
            // Preserves tropical ITCZ, trade winds, and subtropical monsoons (`|lat| ≲ 26°`),
            // while smoothly damping shallow mid-latitude cold-core continental winter highs and
            // summer heat lows that decay with height via thermal wind, and deepening the winter
            // baroclinic trough. Uses C∞ sigmoids so `∇·u_q ∝ ∇²P_trop` never develops grid-scale
            // Dirac-delta convergence bands at high simulation resolutions (`360×180`..`720×360`).
            let mut p_trop_data = Vec::with_capacity(n);
            for y in 0..h {
                let lat_rad = geom.lat_rad(y);
                let lat_deg = lat_rad.to_degrees();
                let p_zonal = zonal_pressure_pa(lat_rad, dec_rad, atm_cfg);
                let mid_lat_w = f64::midpoint(1.0, ((lat_deg.abs() - 32.0) / 5.5).tanh());
                // Winter-hemisphere baroclinic thermal-wind deepening of subpolar westerly trough
                let nh_winter_trough = -cfg.winter_westerly_trough_pa
                    * (-nh_summer)
                    * (-((lat_deg - 58.0) / 13.0).powi(2)).exp();
                let sh_winter_trough = -cfg.winter_westerly_trough_pa
                    * nh_summer
                    * (-((lat_deg + 58.0) / 13.0).powi(2)).exp();
                let thermal_wind_pa = nh_winter_trough + sh_winter_trough;

                let row_off = y * w;
                for x in 0..w {
                    let p_sfc = f64::from(p_s[row_off + x]);
                    let dp_anom = p_sfc - p_zonal;
                    // Smooth blend between high-pressure and low-pressure aloft damping so
                    // `dp_anom = 0` isobars have continuous derivatives under `∇·u_q`.
                    let pos_weight = f64::midpoint(1.0, (dp_anom / 140.0).tanh());
                    let damp_coeff = cfg.warm_low_aloft_damping
                        + (cfg.cold_high_aloft_damping - cfg.warm_low_aloft_damping) * pos_weight;
                    let damped_anom = dp_anom * (1.0 - damp_coeff * mid_lat_w);
                    p_trop_data.push(to_f32(p_zonal + damped_anom + thermal_wind_pa));
                }
            }
            let p_trop_grid = Grid::from_vec(w, h, p_trop_data)?;
            let p_trop_s = p_trop_grid.as_slice();
            let (u_q_grid, v_q_grid) =
                solve_ekman_winds(geom, &p_trop_grid, &free_trop_kappa, FREE_TROP_MAX_WIND_MPS)?;
            let u_s = u_q_grid.as_slice();
            let v_s = v_q_grid.as_slice();

            // 1. Zonal mean ocean SST per latitude row (for cold/warm boundary current anomaly).
            let zonal_sst: Vec<f64> = zonal_ocean_mean(w, mask_s, sst_s)
                .into_iter()
                .map(|mean| mean.unwrap_or(0.0))
                .collect();

            // 2. Exact finite-volume spherical wind divergence `∇ · u` (`s⁻¹`).
            let wind_div = compute_spherical_divergence(geom, u_s, v_s);

            // 3. Build monthly diffusivity `K_eddy(φ, h)`, net reaction `γ_net = (1 - r) γ_syn + γ_orog`,
            //    gross condensation rate `γ_gross`, and ocean evaporation `E_ocean`.
            let mut k_data = Vec::with_capacity(n);
            let mut gamma_net_data = Vec::with_capacity(n);
            let mut gamma_recycle_data = Vec::with_capacity(n);
            let mut e_ocean = Vec::with_capacity(n);
            let mut q_guess_data = Vec::with_capacity(n);
            let storm_shift = 0.22 * dec_deg;

            for (y, &row_sst_mean) in zonal_sst.iter().enumerate() {
                let lat_deg = geom.lat_rad(y).to_degrees();
                // Baroclinic storm tracks span ~30°–60° and intensify in the winter hemisphere
                // where the meridional temperature gradient is steepest.
                let nh_winter_boost = 1.0 - 0.30 * nh_summer;
                let sh_winter_boost = 1.0 + 0.30 * nh_summer;
                let nh_track =
                    nh_winter_boost * (-((lat_deg - (41.0 + storm_shift)) / 17.5).powi(2)).exp();
                let sh_track =
                    sh_winter_boost * (-((lat_deg - (-41.0 + storm_shift)) / 17.5).powi(2)).exp();
                let k_lat = cfg.eddy_diff_base_m2ps
                    + cfg.eddy_diff_storm_peak_m2ps * nh_track.max(sh_track);

                // Effective latitude relative to the seasonally migrating Hadley cell (`|lat - shift|`).
                let abs_lat_eff = (lat_deg - storm_shift).abs();
                // Subtropical Hadley subsidence is strongest around 16°–36° and tapers smoothly
                // into mid-latitude baroclinic frontal belts.
                let hadley_sub_weight =
                    0.22 + 0.78 * f64::midpoint(1.0, -((abs_lat_eff - 41.0) / 5.5).tanh());
                // Smooth mid-latitude warm-land thermal-convection latitude gate (~26°).
                let thermal_lat_gate = f64::midpoint(1.0, ((abs_lat_eff - 26.0) / 3.5).tanh());

                let row_off = y * w;

                for x in 0..w {
                    let idx = row_off + x;
                    k_data.push(to_f32(k_lat * barrier_atten[idx]));

                    let u_val = f64::from(u_s[idx]);
                    let v_val = f64::from(v_s[idx]);
                    let speed = u_val.hypot(v_val);

                    // Ocean evaporation (`mm/s`)
                    let evap = if mask_s[idx] != 0 {
                        let sst_val = sst_s[idx];
                        let sst_f64 = f64::from(sst_val);
                        let q_sat = cfg.q_sat_mm_per_hpa * saturation_vapor_pressure_hpa(sst_f64);
                        let wind_boost = 0.55 + 0.45 * (speed / 6.0).min(2.2);
                        let sst_anom = (sst_f64 - row_sst_mean).clamp(-8.0, 6.0);
                        let sens = if sst_anom >= 0.0 {
                            cfg.cold_current_evap_sensitivity * 1.45
                        } else {
                            cfg.cold_current_evap_sensitivity
                        };
                        let current_stab = (sens * sst_anom).exp();
                        let ice_factor = 1.0 - cfg.sea_ice_evap_suppression * f64::from(ice_s[idx]);
                        q_sat
                            * inv_evap_tau
                            * wind_boost
                            * current_stab
                            * ice_factor
                            * moisture_factor
                    } else {
                        0.0
                    };
                    e_ocean.push(evap);

                    // Condensation / rainout rate `γ_cond` (`s⁻¹`)
                    let div = wind_div[idx];
                    let conv = (-div).max(0.0);
                    let div_pos = div.max(0.0);

                    let dp_sfc_hpa = (f64::from(p_s[idx]) - STANDARD_SEA_LEVEL_PRESSURE_PA) * 0.01;
                    let dp_trop_hpa =
                        (f64::from(p_trop_s[idx]) - STANDARD_SEA_LEVEL_PRESSURE_PA) * 0.01;
                    let sfc_low_weight = f64::midpoint(1.0, -(dp_sfc_hpa / 1.5).tanh());
                    let low_dp = dp_sfc_hpa.min(dp_trop_hpa);
                    let high_dp = dp_trop_hpa * hadley_sub_weight;
                    let eff_dp = high_dp + (low_dp - high_dp) * sfc_low_weight;
                    let pressure_factor = (-cfg.pressure_subsidence_per_hpa * eff_dp)
                        .exp()
                        .clamp(0.14, 2.3);
                    let div_suppress = 1.0 / (1.0 + 3.2e5 * hadley_sub_weight * div_pos);

                    let (orog_rainout, lee_factor) = if mask_s[idx] == 0 {
                        let w_orog = u_val * dh_dx[idx] + v_val * dh_dy_north[idx];
                        if w_orog >= 0.0 {
                            (w_orog / cfg.coarse_orog_scale_height_m, 1.0)
                        } else {
                            let steep_desc = (-w_orog - 0.025).max(0.0);
                            (0.0, (-steep_desc / 0.06).exp().clamp(0.45, 1.0))
                        }
                    } else {
                        (0.0, 1.0)
                    };

                    let thermal_conv = if mask_s[idx] == 0 {
                        let warm = ((f64::from(t_surf_s[idx]) - 14.0) / 16.0).clamp(0.0, 1.0);
                        let press_gate = f64::midpoint(1.0, ((4.0 - dp_sfc_hpa) / 2.0).tanh());
                        1.0 + 0.85 * warm * warm * thermal_lat_gate * press_gate
                    } else {
                        1.0
                    };

                    let marine_stab = if mask_s[idx] != 0 {
                        let sst_anom = (f64::from(sst_s[idx]) - row_sst_mean).clamp(-8.0, 4.0);
                        if sst_anom < 0.0 {
                            (0.08 * sst_anom).exp()
                        } else {
                            1.0
                        }
                    } else {
                        1.0
                    };

                    let gamma_syn = base_cond_rate
                        * pressure_factor
                        * div_suppress
                        * lee_factor
                        * marine_stab
                        * thermal_conv
                        + cfg.convergence_rainout_gain * conv;

                    let recycle_frac = if mask_s[idx] == 0 {
                        let warm_frac = ((f64::from(t_surf_s[idx]) + 2.0) / 26.0).clamp(0.0, 1.0);
                        cfg.max_evap_recycle_fraction * warm_frac * warm_frac
                    } else {
                        0.0
                    };
                    let gamma_rec = recycle_frac * gamma_syn;
                    let gamma_net =
                        ((1.0 - recycle_frac) * gamma_syn + orog_rainout).max(conv * 1.08 + 1.0e-7);

                    gamma_net_data.push(to_f32(gamma_net));
                    gamma_recycle_data.push(gamma_rec);
                    q_guess_data.push(to_f32((evap / gamma_net).min(80.0)));
                }
            }

            let k_grid = Grid::from_vec(w, h, k_data)?;
            let gamma_net_grid = Grid::from_vec(w, h, gamma_net_data)?;
            let e_ocean_grid = Grid::from_vec(w, h, e_ocean.iter().map(|&v| to_f32(v)).collect())?;
            let q_guess_grid = Grid::from_vec(w, h, q_guess_data)?;

            // Single exact implicit solve with infinite-pass land evapotranspiration recycling:
            // `∇ · (u_q q) - ∇ · (K ∇q) + γ_net q = E_ocean`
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
                    initial_guess: Some(&q_guess_grid),
                },
                solver_cfg,
            )?
            .into_converged_field("moisture.transport")?;

            // Convert to strictly non-negative monthly `q (mm)`, `E (mm/month)`, `P (mm/month)`.
            let mut q_out = Vec::with_capacity(n);
            let mut evap_out = Vec::with_capacity(n);
            let mut precip_out = Vec::with_capacity(n);
            let q_s = sol.as_slice();
            let gnet_s = gamma_net_grid.as_slice();
            for i in 0..n {
                let q_mm = f64::from(q_s[i]).max(0.0);
                let g_net = f64::from(gnet_s[i]);
                let g_rec = gamma_recycle_data[i];
                let p_mm = q_mm * (g_net + g_rec) * SECONDS_PER_MONTH;
                let e_mm = (e_ocean[i] + q_mm * g_rec) * SECONDS_PER_MONTH;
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
        })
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
    params: OrographicDownscaleParams,
}

const OROG_CONV_FRACS: [f64; 5] = [0.0, 0.25, 0.55, 0.90, 1.35];
const OROG_SHADOW_DISTS_M: [f64; 4] = [60_000.0, 120_000.0, 190_000.0, 270_000.0];

impl OrographicContext {
    /// Precomputes resolution-independent gradient steps and upwind convolution weights once per pass.
    #[must_use]
    pub(crate) fn new(grad_step_m: f64, params: OrographicDownscaleParams) -> Self {
        let conv_weights = OROG_CONV_FRACS.map(|frac| (-frac).exp());
        let wt_sum: f64 = conv_weights.iter().sum();
        Self {
            grad_dlat_deg: grad_step_m * DEG_LAT_PER_M,
            inv_span_m: 1.0 / (2.0 * grad_step_m),
            conv_weights,
            inv_wt_sum: 1.0 / wt_sum,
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
    if speed < 0.25 {
        return to_f32(p_syn);
    }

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

    // Upwind ridge barrier height for rain-shadow moisture stripping (ignore gentle < 300 m plains).
    let mut max_upwind_excess_m = 0.0_f64;
    for &dist_m in &OROG_SHADOW_DISTS_M {
        let s_lat = (lat + upwind_dlat_per_m * dist_m).clamp(-89.5, 89.5);
        let s_lon = lon + upwind_dlon_per_m * dist_m;
        let h_up = f64::from(edit_effective_elev_m.sample_bilinear(s_lat, s_lon).max(0.0));
        max_upwind_excess_m = max_upwind_excess_m.max(h_up - elev_m);
    }
    let barrier_excess_m = (max_upwind_excess_m - 300.0).max(0.0);

    let lift = if w_eff > 0.0 {
        1.0 + ctx.params.windward_boost_gain * (w_eff / ctx.params.upslope_scale_mps).tanh()
    } else {
        1.0
    };
    // Ignore tiny gentle-plain slopes (`< 0.012 m/s`) so flat plains don't get false rain shadows.
    let lee_excess = (-w_eff - 0.012).max(0.0);
    let lee =
        (-ctx.params.leeward_suppress_gain * (lee_excess / ctx.params.upslope_scale_mps)).exp();
    let shadow = (-ctx.params.shadow_suppress_gain
        * (barrier_excess_m / ctx.params.shadow_height_scale_m))
        .exp();

    let factor = (lift * lee * shadow).clamp(ctx.params.min_factor, ctx.params.max_factor);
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
}
