//! Adds the detail a finer grid can show without changing the world it shows.

use rayon::prelude::*;

use crate::erosion::{
    Coasts, ErosionStep, SphericalD8Geometry, WAVE_CUT_M, local_relief, standing_relief,
};
use crate::error::EngineError;
use crate::grid::{Grid, lat_deg_for_row, lon_deg_for_col, to_f32};
use crate::noise::SphericalNoise;

use super::super::provinces::CrustSample;
use super::super::random::{Fractal, salts};
use super::super::{GridCoords, TectonicWorld};

/// Rounds of carving.
const ROUNDS: u32 = 8;
/// Share of the refinement's run time that passes before the first round.
const SETUP_SHARE: f64 = 0.1;
/// Duration of one round (`Myr`). Small valleys adjust quickly, so little time is needed.
const ROUND_MYR: f64 = 0.4;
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

        // The history already built the floodplains.
        let mut rivers = self.rivers(
            fine_base,
            crust.samples,
            VALLEY_CELLS * fine_base.dy_m(),
            0.0,
        );
        let coasts = Coasts::new(rivers.geom(), WAVE_CUT_M, None);
        let step = ErosionStep {
            // The large drowned valleys come from the coarser grid.
            sea_level_m,
            duration_myr: ROUND_MYR,
        };
        let coarse_cells = SphericalD8Geometry::from_grid(coarse);
        round_done(SETUP_SHARE)?;
        let before = rivers.geom().merge(&fine);
        let mut cells = before.clone();
        let mut scratch = RestoreScratch::new(coarse.width(), coarse.height(), w, h)?;
        for _ in 0..ROUNDS {
            rivers.erode_cells(&mut cells, &coasts, &step);
            restore_means(
                &mut cells,
                rivers.geom(),
                &kept,
                &coarse_cells,
                sea_level_m,
                &mut scratch,
            );
            round_done((1.0 - SETUP_SHARE) / f64::from(ROUNDS))?;
        }
        let geom = rivers.geom();
        fine.par_iter_mut()
            .zip(geom.delta_to_raster(&before, &cells))
            .for_each(|(e, delta)| *e += delta);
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
        let coarse_cell_rad = coarse.dlat_rad();
        let bends = [salts::COURSE_BEND_NORTH, salts::COURSE_BEND_EAST].map(|stream| Fractal {
            noise: SphericalNoise::new(self.layout.params.detail_seed.wrapping_add(stream)),
            wavelength_rad: 5.0 * coarse_cell_rad,
            gain: 0.6,
        });
        let standing = standing_relief(coarse, coarse_base, f32::NEG_INFINITY)?;
        let coords = GridCoords::new(w, h);
        Ok(fine_base
            .as_slice()
            .par_chunks_exact(w)
            .enumerate()
            .flat_map_iter(|(y, fine_row)| {
                let coords = &coords;
                let standing = &standing;
                let cos_lat = coords.cos_lat(y).max(coarse_cell_rad);
                fine_row.iter().enumerate().map(move |(x, &fine_elev)| {
                    let p = self.globe.apply_inverse(coords.unit_vec(x, y));
                    let [north, east] = bends
                        .map(|f| BEND_CELLS * coarse_cell_rad * f.sample(p, 0, 3, coarse_cell_rad));
                    let (lat, lon) = coords.lat_lon_deg(x, y);
                    // Near a pole a sideways step spans many degrees of longitude.
                    let across = east / cos_lat;
                    let shifted = coarse.sample_bicubic(
                        (lat + north.to_degrees()).clamp(-90.0, 90.0),
                        lon + across.to_degrees(),
                    );
                    let crust_detail = fine_elev - coarse_base.sample_bicubic(lat, lon);
                    f64::from(shifted)
                        + f64::from(standing.sample_bilinear(lat, lon)) * f64::from(crust_detail)
                })
            })
            .collect())
    }

    /// Adds the unevenness that new valleys start from, in proportion to the surrounding relief.
    fn roughen(&self, mut fine: Vec<f64>, relief: &Grid<f32>) -> Vec<f64> {
        let (w, h) = (2 * relief.width(), 2 * relief.height());
        let cell_rad = std::f64::consts::PI / h as f64;
        let coords = GridCoords::new(w, h);
        let roughness = Fractal {
            noise: SphericalNoise::new(
                self.layout
                    .params
                    .detail_seed
                    .wrapping_add(salts::VALLEY_ROUGHNESS),
            ),
            wavelength_rad: 8.0 * cell_rad,
            gain: 0.6,
        };
        fine.par_chunks_exact_mut(w)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, e) in row.iter_mut().enumerate() {
                    let p = self.globe.apply_inverse(coords.unit_vec(x, y));
                    let (lat, lon) = coords.lat_lon_deg(x, y);
                    *e += ROUGHNESS
                        * roughness.sample(p, 0, 3, 2.0 * cell_rad)
                        * f64::from(relief.sample_bilinear(lat, lon));
                }
            });
        fine
    }
}

/// Reusable buffers for [`restore_means`] across refinement rounds and passes.
struct RestoreScratch {
    error: Grid<f32>,
    merged_error: Vec<f64>,
    shift_raster: Vec<f32>,
    shift_merged: Vec<f64>,
}

impl RestoreScratch {
    fn new(cw: usize, ch: usize, fw: usize, fh: usize) -> Result<Self, EngineError> {
        Ok(Self {
            error: Grid::new(cw, ch, 0.0_f32)?,
            merged_error: Vec::new(),
            shift_raster: vec![0.0_f32; fw * fh],
            shift_merged: Vec::new(),
        })
    }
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
    scratch: &mut RestoreScratch,
) {
    /// Smooth shifts overlap neighbouring cells, so a second pass is needed.
    const PASSES: u32 = 2;
    let (cw, w, h) = (coarse.width(), 2 * coarse.width(), 2 * coarse.height());
    for _ in 0..PASSES {
        scratch
            .error
            .as_mut_slice()
            .par_chunks_exact_mut(cw)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, slot) in row.iter_mut().enumerate() {
                    let cells = [0, 1, 2, 3]
                        .map(|k| fine[fine_cells.cell_at((2 * y + k / 2) * w + 2 * x + k % 2).0]);
                    *slot = if cells.iter().any(|&e| e < sea_level_m) {
                        0.0
                    } else {
                        *coarse.get(x, y) - to_f32(0.25 * cells.iter().sum::<f64>())
                    };
                }
            });
        coarse_cells.merge_into(scratch.error.as_slice(), &mut scratch.merged_error);
        let merged = &scratch.merged_error;
        scratch
            .error
            .as_mut_slice()
            .par_iter_mut()
            .enumerate()
            .for_each(|(i, slot)| *slot = to_f32(coarse_cells.interpolate(merged, i)));
        let error = &scratch.error;
        scratch
            .shift_raster
            .par_chunks_exact_mut(w)
            .enumerate()
            .for_each(|(y, row)| {
                let lat = lat_deg_for_row(y, h);
                for (x, slot) in row.iter_mut().enumerate() {
                    *slot = error.sample_bilinear(lat, lon_deg_for_col(x, w));
                }
            });
        fine_cells.merge_into(&scratch.shift_raster, &mut scratch.shift_merged);
        fine.par_iter_mut()
            .zip(&scratch.shift_merged)
            .for_each(|(e, &shift)| {
                if *e >= sea_level_m {
                    *e += shift;
                }
            });
    }
}
