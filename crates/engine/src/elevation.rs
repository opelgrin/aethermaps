use crate::error::EngineError;
use crate::grid::Grid;
use crate::{DEFAULT_SIM_HEIGHT, DEFAULT_SIM_WIDTH};

/// Authoritative world elevation field in meters.
///
/// Sea level is `0.0 m`. Non-destructive sea-level changes shift effective elevation via:
/// `effective_elevation_m = sculpted_elevation_m - sea_level_offset_m`,
/// where `>= 0.0` is land and `< 0.0` is ocean.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldElevation {
    sculpted_m: Grid<f32>,
}

impl WorldElevation {
    /// Creates a validated elevation field (rejects any `NaN` or `Inf`).
    pub fn new(sculpted_m: Grid<f32>) -> Result<Self, EngineError> {
        if !sculpted_m.is_all_finite() {
            return Err(EngineError::NonFiniteValue {
                context: "WorldElevation",
            });
        }
        Ok(Self { sculpted_m })
    }

    /// Grid width.
    #[must_use]
    pub const fn width(&self) -> usize {
        self.sculpted_m.width()
    }

    /// Grid height.
    #[must_use]
    pub const fn height(&self) -> usize {
        self.sculpted_m.height()
    }

    /// Underlying sculpted elevation grid (`m`, before `sea_level_offset_m`).
    #[must_use]
    pub const fn sculpted_grid(&self) -> &Grid<f32> {
        &self.sculpted_m
    }

    /// Mutable access to the sculpted elevation grid (`m`).
    #[must_use]
    pub const fn sculpted_grid_mut(&mut self) -> &mut Grid<f32> {
        &mut self.sculpted_m
    }

    /// Effective elevation in meters at `(x, y)` after applying `sea_level_offset_m`.
    #[inline]
    #[must_use]
    pub fn effective_elevation_m(&self, x: usize, y: usize, sea_level_offset_m: f32) -> f32 {
        *self.sculpted_m.get(x, y) - sea_level_offset_m
    }

    /// Returns `true` if cell `(x, y)` is land (`effective_elevation_m >= 0.0`).
    #[inline]
    #[must_use]
    pub fn is_land(&self, x: usize, y: usize, sea_level_offset_m: f32) -> bool {
        self.effective_elevation_m(x, y, sea_level_offset_m) >= 0.0
    }

    /// Computes the full effective elevation grid (`sculpted_m - sea_level_offset_m`).
    #[must_use]
    pub fn effective_grid(&self, sea_level_offset_m: f32) -> Grid<f32> {
        self.sculpted_m.map(|&v| v - sea_level_offset_m)
    }

    /// Computes a binary land mask (`1 = land`, `0 = ocean`) on the elevation grid.
    #[must_use]
    pub fn land_mask(&self, sea_level_offset_m: f32) -> Grid<u8> {
        self.sculpted_m
            .map(|&v| u8::from(v - sea_level_offset_m >= 0.0))
    }

    /// Computes the spherical area-weighted global land fraction (`[0.0, 1.0]`).
    #[must_use]
    pub fn land_fraction_area_weighted(&self, sea_level_offset_m: f32) -> f64 {
        self.sculpted_m
            .area_weighted_fraction(|v| v - sea_level_offset_m >= 0.0)
    }

    /// Downsamples effective elevation onto a configurable simulation grid `(sim_width, sim_height)`
    /// using spherical area-weighted land/ocean majority classification and conditional class means.
    pub fn downsample_for_sim(
        &self,
        sim_width: usize,
        sim_height: usize,
        sea_level_offset_m: f32,
    ) -> Result<Grid<f32>, EngineError> {
        self.sculpted_m
            .downsample_elevation_for_sim(sim_width, sim_height, sea_level_offset_m)
    }

    /// Downsamples effective elevation alongside the continuous spherical area-weighted land
    /// fraction (`[0.0, 1.0]`) per simulation cell.
    pub(crate) fn downsample_for_sim_with_land_fraction(
        &self,
        sim_width: usize,
        sim_height: usize,
        sea_level_offset_m: f32,
    ) -> Result<(Grid<f32>, Grid<f32>), EngineError> {
        self.sculpted_m
            .downsample_elevation_and_land_fraction_for_sim(
                sim_width,
                sim_height,
                sea_level_offset_m,
            )
    }

    /// Downsamples effective elevation onto the default `180×90` climate simulation grid.
    pub fn downsample_default_sim(
        &self,
        sea_level_offset_m: f32,
    ) -> Result<Grid<f32>, EngineError> {
        self.downsample_for_sim(DEFAULT_SIM_WIDTH, DEFAULT_SIM_HEIGHT, sea_level_offset_m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_finite_elevation() {
        let mut g = Grid::new(8, 4, 100.0_f32).unwrap();
        *g.get_mut(3, 2) = f32::NAN;
        assert!(WorldElevation::new(g).is_err());
    }

    #[test]
    fn sea_level_offset_monotonically_reduces_land_fraction() {
        let grid = Grid::from_fn(36, 18, |x, y| {
            // Smooth elevation ramp from -500m to +500m
            let frac = (x + y * 36) as f32 / (36.0 * 18.0 - 1.0);
            -500.0 + 1000.0 * frac
        })
        .unwrap();
        let elev = WorldElevation::new(grid).unwrap();

        let f_low = elev.land_fraction_area_weighted(-300.0);
        let f_mid = elev.land_fraction_area_weighted(0.0);
        let f_high = elev.land_fraction_area_weighted(300.0);

        assert!(f_low > f_mid);
        assert!(f_mid > f_high);
        assert!((0.0..=1.0).contains(&f_mid));
    }

    #[test]
    fn sea_level_zero_is_land_and_negative_is_ocean() {
        let grid = Grid::from_vec(2, 1, vec![0.0_f32, -0.001_f32]).unwrap();
        let elev = WorldElevation::new(grid).unwrap();
        assert!(elev.is_land(0, 0, 0.0));
        assert!(!elev.is_land(1, 0, 0.0));
    }

    #[test]
    fn downsample_for_sim_preserves_mostly_land_cells_next_to_deep_ocean() {
        // 8×4 edit grid downsampled to 2×1 sim grid: left half is 75% low coastal land (+100 m)
        // and 25% abyssal ocean (-4000 m); right half is 75% ocean (-2000 m) and 25% mountain (+3000 m).
        // Raw elevation averaging would invert both cells; majority land/ocean classification must not.
        let grid = Grid::from_fn(8, 4, |x, _| match x {
            0..=2 => 100.0_f32,
            3 => -4_000.0_f32,
            4 => 3_000.0_f32,
            _ => -2_000.0_f32,
        })
        .unwrap();
        let elev = WorldElevation::new(grid).unwrap();
        let sim = elev.downsample_for_sim(2, 1, 0.0).unwrap();

        let left = *sim.get(0, 0);
        let right = *sim.get(1, 0);
        assert!(
            (left - 100.0).abs() < 1.0e-3,
            "mostly-land cell must stay land with mean land height 100 m, got {left}"
        );
        assert!(
            (right - (-2_000.0)).abs() < 1.0e-3,
            "mostly-ocean cell must stay ocean with mean ocean depth -2000 m, got {right}"
        );
    }
}
