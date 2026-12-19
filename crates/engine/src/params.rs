use serde::{Deserialize, Serialize};

use crate::error::EngineError;

/// Minimum allowed global mean temperature offset (`°C`).
pub const MIN_GLOBAL_TEMP_OFFSET_C: f32 = -8.0;
/// Maximum allowed global mean temperature offset (`°C`).
pub const MAX_GLOBAL_TEMP_OFFSET_C: f32 = 8.0;
/// Default global mean temperature offset (`°C`).
pub const DEFAULT_GLOBAL_TEMP_OFFSET_C: f32 = 0.0;

/// Minimum allowed planetary axial tilt (`deg`).
pub const MIN_AXIAL_TILT_DEG: f32 = 10.0;
/// Maximum allowed planetary axial tilt (`deg`).
pub const MAX_AXIAL_TILT_DEG: f32 = 35.0;
/// Default Earth-like axial tilt (`deg`).
pub const DEFAULT_AXIAL_TILT_DEG: f32 = 23.44;

/// Minimum allowed non-destructive sea-level offset (`m`).
pub const MIN_SEA_LEVEL_OFFSET_M: f32 = -500.0;
/// Maximum allowed non-destructive sea-level offset (`m`).
pub const MAX_SEA_LEVEL_OFFSET_M: f32 = 500.0;
/// Default sea-level offset (`m`).
pub const DEFAULT_SEA_LEVEL_OFFSET_M: f32 = 0.0;

/// Minimum allowed atmospheric moisture multiplier.
pub const MIN_MOISTURE_FACTOR: f32 = 0.5;
/// Maximum allowed atmospheric moisture multiplier.
pub const MAX_MOISTURE_FACTOR: f32 = 1.5;
/// Default atmospheric moisture multiplier.
pub const DEFAULT_MOISTURE_FACTOR: f32 = 1.0;

/// Four bounded Earth-like worldbuilding knobs.
///
/// Planetary radius, gravity, and rotation rate stay fixed at Earth values;
/// these knobs give wide climatic variety without destabilizing atmospheric dynamics.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlanetParams {
    /// Global mean temperature shift in Celsius (`[-8.0, +8.0]`).
    pub global_temp_offset_c: f32,
    /// Axial obliquity in degrees (`[10.0, 35.0]`).
    pub axial_tilt_deg: f32,
    /// Non-destructive sea-level offset in meters (`[-500.0, +500.0]`).
    pub sea_level_offset_m: f32,
    /// Global atmospheric moisture/precipitation multiplier (`[0.5, 1.5]`).
    pub moisture_factor: f32,
}

impl Default for PlanetParams {
    fn default() -> Self {
        Self {
            global_temp_offset_c: DEFAULT_GLOBAL_TEMP_OFFSET_C,
            axial_tilt_deg: DEFAULT_AXIAL_TILT_DEG,
            sea_level_offset_m: DEFAULT_SEA_LEVEL_OFFSET_M,
            moisture_factor: DEFAULT_MOISTURE_FACTOR,
        }
    }
}

impl PlanetParams {
    /// Validates that every parameter is finite and within its bounded physical range.
    pub fn validate(&self) -> Result<(), EngineError> {
        check_range(
            "global_temp_offset_c",
            self.global_temp_offset_c,
            MIN_GLOBAL_TEMP_OFFSET_C,
            MAX_GLOBAL_TEMP_OFFSET_C,
        )?;
        check_range(
            "axial_tilt_deg",
            self.axial_tilt_deg,
            MIN_AXIAL_TILT_DEG,
            MAX_AXIAL_TILT_DEG,
        )?;
        check_range(
            "sea_level_offset_m",
            self.sea_level_offset_m,
            MIN_SEA_LEVEL_OFFSET_M,
            MAX_SEA_LEVEL_OFFSET_M,
        )?;
        check_range(
            "moisture_factor",
            self.moisture_factor,
            MIN_MOISTURE_FACTOR,
            MAX_MOISTURE_FACTOR,
        )?;
        Ok(())
    }

    /// Returns a copy with all parameters clamped to their valid bounds.
    /// Non-finite values (`NaN`, `Inf`) fall back to Earth-like defaults.
    #[must_use]
    pub const fn clamped(self) -> Self {
        Self {
            global_temp_offset_c: clamp_or_default(
                self.global_temp_offset_c,
                MIN_GLOBAL_TEMP_OFFSET_C,
                MAX_GLOBAL_TEMP_OFFSET_C,
                DEFAULT_GLOBAL_TEMP_OFFSET_C,
            ),
            axial_tilt_deg: clamp_or_default(
                self.axial_tilt_deg,
                MIN_AXIAL_TILT_DEG,
                MAX_AXIAL_TILT_DEG,
                DEFAULT_AXIAL_TILT_DEG,
            ),
            sea_level_offset_m: clamp_or_default(
                self.sea_level_offset_m,
                MIN_SEA_LEVEL_OFFSET_M,
                MAX_SEA_LEVEL_OFFSET_M,
                DEFAULT_SEA_LEVEL_OFFSET_M,
            ),
            moisture_factor: clamp_or_default(
                self.moisture_factor,
                MIN_MOISTURE_FACTOR,
                MAX_MOISTURE_FACTOR,
                DEFAULT_MOISTURE_FACTOR,
            ),
        }
    }
}

fn check_range(name: &'static str, value: f32, min: f32, max: f32) -> Result<(), EngineError> {
    if !value.is_finite() || value < min || value > max {
        return Err(EngineError::InvalidParameter {
            name,
            value,
            min,
            max,
        });
    }
    Ok(())
}

const fn clamp_or_default(value: f32, min: f32, max: f32, default: f32) -> f32 {
    if !value.is_finite() {
        default
    } else if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_params_are_valid() {
        assert!(PlanetParams::default().validate().is_ok());
    }

    #[test]
    fn out_of_range_and_non_finite_params_fail_validation_and_clamp_cleanly() {
        let extreme = PlanetParams {
            global_temp_offset_c: 42.0,
            axial_tilt_deg: f32::NAN,
            sea_level_offset_m: -9999.0,
            moisture_factor: f32::INFINITY,
        };
        assert!(extreme.validate().is_err());

        let clamped = extreme.clamped();
        assert!(clamped.validate().is_ok());
        assert!((clamped.global_temp_offset_c - MAX_GLOBAL_TEMP_OFFSET_C).abs() < f32::EPSILON);
        assert!((clamped.axial_tilt_deg - DEFAULT_AXIAL_TILT_DEG).abs() < f32::EPSILON);
        assert!((clamped.sea_level_offset_m - MIN_SEA_LEVEL_OFFSET_M).abs() < f32::EPSILON);
        assert!((clamped.moisture_factor - DEFAULT_MOISTURE_FACTOR).abs() < f32::EPSILON);
    }
}
