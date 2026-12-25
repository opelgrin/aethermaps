//! Physical configuration and named constants for Stage 1.4 moisture transport and orography.

use std::f64::consts::PI;

use crate::climate::{DAYS_PER_MONTH, OrographicDownscaleParams, SECONDS_PER_DAY};
use crate::grid::EARTH_RADIUS_M;

/// Degrees of latitude per meter of meridional arc on the sphere.
pub(super) const DEG_LAT_PER_M: f64 = 180.0 / (PI * EARTH_RADIUS_M);
/// Reference Earth obliquity (`deg`) used to normalize seasonal amplitude scalings.
pub(super) const EARTH_REF_TILT_DEG: f64 = 23.44;
/// Ocean-buffered seasonal migration factor for the equatorial convective & Hadley-edge regime.
///
/// Smaller than `Atmosphere25dConfig::itcz_migration_factor` (`0.48`, which tracks the continental
/// pressure trough) because high ocean heat capacity anchors the equatorial warm pool and tropical
/// rainforest belt closer to the geographic equator, keeping `~20°–25°` subtropical deserts
/// (Atacama, Namib, Sahara) inside the subsidence belt during summer solstice.
pub(super) const THERMAL_EQUATOR_MIGRATION_FACTOR: f64 = 0.22;
/// Uniform lower-tropospheric Ekman drag (`s⁻¹`) for moisture transport winds.
pub(super) const FREE_TROP_DRAG_INV_S: f64 = 3.6e-5;
/// Cross-isobar frictional fraction for column-moisture-weighted transport winds (`H_E / H_q`).
///
/// Water vapor extends over a deeper scale height (`~2.2 km`) than the frictional Ekman layer
/// (`~0.9 km`), so column-integrated flow turns less strongly across isobars into the ITCZ than
/// surface winds, preserving subtropical precipitable water for poleward eddy export.
pub(super) const COLUMN_CROSS_ISOBAR_SCALE: f64 = 0.45;
/// Speed cap (`m/s`) for the ~850 hPa moisture transport wind.
pub(super) const FREE_TROP_MAX_WIND_MPS: f64 = 14.0;
/// Number of Picard fixed-point iterations per month for coupled RH & Budyko recycling convergence.
pub(super) const PICARD_ITERS: usize = 3;
/// Relaxation factor for Picard updates (`new = alpha * target + (1 - alpha) * prev`).
pub(super) const PICARD_RELAXATION: f64 = 0.60;
/// Equatorial tropical convective eddy moisture diffusivity (`m²/s`, e.g. easterly waves / MJO),
/// confined around the seasonal ITCZ so subtropical deserts stay insulated.
pub(super) const EQUATORIAL_CONV_DIFF_M2PS: f64 = 2.2e6;
/// Turc–Pike / Budyko shape exponent controlling energy- vs. water-limited land evapotranspiration.
pub(super) const BUDYKO_SHAPE_OMEGA: f64 = 2.4;
/// Half-saturation monthly PET scale (`mm/month`) for initializing land recycling before Picard.
pub(super) const INIT_RECYCLE_PET_HALF_MM: f64 = 55.0;
/// Softplus smoothing scale (`s⁻¹`) for separating convergence smoothly across `div = 0`.
pub(super) const DIV_SMOOTH_EPS_INV_S: f64 = 2.5e-7;
/// M-matrix positivity safety multiplier on hard convergence in `split_recycling_rates`.
pub(super) const CONVERGENCE_MMATRIX_FLOOR_FACTOR: f64 = 1.05;
/// Minimum net condensation sink floor (`s⁻¹`) guaranteeing strict diagonal dominance.
pub(super) const MIN_NET_COND_RATE_INV_S: f64 = 1.0e-7;
/// Gentle-plain vertical velocity deadzone (`m/s`) below which coarse sim-grid slopes do not
/// trigger extra orographic rainout (prevents lowland hills and coastlines from draining vapor).
pub(super) const COARSE_OROG_UPSLOPE_THRESHOLD_MPS: f64 = 0.008;
/// Gentle-plain vertical velocity deadzone (`m/s`) on the edit grid (symmetric for windward/leeward).
pub(super) const EDIT_OROG_SLOPE_DEADZONE_MPS: f64 = 0.008;
/// Wind speed (`m/s`) at and below which edit-grid directional orographic modulation smoothly
/// reaches `1.0` (eliminates calm-trough step cliffs and 180° upwind-ray flips).
pub(super) const OROG_MIN_WIND_MPS: f64 = 0.25;
/// Wind speed (`m/s`) at which edit-grid directional orographic modulation reaches full strength.
pub(super) const OROG_FULL_WIND_MPS: f64 = 2.50;
/// Upwind rain-shadow distance (`m`) where downwind moisture recovery taper begins.
pub(super) const OROG_SHADOW_TAPER_START_M: f64 = 140_000.0;
/// Upwind rain-shadow distance (`m`) where downwind moisture recovery taper reaches zero.
pub(super) const OROG_SHADOW_TAPER_END_M: f64 = 310_000.0;
/// Distance (`deg` of arc, `~330 km` in both directions at any latitude) over which windward gains
/// of the edit-grid orographic modulation must be offset by losses.
///
/// Matches the reach of a rain shadow (`OROG_SHADOW_TAPER_END_M`), so both flanks of a range share
/// one budget.
pub(super) const OROG_BUDGET_NODE_SPACING_DEG: f64 = 3.0;
/// Spacing (`m`) at which inland rain is sampled for the orographic rain budget.
///
/// Budget nodes are `~330 km` apart, so finer edit grids can skip cells away from coasts: compared
/// with sampling every cell, 99% of land cells change by less than 1%.
pub(super) const OROG_BUDGET_SAMPLE_SPACING_M: f64 = 40_000.0;
/// Radiative-energy saturation scale (`mm`) tempering pure Clausius–Clapeyron ocean evaporation
/// at warm tropical SSTs (surface Bowen-ratio / energy limit).
pub(super) const OCEAN_EVAP_ENERGY_CAP_MM: f64 = 110.0;
/// Baseline bulk-aerodynamic ocean evaporation factor at calm winds (`dimensionless`).
pub(super) const OCEAN_WIND_EVAP_BASE: f64 = 0.55;
/// Linear wind-speed sensitivity of bulk ocean evaporation (`dimensionless` at `OCEAN_WIND_EVAP_REF_MPS`).
pub(super) const OCEAN_WIND_EVAP_SLOPE: f64 = 0.45;
/// Reference lower-tropospheric wind speed (`m/s`) for bulk ocean evaporation scaling.
pub(super) const OCEAN_WIND_EVAP_REF_MPS: f64 = 6.0;
/// Maximum normalized wind-speed ratio (`speed / ref`) in bulk ocean evaporation.
pub(super) const OCEAN_WIND_EVAP_MAX_RATIO: f64 = 2.2;
/// Marine boundary-layer condensation suppression per `°C` of cold-current SST anomaly (`°C⁻¹`).
pub(super) const MARINE_COLD_STAB_PER_C: f64 = 0.10;
/// Minimum/maximum SST anomaly bounds (`°C`) for cold/warm current evaporation & stability scaling.
pub(super) const SST_ANOM_MIN_C: f64 = -8.0;
pub(super) const SST_ANOM_MAX_C: f64 = 6.0;
/// Reference meridional temperature gradient (`°C/m`) for baroclinic storm-track diffusivity scaling.
pub(super) const BAROCLINIC_DTDY_REF_C_PER_M: f64 = 9.0e-6;
/// Minimum/maximum pressure-anomaly condensation multiplier (`dimensionless`).
pub(super) const MIN_PRESSURE_COND_FACTOR: f64 = 0.05;
pub(super) const MAX_PRESSURE_COND_BOOST: f64 = 1.75;
/// Reference column relative humidity (`q / q_sat`) where condensation efficiency equals `1.0`.
pub(super) const RH_COND_REF_FRAC: f64 = 0.55;
/// Power-law exponent for relative-humidity condensation efficiency.
pub(super) const RH_COND_EXPONENT: f64 = 1.35;
/// Lower/upper clamps for relative-humidity condensation efficiency.
pub(super) const RH_COND_MIN_FACTOR: f64 = 0.12;
pub(super) const RH_COND_MAX_FACTOR: f64 = 2.4;
/// Minimum column saturation precipitable water floor (`mm`) in very cold polar air.
pub(super) const MIN_Q_SAT_MM: f64 = 2.5;
/// Warm equatorial land deep-convection condensation multiplier (`dimensionless`).
pub(super) const EQ_CONV_LAND_BOOST: f64 = 1.25;
/// Temperature ramp (`°C`) for equatorial land deep-convection onset (`smoothstep(min, full, T)`).
pub(super) const EQ_CONV_TEMP_MIN_C: f64 = 18.0;
pub(super) const EQ_CONV_TEMP_FULL_C: f64 = 26.0;
/// Average seconds per calendar month (`365 / 12` days).
pub(super) const SECONDS_PER_MONTH: f64 = DAYS_PER_MONTH * SECONDS_PER_DAY;

/// Internal physical tuning parameters for Stage 1.4 (kept separate from [`crate::PlanetParams`]).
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
            ocean_evap_time_s: 5.80 * 86_400.0,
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
