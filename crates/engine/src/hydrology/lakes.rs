//! Depression basins and the water balance that makes each an overflowing lake or a closed one.

use std::collections::{HashMap, VecDeque};

use rayon::prelude::*;

use crate::d8::{FloodQueue, d8_dir_code, d8_neighbor_indices};
use crate::grid::{lon_deg_for_col, to_f32};
use crate::math::cell_u32;

use super::outlets::Overflow;
use super::routing::{FilledSurface, FlowRouting, NO_DOWNSTREAM, RoutingGrid};
use super::{FLOW_DIR_SINK, HydrologyConfig, LakeCellEvap, LakeKind, OpenWaterClimate};

/// Temporary unvisited marker used inside `reroute_endorheic_basin_inward`.
const BASIN_UNVISITED: u32 = u32::MAX - 1;

pub(super) struct DepressionBasin {
    pub(super) id: u32,
    pub(super) spill_elev_m: f32,
    pub(super) max_depth_m: f32,
    pub(super) max_step: u32,
    pub(super) cells: Vec<u32>,
}

impl DepressionBasin {
    /// Water surface elevation (`m`) of a closed lake covering the `eq_count >= 1` deepest cells
    /// (`cells` sorted floor-upward).
    fn closed_lake_surface_m(&self, elev_s: &[f32], eq_count: usize) -> f32 {
        if eq_count < self.cells.len() {
            f32::midpoint(
                elev_s[self.cells[eq_count - 1] as usize],
                elev_s[self.cells[eq_count] as usize],
            )
        } else {
            self.spill_elev_m
        }
    }
}

/// Every filled depression on the edit grid.
pub(super) struct DepressionBasins {
    /// Basin id per cell (`u32::MAX` outside any depression).
    pub(super) basin_id: Vec<u32>,
    /// Basins ordered upstream to downstream (highest spill elevation first).
    pub(super) basins: Vec<DepressionBasin>,
}

/// Stage 3: groups filled land cells into connected depression basins sharing one spill
/// elevation, ordered upstream to downstream.
pub(super) fn identify_depression_basins(
    grid: &RoutingGrid<'_>,
    surface: &FilledSurface,
) -> DepressionBasins {
    let elev_s = grid.elev_s;
    let FilledSurface {
        filled_m,
        flat_step,
    } = surface;
    let n = grid.len();
    let mut basin_id = vec![u32::MAX; n];
    let mut basins: Vec<DepressionBasin> = Vec::new();
    let mut bfs: VecDeque<u32> = VecDeque::new();

    for i in 0..n {
        if elev_s[i] < 0.0 || basin_id[i] != u32::MAX || filled_m[i] <= elev_s[i] {
            continue;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "number of distinct basins fits well within u32"
        )]
        let bid = basins.len() as u32;
        let spill_elev_m = filled_m[i];
        let mut cells = Vec::new();
        let mut max_depth_m = 0.0_f32;
        let mut max_step = 0_u32;

        basin_id[i] = bid;
        bfs.push_back(cell_u32(i));
        while let Some(c_u32) = bfs.pop_front() {
            let c = c_u32 as usize;
            cells.push(c_u32);
            max_depth_m = max_depth_m.max(filled_m[c] - elev_s[c]);
            max_step = max_step.max(flat_step[c]);
            for (_, n_idx) in grid.neighbors(c) {
                if elev_s[n_idx] >= 0.0
                    && basin_id[n_idx] == u32::MAX
                    && filled_m[n_idx] > elev_s[n_idx]
                    && (filled_m[n_idx] - spill_elev_m).abs() < 1.0e-4
                {
                    basin_id[n_idx] = bid;
                    bfs.push_back(cell_u32(n_idx));
                }
            }
        }

        basins.push(DepressionBasin {
            id: bid,
            spill_elev_m,
            max_depth_m,
            max_step,
            cells,
        });
    }

    // Sort basins upstream-to-downstream (highest spill elevation first, tie-break by flat_step).
    basins.sort_by(|a, b| {
        b.spill_elev_m
            .total_cmp(&a.spill_elev_m)
            .then_with(|| b.max_step.cmp(&a.max_step))
            .then_with(|| a.id.cmp(&b.id))
    });

    DepressionBasins { basin_id, basins }
}

