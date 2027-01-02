//! Priority-Flood depression filling, D8 flow directions, and discharge accumulation.

use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};

use rayon::prelude::*;

use crate::climate::SECONDS_PER_YEAR;
use crate::d8::tiled_flood::{self, TiledTopology};
use crate::d8::{
    FloodQueue, d8_dir_code, d8_neighbor_indices, d8_neighbor_indices_xy,
    precompute_row_d8_distances,
};
use crate::grid::{Grid, to_f32};
use crate::math::cell_u32;

use super::{FLOW_DIR_SINK, LakeKind};

/// Sentinel value in `downstream_idx` marking an ocean cell or a terminal endorheic lake sink.
pub(super) const NO_DOWNSTREAM: u32 = u32::MAX;

/// Read-only edit-grid geometry shared by every hydrology routing stage.
pub(super) struct RoutingGrid<'a> {
    /// Effective elevation (`m`, `< 0.0` is ocean), row-major.
    pub(super) elev_s: &'a [f32],
    pub(super) w: usize,
    pub(super) h: usize,
    /// Spherical step distance (`m`) to each D8 neighbor, per row.
    pub(super) row_d8_dist: Vec<[f64; 8]>,
    /// Spherical cell area (`m²`), per row.
    pub(super) row_area_m2: Vec<f64>,
}

impl<'a> RoutingGrid<'a> {
    pub(super) fn new(edit_effective_elev_m: &'a Grid<f32>) -> Self {
        let h = edit_effective_elev_m.height();
        Self {
            elev_s: edit_effective_elev_m.as_slice(),
            w: edit_effective_elev_m.width(),
            h,
            row_d8_dist: precompute_row_d8_distances(edit_effective_elev_m),
            row_area_m2: (0..h)
                .map(|y| edit_effective_elev_m.cell_area_m2(y))
                .collect(),
        }
    }

    pub(super) const fn len(&self) -> usize {
        self.elev_s.len()
    }

    pub(super) fn neighbors(&self, idx: usize) -> impl Iterator<Item = (usize, usize)> {
        d8_neighbor_indices(idx, self.w, self.h)
    }

    fn neighbors_xy(&self, x: usize, y: usize) -> impl Iterator<Item = (usize, usize)> {
        d8_neighbor_indices_xy(x, y, self.w, self.h)
    }

    /// Volumetric flow (`m³/s`) of `1 mm/yr` over one cell of row `y`.
    pub(super) fn mm_yr_to_m3ps(&self, y: usize) -> f64 {
        1.0e-3 * self.row_area_m2[y] / SECONDS_PER_YEAR
    }

    pub(super) fn cell_area_km2(&self, idx: usize) -> f64 {
        self.row_area_m2[idx / self.w] * 1.0e-6
    }
}

/// Depression-filled surface produced by Priority-Flood.
pub(super) struct FilledSurface {
    /// Elevation raised to each depression's spill lip (`m`, `>= elev`; ocean cells unchanged).
    pub(super) filled_m: Vec<f32>,
    /// Breadth-first distance (cells) from a flat's spill edge, used to drain flats without cycles.
    pub(super) flat_step: Vec<u32>,
}

/// Stage 1: Barnes (2014/2016) Priority-Flood depression filling, seeded from coastal ocean cells
/// (or from the global minimum cell on an all-land world). Uses the parallel tiled solver for
/// large grids (`>= 65k` cells).
pub(super) fn priority_flood_fill(grid: &RoutingGrid<'_>) -> FilledSurface {
    let n = grid.len();
    if n >= tiled_flood::TILED_MIN_CELLS && grid.h >= tiled_flood::TILED_MIN_ROWS {
        let topo = TiledTopology::spherical_uniform(grid.w, grid.h);
        let mut filled_m = vec![0.0_f32; n];
        let mut flat_step = vec![0_u32; n];
        let mut outlet_bits = Vec::new();
        tiled_flood::priority_flood_tiled(
            grid.elev_s,
            &topo,
            &[],
            tiled_flood::default_tile_side(n),
            &mut outlet_bits,
            &mut filled_m,
            &mut flat_step,
        );
        return FilledSurface {
            filled_m,
            flat_step,
        };
    }
    priority_flood_fill_serial(grid)
}

