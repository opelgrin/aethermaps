//! Adds the detail a finer grid can show without changing the world it shows.

use rayon::prelude::*;

use crate::erosion::SphericalD8Geometry;
use crate::error::EngineError;
use crate::grid::{Grid, lat_deg_for_row, lon_deg_for_col, to_f32};
use crate::noise::SphericalNoise;

use super::super::provinces::CrustSample;
use super::super::random::Fractal;
use super::super::{TectonicWorld, cell_center};
use super::rivers::{ErosionStep, Rivers};

/// Rounds of carving.
const ROUNDS: u32 = 8;
/// Share of the refinement's run time that passes before the first round.
const SETUP_SHARE: f64 = 0.1;
/// Duration of one round (`Myr`). Small valleys adjust quickly, so little time is needed.
const ROUND_MYR: f64 = 0.4;
/// Relief (`m`) too small to tell worn crust from crust that was always level.
const LEVEL_GROUND_M: f64 = 1.0;
/// Initial roughness that guides new valleys, relative to the relief around a cell.
const ROUGHNESS: f64 = 0.35;
/// Spacing of new valleys in cells of the finer grid.
const VALLEY_CELLS: f64 = 1.5;

/// Largest sideways shift that bends the history grid's straight valley steps into natural courses,
/// in cells of that grid and before noise (which rarely passes `0.5`).
const BEND_CELLS: f64 = 1.1;

/// Crust of the finer grid.
pub(super) struct FineCrust<'a> {
    /// Height of the crust before mountains and erosion (`m`).
    pub(super) base: &'a Grid<f32>,
    pub(super) samples: &'a [CrustSample],
}

impl TectonicWorld {
    /// Doubles the resolution of `coarse`, whose resampled terrain is `target`.
    ///
    /// New valleys are carved by the same rivers as before. After every round the finer surface is
    /// shifted smoothly so that its average over each coarse cell stays put, as ongoing uplift
    /// would do; what remains is only relief the coarser grid could not hold.
    ///
    /// `round_done` receives the share of the work that each part finished and may stop the build.
    pub(super) fn refine(
        &self,
        coarse: &Grid<f32>,
        target: Vec<f64>,
        crust: &FineCrust<'_>,
        sea_level_m: f64,
        mut round_done: impl FnMut(f64) -> Result<(), EngineError>,
    ) -> Result<Grid<f32>, EngineError> {
        let fine_base = crust.base;
        let (w, h) = (fine_base.width(), fine_base.height());
        let kept = Grid::from_vec(w, h, target.iter().map(|&e| to_f32(e)).collect())?
            .downsample_area_weighted(coarse.width(), coarse.height())?;
        let mut fine = self.roughen(target, &local_relief(coarse, 0.0)?);

        let mut rivers = Rivers::new(
            fine_base,
            crust.samples,
            VALLEY_CELLS * fine_base.dy_m(),
            self.layout.params.detail_seed,
            |i| self.globe.apply_inverse(cell_center(i, w, h)),
        );
        let step = ErosionStep {
            // The large drowned valleys come from the coarser grid.
            sea_level_m,
            duration_myr: ROUND_MYR,
            deposit: false,
        };
        let coarse_cells = SphericalD8Geometry::from_grid(coarse);
        round_done(SETUP_SHARE)?;
        let before = rivers.geom().merge(&fine);
        let mut cells = before.clone();
        for _ in 0..ROUNDS {
            rivers.erode_cells(&mut cells, &step);
            restore_means(&mut cells, rivers.geom(), &kept, &coarse_cells, sea_level_m)?;
            round_done((1.0 - SETUP_SHARE) / f64::from(ROUNDS))?;
        }
        for (cell, before) in cells.iter_mut().zip(&before) {
            *cell -= before;
        }
        let geom = rivers.geom();
        fine.par_iter_mut()
            .enumerate()
            .for_each(|(i, e)| *e += geom.interpolate(&cells, i));
        Grid::from_vec(w, h, fine.into_iter().map(to_f32).collect())
    }

