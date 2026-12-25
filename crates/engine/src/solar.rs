//! Planet-agnostic orbital geometry shared by every climate stage and Stage 5 hydrology.

use std::f64::consts::PI;

use crate::climate::{DAYS_PER_MONTH, DAYS_PER_YEAR, MONTHS_PER_YEAR};
use crate::spherical_pde::SphericalGeometry;

/// Day of year of the June solstice (northern summer, declination `= +tilt`).
const JUNE_SOLSTICE_DAY: f64 = 172.0;

/// Parameters for sea-level continental radiative equilibrium temperature shared between
/// Stage 2 (thermal pressure contrast) and Stage 3 (surface air temperature).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LandRadiativeParams {
    pub(crate) seasonal_lag_days: f64,
    pub(crate) t_rad_peak_c: f64,
    pub(crate) t_rad_polar_night_c: f64,
    pub(crate) t_rad_insol_power: f64,
    pub(crate) seasonal_insol_buffering: f64,
}

/// Solar declination `δ` (`rad`) at mid-month `month in 0..12`, optionally phase-lagged by
/// `lag_days` to represent the thermal response delay of a heat reservoir (ocean, land, air).
#[must_use]
pub(crate) fn solar_declination_rad(month: usize, axial_tilt_deg: f32, lag_days: f64) -> f64 {
    let day_of_year = (month as f64 + 0.5) * DAYS_PER_MONTH;
    let phase = 2.0 * PI * (day_of_year - JUNE_SOLSTICE_DAY - lag_days) / DAYS_PER_YEAR;
    f64::from(axial_tilt_deg).to_radians() * phase.cos()
}

/// Exact daily-mean top-of-atmosphere insolation geometry factor
/// `H₀ sin φ sin δ + cos φ cos δ sin H₀` (`>= 0`, zero during polar night), where `H₀` is the
/// sunset hour angle. Multiply by `S₀ / π` for the physical daily-mean flux.
#[inline]
#[must_use]
pub(crate) fn daily_insolation_geom(lat_rad: f64, dec_rad: f64) -> f64 {
    let cos_h0 = (-lat_rad.tan() * dec_rad.tan()).clamp(-1.0, 1.0);
    let h0 = cos_h0.acos();
    (h0 * lat_rad.sin() * dec_rad.sin() + lat_rad.cos() * dec_rad.cos() * h0.sin()).max(0.0)
}

/// Evaluates daily-mean absorbed orbital insolation index weighted for continental surface
/// equilibrium (combines exact hour-angle solar integral, noon zenith transmission, and polar
/// surface albedo).
#[must_use]
pub(crate) fn surface_insolation_index(lat_rad: f64, dec_rad: f64) -> f64 {
    let raw_i = daily_insolation_geom(lat_rad, dec_rad);
    let cos_noon = (lat_rad - dec_rad).cos().max(0.0);
    let transmission = 0.40 + 0.60 * cos_noon;
    let sin_lat = lat_rad.sin();
    let albedo_retention = 1.0 - 0.35 * sin_lat * sin_lat;
    raw_i * transmission * albedo_retention
}

/// Precomputes the 12 monthly declinations and per-row annual-mean [`surface_insolation_index`]
/// for a simulation grid.
#[must_use]
pub(crate) fn land_insolation_climatology(
    geom: &SphericalGeometry,
    axial_tilt_deg: f32,
    seasonal_lag_days: f64,
) -> ([f64; MONTHS_PER_YEAR], Vec<f64>) {
    let dec_months: [f64; MONTHS_PER_YEAR] =
        std::array::from_fn(|m| solar_declination_rad(m, axial_tilt_deg, seasonal_lag_days));
    let annual_insol_by_row: Vec<f64> = (0..geom.height())
        .map(|y| {
            let lat_rad = geom.lat_rad(y);
            dec_months
                .iter()
                .map(|&d| surface_insolation_index(lat_rad, d))
                .sum::<f64>()
                / MONTHS_PER_YEAR as f64
        })
        .collect();
    (dec_months, annual_insol_by_row)
}

/// Evaluates sea-level radiative equilibrium land temperature `T_rad(φ, m)` (`°C`), blending
/// monthly orbital insolation with annual-mean insolation (`seasonal_insol_buffering`) to
/// represent soil heat capacity and atmospheric meridional heat buffering.
#[must_use]
pub(crate) fn radiative_land_equilibrium_c(
    lat_rad: f64,
    dec_rad: f64,
    annual_mean_insol: f64,
    global_temp_offset_c: f64,
    params: &LandRadiativeParams,
) -> f64 {
    let monthly_insol = surface_insolation_index(lat_rad, dec_rad);
    let buf = params.seasonal_insol_buffering.clamp(0.0, 0.75);
    let eff_insol = (1.0 - buf) * monthly_insol + buf * annual_mean_insol;
    // Keep Earth-obliquity normalization anchored at 1.02 so seasonal buffering preserves
    // realistic global mean surface temperature (~15 °C).
    let norm = (eff_insol / 1.02).clamp(0.0, 1.35);
    let span = params.t_rad_peak_c - params.t_rad_polar_night_c;
    params.t_rad_polar_night_c + span * norm.powf(params.t_rad_insol_power) + global_temp_offset_c
}
