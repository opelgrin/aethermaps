//! Outlet incision: overflowing lakes cut gorges through the barriers that hold them.
//!
//! A knickpoint retreats upstream at a speed proportional to the square root of discharge
//! (stream-power law with `m = 0.5`, `n = 1`), so over a fixed landscape age an outlet river cuts
//! through a barrier of limited *length*, however high it is. A separate limit caps the depth.
//! Closed lakes have no outflow and are never cut.
//!
//! Gorges exist only in the routing surface: they are narrower than a grid cell, so the edited
//! terrain keeps its elevation.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use rayon::prelude::*;

use super::{
    DepressionBasin, DepressionBasins, FloodEntry, FlowRouting, HydrologyConfig, LakeKind,
    LakeState, NO_DOWNSTREAM, RoutingGrid, SpillExit,
};

/// Discharge (`m³/s`) at which [`HydrologyConfig::outlet_retreat_km`] is quoted.
const REFERENCE_DISCHARGE_M3PS: f64 = 1_000.0;
/// Cuts lowering an outlet by less than this (`m`) are ignored, which ends the iteration.
const MIN_CUT_M: f32 = 1.0;
/// Bisection steps for the outlet level: resolves a `1 km` range to about `1 cm`.
const LEVEL_BISECTIONS: usize = 17;

/// An overflowing lake found by the basin water balance.
pub(super) struct Overflow {
    /// Position of the lake's basin in [`DepressionBasins::basins`].
    pub(super) basin: usize,
    /// Exit carrying the most water.
    pub(super) exit: SpillExit,
    /// River leaving the lake after its evaporation (`m³/s`).
    pub(super) outflow_m3ps: f64,
}

/// One routing pass over the current, partly cut surface.
pub(super) struct RoutedPass<'a> {
    pub(super) grid: &'a RoutingGrid<'a>,
    /// Depression-filled elevation (`m`).
    pub(super) filled_m: &'a [f32],
    pub(super) routing: &'a FlowRouting,
    pub(super) depressions: &'a DepressionBasins,
    pub(super) lakes: &'a LakeState,
}

/// A cell lowered to `level_m` where a lake outlet has cut a gorge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct OutletCut {
    pub(super) idx: u32,
    pub(super) level_m: f32,
}

/// A cell on the way from a lake's deepest point to the lowland below its outlet.
struct PathCell {
    idx: u32,
    /// Uncut terrain elevation (`m`): cutting work is always measured from here, so repeated
    /// passes do not get a fresh budget.
    terrain_m: f32,
    /// Current river or lake level (`m`), non-increasing downstream of the outlet.
    level_m: f32,
    length_km: f64,
}

/// Cells to lower where lakes in `pass` cut their outlets; `terrain_m` is the
/// uncut terrain. Empty once every outlet has settled.
pub(super) fn cut_outlets(
    pass: &RoutedPass<'_>,
    terrain_m: &[f32],
    cfg: &HydrologyConfig,
) -> Vec<OutletCut> {
    pass.lakes
        .overflows
        .par_iter()
        .flat_map_iter(|overflow| cut_outlet(pass, terrain_m, cfg, overflow))
        .collect()
}

fn cut_outlet(
    pass: &RoutedPass<'_>,
    terrain_m: &[f32],
    cfg: &HydrologyConfig,
    overflow: &Overflow,
) -> Vec<OutletCut> {
    let basin = &pass.depressions.basins[overflow.basin];
    let reach_km =
        cfg.outlet_retreat_km * (overflow.outflow_m3ps.max(0.0) / REFERENCE_DISCHARGE_M3PS).sqrt();
    if reach_km <= 0.0 {
        return Vec::new();
    }
    let lakebed = lakebed_path(pass, terrain_m, basin, overflow.exit.from);
    let (river, base_level_m) = outlet_river(pass, terrain_m, overflow.exit.to, reach_km);

    let highest_m = lakebed
        .iter()
        .chain(&river)
        .fold(f32::MIN, |acc, c| acc.max(c.terrain_m));
    let floor_m = pass.grid.elev_s[basin.cells[0] as usize];
    let mut low = base_level_m
        .max(floor_m)
        .max(highest_m - cfg.max_outlet_incision_m);
    let mut high = basin.spill_elev_m;
    if low >= high {
        return Vec::new();
    }
    // The barrier only gets longer as the level drops, so bisect for the lowest one within reach.
    if barrier_km(&lakebed, &river, low) <= reach_km {
        high = low;
    }
    for _ in 0..LEVEL_BISECTIONS {
        let mid = f32::midpoint(low, high);
        if barrier_km(&lakebed, &river, mid) <= reach_km {
            high = mid;
        } else {
            low = mid;
        }
    }
    if basin.spill_elev_m - high < MIN_CUT_M {
        return Vec::new();
    }
    lakebed
        .iter()
        .chain(river.iter().take_while(|c| c.level_m > high))
        .filter(|c| pass.grid.elev_s[c.idx as usize] > high)
        .map(|c| OutletCut {
            idx: c.idx,
            level_m: high,
        })
        .collect()
}

