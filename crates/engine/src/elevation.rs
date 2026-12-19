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
        if sea_level_offset_m == 0.0 {
            return self.sculpted_m.clone();
        }
        Grid::from_par_fn(self.width(), self.height(), |x, y| {
            self.effective_elevation_m(x, y, sea_level_offset_m)
        })
        .expect("WorldElevation always has valid non-zero dimensions")
    }

    /// Computes a binary land mask (`1 = land`, `0 = ocean`) on the elevation grid.
    #[must_use]
    pub fn land_mask(&self, sea_level_offset_m: f32) -> Grid<u8> {
        Grid::from_par_fn(self.width(), self.height(), |x, y| {
            u8::from(self.is_land(x, y, sea_level_offset_m))
        })
        .expect("WorldElevation always has valid non-zero dimensions")
    }

    /// Computes the spherical area-weighted global land fraction (`[0.0, 1.0]`).
    #[must_use]
    pub fn land_fraction_area_weighted(&self, sea_level_offset_m: f32) -> f64 {
        let mut land_area = 0.0_f64;
        let mut total_area = 0.0_f64;
        for (y, row) in self.sculpted_m.rows().enumerate() {
            let area = self.sculpted_m.cell_area_m2(y);
            let land_cells = row
                .iter()
                .filter(|&&elev| elev - sea_level_offset_m >= 0.0)
                .count();
            land_area += (land_cells as f64) * area;
            total_area += (self.width() as f64) * area;
        }
        land_area / total_area
    }

    /// Downsamples effective elevation onto a configurable simulation grid `(sim_width, sim_height)`
    /// using spherical area-weighted averaging.
    pub fn downsample_for_sim(
        &self,
        sim_width: usize,
        sim_height: usize,
        sea_level_offset_m: f32,
    ) -> Result<Grid<f32>, EngineError> {
        let mut sim = self
            .sculpted_m
            .downsample_area_weighted(sim_width, sim_height)?;
        if sea_level_offset_m != 0.0 {
            for v in sim.as_mut_slice() {
                *v -= sea_level_offset_m;
            }
        }
        Ok(sim)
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
}
