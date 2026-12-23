//! Global planetary hydraulic (Braun & Willett 2013 Fastscape) + thermal erosion solver.

use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::time::Instant;

use rayon::prelude::*;

use crate::error::EngineError;
use crate::grid::{EARTH_RADIUS_M, Grid, lat_deg_for_row, to_f32};
use crate::hydrology::D8_OFFSETS;
use crate::math::cell_u32;
use crate::sculpt::{MAX_SCULPT_ELEVATION_M, MIN_SCULPT_ELEVATION_M};

use super::config::{
    BASE_ERODIBILITY_M, DEFAULT_RAIN_REF_MM, ErosionObserver, ErosionProgress, GlobalErosionConfig,
    GlobalErosionSummary, ISOSTATIC_COAST_TAPER_M, MAX_DEPOSIT_PER_STEP_M, MAX_THERMAL_RATE,
    MIN_COAST_LAND_M, NO_RECEIVER, RAIN_WEIGHT_CAP, RAIN_WEIGHT_FLOOR, STREAM_POWER_M,
    STREAM_POWER_REF_AREA_M2,
};
use super::thermal::step_thermal_talus;

/// Precomputed spherical row geometry shared by fluvial and thermal erosion steps.
pub(super) struct SphericalD8Geometry {
    pub(super) w: usize,
    pub(super) h: usize,
    pub(super) row_d8_dist: Vec<[f64; 8]>,
    pub(super) row_area_m2: Vec<f64>,
}

impl SphericalD8Geometry {
    fn from_grid(grid: &Grid<f32>) -> Self {
        let (w, h) = (grid.width(), grid.height());
        let row_d8_dist = precompute_row_d8_distances(w, h);
        let row_area_m2 = (0..h).map(|y| grid.cell_area_m2(y)).collect();
        Self {
            w,
            h,
            row_d8_dist,
            row_area_m2,
        }
    }
}

/// Priority-Flood heap entry ordered by ascending filled elevation, then deterministic cell index.
#[derive(Debug, Clone, Copy)]
struct FloodEntry {
    elev_m: f32,
    idx: u32,
}

impl PartialEq for FloodEntry {
    fn eq(&self, other: &Self) -> bool {
        self.elev_m.to_bits() == other.elev_m.to_bits() && self.idx == other.idx
    }
}

impl Eq for FloodEntry {}

impl PartialOrd for FloodEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for FloodEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.elev_m
            .total_cmp(&other.elev_m)
            .then_with(|| self.idx.cmp(&other.idx))
    }
}

/// Precomputed spherical step distances (`m`) to each of the 8 D8 neighbors from row `y`.
pub(super) fn precompute_row_d8_distances(w: usize, h: usize) -> Vec<[f64; 8]> {
    let dy_m = std::f64::consts::PI * EARTH_RADIUS_M / h as f64;
    let dlon = 2.0 * std::f64::consts::PI / w as f64;
    let dx_for = |y: usize| {
        let lat_rad = lat_deg_for_row(y, h).to_radians();
        (EARTH_RADIUS_M * lat_rad.cos().abs() * dlon).max(1.0)
    };
    (0..h)
        .map(|y| {
            let dx_row = dx_for(y);
            let dx_n = if y > 0 {
                f64::midpoint(dx_row, dx_for(y - 1))
            } else {
                dx_row
            };
            let dx_s = if y + 1 < h {
                f64::midpoint(dx_row, dx_for(y + 1))
            } else {
                dx_row
            };
            let diag_n = dx_n.hypot(dy_m);
            let diag_s = dx_s.hypot(dy_m);
            [dy_m, diag_n, dx_row, diag_s, dy_m, diag_s, dx_row, diag_n]
        })
        .collect()
}