/// Length (`km`) of terrain a river at `level_m` must cut through.
fn barrier_km(lakebed: &[PathCell], river: &[PathCell], level_m: f32) -> f64 {
    lakebed
        .iter()
        .chain(river.iter().take_while(|c| c.level_m > level_m))
        .filter(|c| c.terrain_m > level_m)
        .map(|c| c.length_km)
        .sum()
}

/// Lowest route across the lake bed from the basin's deepest cell to `exit`.
fn lakebed_path(
    pass: &RoutedPass<'_>,
    terrain_m: &[f32],
    basin: &DepressionBasin,
    exit: u32,
) -> Vec<PathCell> {
    let grid = pass.grid;
    let start = basin.cells[0];
    // Expanding the lowest cell first makes every parent chain a minimax (lowest-sill) path.
    let mut parent: HashMap<u32, (u32, usize)> = HashMap::from([(start, (start, 0))]);
    let mut open = BinaryHeap::from([Reverse(FloodEntry {
        elev_m: grid.elev_s[start as usize],
        idx: start,
    })]);
    while let Some(Reverse(FloodEntry { idx, .. })) = open.pop() {
        if idx == exit {
            break;
        }
        for (dir, n_idx) in grid.neighbors(idx as usize) {
            let next = super::cell_u32(n_idx);
            if pass.depressions.basin_id[n_idx] == basin.id && !parent.contains_key(&next) {
                parent.insert(next, (idx, dir));
                open.push(Reverse(FloodEntry {
                    elev_m: grid.elev_s[n_idx],
                    idx: next,
                }));
            }
        }
    }

    let mut path = Vec::new();
    let mut cell = exit;
    while let Some(&(prev, dir)) = parent.get(&cell)
        && prev != cell
    {
        path.push(PathCell {
            idx: cell,
            terrain_m: terrain_m[cell as usize],
            level_m: basin.spill_elev_m,
            length_km: grid.row_d8_dist[prev as usize / grid.w][dir] * 1.0e-3,
        });
        cell = prev;
    }
    path
}

/// River from the first cell below the lake down to the sea, the next lake, a closed basin's
/// floor, or `reach_km`, with the lowest level it leads to (`m`).
fn outlet_river(
    pass: &RoutedPass<'_>,
    terrain_m: &[f32],
    start: u32,
    reach_km: f64,
) -> (Vec<PathCell>, f32) {
    let grid = pass.grid;
    let mut river = Vec::new();
    let mut length_km = 0.0;
    let mut level_m = 0.0;
    let mut cell = start;
    while cell != NO_DOWNSTREAM {
        let c = cell as usize;
        if grid.elev_s[c] < 0.0 {
            return (river, 0.0);
        }
        if pass.lakes.lake_mask[c] != LakeKind::None.id() {
            return (river, grid.elev_s[c] + pass.lakes.lake_depth_m[c]);
        }
        level_m = pass.filled_m[c];
        if length_km > reach_km {
            break;
        }
        let dir = pass.routing.flow_dir[c] as usize;
        let step_km = grid.row_d8_dist[c / grid.w]
            .get(dir)
            .map_or(0.0, |d| d * 1.0e-3);
        length_km += step_km;
        river.push(PathCell {
            idx: cell,
            terrain_m: terrain_m[c],
            level_m,
            length_km: step_km,
        });
        cell = pass.routing.downstream_idx[c];
    }
    (river, level_m)
}

#[cfg(test)]
mod tests {
    use super::super::{HydrologyMaps, WaterBalanceGrids, route_hydrology_from_water_balance};
    use super::*;
    use crate::grid::Grid;

    const W: usize = 720;
    const H: usize = 360;
    /// Row of the valley axis, on the equator.
    const AXIS: usize = 180;

    /// West–east valley (`~55 km` cells) draining to an eastern sea. Its head is a basin with a
    /// floor at `floor_m`, held by a `barrier_m` high dam `barrier_cols` long; the valley beyond
    /// lies at `100 m`.
    fn dammed_valley(floor_m: f32, barrier_m: f32, barrier_cols: usize) -> Grid<f32> {
        Grid::from_fn(W, H, |x, y| {
            let dam_end = 60 + barrier_cols;
            let off_axis = y.abs_diff(AXIS);
            if !(38..130).contains(&x) || off_axis > 7 {
                -500.0
            } else if off_axis > 5 || x < 40 {
                2_000.0
            } else if x < 60 {
                floor_m + off_axis as f32
            } else if x < dam_end {
                barrier_m + off_axis as f32
            } else {
                100.0 - 0.1 * (x - dam_end) as f32 + off_axis as f32
            }
        })
        .unwrap()
    }