/// Serial Barnes (2014) Priority-Flood (small test grids and equivalence reference).
pub(super) fn priority_flood_fill_serial(grid: &RoutingGrid<'_>) -> FilledSurface {
    let elev_s = grid.elev_s;
    let n = grid.len();
    let w = grid.w;
    let h = grid.h;
    let mut visited = vec![false; n];
    let mut filled_m = elev_s.to_vec();
    let mut flat_step = vec![0_u32; n];
    let mut open = FloodQueue::default();
    let mut pit_queue: VecDeque<u32> = VecDeque::new();

    let mut ocean_count = 0_usize;
    for y in 0..h {
        let row_off = y * w;
        for x in 0..w {
            let idx = row_off + x;
            let e = elev_s[idx];
            if e < 0.0 {
                visited[idx] = true;
                ocean_count += 1;
                // Only push coastal ocean cells (adjacent to land) to keep the min-heap compact.
                if grid.neighbors_xy(x, y).any(|(_, nb)| elev_s[nb] >= 0.0) {
                    open.push(e, cell_u32(idx));
                }
            }
        }
    }

    // Fallback for an all-land world with zero ocean cells: seed the global minimum cell.
    if ocean_count == 0 && n > 0 {
        let mut min_idx = 0_usize;
        let mut min_e = elev_s[0];
        for (i, &e) in elev_s.iter().enumerate().skip(1) {
            if e < min_e {
                min_e = e;
                min_idx = i;
            }
        }
        visited[min_idx] = true;
        open.push(min_e, cell_u32(min_idx));
    }

    while !open.is_empty() || !pit_queue.is_empty() {
        let c_idx = if let Some(p_idx) = pit_queue.pop_front() {
            p_idx as usize
        } else if let Some((_, idx)) = open.pop() {
            idx as usize
        } else {
            break;
        };

        let c_fill = filled_m[c_idx];
        let c_step = flat_step[c_idx];
        for (_, n_idx) in grid.neighbors(c_idx) {
            if visited[n_idx] {
                continue;
            }
            visited[n_idx] = true;
            let ne = elev_s[n_idx];
            if ne <= c_fill {
                filled_m[n_idx] = c_fill;
                flat_step[n_idx] = c_step.saturating_add(1);
                pit_queue.push_back(cell_u32(n_idx));
            } else {
                filled_m[n_idx] = ne;
                flat_step[n_idx] = 0;
                open.push(ne, cell_u32(n_idx));
            }
        }
    }

    FilledSurface {
        filled_m,
        flat_step,
    }
}

/// D8 drainage graph (`FLOW_DIR_SINK` / `NO_DOWNSTREAM` on ocean cells and terminal sinks).
pub(super) struct FlowRouting {
    pub(super) flow_dir: Vec<u8>,
    pub(super) downstream_idx: Vec<u32>,
}

/// Stage 2: cycle-free, flat-aware D8 flow directions on the filled surface.
pub(super) fn compute_flow_directions(
    grid: &RoutingGrid<'_>,
    surface: &FilledSurface,
) -> FlowRouting {
    let n = grid.len();
    let w = grid.w;
    let mut flow_dir = vec![FLOW_DIR_SINK; n];
    let mut downstream_idx = vec![NO_DOWNSTREAM; n];

    flow_dir
        .par_chunks_mut(w)
        .zip(downstream_idx.par_chunks_mut(w))
        .zip(grid.row_d8_dist.par_iter())
        .enumerate()
        .for_each(|(y, ((dir_row, ds_row), dists))| {
            let row_off = y * w;
            for x in 0..w {
                let idx = row_off + x;
                if grid.elev_s[idx] < 0.0 {
                    continue;
                }
                if let Some((dir, ds)) = select_downstream_neighbor(grid, surface, x, y, idx, dists)
                {
                    dir_row[x] = dir;
                    ds_row[x] = cell_u32(ds);
                }
            }
        });

    FlowRouting {
        flow_dir,
        downstream_idx,
    }
}

