//! Symmetric, spherically volume-conserving parallel thermal talus-creep solver.

use rayon::prelude::*;

use crate::grid::to_f32;
use crate::math::PAR_MIN_CELLS;

use super::config::MAX_THERMAL_RATE;
use super::drainage::D8Geometry;

/// How ground that stands too steeply moves downhill.
#[derive(Debug, Clone, Copy)]
pub(super) struct Talus {
    /// Steepest slope that holds (`m/m`).
    pub(super) slope: f64,
    /// Share of the excess height exchanged per pass, at most [`MAX_THERMAL_RATE`].
    pub(super) rate: f64,
    pub(super) passes: u32,
    /// Whether ground below sea level stays as it is.
    pub(super) protect_ocean: bool,
}

/// Reusable `f32` scratch buffers for [`Talus::relax_with`].
#[derive(Debug, Default)]
pub(super) struct TalusScratch {
    after: Vec<f32>,
    previous: Vec<f32>,
}

impl Talus {
    /// One iteration of creep with a fixed physical diffusivity.
    ///
    /// The share of the excess height exchanged with each neighbor is `creep_diffusivity_m2 / Δy²`,
    /// so material spreads equally far on every grid. Fine grids split it into several passes to
    /// keep each one within [`MAX_THERMAL_RATE`].
    pub(super) fn creep(
        geom: &D8Geometry,
        slope: f64,
        creep_diffusivity_m2: f64,
        protect_ocean: bool,
    ) -> Self {
        let dy_m = geom.dy_m();
        let rate = 8.0 * creep_diffusivity_m2 / (dy_m * dy_m);
        let mut passes = 1_u32;
        while rate / f64::from(passes) > MAX_THERMAL_RATE {
            passes += 1;
        }
        Self {
            slope,
            rate: rate / f64::from(passes),
            passes,
            protect_ocean,
        }
    }

    /// Moves material downhill in `elevation_m`, given per merged cell, reusing `scratch` buffers.
    pub(super) fn relax_with(
        &self,
        elevation_m: &mut [f64],
        sea_level_m: f64,
        geom: &D8Geometry,
        scratch: &mut TalusScratch,
    ) {
        let n = elevation_m.len();
        scratch.after.resize(n, 0.0);
        scratch.previous.resize(n, 0.0);
        scratch
            .after
            .par_iter_mut()
            .zip(&*elevation_m)
            .with_min_len(PAR_MIN_CELLS)
            .for_each(|(dst, &e)| *dst = to_f32(e - sea_level_m));
        for _ in 0..self.passes {
            std::mem::swap(&mut scratch.previous, &mut scratch.after);
            self.pass(&scratch.previous, &mut scratch.after, geom);
        }
        elevation_m
            .par_iter_mut()
            .zip(&scratch.after)
            .with_min_len(PAR_MIN_CELLS)
            .for_each(|(e, &after)| {
                let before = to_f32(*e - sea_level_m);
                *e += f64::from(after - before);
            });
    }

    /// One symmetric, spherically volume-conserving parallel pass from `src` to `dst`.
    ///
    /// For every pair of adjacent cells `(a, b)` whose slope exceeds the steepest one that holds,
    /// moves excess volume `ΔV = (rate / 8) * excess_m * min(A_a, A_b)` from the higher cell to the
    /// lower cell. Because every directed edge is symmetric, total spherical volume `Σ h_i A_i` is
    /// conserved exactly (up to floating-point rounding) while running lock-free in parallel.
    fn pass(&self, src: &[f32], dst: &mut [f32], geom: &D8Geometry) {
        if !geom.wraps {
            self.pass_planar(src, dst, geom);
            return;
        }
        let coeff = self.rate / 8.0;
        dst.par_iter_mut()
            .with_min_len(PAR_MIN_CELLS)
            .enumerate()
            .for_each(|(idx, dst_cell)| {
                let h_i = src[idx];
                if self.protect_ocean && h_i < 0.0 {
                    *dst_cell = h_i;
                    return;
                }
                let area_i = geom.cell_area_m2(idx);
                let mut net_vol_m3 = 0.0_f64;
                geom.for_each_neighbor(idx, |n_idx, dist_m| {
                    let h_n = src[n_idx];
                    if self.protect_ocean && h_n < 0.0 {
                        return;
                    }
                    let thresh_m = self.slope * dist_m;
                    let dh = f64::from(h_i) - f64::from(h_n);
                    let pair_area = area_i.min(geom.cell_area_m2(n_idx));
                    if dh > thresh_m {
                        net_vol_m3 -= coeff * (dh - thresh_m) * pair_area;
                    } else if -dh > thresh_m {
                        net_vol_m3 += coeff * (-dh - thresh_m) * pair_area;
                    }
                });
                *dst_cell = h_i + to_f32(net_vol_m3 * (1.0 / area_i));
            });
    }