/// Lake rasters and tallies produced by the basin water-balance solve.
pub(super) struct LakeState {
    pub(super) lake_mask: Vec<u8>,
    pub(super) lake_depth_m: Vec<f32>,
    /// Sparse lake evaporation (`m³/s`) debited at each freshwater lake's spill exit cells, where
    /// the whole lake's inflow has gathered (a lake cell's own flow may not cover its evaporation).
    pub(super) freshwater_evap_sink_m3ps: HashMap<u32, f64>,
    pub(super) lake_evap: Vec<LakeCellEvap>,
    pub(super) overflows: Vec<Overflow>,
    pub(super) freshwater_lake_count: usize,
    pub(super) endorheic_lake_count: usize,
    pub(super) freshwater_lake_area_km2: f64,
    pub(super) endorheic_lake_area_km2: f64,
}

impl LakeState {
    fn new(n: usize) -> Self {
        Self {
            lake_mask: vec![LakeKind::None.id(); n],
            lake_depth_m: vec![0.0_f32; n],
            freshwater_evap_sink_m3ps: HashMap::new(),
            lake_evap: Vec::new(),
            overflows: Vec::new(),
            freshwater_lake_count: 0,
            endorheic_lake_count: 0,
            freshwater_lake_area_km2: 0.0,
            endorheic_lake_area_km2: 0.0,
        }
    }

    /// Floods an exorheic basin to its spill lip and debits the lake's evaporation from `exits`.
    /// Returns that total evaporation (`m³/s`).
    fn fill_freshwater_lake(
        &mut self,
        grid: &RoutingGrid<'_>,
        cfg: &HydrologyConfig,
        basin: &DepressionBasin,
        cell_evap_m3ps: &[f64],
        exits: &[SpillExit],
    ) -> f64 {
        let mut lake_evap_m3ps = 0.0_f64;
        let mut lake_area_km2 = 0.0_f64;
        for (&c_u32, &cell_evap) in basin.cells.iter().zip(cell_evap_m3ps) {
            let c = c_u32 as usize;
            let depth = (basin.spill_elev_m - grid.elev_s[c]).max(0.0);
            if depth > 0.0 {
                self.lake_mask[c] = LakeKind::Freshwater.id();
                self.lake_depth_m[c] = depth;
                lake_evap_m3ps += cell_evap;
                lake_area_km2 += grid.cell_area_km2(c);
            }
        }
        if lake_area_km2 >= cfg.min_lake_area_km2 {
            self.freshwater_lake_count += 1;
            self.freshwater_lake_area_km2 += lake_area_km2;
        }
        self.freshwater_evap_sink_m3ps.extend(
            split_across_exits(exits, lake_evap_m3ps).map(|(exit, share)| (exit.from, share)),
        );
        lake_evap_m3ps
    }

    /// Records what each visible lake cell among `cells` evaporates: the rain and river water it
    /// loses, with `net_loss_m3ps` scaled so the lake as a whole loses exactly `lake_loss_m3ps`.
    fn record_evaporation(
        &mut self,
        grid: &RoutingGrid<'_>,
        climate: &LakeClimate<'_>,
        cells: &[u32],
        net_loss_m3ps: &[f64],
        lake_loss_m3ps: f64,
    ) {
        let net_sum: f64 = net_loss_m3ps.iter().sum();
        let scale = if net_sum > 0.0 {
            lake_loss_m3ps / net_sum
        } else {
            0.0
        };
        for (&idx, &net_loss) in cells.iter().zip(net_loss_m3ps) {
            let c = idx as usize;
            if self.lake_mask[c] == LakeKind::None.id() {
                continue;
            }
            // `local_q` was counted as inflow, so only the rest of the rain is added back.
            let inflow_loss_mm =
                (net_loss * scale - climate.local_q_m3ps[c]) / grid.mm_yr_to_m3ps(c / grid.w);
            let evap_mm = (inflow_loss_mm + f64::from(climate.precip_s[c])).max(0.0);
            self.lake_evap.push(LakeCellEvap {
                idx,
                evap_mm_yr: to_f32(evap_mm),
            });
        }
    }

    /// Marks the closed salt lake covering the `eq_count` deepest cells of an endorheic basin
    /// (cells sorted floor-upward), when inflow sustains a visible water area.
    fn fill_endorheic_lake(
        &mut self,
        grid: &RoutingGrid<'_>,
        cfg: &HydrologyConfig,
        basin: &DepressionBasin,
        eq_count: usize,
    ) {
        let elev_s = grid.elev_s;
        let lake_cells = &basin.cells[..eq_count];
        let eq_area_km2: f64 = lake_cells
            .iter()
            .map(|&c| grid.cell_area_km2(c as usize))
            .sum();
        if eq_count > 0 && eq_area_km2 >= cfg.min_lake_area_km2 {
            let water_surface_m = basin.closed_lake_surface_m(elev_s, eq_count);
            self.endorheic_lake_count += 1;
            self.endorheic_lake_area_km2 += eq_area_km2;
            for &c_u32 in lake_cells {
                let c = c_u32 as usize;
                self.lake_mask[c] = LakeKind::Endorheic.id();
                self.lake_depth_m[c] = (water_surface_m - elev_s[c]).max(0.5);
            }
        }
    }
}