/// Resolves wrapped D8 neighbor `(nx, ny)` for `(x, y)` and direction `dir in 0..8`.
#[inline]
pub(super) const fn d8_neighbor(
    x: usize,
    y: usize,
    dir: usize,
    w: usize,
    h: usize,
) -> Option<(usize, usize)> {
    let (dx, dy) = D8_OFFSETS[dir];
    let ny_i = y.cast_signed() + dy;
    if ny_i < 0 || ny_i >= h.cast_signed() {
        return None;
    }
    let ny = ny_i.cast_unsigned();
    let nx = match dx {
        ..0 => {
            if x == 0 {
                w - 1
            } else {
                x - 1
            }
        }
        1.. => {
            if x + 1 == w {
                0
            } else {
                x + 1
            }
        }
        0 => x,
    };
    Some((nx, ny))
}

/// Computes normalized per-cell rainfall erosion weights (`[RAIN_WEIGHT_FLOOR, RAIN_WEIGHT_CAP]`).
fn build_rain_weights(
    eff_elev_m: &[f32],
    geom: &SphericalD8Geometry,
    rainfall_mm: Option<&Grid<f32>>,
) -> (Vec<f32>, bool) {
    let n = eff_elev_m.len();
    let Some(rain_grid) = rainfall_mm else {
        return (vec![1.0_f32; n], false);
    };
    if rain_grid.len() != n {
        return (vec![1.0_f32; n], false);
    }

    let rain_s = rain_grid.as_slice();
    let mut sum_weighted = 0.0_f64;
    let mut sum_area = 0.0_f64;
    for (idx, (&elev, &r)) in eff_elev_m.iter().zip(rain_s).enumerate() {
        if elev >= 0.0 && r.is_finite() && r > 0.0 {
            let area = geom.row_area_m2[idx / geom.w];
            sum_weighted += f64::from(r) * area;
            sum_area += area;
        }
    }
    let rain_ref = if sum_area > 0.0 && sum_weighted / sum_area > 10.0 {
        sum_weighted / sum_area
    } else {
        DEFAULT_RAIN_REF_MM
    };

    let inv_ref = 1.0 / rain_ref;
    let weights = rain_s
        .par_iter()
        .map(|&r| {
            let norm = if r.is_finite() && r > 0.0 {
                f64::from(r) * inv_ref
            } else {
                0.0
            };
            let w_val = (RAIN_WEIGHT_FLOOR + (1.0 - RAIN_WEIGHT_FLOOR) * norm)
                .clamp(RAIN_WEIGHT_FLOOR, RAIN_WEIGHT_CAP);
            to_f32(w_val)
        })
        .collect();
    (weights, true)
}

/// Reusable scratch buffers for [`erode_global`] so iterations allocate zero memory.
struct ErosionScratch {
    filled_elev: Vec<f32>,
    flood_rank: Vec<u32>,
    visited: Vec<u8>,
    receiver: Vec<u32>,
    receiver_dist_m: Vec<f32>,
    donor_count: Vec<u8>,
    order: Vec<u32>,
    drainage_m2: Vec<f32>,
    incised_m: Vec<f32>,
    sediment_m3: Vec<f32>,
    thermal_buf: Vec<f32>,
}

impl ErosionScratch {
    fn new(n: usize) -> Self {
        Self {
            filled_elev: vec![0.0; n],
            flood_rank: vec![0; n],
            visited: vec![0; n],
            receiver: vec![NO_RECEIVER; n],
            receiver_dist_m: vec![1.0; n],
            donor_count: vec![0; n],
            order: Vec::with_capacity(n),
            drainage_m2: vec![0.0; n],
            incised_m: vec![0.0; n],
            sediment_m3: vec![0.0; n],
            thermal_buf: vec![0.0; n],
        }
    }
}

