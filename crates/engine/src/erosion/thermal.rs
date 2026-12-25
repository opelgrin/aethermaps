//! Symmetric, spherically volume-conserving parallel thermal talus-creep solver.

use rayon::prelude::*;

use crate::grid::to_f32;

use super::config::MAX_THERMAL_RATE;
use super::drainage::SphericalD8Geometry;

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
    before: Vec<f32>,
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
        geom: &SphericalD8Geometry,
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
        geom: &SphericalD8Geometry,
        scratch: &mut TalusScratch,
    ) {
        let n = elevation_m.len();
        scratch.before.resize(n, 0.0);
        scratch.after.resize(n, 0.0);
        scratch.previous.resize(n, 0.0);
        scratch
            .before
            .par_iter_mut()
            .zip(&*elevation_m)
            .for_each(|(dst, &e)| *dst = to_f32(e - sea_level_m));
        scratch.after.copy_from_slice(&scratch.before);
        for _ in 0..self.passes {
            std::mem::swap(&mut scratch.previous, &mut scratch.after);
            self.pass(&scratch.previous, &mut scratch.after, geom);
        }
        elevation_m
            .par_iter_mut()
            .zip(&scratch.after)
            .zip(&scratch.before)
            .for_each(|((e, after), before)| *e += f64::from(after - before));
    }

    /// One symmetric, spherically volume-conserving parallel pass from `src` to `dst`.
    ///
    /// For every pair of adjacent cells `(a, b)` whose slope exceeds the steepest one that holds,
    /// moves excess volume `ΔV = (rate / 8) * excess_m * min(A_a, A_b)` from the higher cell to the
    /// lower cell. Because every directed edge is symmetric, total spherical volume `Σ h_i A_i` is
    /// conserved exactly (up to floating-point rounding) while running lock-free in parallel.
    fn pass(&self, src: &[f32], dst: &mut [f32], geom: &SphericalD8Geometry) {
        let coeff = self.rate / 8.0;
        dst.par_iter_mut().enumerate().for_each(|(idx, dst_cell)| {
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
}
