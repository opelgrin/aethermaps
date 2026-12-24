//! Symmetric, spherically volume-conserving parallel thermal talus-creep solver.

use rayon::prelude::*;

use crate::d8::d8_neighbor;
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
    let (w, h) = (geom.w, geom.h);

    eff_m
        .par_chunks_exact_mut(w)
        .enumerate()
        .for_each(|(y, dst_row)| {
            let area_i = geom.row_area_m2[y];
            let inv_area_i = 1.0 / area_i;
            let dists = &geom.row_d8_dist[y];
            let row_off = y * w;

            for (x, dst_cell) in dst_row.iter_mut().enumerate().take(w) {
                let idx = row_off + x;
                let h_i = src[idx];
                if protect_ocean && h_i < 0.0 {
                    *dst_cell = h_i;
                    continue;
                }

                let mut net_vol_m3 = 0.0_f64;
                for (dir, &dist_m) in dists.iter().enumerate() {
                    let Some((nx, ny)) = d8_neighbor(x, y, dir, w, h) else {
                        continue;
                    };
                    let n_idx = ny * w + nx;
                    let h_n = src[n_idx];
                    if protect_ocean && h_n < 0.0 {
                        continue;
                    }

                    // Use exact symmetric pair distance (average of row `y` and row `ny` edge
                    // lengths, which is identical for N/S/E/W and diagonal neighbors!).
                    let opp_dir = (dir + 4) & 7;
                    let pair_dist_m = f64::midpoint(dist_m, geom.row_d8_dist[ny][opp_dir]);
                    let thresh_m = talus_tan * pair_dist_m;
                    let dh = f64::from(h_i) - f64::from(h_n);
                    let pair_area = area_i.min(geom.row_area_m2[ny]);

                    if dh > thresh_m {
                        net_vol_m3 -= coeff * (dh - thresh_m) * pair_area;
                    } else if -dh > thresh_m {
                        net_vol_m3 += coeff * (-dh - thresh_m) * pair_area;
                    }
                }

                *dst_cell = h_i + to_f32(net_vol_m3 * inv_area_i);
            }
        });
}