/// Seeds the Barnes (2014) Priority-Flood heap from coastal ocean cells (or the global minimum).
fn seed_priority_flood(
    eff_m: &[f32],
    w: usize,
    h: usize,
    protect_ocean: bool,
    scratch: &mut ErosionScratch,
) -> BinaryHeap<Reverse<FloodEntry>> {
    let mut heap = BinaryHeap::new();
    let mut has_ocean = false;

    if protect_ocean {
        for (idx, &elev) in eff_m.iter().enumerate() {
            if elev < 0.0 {
                has_ocean = true;
                scratch.visited[idx] = 1;
                scratch.flood_rank[idx] = 0;
                let (x, y) = (idx % w, idx / w);
                let touches_land = (0..8)
                    .filter_map(|dir| d8_neighbor(x, y, dir, w, h))
                    .any(|(nx, ny)| eff_m[ny * w + nx] >= 0.0);
                if touches_land {
                    heap.push(Reverse(FloodEntry {
                        elev_m: 0.0,
                        idx: cell_u32(idx),
                    }));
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
        scratch.visited[min_idx] = 1;
        scratch.flood_rank[min_idx] = 0;
        heap.push(Reverse(FloodEntry {
            elev_m: min_elev,
            idx: cell_u32(min_idx),
        }));
    }

    heap
}

/// Barnes (2014) Priority-Flood pass filling depressions and assigning strict monotone `flood_rank`.
fn priority_flood_order(
    eff_m: &[f32],
    w: usize,
    h: usize,
    protect_ocean: bool,
    scratch: &mut ErosionScratch,
) {
    scratch.visited.fill(0);
    scratch.filled_elev.copy_from_slice(eff_m);
    scratch.flood_rank.fill(u32::MAX);

    let mut heap = seed_priority_flood(eff_m, w, h, protect_ocean, scratch);
    let mut rank_counter = 1_u32;

    while let Some(Reverse(entry)) = heap.pop() {
        let u = entry.idx as usize;
        let (x, y) = (u % w, u / w);
        let u_fill = entry.elev_m;
        for dir in 0..8 {
            let Some((nx, ny)) = d8_neighbor(x, y, dir, w, h) else {
                continue;
            };
            let v = ny * w + nx;
            if scratch.visited[v] != 0 {
                continue;
            }
            scratch.visited[v] = 1;
            let fill_v = eff_m[v].max(u_fill);
            scratch.filled_elev[v] = fill_v;
            scratch.flood_rank[v] = rank_counter;
            rank_counter = rank_counter.saturating_add(1);
            heap.push(Reverse(FloodEntry {
                elev_m: fill_v,
                idx: cell_u32(v),
            }));
        }
    }

    debug_assert_eq!(scratch.filled_elev.len(), eff_m.len());
}

/// Selects each active cell's steepest-descent D8 receiver on `(filled_elev, flood_rank)`.
fn assign_d8_receivers(
    eff_m: &[f32],
    geom: &SphericalD8Geometry,
    protect_ocean: bool,
    scratch: &mut ErosionScratch,
) {
    let (w, h) = (geom.w, geom.h);
    let filled = &scratch.filled_elev;
    let rank = &scratch.flood_rank;

    scratch
        .receiver
        .par_chunks_exact_mut(w)
        .zip(scratch.receiver_dist_m.par_chunks_exact_mut(w))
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

/// Builds an `O(N)` Kahn topological ordering (`scratch.order`, upstream → downstream).
fn build_topological_order(eff_m: &[f32], protect_ocean: bool, scratch: &mut ErosionScratch) {
    let n = eff_m.len();
    scratch.donor_count.fill(0);
    for &rec in &scratch.receiver {
        if rec != NO_RECEIVER {
            let r = rec as usize;
            if scratch.receiver[r] != NO_RECEIVER || !protect_ocean || eff_m[r] >= 0.0 {
                scratch.donor_count[r] = scratch.donor_count[r].saturating_add(1);
            }
        }
    }

    scratch.order.clear();
    for idx in 0..n {
        if scratch.receiver[idx] != NO_RECEIVER && scratch.donor_count[idx] == 0 {
            scratch.order.push(cell_u32(idx));
        }
    }

    let mut head = 0_usize;
    while head < scratch.order.len() {
        let u = scratch.order[head] as usize;
        head += 1;
        let rec = scratch.receiver[u];
        if rec == NO_RECEIVER {
            continue;
        }
        let r = rec as usize;
        if scratch.receiver[r] == NO_RECEIVER {
            continue;
        }
        let next = scratch.donor_count[r].saturating_sub(1);
        scratch.donor_count[r] = next;
        if next == 0 {
            scratch.order.push(rec);
        }
    }
}

/// Accumulates rainfall-weighted spherical drainage area (`m²`) upstream → downstream.
fn accumulate_drainage_area(
    geom: &SphericalD8Geometry,
    rain_weights: &[f32],
    scratch: &mut ErosionScratch,
) {
    for (y, &area) in geom.row_area_m2.iter().enumerate().take(geom.h) {
        let row_off = y * geom.w;
        for x in 0..geom.w {
            let idx = row_off + x;
            scratch.drainage_m2[idx] = if scratch.receiver[idx] == NO_RECEIVER {
                0.0
            } else {
                to_f32(area * f64::from(rain_weights[idx]))
            };
        }
    }
    for &u_u32 in &scratch.order {
        let u = u_u32 as usize;
        let rec = scratch.receiver[u];
        if rec != NO_RECEIVER {
            scratch.drainage_m2[rec as usize] += scratch.drainage_m2[u];
        }
    }
}

/// Applies Braun & Willett (2013) implicit stream-power incision (downstream → upstream),
/// returning `(sum_incised_volume_m3, sum_land_area_m2)` for optional isostatic rebound.
fn apply_stream_power_incision(
    eff_m: &mut [f32],
    geom: &SphericalD8Geometry,
    config: &GlobalErosionConfig,
    scratch: &mut ErosionScratch,
) -> (f64, f64) {
    scratch.incised_m.fill(0.0);
    let k_step_m = BASE_ERODIBILITY_M * f64::from(config.hydraulic_strength);
    let inv_ref_area = 1.0 / STREAM_POWER_REF_AREA_M2;
    let mut sum_incised_area_m3 = 0.0_f64;
    let mut sum_land_area_m2 = 0.0_f64;

    for &u_u32 in scratch.order.iter().rev() {
        let u = u_u32 as usize;
        let rec = scratch.receiver[u];
        if rec == NO_RECEIVER {
            continue;
        }
        let r = rec as usize;
        let h_u = eff_m[u];
        let h_r = if config.protect_ocean && eff_m[r] < 0.0 {
            MIN_COAST_LAND_M.min(h_u)
        } else {
            eff_m[r]
        };

        let area_u = geom.row_area_m2[u / geom.w];
        sum_land_area_m2 += area_u;

        if h_u > h_r {
            let q_norm =
                (f64::from(scratch.drainage_m2[u]).max(0.0) * inv_ref_area).powf(STREAM_POWER_M);
            let dist_m = f64::from(scratch.receiver_dist_m[u]).max(1.0);
            let factor = (k_step_m * q_norm) / dist_m;
            let h_new = to_f32((f64::from(h_u) + factor * f64::from(h_r)) / (1.0 + factor));
            let dh = (h_u - h_new).max(0.0);
            eff_m[u] = h_new;
            scratch.incised_m[u] = dh;
            sum_incised_area_m3 += f64::from(dh) * area_u;
        }
    }

    (sum_incised_area_m3, sum_land_area_m2)
}

/// Deposits a fraction of incised fluvial sediment along low-slope plains, piedmonts, and pits.
fn apply_alluvial_deposition(
    eff_m: &mut [f32],
    geom: &SphericalD8Geometry,
    config: &GlobalErosionConfig,
    scratch: &mut ErosionScratch,
) {
    if config.deposition_fraction <= 1.0e-4 {
        return;
    }
    scratch.sediment_m3.fill(0.0);
    let dep_frac = f64::from(config.deposition_fraction);
    let alluvial_slope_ref = 0.008_f64;

    for &u_u32 in &scratch.order {
        let u = u_u32 as usize;
        let area_u = geom.row_area_m2[u / geom.w];
        let incoming =
            f64::from(scratch.sediment_m3[u]) + f64::from(scratch.incised_m[u]) * area_u * dep_frac;

        let rec = scratch.receiver[u];
        if rec == NO_RECEIVER {
            continue;
        }
        let r = rec as usize;
        let h_u = eff_m[u];
        let h_r = if config.protect_ocean && eff_m[r] < 0.0 {
            0.0_f32
        } else {
            eff_m[r]
        };
        let dist_m = f64::from(scratch.receiver_dist_m[u]).max(1.0);
        let slope = f64::from(h_u - h_r) / dist_m;

        let mut remaining = incoming;
        if incoming > 0.0 && (!config.protect_ocean || h_u >= 0.0) {
            if slope <= 0.0 {
                let headroom_m = f64::from((h_r - h_u).min(MAX_DEPOSIT_PER_STEP_M)).max(0.0);
                let avail_m = (incoming / area_u).min(headroom_m * 0.5);
                if avail_m > 0.0 {
                    eff_m[u] = h_u + to_f32(avail_m);
                    remaining = (incoming - avail_m * area_u).max(0.0);
                }
            } else if slope < alluvial_slope_ref {
                let flat_factor = 1.0 - (slope / alluvial_slope_ref);
                let deposit_ratio = (0.35 * flat_factor * flat_factor).clamp(0.0, 0.35);
                let dep_m = ((incoming * deposit_ratio) / area_u)
                    .min(f64::from(MAX_DEPOSIT_PER_STEP_M))
                    .min(f64::from(h_u - h_r).max(0.0) * 0.25 + 15.0);
                if dep_m > 0.0 {
                    eff_m[u] = h_u + to_f32(dep_m);
                    remaining = (incoming - dep_m * area_u).max(0.0);
                }
            }
        }

        if scratch.receiver[r] != NO_RECEIVER {
            scratch.sediment_m3[r] += to_f32(remaining);
        }
    }
}

/// Applies optional Airy-style isostatic uplift tapered cleanly to zero at coasts.
fn apply_isostatic_rebound(
    eff_m: &mut [f32],
    uplift_preservation: f32,
    sum_incised_area_m3: f64,
    sum_land_area_m2: f64,
) {
    if uplift_preservation <= 1.0e-4 || sum_land_area_m2 <= 0.0 || sum_incised_area_m3 <= 0.0 {
        return;
    }
    let mean_incised_m = sum_incised_area_m3 / sum_land_area_m2;
    let rebound_m = to_f32(mean_incised_m * f64::from(uplift_preservation));
    if rebound_m > 1.0e-4 {
        eff_m.par_iter_mut().for_each(|elev| {
            if *elev > 0.0 {
                let taper = (*elev / ISOSTATIC_COAST_TAPER_M).clamp(0.0, 1.0);
                *elev += rebound_m * taper;
            }
        });
    }
}

/// Runs one coupled Fastscape fluvial incision + alluvial deposition + isostatic rebound step.
fn step_fluvial_fastscape(
    eff_m: &mut [f32],
    geom: &SphericalD8Geometry,
    rain_weights: &[f32],
    config: &GlobalErosionConfig,
    scratch: &mut ErosionScratch,
) {
    priority_flood_order(eff_m, geom.w, geom.h, config.protect_ocean, scratch);
    assign_d8_receivers(eff_m, geom, config.protect_ocean, scratch);
    build_topological_order(eff_m, config.protect_ocean, scratch);
    accumulate_drainage_area(geom, rain_weights, scratch);
    let (sum_incised_m3, sum_land_m2) = apply_stream_power_incision(eff_m, geom, config, scratch);
    apply_alluvial_deposition(eff_m, geom, config, scratch);
    apply_isostatic_rebound(
        eff_m,
        config.uplift_preservation,
        sum_incised_m3,
        sum_land_m2,
    );
}

/// Writes clamped sculpted elevation back into `sculpted_m` and aggregates summary diagnostics.
fn finalize_global_erosion(
    sculpted_m: &mut Grid<f32>,
    eff_m: &[f32],
    initial_eff_m: &[f32],
    sea_level_offset_m: f32,
) -> (f64, f32, f32) {
    let mut sum_abs_delta_m = 0.0_f64;
    let mut land_count = 0_usize;
    let mut max_incision_m = 0.0_f32;
    let mut max_deposition_m = 0.0_f32;

    let dst = sculpted_m.as_mut_slice();
    for idx in 0..eff_m.len() {
        let clamped_sculpted =
            (eff_m[idx] + sea_level_offset_m).clamp(MIN_SCULPT_ELEVATION_M, MAX_SCULPT_ELEVATION_M);
        let final_eff = clamped_sculpted - sea_level_offset_m;
        dst[idx] = clamped_sculpted;

        let delta = final_eff - initial_eff_m[idx];
        if initial_eff_m[idx] >= 0.0 || final_eff >= 0.0 {
            sum_abs_delta_m += f64::from(delta.abs());
            land_count += 1;
        }
        if delta < 0.0 {
            max_incision_m = max_incision_m.max(-delta);
        } else if delta > 0.0 {
            max_deposition_m = max_deposition_m.max(delta);
        }
    }

    let mean_abs_delta_m = if land_count > 0 {
        sum_abs_delta_m / land_count as f64
    } else {
        0.0
    };
    (mean_abs_delta_m, max_incision_m, max_deposition_m)
}

/// Runs a deterministic global hydraulic + thermal erosion pass on `sculpted_m` in place.
///
/// Operates on effective elevation (`sculpted_m - sea_level_offset_m`), optionally weighting
/// fluvial incision by `rainfall_mm` (e.g. cached annual runoff or precipitation in `mm/yr`),
/// and writes clamped sculpted elevation back into `sculpted_m`.
pub fn erode_global(
    sculpted_m: &mut Grid<f32>,
    sea_level_offset_m: f32,
    config: &GlobalErosionConfig,
    rainfall_mm: Option<&Grid<f32>>,
    observer: &mut dyn ErosionObserver,
) -> Result<GlobalErosionSummary, EngineError> {
    config.validate()?;
    if !sea_level_offset_m.is_finite() {
        return Err(EngineError::NonFiniteValue {
            context: "erode_global sea_level_offset_m",
        });
    }
    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    let started = Instant::now();
    let geom = SphericalD8Geometry::from_grid(sculpted_m);
    let mut eff_m: Vec<f32> = sculpted_m
        .as_slice()
        .par_iter()
        .map(|&s| s - sea_level_offset_m)
        .collect();
    let initial_eff_m = eff_m.clone();

    let effective_rain = config.use_simulated_rain.then_some(rainfall_mm).flatten();
    let (rain_weights, used_simulated_rain) = build_rain_weights(&eff_m, &geom, effective_rain);

    let talus_tan = f64::from(config.talus_angle_deg).to_radians().tan();
    let thermal_rate = f64::from(config.thermal_strength) * MAX_THERMAL_RATE;
    let run_hydraulic = config.hydraulic_strength > 1.0e-4;
    let run_thermal = config.thermal_strength > 1.0e-4;
    let mut scratch = ErosionScratch::new(geom.w * geom.h);

    for iter in 0..config.iterations {
        if observer.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        observer.on_progress(ErosionProgress {
            iteration: iter + 1,
            total_iterations: config.iterations,
            fraction: iter as f32 / config.iterations as f32,
            message: format!("Eroding terrain ({}/{})…", iter + 1, config.iterations),
        });

        if run_hydraulic {
            step_fluvial_fastscape(&mut eff_m, &geom, &rain_weights, config, &mut scratch);
        }
        if run_thermal {
            step_thermal_talus(
                &mut eff_m,
                &geom,
                talus_tan,
                thermal_rate,
                config.protect_ocean,
                &mut scratch.thermal_buf,
            );
        }
    }

    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    let (mean_abs_delta_m, max_incision_m, max_deposition_m) =
        finalize_global_erosion(sculpted_m, &eff_m, &initial_eff_m, sea_level_offset_m);

    observer.on_progress(ErosionProgress {
        iteration: config.iterations,
        total_iterations: config.iterations,
        fraction: 1.0,
        message: "Erosion complete".to_string(),
    });

    Ok(GlobalErosionSummary {
        iterations: config.iterations,
        elapsed_ms: started.elapsed().as_secs_f64() * 1_000.0,
        mean_abs_delta_m,
        max_incision_m,
        max_deposition_m,
        used_simulated_rain,
    })
}
