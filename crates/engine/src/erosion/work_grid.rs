//! Terrain on cells small enough for rivers, and the way back to the edit grid.
//!
//! Valleys are at least one cell wide, so the cell size decides how wide valleys and floodplains
//! become. Every edit size is therefore eroded on the same grid. Smaller maps take averages of the
//! result, and larger ones keep their own fine detail on top of it.

use rayon::prelude::*;

use crate::error::EngineError;
use crate::grid::{Grid, lat_deg_for_row, lon_deg_for_col, to_f32};

use super::config::MIN_COAST_LAND_M;

/// Height of the grid that rivers run on (`2048 x 1024`, cells of about 20 km).
pub(crate) const RIVER_GRID_HEIGHT: usize = 1024;
/// Relief (`m`) too small to tell worn ground from ground that was always level.
const LEVEL_GROUND_M: f64 = 1.0;

/// Terrain of one edit grid on river-sized cells.
pub(super) struct WorkGrid<'a> {
    edit_m: &'a Grid<f32>,
    pub(super) before_m: Grid<f32>,
}

impl<'a> WorkGrid<'a> {
    /// `edit_m` holds heights above sea level.
    ///
    /// Grids smaller than half of [`RIVER_GRID_HEIGHT`] only double: finer cells would hold nothing
    /// but interpolation.
    pub(super) fn new(edit_m: &'a Grid<f32>) -> Result<Self, EngineError> {
        let (ew, eh) = (edit_m.width(), edit_m.height());
        let h = RIVER_GRID_HEIGHT.min(2 * eh);
        let w = (ew * h / eh).max(1);
        let before_m = if 2 * eh <= RIVER_GRID_HEIGHT {
            subdivide(edit_m)?
        } else if h == eh && w == ew {
            edit_m.clone()
        } else if h < eh && w <= ew {
            edit_m.downsample_elevation_for_sim(w, h, 0.0)?
        } else {
            resize(edit_m, w, h)?
        };
        Ok(Self { edit_m, before_m })
    }

    /// Brings `field`, given on the edit grid, to river-sized cells.
    pub(super) fn resample(&self, field: &Grid<f32>) -> Result<Grid<f32>, EngineError> {
        resize(field, self.before_m.width(), self.before_m.height())
    }

    /// Whether the edit grid is finer than river-sized cells.
    pub(super) const fn edit_is_finer(&self) -> bool {
        self.edit_m.height() > self.before_m.height()
    }

    /// Heights of the edit grid after erosion turned [`Self::before_m`] into `after_m`. With
    /// `protect_ocean` the sea floor stays, and land turns into sea only where waves removed some of `wave_cut_m`.
    pub(super) fn finish(
        &self,
        after_m: &Grid<f32>,
        wave_cut_m: Option<&Grid<f32>>,
        protect_ocean: bool,
    ) -> Result<Grid<f32>, EngineError> {
        let (w, h) = (self.edit_m.width(), self.edit_m.height());
        let mut change_m = after_m.clone();
        change_m
            .as_mut_slice()
            .par_iter_mut()
            .zip(self.before_m.as_slice())
            .for_each(|(change, before)| *change -= before);
        let change_m = resize(&change_m, w, h)?;
        let wave_cut_m = wave_cut_m.map(|cut_m| resize(cut_m, w, h)).transpose()?;
        let worn_m = self
            .edit_is_finer()
            .then(|| self.worn_detail_m(after_m))
            .transpose()?;
        let at = |field: &Option<Grid<f32>>, x, y| field.as_ref().map_or(0.0, |f| *f.get(x, y));
        Grid::from_par_fn(w, h, |x, y| {
            let before = *self.edit_m.get(x, y);
            if before < 0.0 && protect_ocean {
                return before;
            }
            let after = before + *change_m.get(x, y) - at(&worn_m, x, y);
            if before < 0.0 || at(&wave_cut_m, x, y) > 0.0 {
                after
            } else {
                keep_land(before, after)
            }
        })
    }

    /// Detail of a finer edit grid that goes when rivers level or bury the ground it belongs to
    /// (`m`).
    fn worn_detail_m(&self, after_m: &Grid<f32>) -> Result<Grid<f32>, EngineError> {
        let left = standing_relief(after_m, &self.before_m, 0.0)?;
        let land_m = self.before_m.map(|e| e.max(0.0));
        Grid::from_par_fn(self.edit_m.width(), self.edit_m.height(), |x, y| {
            let (lat, lon) = (self.edit_m.lat_deg(y), self.edit_m.lon_deg(x));
            let detail = self.edit_m.get(x, y).max(0.0) - land_m.sample_bilinear(lat, lon);
            (1.0 - left.sample_bilinear(lat, lon)) * detail
        })
    }
}

/// Brings `field` to `w x h` cells: averages of its own cells, or values between them on finer grids.
fn resize(field: &Grid<f32>, w: usize, h: usize) -> Result<Grid<f32>, EngineError> {
    if w <= field.width() && h <= field.height() {
        return field.downsample_area_weighted(w, h);
    }
    Grid::from_par_fn(w, h, |x, y| {
        field.sample_bilinear(lat_deg_for_row(y, h), lon_deg_for_col(x, w))
    })
}

/// Height after rivers worked on land that stood at `before_m`: they never lower it into the sea.
pub(super) const fn keep_land(before_m: f32, after_m: f32) -> f32 {
    after_m.max(MIN_COAST_LAND_M.min(before_m))
}

