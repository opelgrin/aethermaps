//! Drainage routing shared by every fluvial solver: depression filling, D8 receivers, an
//! upstream-to-downstream order, and drainage area.

use rayon::prelude::*;

use crate::d8::{FloodQueue, d8_neighbor, precompute_row_d8_distances};
use crate::grid::{Grid, to_f32};
use crate::math::cell_u32;

use super::config::NO_RECEIVER;

/// Precomputed spherical row geometry shared by fluvial and thermal erosion steps.
pub(crate) struct SphericalD8Geometry {
    pub(crate) w: usize,
    pub(crate) h: usize,
    pub(crate) row_d8_dist: Vec<[f64; 8]>,
    pub(crate) row_area_m2: Vec<f64>,
}

impl SphericalD8Geometry {
    pub(crate) fn from_grid(grid: &Grid<f32>) -> Self {
        let (w, h) = (grid.width(), grid.height());
        let row_d8_dist = precompute_row_d8_distances(grid);
        let row_area_m2 = (0..h).map(|y| grid.cell_area_m2(y)).collect();
        Self {
            w,
            h,
            row_d8_dist,
            row_area_m2,
        }
    }
}

/// Drainage network of one surface; buffers are reused between iterations.
pub(crate) struct DrainageNetwork {
    /// Surface with depressions filled to their spill level (`m`).
    pub(crate) filled_elev: Vec<f32>,
    flood_rank: Vec<u32>,
    visited: Vec<u8>,
    /// Downstream neighbor of each cell, or [`NO_RECEIVER`].
    pub(crate) receiver: Vec<u32>,
    /// Distance to the receiver (`m`).
    pub(crate) receiver_dist_m: Vec<f32>,
    donor_count: Vec<u8>,
    /// Cells with a receiver, upstream before downstream.
    pub(crate) order: Vec<u32>,
    /// Rainfall-weighted upstream area including the cell itself (`m²`).
    pub(crate) drainage_m2: Vec<f32>,
}

impl DrainageNetwork {
    pub(crate) fn new(n: usize) -> Self {
        Self {
            filled_elev: vec![0.0; n],
            flood_rank: vec![0; n],
            visited: vec![0; n],
            receiver: vec![NO_RECEIVER; n],
            receiver_dist_m: vec![1.0; n],
            donor_count: vec![0; n],
            order: Vec::with_capacity(n),
            drainage_m2: vec![0.0; n],
        }
    }

    /// Routes water over `eff_m`. With `protect_ocean`, cells below `0.0` are the sea that all
    /// rivers end in; otherwise everything drains to the lowest cell.
    pub(crate) fn route(
        &mut self,
        eff_m: &[f32],
        geom: &SphericalD8Geometry,
        rain_weights: &[f32],
        protect_ocean: bool,
    ) {
        priority_flood_order(eff_m, geom.w, geom.h, protect_ocean, self);
        assign_d8_receivers(eff_m, geom, protect_ocean, self);
        build_topological_order(eff_m, protect_ocean, self);
        accumulate_drainage_area(geom, rain_weights, self);
    }
}

/// Seeds the Barnes (2014) Priority-Flood heap from coastal ocean cells (or the global minimum).
fn seed_priority_flood(
    eff_m: &[f32],
    w: usize,
    h: usize,
    protect_ocean: bool,
    flow: &mut DrainageNetwork,
) -> FloodQueue {
    let mut heap = FloodQueue::default();
    let mut has_ocean = false;

    if protect_ocean {
        for (idx, &elev) in eff_m.iter().enumerate() {
            if elev < 0.0 {
                has_ocean = true;
                flow.visited[idx] = 1;
                flow.flood_rank[idx] = 0;
                let (x, y) = (idx % w, idx / w);
                let touches_land = (0..8)
                    .filter_map(|dir| d8_neighbor(x, y, dir, w, h))
                    .any(|(nx, ny)| eff_m[ny * w + nx] >= 0.0);
                if touches_land {
                    heap.push(0.0, cell_u32(idx));
                }
            }
        }
    }

    if !has_ocean {
        let mut min_idx = 0_usize;
        let mut min_elev = f32::INFINITY;
        for (idx, &elev) in eff_m.iter().enumerate() {
            if elev < min_elev {
                min_elev = elev;
                min_idx = idx;
            }
        }
        flow.visited[min_idx] = 1;
        flow.flood_rank[min_idx] = 0;
        heap.push(min_elev, cell_u32(min_idx));
    }

    heap
}

