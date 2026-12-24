//! Resolution-independent stream-power discharge: gathers D8 drainage over a fixed physical width.
//!
//! Raw D8 drainage is only grid-independent in a channel. On an unchannelled slope the flow stays
//! parallel, so each cell carries `upslope length × cell width` and stream-power incision (`∝ A^m`)
//! fades as cells shrink; the one-cell-wide strips also turn into parallel, grid-aligned gullies.
//! Averaging the discharge per unit width over a fixed window and multiplying by the window width
//! gives the same value on every grid in both limits: `upslope length × width` on a planar slope,
//! and the full upstream area in a channel narrower than the window.

use rayon::prelude::*;

use crate::grid::to_f32;

use super::config::NO_RECEIVER;
use super::drainage::SphericalD8Geometry;

/// Square `width_m × width_m` land-only averaging window centred on each cell.
pub(crate) struct FlowWindow {
    width_m: f64,
    /// Row offsets the window overlaps, with the covered fraction of each row (`0..=1`).
    row_coverage: Vec<(isize, f32)>,
    /// Zonal half-width of the window in cells, per row (at most half the parallel).
    row_half_cells: Vec<f64>,
    /// Land area inside the window around each cell (`m²`).
    land_area_m2: Vec<f32>,
    /// Zonal window sums, reused between iterations.
    zonal_sums: Vec<f32>,
    /// Result per raster cell, reused between iterations.
    gathered_m2: Vec<f32>,
}

impl FlowWindow {
    /// Builds the window for `geom`; `is_land` selects the cells that carry discharge.
    ///
    /// The width is `min_width_m`, or one cell on grids too coarse to resolve it.
    pub(crate) fn new(
        geom: &SphericalD8Geometry,
        min_width_m: f64,
        is_land: impl Fn(usize) -> bool + Sync,
    ) -> Self {
        let dy_m = geom.row_d8_dist[0][0];
        let width_m = geom
            .row_d8_dist
            .iter()
            .fold(min_width_m.max(dy_m), |acc, dists| acc.max(dists[2]));

        let half_rows = 0.5 * width_m / dy_m;
        let mut row_coverage = vec![(0_isize, to_f32((2.0 * half_rows).min(1.0)))];
        for offset in 1..geom.h.cast_signed() {
            let covered = (half_rows - (offset as f64 - 0.5)).min(1.0);
            if covered <= 0.0 {
                break;
            }
            row_coverage.extend([(-offset, to_f32(covered)), (offset, to_f32(covered))]);
        }

        let max_half_cells = 0.5 * geom.w as f64;
        let row_half_cells = geom
            .row_d8_dist
            .iter()
            .map(|dists| (0.5 * width_m / dists[2]).min(max_half_cells))
            .collect();

        let mut window = Self {
            width_m,
            row_coverage,
            row_half_cells,
            land_area_m2: Vec::new(),
            zonal_sums: vec![0.0; geom.w * geom.h],
            gathered_m2: vec![0.0; geom.w * geom.h],
        };
        let mut land_area_m2 = vec![0.0; geom.w * geom.h];
        window.sum_into(geom, &mut land_area_m2, |idx| {
            if is_land(geom.cell_at(idx).0) {
                geom.row_area_m2[idx / geom.w]
            } else {
                0.0
            }
        });
        window.land_area_m2 = land_area_m2;
        window
    }

    /// Writes the drainage area (`m²`) gathered over the window width into `gathered_m2`.
    ///
    /// A D8 step of length `d` crosses a cell along a strip of width `cell area / d`, so discharge
    /// per unit width times cell area is `drainage × d`.
    pub(crate) fn gather(
        &mut self,
        geom: &SphericalD8Geometry,
        drainage_m2: &[f32],
        receiver: &[u32],
        receiver_dist_m: &[f32],
        gathered_m2: &mut [f32],
    ) {
        // The window works on the raster, over which a merged cell spreads its flow evenly.
        let mut gathered = std::mem::take(&mut self.gathered_m2);
        self.sum_into(geom, &mut gathered, |idx| {
            let (cell, merged) = geom.cell_at(idx);
            if receiver[cell] == NO_RECEIVER {
                0.0
            } else {
                f64::from(drainage_m2[cell]) * f64::from(receiver_dist_m[cell]) / merged as f64
            }
        });
        let width_m = to_f32(self.width_m);
        gathered
            .par_iter_mut()
            .zip(&self.land_area_m2)
            .for_each(|(sum, &land_m2)| {
                *sum = if land_m2 > 0.0 {
                    width_m * (*sum / land_m2)
                } else {
                    0.0
                };
            });
        for (out, mean) in gathered_m2.iter_mut().zip(geom.merge(&gathered)) {
            *out = to_f32(mean);
        }
        self.gathered_m2 = gathered;
    }

    /// Sums `value(idx)` over the window around every cell, counting partly covered cells by their
    /// covered fraction. Wraps in longitude and stops at the poles.
    fn sum_into(
        &mut self,
        geom: &SphericalD8Geometry,
        out: &mut [f32],
        value: impl Fn(usize) -> f64 + Sync,
    ) {
        let (w, h) = (geom.w, geom.h);
        let row_half_cells = &self.row_half_cells;
        self.zonal_sums
            .par_chunks_exact_mut(w)
            .enumerate()
            .for_each_init(
                || vec![0.0_f64; w + 1],
                |prefix, (y, row)| {
                    for x in 0..w {
                        prefix[x + 1] = prefix[x] + value(y * w + x);
                    }
                    let half = row_half_cells[y];
                    for (x, sum) in row.iter_mut().enumerate() {
                        let center = x as f64 + 0.5;
                        *sum = to_f32(
                            wrapped_prefix(prefix, center + half)
                                - wrapped_prefix(prefix, center - half),
                        );
                    }
                },
            );

        let zonal_sums = &self.zonal_sums;
        let row_coverage = &self.row_coverage;
        out.par_chunks_exact_mut(w)
            .enumerate()
            .for_each(|(y, row)| {
                row.fill(0.0);
                for &(offset, covered) in row_coverage {
                    let Some(ny) = y.checked_add_signed(offset).filter(|&ny| ny < h) else {
                        continue;
                    };
                    for (sum, &zonal) in row.iter_mut().zip(&zonal_sums[ny * w..(ny + 1) * w]) {
                        *sum += covered * zonal;
                    }
                }
            });
    }
}

/// Integral of a periodic row from `x = 0` to the fractional cell edge `pos` (within one turn of
/// the row), given its prefix sums.
#[inline]
fn wrapped_prefix(prefix: &[f64], pos: f64) -> f64 {
    let w = prefix.len() - 1;
    let width = w as f64;
    let (turn_total, local) = if pos < 0.0 {
        (-prefix[w], pos + width)
    } else if pos >= width {
        (prefix[w], pos - width)
    } else {
        (0.0, pos)
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "`local` is within `0.0..=width`"
    )]
    let cell = (local as usize).min(w - 1);
    turn_total + prefix[cell] + (prefix[cell + 1] - prefix[cell]) * (local - cell as f64)
}