/// Share of the relief of `before_m` around each cell that still stands in `after_m` (`0..=1`).
/// Ground below `floor_m` counts as level.
pub(crate) fn standing_relief(
    after_m: &Grid<f32>,
    before_m: &Grid<f32>,
    floor_m: f32,
) -> Result<Grid<f32>, EngineError> {
    let after = local_relief(after_m, floor_m)?;
    let before = local_relief(before_m, floor_m)?;
    Grid::from_par_fn(after_m.width(), after_m.height(), |x, y| {
        let [after, before] =
            [&after, &before].map(|relief| f64::from(*relief.get(x, y)) + LEVEL_GROUND_M);
        to_f32((after / before).min(1.0))
    })
}

/// Difference between the highest and lowest cell around each cell (`m`). Ground below `floor_m`
/// counts as level.
pub(crate) fn local_relief(grid: &Grid<f32>, floor_m: f32) -> Result<Grid<f32>, EngineError> {
    Grid::from_par_fn(grid.width(), grid.height(), |x, y| {
        let (x, y) = (x.cast_signed(), y.cast_signed());
        let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
        for (dx, dy) in (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (dx, dy))) {
            let e = grid.get_wrapped(x + dx, y + dy).max(floor_m);
            low = low.min(e);
            high = high.max(e);
        }
        high - low
    })
}

/// Doubles the resolution. The four new cells slope like the ground around the old one, never past
/// its neighbours, and keep its average: any other choice would hand rivers rock to remove that was
/// never there. The sea counts as level ground beside land and the other way round, so shores stay
/// where they are.
fn subdivide(edit_m: &Grid<f32>) -> Result<Grid<f32>, EngineError> {
    Grid::from_par_fn(2 * edit_m.width(), 2 * edit_m.height(), |x, y| {
        let (cx, cy) = ((x / 2).cast_signed(), (y / 2).cast_signed());
        let here = *edit_m.get(x / 2, y / 2);
        let beside = |dx: isize, dy: isize| {
            let e = *edit_m.get_wrapped(cx + dx, cy + dy);
            if (e >= 0.0) == (here >= 0.0) { e } else { 0.0 }
        };
        let side = |odd: usize| if odd == 1 { 0.25 } else { -0.25 };
        here + side(x % 2) * limited_slope(beside(-1, 0), here, beside(1, 0))
            + side(y % 2) * limited_slope(beside(0, -1), here, beside(0, 1))
    })
}

/// Height difference per cell, zero on ridges and in valleys and otherwise at most what keeps the
/// ground between its neighbours (van Leer's monotonized central limiter).
fn limited_slope(before: f32, here: f32, after: f32) -> f32 {
    let (rise, next_rise) = (here - before, after - here);
    if rise * next_rise <= 0.0 {
        return 0.0;
    }
    let steepest = 2.0 * rise.abs().min(next_rise.abs());
    (0.5 * (after - before)).clamp(-steepest, steepest)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rough land and sea floor with cliffs between them.
    fn rough(width: usize) -> Grid<f32> {
        Grid::from_par_fn(width, width / 2, |x, y| {
            let wave = to_f32((0.9 * x as f64).sin() * (0.7 * y as f64).cos());
            if (x / 9 + y / 7) % 2 == 0 {
                300.0 + 280.0 * wave
            } else {
                -2_000.0 + 900.0 * wave
            }
        })
        .expect("grid")
    }

    #[test]
    fn finer_cells_keep_averages_and_shores() {
        let edit = rough(64);
        let fine = WorkGrid::new(&edit).expect("work grid").before_m;
        for (y, x) in (0..edit.height()).flat_map(|y| (0..edit.width()).map(move |x| (y, x))) {
            let here = *edit.get(x, y);
            let cells = [0, 1, 2, 3].map(|k| *fine.get(2 * x + k % 2, 2 * y + k / 2));
            let mean = 0.25 * cells.iter().sum::<f32>();
            assert!((mean - here).abs() < 0.01, "{here} m became {mean} m");
            assert!(cells.iter().all(|&e| (e >= 0.0) == (here >= 0.0)));
        }
    }

    #[test]
    fn terrain_that_did_not_erode_returns_unchanged() {
        let river_grid = 2 * RIVER_GRID_HEIGHT;
        for width in [64, river_grid, 2 * river_grid] {
            let edit = rough(width);
            let work = WorkGrid::new(&edit).expect("work grid");
            let after = work.finish(&work.before_m, None, false).expect("edit grid");
            for (before, after) in edit.as_slice().iter().zip(after.as_slice()) {
                assert!((before - after).abs() < 0.01, "{before} m became {after} m");
            }
        }
    }

    #[test]
    fn detail_goes_where_rivers_level_the_ground() {
        let edit = rough(4 * RIVER_GRID_HEIGHT).map(|e| e.abs() + 10.0);
        let work = WorkGrid::new(&edit).expect("work grid");
        let level = work.before_m.map(|_| 50.0);
        let after = work.finish(&level, None, true).expect("edit grid");
        let (low, high) = after.min_max();
        let (lowest, highest) = edit.min_max();
        assert!(
            high - low < 0.1 * (highest - lowest),
            "relief of {} m is left on a plain",
            high - low
        );
    }
}
