//! Resolution-independent stream-power discharge: gathers D8 drainage over a fixed physical width.
//!
//! Raw D8 drainage is only grid-independent in a channel. On an unchannelled slope the flow stays
//! parallel, so each cell carries `upslope length × cell width` and stream-power incision (`∝ A^m`)
//! fades as cells shrink; the one-cell-wide strips also turn into parallel, grid-aligned gullies.
//! Averaging the discharge per unit width over a fixed window and multiplying by the window width
//! gives the same value on every grid in both limits: `upslope length × width` on a planar slope,
//! and the full upstream area in a channel narrower than the window.

use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use crate::grid::to_f32;

use super::config::NO_RECEIVER;
use super::drainage::{D8Geometry, DrainageNetwork};

/// Minimum cell count before splitting Rayon parallel loops across worker threads.
const PAR_MIN_CELLS: usize = 16_384;

/// Square averaging window centred on each raster cell, with reusable raster scratch buffers.
pub(super) struct FlowWindow {
    width_m: f64,
    /// Row offsets the window overlaps, with the covered fraction of each row (`0..=1`).
    row_coverage: Vec<(isize, f32)>,
    /// Zonal half-width of the window in cells, per row (at most half the parallel).
    row_half_cells: Vec<f64>,
    zonal_sums: Vec<f32>,
    land_area_m2: Vec<f32>,
    /// Compact `1 bit/cell` raster land mask from the last `land_area_m2` computation.
    land_mask: Vec<u64>,
    land_area_valid: bool,
    /// Spherical-only raster staging buffer (planar grids write directly into `out`).
    gathered_raster_m2: Vec<f32>,
}

impl FlowWindow {
    pub(super) fn new(geom: &D8Geometry, min_width_m: f64) -> Self {
        let dy_m = geom.dy_m();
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
        let raster_len = geom.w * geom.h;
        Self {
            width_m,
            row_coverage,
            row_half_cells,
            zonal_sums: vec![0.0_f32; raster_len],
            land_area_m2: vec![0.0_f32; raster_len],
            land_mask: vec![0_u64; raster_len.div_ceil(64)],
            land_area_valid: false,
            gathered_raster_m2: if geom.wraps {
                vec![0.0_f32; raster_len]
            } else {
                Vec::new()
            },
        }
    }

    /// Drainage area (`m²`) of every merged cell, gathered over a square land-only window centred
    /// on it, written directly into `out`.
    pub(super) fn gather_into(
        &mut self,
        geom: &D8Geometry,
        is_land: impl Fn(usize) -> bool + Sync,
        flow: &DrainageNetwork,
        out: &mut Vec<f32>,
    ) {
        let w = geom.w;
        let raster_len = geom.w * geom.h;
        let land_changed = self.refresh_land_mask(geom, &is_land, raster_len);
        if !self.land_area_valid || land_changed {
            sum_window(
                geom,
                &self.row_coverage,
                &self.row_half_cells,
                &mut self.zonal_sums,
                &mut self.land_area_m2,
                |idx| {
                    if is_land(geom.cell_at(idx).0) {
                        geom.row_area_m2[idx / w]
                    } else {
                        0.0
                    }
                },
            );
            self.land_area_valid = true;
        }
        let width_m = to_f32(self.width_m);
        if !geom.wraps {
            // Planar grids have `1:1` raster-to-cell mapping (`merged == 1`), so gather directly
            // into `out` without allocating or copying a staging buffer.
            out.resize(raster_len, 0.0);
            sum_window(
                geom,
                &self.row_coverage,
                &self.row_half_cells,
                &mut self.zonal_sums,
                out,
                |idx| {
                    if flow.receiver[idx] == NO_RECEIVER {
                        0.0
                    } else {
                        f64::from(flow.drainage_m2[idx]) * f64::from(flow.receiver_dist_m[idx])
                    }
                },
            );
            normalize_by_land(out, &self.land_area_m2, width_m);
            return;
        }
        // The window works on the raster, over which a merged cell spreads its flow evenly.
        sum_window(
            geom,
            &self.row_coverage,
            &self.row_half_cells,
            &mut self.zonal_sums,
            &mut self.gathered_raster_m2,
            |idx| {
                let (cell, merged) = geom.cell_at(idx);
                if flow.receiver[cell] == NO_RECEIVER {
                    0.0
                } else {
                    f64::from(flow.drainage_m2[cell]) * f64::from(flow.receiver_dist_m[cell])
                        / merged as f64
                }
            },
        );
        normalize_by_land(&mut self.gathered_raster_m2, &self.land_area_m2, width_m);
        geom.merge_into_f32(&self.gathered_raster_m2, out);
    }