/// Barnes (2014) Priority-Flood pass filling depressions and assigning strict monotone `flood_rank`.
fn priority_flood_order(
    eff_m: &[f32],
    w: usize,
    h: usize,
    protect_ocean: bool,
    flow: &mut DrainageNetwork,
) {
    flow.visited.fill(0);
    flow.filled_elev.copy_from_slice(eff_m);
    flow.flood_rank.fill(u32::MAX);

    let mut heap = seed_priority_flood(eff_m, w, h, protect_ocean, flow);
    let mut rank_counter = 1_u32;

    while let Some((u_fill, u_idx)) = heap.pop() {
        let u = u_idx as usize;
        let (x, y) = (u % w, u / w);
        for dir in 0..8 {
            let Some((nx, ny)) = d8_neighbor(x, y, dir, w, h) else {
                continue;
            };
            let v = ny * w + nx;
            if flow.visited[v] != 0 {
                continue;
            }
            flow.visited[v] = 1;
            let fill_v = eff_m[v].max(u_fill);
            flow.filled_elev[v] = fill_v;
            flow.flood_rank[v] = rank_counter;
            rank_counter = rank_counter.saturating_add(1);
            heap.push(fill_v, cell_u32(v));
        }
    }

    debug_assert_eq!(flow.filled_elev.len(), eff_m.len());
}

/// Selects each active cell's steepest-descent D8 receiver on `(filled_elev, flood_rank)`.
fn assign_d8_receivers(
    eff_m: &[f32],
    geom: &SphericalD8Geometry,
    protect_ocean: bool,
    flow: &mut DrainageNetwork,
) {
    let (w, h) = (geom.w, geom.h);
    let filled = &flow.filled_elev;
    let rank = &flow.flood_rank;

    flow.receiver
        .par_chunks_exact_mut(w)
        .zip(flow.receiver_dist_m.par_chunks_exact_mut(w))
        .enumerate()
        .for_each(|(y, (rec_row, dist_row))| {
            let dists = &geom.row_d8_dist[y];
            let row_off = y * w;
            for x in 0..w {
                let idx = row_off + x;
                if (protect_ocean && eff_m[idx] < 0.0) || rank[idx] == 0 {
                    rec_row[x] = NO_RECEIVER;
                    dist_row[x] = 1.0;
                    continue;
                }
                let f_self = filled[idx];
                let r_self = rank[idx];
                let mut best = (NO_RECEIVER, -1.0_f64, u32::MAX, f64::INFINITY);

                for (dir, &dist_m) in dists.iter().enumerate() {
                    let Some((nx, ny)) = d8_neighbor(x, y, dir, w, h) else {
                        continue;
                    };
                    let n_idx = ny * w + nx;
                    let (f_n, r_n) = (filled[n_idx], rank[n_idx]);
                    if f_n < f_self {
                        let slope = f64::from(f_self - f_n) / dist_m;
                        if slope > best.1 + 1.0e-12 {
                            best = (cell_u32(n_idx), slope, r_n, dist_m);
                        }
                    } else if f_n.to_bits() == f_self.to_bits()
                        && r_n < r_self
                        && best.1 <= 0.0
                        && (r_n < best.2 || (r_n == best.2 && dist_m < best.3))
                    {
                        best = (cell_u32(n_idx), 0.0, r_n, dist_m);
                    }
                }

                rec_row[x] = best.0;
                dist_row[x] = if best.0 == NO_RECEIVER {
                    1.0
                } else {
                    to_f32(best.3.max(1.0))
                };
            }
        });
}

/// Builds an `O(N)` Kahn topological ordering (`flow.order`, upstream → downstream).
fn build_topological_order(eff_m: &[f32], protect_ocean: bool, flow: &mut DrainageNetwork) {
    let n = eff_m.len();
    flow.donor_count.fill(0);
    for &rec in &flow.receiver {
        if rec != NO_RECEIVER {
            let r = rec as usize;
            if flow.receiver[r] != NO_RECEIVER || !protect_ocean || eff_m[r] >= 0.0 {
                flow.donor_count[r] = flow.donor_count[r].saturating_add(1);
            }
        }
    }

    flow.order.clear();
    for idx in 0..n {
        if flow.receiver[idx] != NO_RECEIVER && flow.donor_count[idx] == 0 {
            flow.order.push(cell_u32(idx));
        }
    }

    let mut head = 0_usize;
    while head < flow.order.len() {
        let u = flow.order[head] as usize;
        head += 1;
        let rec = flow.receiver[u];
        if rec == NO_RECEIVER {
            continue;
        }
        let r = rec as usize;
        if flow.receiver[r] == NO_RECEIVER {
            continue;
        }
        let next = flow.donor_count[r].saturating_sub(1);
        flow.donor_count[r] = next;
        if next == 0 {
            flow.order.push(rec);
        }
    }
}

/// Accumulates rainfall-weighted spherical drainage area (`m²`) upstream → downstream.
fn accumulate_drainage_area(
    geom: &SphericalD8Geometry,
    rain_weights: &[f32],
    flow: &mut DrainageNetwork,
) {
    for (y, &area) in geom.row_area_m2.iter().enumerate().take(geom.h) {
        let row_off = y * geom.w;
        for x in 0..geom.w {
            let idx = row_off + x;
            flow.drainage_m2[idx] = if flow.receiver[idx] == NO_RECEIVER {
                0.0
            } else {
                to_f32(area * f64::from(rain_weights[idx]))
            };
        }
    }
    for &u_u32 in &flow.order {
        let u = u_u32 as usize;
        let rec = flow.receiver[u];
        if rec != NO_RECEIVER {
            flow.drainage_m2[rec as usize] += flow.drainage_m2[u];
        }
    }
}