/// A basin cell whose water leaves the basin.
#[derive(Debug, Clone, Copy)]
pub(super) struct SpillExit {
    pub(super) from: u32,
    /// Receiving cell outside the basin (or [`NO_DOWNSTREAM`]).
    pub(super) to: u32,
    pub(super) discharge_m3ps: f64,
}

/// A depression basin's routing boundary under the initial (evaporation-free) accumulation.
struct BasinBoundary {
    /// Discharge entering the basin from upstream land cells outside it (`m³/s`).
    external_inflow_m3ps: f64,
    exits: Vec<SpillExit>,
}

fn basin_boundary(
    grid: &RoutingGrid<'_>,
    basin: &DepressionBasin,
    basin_id: &[u32],
    downstream_idx: &[u32],
    q_acc: &[f64],
) -> BasinBoundary {
    let elev_s = grid.elev_s;
    let bid = basin.id;
    let mut external_inflow_m3ps = 0.0_f64;
    let mut exits: Vec<SpillExit> = Vec::new();
    for &c_u32 in &basin.cells {
        let c = c_u32 as usize;
        let ds = downstream_idx[c];
        if ds == NO_DOWNSTREAM || elev_s[ds as usize] < 0.0 || basin_id[ds as usize] != bid {
            exits.push(SpillExit {
                from: c_u32,
                to: ds,
                discharge_m3ps: q_acc[c],
            });
        }
        for (_, n_idx) in grid.neighbors(c) {
            if elev_s[n_idx] >= 0.0 && basin_id[n_idx] != bid && downstream_idx[n_idx] == c_u32 {
                external_inflow_m3ps += q_acc[n_idx];
            }
        }
    }
    BasinBoundary {
        external_inflow_m3ps,
        exits,
    }
}

/// A cell joins a closed lake while the inflow not yet evaporated by deeper cells still covers
/// at least this fraction of the cell's own open-water evaporation.
const ENDORHEIC_MIN_COVERED_EVAP_FRACTION: f64 = 0.35;

/// Number of a closed basin's deepest cells (`cell_evap_m3ps` sorted floor-upward) that its lake
/// covers once open-water evaporation balances `inflow_m3ps`.
fn endorheic_equilibrium_cell_count(cell_evap_m3ps: &[f64], inflow_m3ps: f64) -> usize {
    let mut cum_evap = 0.0_f64;
    let mut eq_count = 0_usize;
    if inflow_m3ps > 0.0 {
        for (k, &cell_evap) in cell_evap_m3ps.iter().enumerate() {
            let remaining = inflow_m3ps - cum_evap;
            if cell_evap <= 0.0 || remaining >= ENDORHEIC_MIN_COVERED_EVAP_FRACTION * cell_evap {
                eq_count = k + 1;
            }
            cum_evap += cell_evap;
            if cum_evap >= inflow_m3ps {
                break;
            }
        }
    }
    eq_count
}

/// Fewest lake cells worth handing to another thread. Most basins are far smaller, and waking the
/// thread pool costs more than evaluating their evaporation.
const MIN_LAKE_CELLS_PER_TASK: usize = 1024;

/// Annual climate inputs for a depression's open-water balance on the edit grid.
pub(super) struct LakeClimate<'a> {
    pub(super) precip_s: &'a [f32],
    /// Annual PET at the terrain (lake bed) elevation, used when `open_water` is `None`.
    pub(super) pet_s: &'a [f32],
    pub(super) local_q_m3ps: &'a [f64],
    pub(super) open_water: Option<&'a OpenWaterClimate>,
}

