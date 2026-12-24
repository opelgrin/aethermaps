//! Symmetric, spherically volume-conserving parallel thermal talus-creep solver.

use rayon::prelude::*;

use crate::grid::to_f32;

use super::config::MAX_THERMAL_RATE;
use super::drainage::SphericalD8Geometry;

/// One iteration of thermal talus creep with a fixed physical diffusivity.
///
/// The share of the excess height exchanged with each neighbor is `creep_diffusivity_m2 / Δy²`, so
/// material spreads equally far on every grid. Fine grids split it into several passes to keep each
/// one within [`MAX_THERMAL_RATE`].
pub(super) fn step_thermal_talus(
    eff_m: &mut [f32],
    geom: &SphericalD8Geometry,
    talus_tan: f64,
    creep_diffusivity_m2: f64,
    protect_ocean: bool,
    scratch_buf: &mut [f32],
) {
    let dy_m = geom.row_d8_dist[0][0];
    let rate = 8.0 * creep_diffusivity_m2 / (dy_m * dy_m);
    let mut passes = 1_u32;
    while rate / f64::from(passes) > MAX_THERMAL_RATE {
        passes += 1;
    }
    for _ in 0..passes {
        thermal_talus_pass(
            eff_m,
            geom,
            talus_tan,
            rate / f64::from(passes),
            protect_ocean,
            scratch_buf,
        );
    }
}

/// One symmetric, spherically volume-conserving parallel thermal talus-creep pass.
///
/// For every pair of adjacent cells `(a, b)` with physical slope exceeding `tan(talus_angle_deg)`,
/// moves excess volume `ΔV = (rate / 8) * excess_m * min(A_a, A_b)` from the higher cell to the
/// lower cell. Because every directed edge is symmetric, total spherical volume `Σ h_i A_i` is
/// conserved exactly (up to floating-point rounding) while running lock-free in parallel.
pub(crate) fn thermal_talus_pass(
    eff_m: &mut [f32],
    geom: &SphericalD8Geometry,
    talus_tan: f64,
    rate: f64,
    protect_ocean: bool,
    scratch_buf: &mut [f32],
) {
    scratch_buf.copy_from_slice(eff_m);
    let src: &[f32] = scratch_buf;
    let coeff = (rate.clamp(0.0, MAX_THERMAL_RATE)) / 8.0;

    eff_m
        .par_iter_mut()
        .enumerate()
        .for_each(|(idx, dst_cell)| {
            let h_i = src[idx];
            if protect_ocean && h_i < 0.0 {
                return;
            }
            let area_i = geom.cell_area_m2(idx);
            let mut net_vol_m3 = 0.0_f64;
            geom.for_each_neighbor(idx, |n_idx, dist_m| {
                let h_n = src[n_idx];
                if protect_ocean && h_n < 0.0 {
                    return;
                }
                let thresh_m = talus_tan * dist_m;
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