    /// Updates `self.land_mask` from `is_land` and returns whether any cell changed status.
    fn refresh_land_mask(
        &mut self,
        geom: &D8Geometry,
        is_land: &(impl Fn(usize) -> bool + Sync),
        raster_len: usize,
    ) -> bool {
        let changed = AtomicBool::new(false);
        self.land_mask
            .par_iter_mut()
            .with_min_len(PAR_MIN_CELLS / 64)
            .enumerate()
            .for_each(|(word_idx, slot)| {
                let base = word_idx * 64;
                let end = (base + 64).min(raster_len);
                let mut word = 0_u64;
                if geom.wraps {
                    for idx in base..end {
                        if is_land(geom.cell_at(idx).0) {
                            word |= 1_u64 << (idx - base);
                        }
                    }
                } else {
                    for idx in base..end {
                        if is_land(idx) {
                            word |= 1_u64 << (idx - base);
                        }
                    }
                }
                if *slot != word {
                    *slot = word;
                    changed.store(true, Ordering::Relaxed);
                }
            });
        changed.into_inner()
    }
}

fn normalize_by_land(gathered: &mut [f32], land_area_m2: &[f32], width_m: f32) {
    gathered
        .par_iter_mut()
        .zip(land_area_m2)
        .with_min_len(PAR_MIN_CELLS)
        .for_each(|(sum, &land_m2)| {
            *sum = if land_m2 > 0.0 {
                width_m * (*sum / land_m2)
            } else {
                0.0
            };
        });
}

/// Sums `value(idx)` over the window around every raster cell into `out`, counting partly covered
/// cells by their covered fraction. Wraps in longitude around the globe and stops at open edges and
/// the poles.
fn sum_window(
    geom: &D8Geometry,
    row_coverage: &[(isize, f32)],
    row_half_cells: &[f64],
    zonal_sums: &mut [f32],
    out: &mut [f32],
    value: impl Fn(usize) -> f64 + Sync,
) {
    let (w, h) = (geom.w, geom.h);
    let min_rows = PAR_MIN_CELLS.div_ceil(w.max(1));
    zonal_sums
        .par_chunks_exact_mut(w)
        .with_min_len(min_rows)
        .enumerate()
        .for_each_init(
            || vec![0.0_f64; w + 1],
            |prefix, (y, row)| {
                prefix[0] = 0.0;
                for x in 0..w {
                    prefix[x + 1] = prefix[x] + value(y * w + x);
                }
                let half = row_half_cells[y];
                for (x, sum) in row.iter_mut().enumerate() {
                    let center = x as f64 + 0.5;
                    let (west, east) = (center - half, center + half);
                    *sum = to_f32(if geom.wraps {
                        wrapped_prefix(prefix, east) - wrapped_prefix(prefix, west)
                    } else {
                        let edge = w as f64;
                        wrapped_prefix(prefix, east.min(edge))
                            - wrapped_prefix(prefix, west.max(0.0))
                    });
                }
            },
        );

    out.par_chunks_exact_mut(w)
        .with_min_len(min_rows)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flow_window_land_area_cache_reuses_and_invalidates_on_single_cell_flip() {
        let (w, h, cell_m) = (32, 24, 250.0);
        let geom = D8Geometry::planar(w, h, cell_m);
        let n = geom.cell_count();
        let mut elev: Vec<f32> = (0..n)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if x < 4 {
                    -10.0
                } else {
                    (x as f32) * 3.0 + (y as f32) * 0.5
                }
            })
            .collect();
        let rain = vec![1.0_f32; n];
        let mut flow = DrainageNetwork::new(n);
        flow.route(&elev, &geom, &rain);

        let mut cached = FlowWindow::new(&geom, 1.5 * cell_m);
        let mut out_first = Vec::new();
        cached.gather_into(&geom, |i| elev[i] >= 0.0, &flow, &mut out_first);

        // Repeat with unchanged land mask: cached land_area_m2 must match bit-for-bit.
        let mut out_second = Vec::new();
        cached.gather_into(&geom, |i| elev[i] >= 0.0, &flow, &mut out_second);
        assert_eq!(out_first, out_second);

        // Flip a single coastal cell from land to sea and verify exact invalidation.
        let flip_idx = 12 * w + 4;
        elev[flip_idx] = -1.0;
        flow.route(&elev, &geom, &rain);

        let mut out_cached_flipped = Vec::new();
        cached.gather_into(&geom, |i| elev[i] >= 0.0, &flow, &mut out_cached_flipped);

        let mut fresh = FlowWindow::new(&geom, 1.5 * cell_m);
        let mut out_fresh_flipped = Vec::new();
        fresh.gather_into(&geom, |i| elev[i] >= 0.0, &flow, &mut out_fresh_flipped);

        assert_eq!(out_cached_flipped, out_fresh_flipped);
        assert_ne!(out_cached_flipped, out_first);
    }
}
