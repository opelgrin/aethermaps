//! Planet-agnostic orbital geometry shared by every climate stage and Stage 5 hydrology.

use std::f64::consts::PI;

use crate::climate::{DAYS_PER_MONTH, DAYS_PER_YEAR};

/// Day of year of the June solstice (northern summer, declination `= +tilt`).
const JUNE_SOLSTICE_DAY: f64 = 172.0;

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