impl LakeClimate<'_> {
    /// Water each of `cells` loses (`m³/s`) once submerged by a lake whose surface is at
    /// `surface_m`: open-water evaporation minus rain, plus the local runoff already counted as
    /// inflow (capped `>= 0` so wet lakes don't synthesize extra water).
    fn submerged_evap_m3ps(
        &self,
        grid: &RoutingGrid<'_>,
        cfg: &HydrologyConfig,
        cells: &[u32],
        surface_m: f32,
    ) -> Vec<f64> {
        cells
            .par_iter()
            .with_min_len(MIN_LAKE_CELLS_PER_TASK)
            .map(|&c_u32| {
                let c = c_u32 as usize;
                let (x, y) = (c % grid.w, c / grid.w);
                let pet_mm = self.open_water.map_or_else(
                    || f64::from(self.pet_s[c]),
                    |climate| climate.annual_pet_mm(y, lon_deg_for_col(x, grid.w), surface_m),
                );
                let net_evap_mm = cfg.open_water_evap_factor * pet_mm.max(0.0)
                    - f64::from(self.precip_s[c]).max(0.0);
                (net_evap_mm * grid.mm_yr_to_m3ps(y) + self.local_q_m3ps[c]).max(0.0)
            })
            .collect()
    }
}

/// Maximum refinements of a closed lake's level against its level-dependent evaporation. A level
/// shift of 100 m changes PET by only a few percent, so the cell count settles almost at once.
const CLOSED_LAKE_LEVEL_ITERS: usize = 4;

/// Number of the basin's deepest cells covered by a closed lake that evaporates `inflow_m3ps`,
/// with those cells' evaporation (`m³/s`) at the lake's level. Starts from `spill_evap_m3ps`
/// (evaporation with the surface at the spill lip).
fn solve_closed_lake(
    grid: &RoutingGrid<'_>,
    cfg: &HydrologyConfig,
    climate: &LakeClimate<'_>,
    basin: &DepressionBasin,
    spill_evap_m3ps: Vec<f64>,
    inflow_m3ps: f64,
) -> (usize, Vec<f64>) {
    let mut evap_m3ps = spill_evap_m3ps;
    let mut eq_count = endorheic_equilibrium_cell_count(&evap_m3ps, inflow_m3ps);
    for _ in 0..CLOSED_LAKE_LEVEL_ITERS {
        if eq_count == 0 {
            break;
        }
        let surface_m = basin.closed_lake_surface_m(grid.elev_s, eq_count);
        evap_m3ps = climate.submerged_evap_m3ps(grid, cfg, &basin.cells, surface_m);
        let refined = endorheic_equilibrium_cell_count(&evap_m3ps, inflow_m3ps);
        if refined == eq_count {
            break;
        }
        eq_count = refined;
    }
    evap_m3ps.truncate(eq_count);
    (eq_count, evap_m3ps)
}

/// Stage 6: solves each significant depression's water balance, upstream to downstream.
///
/// A basin whose full open-water evaporation is below its inflow becomes an exorheic freshwater
/// lake that spills downstream minus its evaporation. Otherwise it becomes a closed endorheic
/// basin: its spill outflow is cut off downstream and its cells are rerouted inward to its floor.
/// `q_acc` is kept up to date so downstream basins see the reduced inflow.
pub(super) fn resolve_depression_lakes(
    grid: &RoutingGrid<'_>,
    cfg: &HydrologyConfig,
    climate: &LakeClimate<'_>,
    depressions: &mut DepressionBasins,
    routing: &mut FlowRouting,
    q_acc: &mut [f64],
) -> LakeState {
    let elev_s = grid.elev_s;
    let DepressionBasins { basin_id, basins } = depressions;
    let mut lakes = LakeState::new(grid.len());

    for (basin_idx, basin) in basins.iter_mut().enumerate() {
        // Skip tiny quantization micro-pits (keep them filled and spilling cleanly).
        let basin_area_km2: f64 = basin
            .cells
            .iter()
            .map(|&c| grid.cell_area_km2(c as usize))
            .sum();
        if basin.max_depth_m < cfg.min_lake_depth_m || basin_area_km2 < cfg.min_lake_area_km2 {
            continue;
        }

        let boundary = basin_boundary(grid, basin, basin_id, &routing.downstream_idx, q_acc);
        let internal_runoff_m3ps: f64 = basin
            .cells
            .iter()
            .map(|&c| climate.local_q_m3ps[c as usize])
            .sum();
        let initial_outflow_m3ps = boundary.external_inflow_m3ps + internal_runoff_m3ps;

        // Sort basin cells from deepest floor upward to evaluate lake level equilibrium.
        basin.cells.sort_by(|&a, &b| {
            elev_s[a as usize]
                .total_cmp(&elev_s[b as usize])
                .then_with(|| a.cmp(&b))
        });

        let spill_evap_m3ps =
            climate.submerged_evap_m3ps(grid, cfg, &basin.cells, basin.spill_elev_m);
        let full_evap_m3ps = spill_evap_m3ps.iter().fold(0.0_f64, |acc, &e| acc + e);

        if full_evap_m3ps < initial_outflow_m3ps {
            // Exorheic freshwater lake: fills to spill elevation and overflows downstream, so
            // propagate its evaporation loss downstream for the basins below it.
            let lake_evap_m3ps =
                lakes.fill_freshwater_lake(grid, cfg, basin, &spill_evap_m3ps, &boundary.exits);
            lakes.record_evaporation(
                grid,
                climate,
                &basin.cells,
                &spill_evap_m3ps,
                lake_evap_m3ps,
            );
            subtract_split_across_exits(
                &boundary.exits,
                lake_evap_m3ps,
                elev_s,
                &routing.downstream_idx,
                q_acc,
            );
            if let Some(&exit) = boundary
                .exits
                .iter()
                .max_by(|a, b| a.discharge_m3ps.total_cmp(&b.discharge_m3ps))
            {
                lakes.overflows.push(Overflow {
                    basin: basin_idx,
                    exit,
                    outflow_m3ps: initial_outflow_m3ps - lake_evap_m3ps,
                });
            }
        } else {
            // Endorheic closed basin: evaporation balances inflow below the spill lip, so no
            // spill river leaves it.
            let (eq_count, evap_m3ps) = solve_closed_lake(
                grid,
                cfg,
                climate,
                basin,
                spill_evap_m3ps,
                initial_outflow_m3ps,
            );
            lakes.fill_endorheic_lake(grid, cfg, basin, eq_count);
            lakes.record_evaporation(
                grid,
                climate,
                &basin.cells[..eq_count],
                &evap_m3ps,
                initial_outflow_m3ps,
            );
            subtract_split_across_exits(
                &boundary.exits,
                initial_outflow_m3ps,
                elev_s,
                &routing.downstream_idx,
                q_acc,
            );
            reroute_endorheic_basin_inward(
                &basin.cells,
                basin.id,
                grid.w,
                grid.h,
                elev_s,
                basin_id,
                &mut routing.flow_dir,
                &mut routing.downstream_idx,
            );
        }
    }

    lakes
}

