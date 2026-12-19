#![warn(clippy::print_stdout, clippy::print_stderr)]

//! Pure, deterministic terrain, climate, and hydrology engine for AetherMaps.

/// Default simulation grid width (`2 deg` longitude spacing).
pub const DEFAULT_SIM_WIDTH: usize = 180;
/// Default simulation grid height (`2 deg` latitude spacing).
pub const DEFAULT_SIM_HEIGHT: usize = 90;
/// Default interactive edit grid width.
pub const DEFAULT_EDIT_WIDTH: usize = 1024;
/// Default interactive edit grid height.
pub const DEFAULT_EDIT_HEIGHT: usize = 512;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_grid_dimensions_are_2_to_1() {
        assert_eq!(DEFAULT_SIM_WIDTH, DEFAULT_SIM_HEIGHT * 2);
        assert_eq!(DEFAULT_EDIT_WIDTH, DEFAULT_EDIT_HEIGHT * 2);
    }
}