/// Picks the D8 receiver `(dir, neighbor_idx)` of land cell `(x, y)` / `idx`, or `None` for a sink.
///
/// The receiver is always strictly lower in the lexicographic key
/// `(filled_m, flat_step, elev_m, idx)`, which keeps the drainage graph acyclic: the steepest
/// spherical slope among strictly downhill neighbors wins, else the smallest
/// `(flat_step, elev_m, dist_m, idx)` across the flat.
fn select_downstream_neighbor(
    grid: &RoutingGrid<'_>,
    surface: &FilledSurface,
    x: usize,
    y: usize,
    idx: usize,
    dists: &[f64; 8],
) -> Option<(u8, usize)> {
    let FilledSurface {
        filled_m,
        flat_step,
    } = surface;
    let elev_s = grid.elev_s;
    let f_c = filled_m[idx];
    let step_c = flat_step[idx];
    let e_c = elev_s[idx];

    let mut best_slope = 0.0_f64;
    let mut best_downhill: Option<(u8, usize)> = None;
    let mut best_flat_key = (u32::MAX, f32::INFINITY, f64::INFINITY, usize::MAX);
    let mut best_flat: Option<(u8, usize)> = None;

    for (dir, n_idx) in grid.neighbors_xy(x, y) {
        let dist_m = dists[dir];
        let f_n = filled_m[n_idx];
        match f_n.total_cmp(&f_c) {
            Ordering::Less => {
                let slope = f64::from(f_c - f_n) / dist_m;
                if slope > best_slope {
                    best_slope = slope;
                    best_downhill = Some((d8_dir_code(dir), n_idx));
                }
            }
            Ordering::Equal => {
                let n_step = flat_step[n_idx];
                let n_e = elev_s[n_idx];
                let strictly_lower = n_step
                    .cmp(&step_c)
                    .then_with(|| n_e.total_cmp(&e_c))
                    .then_with(|| n_idx.cmp(&idx))
                    .is_lt();
                if strictly_lower {
                    let is_better = n_step
                        .cmp(&best_flat_key.0)
                        .then_with(|| n_e.total_cmp(&best_flat_key.1))
                        .then_with(|| dist_m.total_cmp(&best_flat_key.2))
                        .then_with(|| n_idx.cmp(&best_flat_key.3))
                        .is_lt();
                    if is_better {
                        best_flat_key = (n_step, n_e, dist_m, n_idx);
                        best_flat = Some((d8_dir_code(dir), n_idx));
                    }
                }
            }
            Ordering::Greater => {}
        }
    }

    best_downhill.or(best_flat)
}

/// Stage 4: converts annual local runoff (`mm/yr`) into per-cell volumetric runoff (`m³/s`, zero
/// on ocean) in parallel over rows, returning `(local_q_m3ps, total_runoff_m3ps)`.
pub(super) fn compute_local_runoff_m3ps(
    grid: &RoutingGrid<'_>,
    runoff_s: &[f32],
) -> (Vec<f64>, f64) {
    let n = grid.len();
    let w = grid.w;
    let elev_s = grid.elev_s;
    let mut local_q_m3ps = vec![0.0_f64; n];

    // Reduce row totals deterministically in row order `0..h`.
    let row_totals: Vec<f64> = local_q_m3ps
        .par_chunks_exact_mut(w)
        .zip(grid.row_area_m2.par_iter())
        .enumerate()
        .map(|(y, (q_row, &area_m2))| {
            let mm_yr_to_m3ps = (1.0e-3 * area_m2) / SECONDS_PER_YEAR;
            let row_off = y * w;
            let elev_row = &elev_s[row_off..row_off + w];
            let ro_row = &runoff_s[row_off..row_off + w];
            let mut row_sum = 0.0_f64;
            for ((dst, &e), &ro) in q_row.iter_mut().zip(elev_row).zip(ro_row) {
                if e >= 0.0 {
                    let q = f64::from(ro).max(0.0) * mm_yr_to_m3ps;
                    *dst = q;
                    row_sum += q;
                }
            }
            row_sum
        })
        .collect();

    let total_runoff_m3ps: f64 = row_totals.into_iter().sum();
    (local_q_m3ps, total_runoff_m3ps)
}