/// Splits `total_m3ps` across a basin's spill `exits` in proportion to each exit's discharge,
/// falling back to an even split when no exit carries flow.
fn split_across_exits(
    exits: &[SpillExit],
    total_m3ps: f64,
) -> impl Iterator<Item = (SpillExit, f64)> {
    let exit_q_sum: f64 = exits.iter().map(|e| e.discharge_m3ps.max(0.0)).sum();
    exits.iter().map(move |&exit| {
        let share = if exit_q_sum > 0.0 {
            total_m3ps * (exit.discharge_m3ps.max(0.0) / exit_q_sum)
        } else {
            total_m3ps / exits.len() as f64
        };
        (exit, share)
    })
}

/// Removes `total_m3ps` from the rivers leaving a basin through `exits` and propagates each
/// exit's share downstream.
fn subtract_split_across_exits(
    exits: &[SpillExit],
    total_m3ps: f64,
    elev_s: &[f32],
    downstream_idx: &[u32],
    q_acc: &mut [f64],
) {
    if total_m3ps <= 0.0 {
        return;
    }
    for (exit, share) in split_across_exits(exits, total_m3ps) {
        subtract_downstream_q(exit.to, share, elev_s, downstream_idx, q_acc);
    }
}

/// Propagates a discharge reduction `delta_q` downstream from `start` along the DAG.
fn subtract_downstream_q(
    start: u32,
    delta_q: f64,
    elev_s: &[f32],
    downstream_idx: &[u32],
    q_acc: &mut [f64],
) {
    let mut cur = start;
    let mut guard = 0_usize;
    let max_steps = elev_s.len();
    while cur != NO_DOWNSTREAM && elev_s[cur as usize] >= 0.0 && guard < max_steps {
        let idx = cur as usize;
        q_acc[idx] = (q_acc[idx] - delta_q).max(0.0);
        cur = downstream_idx[idx];
        guard += 1;
    }
}