    /// Resamples the coarse grid's terrain and adds the detail of the finer crust, as far as the
    /// history left the crust's own relief standing: worn and buried ground stays level. Valleys are
    /// moved sideways by up to about half of [`BEND_CELLS`].
    pub(super) fn bend_courses(
        &self,
        coarse: &Grid<f32>,
        coarse_base: &Grid<f32>,
        fine_base: &Grid<f32>,
    ) -> Result<Vec<f64>, EngineError> {
        let (w, h) = (fine_base.width(), fine_base.height());
        let coarse_cell_rad = std::f64::consts::PI / coarse.height() as f64;
        let bends = [0x6265_6e64, 0x7475_726e].map(|stream| Fractal {
            noise: SphericalNoise::new(self.layout.params.detail_seed.wrapping_add(stream)),
            wavelength_rad: 5.0 * coarse_cell_rad,
            gain: 0.6,
        });
        let now = local_relief(coarse, f32::NEG_INFINITY)?;
        let own = local_relief(coarse_base, f32::NEG_INFINITY)?;
        let standing = Grid::from_par_fn(coarse.width(), coarse.height(), |x, y| {
            let [now, own] = [&now, &own].map(|g| f64::from(*g.get(x, y)) + LEVEL_GROUND_M);
            to_f32((now / own).min(1.0))
        })?;
        Ok((0..w * h)
            .into_par_iter()
            .map(|i| {
                let center = cell_center(i, w, h);
                let p = self.globe.apply_inverse(center);
                let [north, east] = bends
                    .map(|f| BEND_CELLS * coarse_cell_rad * f.sample(p, 0, 3, coarse_cell_rad));
                let lat = lat_deg_for_row(i / w, h);
                let lon = lon_deg_for_col(i % w, w);
                // Near a pole a sideways step spans many degrees of longitude.
                let across = east / lat.to_radians().cos().max(coarse_cell_rad);
                let shifted = coarse.sample_bicubic(
                    (lat + north.to_degrees()).clamp(-90.0, 90.0),
                    lon + across.to_degrees(),
                );
                let crust_detail = fine_base.as_slice()[i] - coarse_base.sample_bicubic(lat, lon);
                f64::from(shifted)
                    + f64::from(standing.sample_bilinear(lat, lon)) * f64::from(crust_detail)
            })
            .collect())
    }

    /// Adds the unevenness that new valleys start from, in proportion to the surrounding relief.
    fn roughen(&self, mut fine: Vec<f64>, relief: &Grid<f32>) -> Vec<f64> {
        let (w, h) = (2 * relief.width(), 2 * relief.height());
        let cell_rad = std::f64::consts::PI / h as f64;
        let roughness = Fractal {
            noise: SphericalNoise::new(self.layout.params.detail_seed.wrapping_add(0x726f_7567)),
            wavelength_rad: 8.0 * cell_rad,
            gain: 0.6,
        };
        fine.par_iter_mut().enumerate().for_each(|(i, e)| {
            let p = self.globe.apply_inverse(cell_center(i, w, h));
            let (lat, lon) = (lat_deg_for_row(i / w, h), lon_deg_for_col(i % w, w));
            *e += ROUGHNESS
                * roughness.sample(p, 0, 3, 2.0 * cell_rad)
                * f64::from(relief.sample_bilinear(lat, lon));
        });
        fine
    }
}

/// Difference between the highest and lowest cell around each cell (`m`). Ground below `floor_m`
/// counts as level.
fn local_relief(grid: &Grid<f32>, floor_m: f32) -> Result<Grid<f32>, EngineError> {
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

/// Shifts land in `fine` smoothly until its average over every coarse cell matches `coarse`. Cells
/// that straddle a shore are left alone.
///
/// Both levels work on merged cells near the poles, as rivers do.
fn restore_means(
    fine: &mut [f64],
    fine_cells: &SphericalD8Geometry,
    coarse: &Grid<f32>,
    coarse_cells: &SphericalD8Geometry,
    sea_level_m: f64,
) -> Result<(), EngineError> {
    /// Smooth shifts overlap neighbouring cells, so a second pass is needed.
    const PASSES: u32 = 2;
    let (w, h) = (2 * coarse.width(), 2 * coarse.height());
    for _ in 0..PASSES {
        let error = Grid::from_par_fn(coarse.width(), coarse.height(), |x, y| {
            let cells = [0, 1, 2, 3]
                .map(|k| fine[fine_cells.cell_at((2 * y + k / 2) * w + 2 * x + k % 2).0]);
            if cells.iter().any(|&e| e < sea_level_m) {
                return 0.0;
            }
            *coarse.get(x, y) - to_f32(0.25 * cells.iter().sum::<f64>())
        })?;
        let merged = coarse_cells.merge(error.as_slice());
        let error = Grid::from_par_fn(coarse.width(), coarse.height(), |x, y| {
            to_f32(coarse_cells.interpolate(&merged, y * coarse.width() + x))
        })?;
        let shift: Vec<f32> = (0..w * h)
            .into_par_iter()
            .map(|i| error.sample_bilinear(lat_deg_for_row(i / w, h), lon_deg_for_col(i % w, w)))
            .collect();
        for (e, shift) in fine.iter_mut().zip(fine_cells.merge(&shift)) {
            if *e >= sea_level_m {
                *e += shift;
            }
        }
    }
    Ok(())
}