/// Edit-grid discharge raster and global routing totals from the final accumulation.
#[expect(
    clippy::struct_field_names,
    reason = "explicit physical unit suffix (_m3ps) per repo convention"
)]
pub(super) struct DischargeSummary {
    /// River discharge per cell (`m³/s`, `0.0` on ocean).
    pub(super) discharge_m3ps: Vec<f32>,
    pub(super) max_discharge_m3ps: f32,
    pub(super) ocean_outflow_m3ps: f64,
    pub(super) lake_evap_m3ps: f64,
}

/// Visits every land cell in upstream-to-downstream topological (Kahn) order along
/// `downstream_idx`, calling `visit(u, ds)` with `u`'s land downstream neighbor (if any) before
/// that neighbor itself is visited.
fn for_each_land_cell_topological(
    elev_s: &[f32],
    downstream_idx: &[u32],
    mut visit: impl FnMut(usize, Option<usize>),
) {
    let n = elev_s.len();
    let land_ds = |i: usize| {
        let ds = downstream_idx[i];
        (ds != NO_DOWNSTREAM && elev_s[ds as usize] >= 0.0).then_some(ds as usize)
    };
    // Every cell has at most 8 D8 upstream neighbors, so `u8` saves 24 MiB at 4K.
    let mut in_deg = vec![0_u8; n];
    for (i, &e) in elev_s.iter().enumerate() {
        if e >= 0.0
            && let Some(ds) = land_ds(i)
        {
            in_deg[ds] += 1;
        }
    }

    let mut queue: VecDeque<u32> = VecDeque::new();
    for (i, &e) in elev_s.iter().enumerate() {
        if e >= 0.0 && in_deg[i] == 0 {
            queue.push_back(cell_u32(i));
        }
    }
    while let Some(u_u32) = queue.pop_front() {
        let u = u_u32 as usize;
        let ds = land_ds(u);
        visit(u, ds);
        if let Some(ds) = ds {
            in_deg[ds] -= 1;
            if in_deg[ds] == 0 {
                queue.push_back(cell_u32(ds));
            }
        }
    }
}

/// Topological accumulation of `local_q_m3ps` across all land cells along `downstream_idx`.
pub(super) fn accumulate_discharge_dag(
    elev_s: &[f32],
    downstream_idx: &[u32],
    local_q_m3ps: &[f64],
) -> Vec<f64> {
    let mut q_acc = local_q_m3ps.to_vec();
    for_each_land_cell_topological(elev_s, downstream_idx, |u, ds| {
        if let Some(ds) = ds {
            q_acc[ds] += q_acc[u];
        }
    });
    q_acc
}