    fn route(elev: &Grid<f32>, runoff_mm: f32, cfg: &HydrologyConfig) -> HydrologyMaps {
        route_from(elev, runoff_mm, cfg, Vec::new())
    }

    fn route_from(
        elev: &Grid<f32>,
        runoff_mm: f32,
        cfg: &HydrologyConfig,
        cuts: Vec<OutletCut>,
    ) -> HydrologyMaps {
        let uniform = |v: f32| elev.map(|&e| if e >= 0.0 { v } else { 0.0 });
        let wb = WaterBalanceGrids {
            annual_precip_mm: uniform(runoff_mm * 2.0),
            annual_pet_mm: uniform(1_000.0),
            annual_runoff_mm: uniform(runoff_mm),
            mean_soil_moisture: uniform(0.5),
            open_water: None,
        };
        let hydro = route_hydrology_from_water_balance(elev, wb, cfg, cuts).unwrap();
        let s = &hydro.stats;
        let balance = s.ocean_outflow_m3ps + s.lake_evap_m3ps;
        assert!((balance / s.total_runoff_m3ps - 1.0).abs() < 1.0e-9);
        hydro
    }

    fn lake_depth_m(hydro: &HydrologyMaps) -> f32 {
        *hydro.lake_depth_m.get(50, AXIS)
    }

    fn cutting(outlet_retreat_km: f64) -> HydrologyConfig {
        HydrologyConfig {
            outlet_retreat_km,
            max_outlet_incision_m: 300.0,
            ..HydrologyConfig::default()
        }
    }

    #[test]
    fn overflowing_lake_drains_through_a_short_barrier_but_not_a_long_one() {
        let short = dammed_valley(150.0, 350.0, 1);
        assert!(lake_depth_m(&route(&short, 1_000.0, &cutting(0.0))) > 190.0);
        let drained = route(&short, 1_000.0, &cutting(200.0));
        assert!(
            lake_depth_m(&drained).abs() < f32::EPSILON,
            "lake behind a one-cell barrier should drain, got {} m",
            lake_depth_m(&drained)
        );

        let long = dammed_valley(150.0, 350.0, 35);
        assert!(lake_depth_m(&route(&long, 1_000.0, &cutting(200.0))) > 190.0);
    }

    #[test]
    fn deep_basin_keeps_a_lake_below_the_lowland_outside_and_below_the_depth_limit() {
        // Floor 100 m below the valley outside: only the water above that valley can leave.
        let sunken = route(&dammed_valley(1.0, 250.0, 1), 1_000.0, &cutting(200.0));
        let depth_m = lake_depth_m(&sunken);
        assert!((90.0..=110.0).contains(&depth_m), "sunken: {depth_m} m");

        // An 800 m high dam is cut by at most 300 m.
        let high_dam = route(&dammed_valley(150.0, 950.0, 1), 1_000.0, &cutting(200.0));
        let depth_m = lake_depth_m(&high_dam);
        assert!((495.0..=505.0).contains(&depth_m), "high dam: {depth_m} m");
    }

    #[test]
    fn restarting_from_earlier_cuts_does_not_cut_further() {
        // Cutting work is measured from the original terrain, so a restart gets no new budget.
        let elev = dammed_valley(150.0, 950.0, 1);
        let first = route(&elev, 1_000.0, &cutting(200.0));
        assert_ne!(first.outlet_cuts, Vec::new());
        let again = route_from(&elev, 1_000.0, &cutting(200.0), first.outlet_cuts.clone());
        assert_eq!(first, again);
    }

    #[test]
    fn closed_lakes_are_never_cut() {
        let elev = dammed_valley(150.0, 350.0, 1);
        let uncut = route(&elev, 60.0, &cutting(0.0));
        assert_eq!(uncut.stats.endorheic_lake_count, 1);
        assert_eq!(uncut, route(&elev, 60.0, &cutting(200.0)));
    }

    #[test]
    fn stronger_outflow_cuts_longer_barriers() {
        // Same lake and dam; the wetter climate sends about four times the water over it.
        let elev = dammed_valley(150.0, 350.0, 14);
        let (weak, strong) = (
            route(&elev, 700.0, &cutting(200.0)),
            route(&elev, 2_800.0, &cutting(200.0)),
        );
        assert!(weak.stats.freshwater_lake_count == 1, "weak outflow");
        assert!(
            lake_depth_m(&weak) > 190.0 && lake_depth_m(&strong) < 1.0,
            "weak {} m, strong {} m",
            lake_depth_m(&weak),
            lake_depth_m(&strong)
        );
    }
}