    /// Planar fast path where all cells have equal area and uniform cardinal/diagonal distances.
    fn pass_planar(&self, src: &[f32], dst: &mut [f32], geom: &D8Geometry) {
        let (w, h) = (geom.w, geom.h);
        let card_m = geom.dy_m();
        let card_thresh = self.slope * card_m;
        let diag_thresh = self.slope * card_m.hypot(card_m);

        dst.par_chunks_exact_mut(w)
            .with_min_len(PAR_MIN_CELLS.div_ceil(w.max(1)))
            .enumerate()
            .for_each(|(y, dst_row)| {
                let row = y * w;
                if y > 0 && y + 1 < h {
                    let row_n = row - w;
                    let row_s = row + w;
                    for (x, dst_cell) in dst_row.iter_mut().enumerate().take(w - 1).skip(1) {
                        let h_i = src[row + x];
                        if self.protect_ocean && h_i < 0.0 {
                            *dst_cell = h_i;
                            continue;
                        }
                        let hi = f64::from(h_i);
                        let net = self.planar_flux_m(hi, src[row_n + x], card_thresh)
                            + self.planar_flux_m(hi, src[row_n + x + 1], diag_thresh)
                            + self.planar_flux_m(hi, src[row + x + 1], card_thresh)
                            + self.planar_flux_m(hi, src[row_s + x + 1], diag_thresh)
                            + self.planar_flux_m(hi, src[row_s + x], card_thresh)
                            + self.planar_flux_m(hi, src[row_s + x - 1], diag_thresh)
                            + self.planar_flux_m(hi, src[row + x - 1], card_thresh)
                            + self.planar_flux_m(hi, src[row_n + x - 1], diag_thresh);
                        *dst_cell = h_i + to_f32(net);
                    }
                    for x in [0, w - 1] {
                        let idx = row + x;
                        dst_row[x] = self.planar_edge_cell(src, idx, geom);
                    }
                } else {
                    for (x, dst_cell) in dst_row.iter_mut().enumerate() {
                        *dst_cell = self.planar_edge_cell(src, row + x, geom);
                    }
                }
            });
    }

    /// Height (`m`) that a cell at `h_i` gains from a neighbour of equal area at `h_n`, beyond a
    /// height difference of `thresh_m`.
    #[inline]
    fn planar_flux_m(&self, h_i: f64, h_n: f32, thresh_m: f64) -> f64 {
        if self.protect_ocean && h_n < 0.0 {
            return 0.0;
        }
        let coeff = self.rate / 8.0;
        let dh = h_i - f64::from(h_n);
        if dh > thresh_m {
            -coeff * (dh - thresh_m)
        } else if -dh > thresh_m {
            coeff * (-dh - thresh_m)
        } else {
            0.0
        }
    }

    fn planar_edge_cell(&self, src: &[f32], idx: usize, geom: &D8Geometry) -> f32 {
        let h_i = src[idx];
        if self.protect_ocean && h_i < 0.0 {
            return h_i;
        }
        let mut net_m = 0.0_f64;
        geom.for_each_neighbor(idx, |n, dist_m| {
            net_m += self.planar_flux_m(f64::from(h_i), src[n], self.slope * dist_m);
        });
        h_i + to_f32(net_m)
    }
}