/// Re-routes all cells of an endorheic basin inward to its lowest cell (`cells[0]`) via BFS so
/// the flow graph remains strictly acyclic and terminates cleanly at the basin sink.
#[expect(
    clippy::too_many_arguments,
    reason = "in-place BFS rerouting over explicit grid slices"
)]
fn reroute_endorheic_basin_inward(
    sorted_cells: &[u32],
    bid: u32,
    w: usize,
    h: usize,
    elev_s: &[f32],
    basin_id: &[u32],
    flow_dir: &mut [u8],
    downstream_idx: &mut [u32],
) {
    let Some(&sink) = sorted_cells.first() else {
        return;
    };
    for &c_u32 in sorted_cells {
        let c = c_u32 as usize;
        flow_dir[c] = FLOW_DIR_SINK;
        downstream_idx[c] = NO_DOWNSTREAM;
    }

    // BFS outward from the deepest sink cell inside the basin using a min-heap by elevation
    // so water routes strictly downhill toward the lake bottom with zero cycles.
    let mut heap = FloodQueue::default();
    // Mark unvisited basin cells with a temporary sentinel (`BASIN_UNVISITED`), leaving `sink` as
    // `NO_DOWNSTREAM` (visited root).
    for &c_u32 in &sorted_cells[1..] {
        downstream_idx[c_u32 as usize] = BASIN_UNVISITED;
    }
    heap.push(elev_s[sink as usize], sink);

    while let Some((_, c_u32)) = heap.pop() {
        let c = c_u32 as usize;
        for (dir, n_idx) in d8_neighbor_indices(c, w, h) {
            if basin_id[n_idx] == bid && downstream_idx[n_idx] == BASIN_UNVISITED {
                // Reverse direction points from neighbor `n_idx` back to `c`.
                flow_dir[n_idx] = d8_dir_code((dir + 4) % 8);
                downstream_idx[n_idx] = c_u32;
                heap.push(elev_s[n_idx], cell_u32(n_idx));
            }
        }
    }

    // Clear any unreachable sentinel (cannot happen in an 8-connected component, defensive).
    for &c_u32 in sorted_cells {
        let c = c_u32 as usize;
        if downstream_idx[c] == BASIN_UNVISITED {
            downstream_idx[c] = NO_DOWNSTREAM;
            flow_dir[c] = FLOW_DIR_SINK;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::routing::SECONDS_PER_YEAR;
    use super::super::tests::synthetic_bowl_continent;
    use super::super::{WaterBalanceGrids, route_hydrology_from_water_balance};
    use super::*;
    use crate::climate::STANDARD_LAPSE_RATE_C_PER_M;
    use crate::grid::Grid;
    use crate::solar::solar_declination_rad;
    use crate::water_balance::radiation_by_row_mj_m2_day;

    #[test]
    fn bowl_basin_is_freshwater_exorheic_when_wet_and_endorheic_when_arid() {
        let w = 64;
        let h = 32;
        let elev = synthetic_bowl_continent(w, h);
        let cfg = HydrologyConfig {
            min_lake_depth_m: 15.0,
            min_lake_area_km2: 1_000.0,
            ..HydrologyConfig::default()
        };

        // 1. Wet climate (high precip & runoff, low PET): depression fills and spills to ocean!
        let wet_p = Grid::new(w, h, 2_000.0_f32).unwrap();
        let wet_pet = Grid::new(w, h, 600.0_f32).unwrap();
        let wet_ro = Grid::new(w, h, 1_400.0_f32).unwrap();
        let wet_sm = Grid::new(w, h, 0.9_f32).unwrap();
        let wet = route_hydrology_from_water_balance(
            &elev,
            WaterBalanceGrids {
                annual_precip_mm: wet_p,
                annual_pet_mm: wet_pet,
                annual_runoff_mm: wet_ro,
                mean_soil_moisture: wet_sm,
                open_water: None,
            },
            &cfg,
            Vec::new(),
        )
        .unwrap();
        assert!(wet.is_valid_for(w, h));
        assert_eq!(wet.stats.freshwater_lake_count, 1);
        assert_eq!(wet.stats.endorheic_lake_count, 0);
        assert!(wet.stats.ocean_outflow_m3ps > wet.stats.total_runoff_m3ps * 0.8);

        // 2. Arid climate (small runoff, huge PET): depression forms an emergent endorheic salt lake
        //    with zero spill outflow from the closed basin!
        let arid_p = Grid::new(w, h, 120.0_f32).unwrap();
        let arid_pet = Grid::new(w, h, 2_200.0_f32).unwrap();
        let arid_ro = Grid::new(w, h, 60.0_f32).unwrap();
        let arid_sm = Grid::new(w, h, 0.1_f32).unwrap();
        let arid = route_hydrology_from_water_balance(
            &elev,
            WaterBalanceGrids {
                annual_precip_mm: arid_p,
                annual_pet_mm: arid_pet,
                annual_runoff_mm: arid_ro,
                mean_soil_moisture: arid_sm,
                open_water: None,
            },
            &cfg,
            Vec::new(),
        )
        .unwrap();
        assert!(arid.is_valid_for(w, h));
        assert_eq!(arid.stats.freshwater_lake_count, 0);
        assert_eq!(arid.stats.endorheic_lake_count, 1);
        assert!(arid.stats.lake_evap_m3ps > 0.0);
        // Vapour handed to the climate is the water the lake loses plus the rain that is not
        // already counted as runoff.
        for (hydro, precip_mm, runoff_mm) in [(&wet, 2_000.0, 1_400.0), (&arid, 120.0, 60.0)] {
            let grid = RoutingGrid::new(&elev);
            let (mut vapour_m3ps, mut rain_m3ps) = (0.0_f64, 0.0_f64);
            for cell in &hydro.lake_evap {
                let m3ps_per_mm = grid.mm_yr_to_m3ps(cell.idx as usize / w);
                vapour_m3ps += f64::from(cell.evap_mm_yr) * m3ps_per_mm;
                rain_m3ps += (precip_mm - runoff_mm) * m3ps_per_mm;
            }
            let expected = hydro.stats.lake_evap_m3ps + rain_m3ps;
            assert!(
                (vapour_m3ps / expected - 1.0).abs() < 1.0e-5,
                "vapour {vapour_m3ps:.1} vs water lost {expected:.1} m3/s"
            );
        }
        // Exact mass conservation: runoff = ocean outflow + lake evaporation
        let balance_err = ((arid.stats.ocean_outflow_m3ps + arid.stats.lake_evap_m3ps)
            - arid.stats.total_runoff_m3ps)
            .abs()
            / arid.stats.total_runoff_m3ps;
        assert!(
            balance_err < 1.0e-6,
            "water conservation error too large: {balance_err}"
        );
    }

    /// Plain sloping east to the ocean with a `5 × 5` pit (`pit_depth_m` below the slope) fed by
    /// the rows west of it, so the lake's catchment is several times larger than the lake.
    fn sloping_plain_with_pit(w: usize, h: usize, pit_depth_m: f32) -> Grid<f32> {
        Grid::from_fn(w, h, |x, y| {
            if !(10..40).contains(&x) || !(8..24).contains(&y) {
                return -500.0;
            }
            let plain_m = 2_600.0 - 20.0 * (x - 10) as f32;
            if (28..33).contains(&x) && (14..19).contains(&y) {
                plain_m - pit_depth_m
            } else {
                plain_m
            }
        })
        .unwrap()
    }

    /// Default settings with every lake kept behind its original barrier.
    fn uncut_outlets() -> HydrologyConfig {
        HydrologyConfig {
            outlet_retreat_km: 0.0,
            ..HydrologyConfig::default()
        }
    }

    #[test]
    fn overflowing_lake_evaporates_its_full_open_water_demand() {
        let (w, h) = (64, 32);
        let elev = sloping_plain_with_pit(w, h, 300.0);
        let cfg = uncut_outlets();
        let (precip_mm, pet_mm, runoff_mm) = (1_000.0_f32, 1_200.0_f32, 600.0_f32);
        let hydro = route_hydrology_from_water_balance(
            &elev,
            WaterBalanceGrids {
                annual_precip_mm: Grid::new(w, h, precip_mm).unwrap(),
                annual_pet_mm: Grid::new(w, h, pet_mm).unwrap(),
                annual_runoff_mm: Grid::new(w, h, runoff_mm).unwrap(),
                mean_soil_moisture: Grid::new(w, h, 0.7_f32).unwrap(),
                open_water: None,
            },
            &cfg,
            Vec::new(),
        )
        .unwrap();
        assert!(hydro.is_valid_for(w, h));
        assert_eq!(hydro.stats.freshwater_lake_count, 1);

        // Each lake cell evaporates more than its own runoff; the river feeding the lake covers
        // the rest, wherever in the lake it happens to be routed.
        let net_evap_mm =
            cfg.open_water_evap_factor * f64::from(pet_mm) - f64::from(precip_mm - runoff_mm);
        let demand_m3ps =
            hydro.stats.freshwater_lake_area_km2 * 1.0e3 * net_evap_mm / SECONDS_PER_YEAR;
        let rel_err = (hydro.stats.lake_evap_m3ps - demand_m3ps).abs() / demand_m3ps;
        assert!(
            rel_err < 1.0e-6,
            "lake evaporated {:.1} m3/s of its {demand_m3ps:.1} m3/s demand",
            hydro.stats.lake_evap_m3ps
        );
    }

    #[test]
    fn lake_outflow_does_not_depend_on_how_deep_its_floor_is() {
        // Same lake surface, area, rain, and catchment; only the submerged floor differs. PET at
        // the floor is far higher in the deep pit, but the water evaporates at its surface.
        let (w, h) = (64, 32);
        let climate = OpenWaterClimate {
            sealevel_temp_monthly_c: std::array::from_fn(|_| Grid::new(8, 4, 25.0_f32).unwrap()),
            lapse_rate_c_per_m: STANDARD_LAPSE_RATE_C_PER_M,
            radiation_by_row: radiation_by_row_mj_m2_day(
                h,
                &std::array::from_fn(|m| solar_declination_rad(m, 23.44, 0.0)),
            ),
        };
        let route = |pit_depth_m: f32| {
            let elev = sloping_plain_with_pit(w, h, pit_depth_m);
            let bed_pet_mm = Grid::from_fn(w, h, |x, y| {
                to_f32(climate.annual_pet_mm(y, elev.lon_deg(x), *elev.get(x, y)))
            })
            .unwrap();
            route_hydrology_from_water_balance(
                &elev,
                WaterBalanceGrids {
                    annual_precip_mm: Grid::new(w, h, 1_000.0_f32).unwrap(),
                    annual_pet_mm: bed_pet_mm,
                    annual_runoff_mm: Grid::new(w, h, 600.0_f32).unwrap(),
                    mean_soil_moisture: Grid::new(w, h, 0.7_f32).unwrap(),
                    open_water: Some(climate.clone()),
                },
                &uncut_outlets(),
                Vec::new(),
            )
            .unwrap()
        };
        let (shallow, deep) = (route(300.0), route(1_800.0));
        for hydro in [&shallow, &deep] {
            assert!(hydro.is_valid_for(w, h));
            assert_eq!(hydro.stats.freshwater_lake_count, 1);
        }
        assert!(shallow.stats.lake_evap_m3ps > 0.0);
        let (q_shallow, q_deep) = (
            shallow.stats.ocean_outflow_m3ps,
            deep.stats.ocean_outflow_m3ps,
        );
        assert!(
            (q_shallow - q_deep).abs() < 1.0e-6 * q_shallow,
            "deeper floor changed the outflow: shallow={q_shallow:.1}, deep={q_deep:.1} m3/s"
        );
    }

    #[test]
    fn endorheic_lake_grows_with_inflow_until_it_covers_the_basin() {
        let evap = [1.0, 1.0, 1.0, 1.0];
        assert_eq!(endorheic_equilibrium_cell_count(&evap, 0.0), 0);
        // The third cell joins only when the leftover inflow covers enough of its evaporation.
        assert_eq!(endorheic_equilibrium_cell_count(&evap, 2.2), 2);
        assert_eq!(endorheic_equilibrium_cell_count(&evap, 2.5), 3);
        assert_eq!(endorheic_equilibrium_cell_count(&evap, 10.0), 4);
        // Cells that evaporate nothing never limit the lake.
        assert_eq!(endorheic_equilibrium_cell_count(&[0.0, 2.0], 1.0), 2);
    }

    #[test]
    fn exit_reduction_is_split_in_proportion_to_exit_discharge() {
        // Two independent land chains `0 -> 1` and `2 -> 3`, each draining to ocean cell `4`.
        let elev_s = [10.0_f32, 5.0, 10.0, 5.0, -10.0];
        let downstream_idx = [1_u32, 4, 3, 4, NO_DOWNSTREAM];
        let mut q_acc = vec![90.0, 90.0, 10.0, 10.0, 0.0];
        let exit = |from, to, discharge_m3ps| SpillExit {
            from,
            to,
            discharge_m3ps,
        };

        // Exits `1` and `3` carry 90 and 10 m³/s; removing 50 m³/s should take 45 and 5.
        subtract_split_across_exits(
            &[exit(0, 1, 90.0), exit(2, 3, 10.0)],
            50.0,
            &elev_s,
            &downstream_idx,
            &mut q_acc,
        );
        assert!((q_acc[1] - 45.0).abs() < 1.0e-12, "got {}", q_acc[1]);
        assert!((q_acc[3] - 5.0).abs() < 1.0e-12, "got {}", q_acc[3]);

        // Zero-flow exits fall back to an even split.
        let mut q_even = vec![0.0, 8.0, 0.0, 8.0, 0.0];
        subtract_split_across_exits(
            &[exit(0, 1, 0.0), exit(2, 3, 0.0)],
            4.0,
            &elev_s,
            &downstream_idx,
            &mut q_even,
        );
        assert!((q_even[1] - 6.0).abs() < 1.0e-12 && (q_even[3] - 6.0).abs() < 1.0e-12);
    }
}