/// Stage 7: final mass-conserving topological discharge accumulation and scalar summary.
///
/// Reuses `discharge_buf` (initialized with `local_q_m3ps`) in-place and accumulates
/// `ocean_outflow_m3ps` / `lake_evap_m3ps` directly without allocating dense `outflow` or
/// `evaporated` buffers (-192 MiB at `4096×2048`).
pub(super) fn accumulate_and_summarize_discharge(
    elev_s: &[f32],
    downstream_idx: &[u32],
    mut discharge_buf: Vec<f64>,
    lake_mask: &[u8],
    freshwater_evap_sink_m3ps: &HashMap<u32, f64>,
) -> DischargeSummary {
    let n = elev_s.len();
    let mut discharge_m3ps = vec![0.0_f32; n];
    let mut max_discharge_m3ps = 0.0_f32;
    let mut ocean_outflow_m3ps = 0.0_f64;
    let mut lake_evap_m3ps = 0.0_f64;
    let freshwater_id = LakeKind::Freshwater.id();

    for_each_land_cell_topological(elev_s, downstream_idx, |u, land_ds| {
        let avail = discharge_buf[u].max(0.0);
        let evap = if lake_mask[u] == freshwater_id {
            freshwater_evap_sink_m3ps
                .get(&cell_u32(u))
                .copied()
                .unwrap_or(0.0)
                .clamp(0.0, avail)
        } else {
            0.0
        };
        // A lake's evaporation is debited at its spill exits, so they report the river leaving it.
        let out = (avail - evap).max(0.0);
        lake_evap_m3ps += evap;
        let q_f32 = to_f32(out);
        discharge_m3ps[u] = q_f32;
        max_discharge_m3ps = max_discharge_m3ps.max(q_f32);

        if let Some(ds) = land_ds {
            discharge_buf[ds] += out;
        } else {
            let raw_ds = downstream_idx[u];
            if raw_ds == NO_DOWNSTREAM {
                // Terminal endorheic sink: all remaining water reaching the sink evaporates.
                lake_evap_m3ps += out;
            } else {
                // `land_ds` is `None` and `raw_ds != NO_DOWNSTREAM`, so `raw_ds` is an ocean cell.
                ocean_outflow_m3ps += out;
            }
        }
    });

    DischargeSummary {
        discharge_m3ps,
        max_discharge_m3ps,
        ocean_outflow_m3ps,
        lake_evap_m3ps,
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::synthetic_bowl_continent;
    use super::super::{HydrologyConfig, WaterBalanceGrids, route_hydrology_from_water_balance};
    use super::*;

    #[test]
    fn priority_flood_never_lowers_terrain_and_fills_the_bowl() {
        let elev = synthetic_bowl_continent(64, 32);
        let grid = RoutingGrid::new(&elev);
        let surface = priority_flood_fill(&grid);
        for (i, (&e, &f)) in grid.elev_s.iter().zip(&surface.filled_m).enumerate() {
            assert!(f >= e, "cell {i} lowered from {e} to {f}");
            if e < 0.0 {
                assert_eq!(f.to_bits(), e.to_bits(), "ocean cell {i} was modified");
            }
        }
        // The 200 m bowl floor at the centre is filled up to its (much higher) rim.
        let centre = 16 * 64 + 32;
        assert!(surface.filled_m[centre] > grid.elev_s[centre] + 500.0);
    }

    #[test]
    fn flow_directions_drain_every_land_cell_downhill_to_the_ocean() {
        let elev = synthetic_bowl_continent(64, 32);
        let grid = RoutingGrid::new(&elev);
        let surface = priority_flood_fill(&grid);
        let routing = compute_flow_directions(&grid, &surface);
        for start in (0..grid.len()).filter(|&i| grid.elev_s[i] >= 0.0) {
            let mut cur = start;
            for _ in 0..grid.len() {
                let ds = routing.downstream_idx[cur];
                assert_ne!(ds, NO_DOWNSTREAM, "land cell {cur} has no receiver");
                let ds = ds as usize;
                assert!(
                    surface.filled_m[ds] <= surface.filled_m[cur],
                    "cell {cur} routes uphill to {ds}"
                );
                cur = ds;
                if grid.elev_s[cur] < 0.0 {
                    break;
                }
            }
            assert!(
                grid.elev_s[cur] < 0.0,
                "cell {start} never reaches the ocean"
            );
        }
    }

    #[test]
    fn river_routes_seamlessly_across_antimeridian() {
        let w = 64;
        let h = 32;
        // Continent straddling the ±180° seam: highest ridge at x = w - 4 sloping eastward across
        // x = w - 1 -> x = 0 -> ocean at x = 6.
        let mut data = vec![-200.0_f32; w * h];
        for y in 10..22 {
            for step in 0..10 {
                let x = (w - 4 + step) % w;
                data[y * w + x] = 1_000.0 - step as f32 * 95.0;
            }
        }
        let elev = Grid::from_vec(w, h, data).unwrap();
        let p = Grid::new(w, h, 1_000.0_f32).unwrap();
        let pet = Grid::new(w, h, 400.0_f32).unwrap();
        let ro = Grid::new(w, h, 600.0_f32).unwrap();
        let sm = Grid::new(w, h, 0.7_f32).unwrap();
        let hydro = route_hydrology_from_water_balance(
            &elev,
            WaterBalanceGrids {
                annual_precip_mm: p,
                annual_pet_mm: pet,
                annual_runoff_mm: ro,
                mean_soil_moisture: sm,
                open_water: None,
            },
            &HydrologyConfig::default(),
            Vec::new(),
        )
        .unwrap();
        assert!(hydro.is_valid_for(w, h));
        // River at x = 0 (just east of the seam) must carry accumulated discharge from x = w - 4..w - 1!
        let q_ridge = *hydro.discharge_m3ps.get(w - 4, 16);
        let q_across_seam = *hydro.discharge_m3ps.get(0, 16);
        assert!(
            q_across_seam > q_ridge * 3.0,
            "expected discharge accumulation across ±180° seam: ridge={q_ridge:.1}, seam={q_across_seam:.1}"
        );
    }

    #[test]
    fn tiled_hydrology_priority_flood_matches_serial_and_is_acyclic() {
        let (w, h) = (96, 48);
        let mut state = 0x1234_ABCD_9988_7766_u64;
        let mut next_u32 = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 32) as u32
        };

        // Case 1: coastal world with a bowl straddling the ±180° antimeridian and quantized flats.
        let mut data = vec![-200.0_f32; w * h];
        for y in 6..42 {
            for x in 0..w {
                if !(20..76).contains(&x) {
                    let is_bowl = (14..34).contains(&y) && (x < 10 || x >= w - 10);
                    data[y * w + x] = if is_bowl {
                        40.0 + ((next_u32() % 3) as f32) * 5.0
                    } else {
                        180.0 + ((next_u32() % 8) as f32) * 15.0
                    };
                }
            }
        }
        // Case 2: all-land spherical world (global-minimum outlet fallback).
        let all_land: Vec<f32> = (0..w * h)
            .map(|_| 50.0 + ((next_u32() % 10) as f32) * 10.0)
            .collect();

        for elev_data in [data, all_land] {
            let elev = Grid::from_vec(w, h, elev_data).unwrap();
            let grid = RoutingGrid::new(&elev);
            let serial = priority_flood_fill_serial(&grid);
            let topo = TiledTopology::spherical_uniform(w, h);

            let mut ref_steps: Option<Vec<u32>> = None;
            for tile_side in [12, 24, 48] {
                let mut filled_m = vec![0.0_f32; w * h];
                let mut flat_step = vec![0_u32; w * h];
                let mut bits = Vec::new();
                tiled_flood::priority_flood_tiled(
                    grid.elev_s,
                    &topo,
                    &[],
                    tile_side,
                    &mut bits,
                    &mut filled_m,
                    &mut flat_step,
                );
                for (i, (&got, &want)) in filled_m.iter().zip(&serial.filled_m).enumerate() {
                    assert_eq!(
                        got.to_bits(),
                        want.to_bits(),
                        "hydrology filled_m mismatch at {i} for tile_side={tile_side}"
                    );
                }
                if let Some(ref base) = ref_steps {
                    assert_eq!(
                        flat_step, *base,
                        "flat_step varied for tile_side={tile_side}"
                    );
                } else {
                    ref_steps = Some(flat_step.clone());
                }

                // Every land cell must either reach ocean or the single all-land sink without cycles.
                let surface = FilledSurface {
                    filled_m,
                    flat_step,
                };
                let routing = compute_flow_directions(&grid, &surface);
                let mut visited_stamp = vec![0_u32; w * h];
                for start in 0..w * h {
                    if grid.elev_s[start] < 0.0 || visited_stamp[start] != 0 {
                        continue;
                    }
                    let stamp = cell_u32(start + 1);
                    let mut cur = start;
                    loop {
                        visited_stamp[cur] = stamp;
                        let ds = routing.downstream_idx[cur];
                        if ds == NO_DOWNSTREAM {
                            break;
                        }
                        cur = ds as usize;
                        assert_ne!(
                            visited_stamp[cur], stamp,
                            "cycle detected in tiled hydrology flow at cell {cur}"
                        );
                        if visited_stamp[cur] != 0 {
                            break;
                        }
                    }
                }
            }
        }
    }
}
