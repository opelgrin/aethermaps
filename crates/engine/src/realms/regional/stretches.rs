//! Shared route stretches on planar regional grids: merges world projected legs, regional town
//! legs, and regional village legs into unified Road and Boat edge graphs, splits at places,
//! gates, junctions, level changes, and river↔open-water transitions, smooths each stretch once
//! with fine river centerline snapping and fine-coast guards, and reassembles complete routes.

use std::collections::{HashMap, HashSet};

use crate::grid::to_f32;
use crate::math::cell_u32;
use crate::regional::Region;

use super::super::ground::Ground;
use super::super::{RouteLevel, RouteWay, WaterSpan, WaterSpanKind};
use super::banks::RiverBankIndex;
use super::clip::PointM;
use super::trace::{RiverCenterlineIndex, smooth_line_planar_fine};

type EdgeKey = (usize, usize);

#[derive(Clone, Copy)]
struct EdgeInfo {
    level: RouteLevel,
    water_kind: Option<WaterSpanKind>,
}

/// One logical leg (world projected or regional) participating in shared-stretch smoothing.
pub(super) struct PlanarLegInput {
    pub(super) way: RouteWay,
    pub(super) level: RouteLevel,
    pub(super) cells: Vec<usize>,
    pub(super) cell_water_kinds: Vec<WaterSpanKind>,
    pub(super) start_m: PointM,
    pub(super) end_m: PointM,
}

/// Reassembled polyline and water-kind spans for one [`PlanarLegInput`].
pub(super) struct AssembledPlanar {
    pub(super) line_m: Vec<[f32; 2]>,
    pub(super) water_spans: Vec<WaterSpan>,
}

struct Stretch {
    way: RouteWay,
    water_kind: Option<WaterSpanKind>,
    cells: Vec<usize>,
    line_m: Vec<[f32; 2]>,
}

struct StretchIndex {
    stretches: Vec<Stretch>,
    edge_to_stretch: HashMap<EdgeKey, usize>,
}

const fn edge_key(a: usize, b: usize) -> EdgeKey {
    if a < b { (a, b) } else { (b, a) }
}

/// Smooths every shared stretch across `legs` once with endpoints pinned and reassembles complete
/// polylines and `water_spans` for each input leg in the same order.
pub(super) fn assemble_planar_routes(
    region: &Region,
    ground: &Ground,
    river_index: &RiverCenterlineIndex,
    river_banks: &RiverBankIndex,
    legs: &[PlanarLegInput],
    place_positions: &HashMap<usize, PointM>,
) -> Vec<AssembledPlanar> {
    let place_cells: HashSet<usize> = place_positions.keys().copied().collect();
    let road_idx = build_stretches(
        region,
        ground,
        river_index,
        river_banks,
        legs,
        RouteWay::Road,
        &place_cells,
        place_positions,
    );
    let boat_idx = build_stretches(
        region,
        ground,
        river_index,
        river_banks,
        legs,
        RouteWay::Boat,
        &place_cells,
        place_positions,
    );
    legs.iter()
        .map(|leg| {
            let index = match leg.way {
                RouteWay::Road => &road_idx,
                RouteWay::Boat => &boat_idx,
            };
            assemble_one(ground, leg, index)
        })
        .collect()
}

#[expect(
    clippy::too_many_arguments,
    reason = "builds deduplicated smoothed stretches sharing region, rivers, banks, and endpoints"
)]
fn build_stretches(
    region: &Region,
    ground: &Ground,
    river_index: &RiverCenterlineIndex,
    river_banks: &RiverBankIndex,
    legs: &[PlanarLegInput],
    way: RouteWay,
    place_cells: &HashSet<usize>,
    place_pos: &HashMap<usize, PointM>,
) -> StretchIndex {
    let edges = collect_edges(legs, way);
    let adj = build_adj(&edges);
    let is_split = |cell: usize| -> bool {
        if place_cells.contains(&cell) {
            return true;
        }
        let Some(nbs) = adj.get(&cell) else {
            return true;
        };
        if nbs.len() != 2 {
            return true;
        }
        nbs[0].1.level != nbs[1].1.level || nbs[0].1.water_kind != nbs[1].1.water_kind
    };

    let mut visited: HashSet<EdgeKey> = HashSet::with_capacity(edges.len());
    let mut stretches = Vec::new();
    let mut edge_to_stretch = HashMap::with_capacity(edges.len());
    let mut nodes: Vec<usize> = adj.keys().copied().collect();
    nodes.sort_unstable();

    for splits_only in [true, false] {
        for &start in &nodes {
            if splits_only && !is_split(start) {
                continue;
            }
            let Some(nbs) = adj.get(&start) else {
                continue;
            };
            for &(next, info) in nbs {
                if !visited.insert(edge_key(start, next)) {
                    continue;
                }
                let cells = walk_chain(start, next, &adj, &mut visited, |c| {
                    if splits_only { is_split(c) } else { c == start }
                });
                let idx = stretches.len();
                for pair in cells.windows(2) {
                    edge_to_stretch.insert(edge_key(pair[0], pair[1]), idx);
                }
                let pos = |cell: usize| {
                    place_pos
                        .get(&cell)
                        .copied()
                        .or_else(|| ground.grid.cell_center_m(cell))
                        .unwrap_or((0.0, 0.0))
                };
                let start_m = pos(cells[0]);
                let end_m = pos(*cells.last().unwrap_or(&cells[0]));
                let kinds = if way == RouteWay::Boat {
                    vec![
                        info.water_kind.unwrap_or(WaterSpanKind::OpenWater);
                        cells.len().saturating_sub(1)
                    ]
                } else {
                    Vec::new()
                };
                let is_pure_river =
                    way == RouteWay::Boat && info.water_kind == Some(WaterSpanKind::River);
                let line_m = smooth_line_planar_fine(
                    region,
                    ground,
                    river_index,
                    river_banks,
                    &cells,
                    &kinds,
                    way,
                    is_pure_river,
                    start_m,
                    end_m,
                );
                stretches.push(Stretch {
                    way,
                    water_kind: info.water_kind,
                    cells,
                    line_m,
                });
            }
        }
    }
    StretchIndex {
        stretches,
        edge_to_stretch,
    }
}

fn collect_edges(legs: &[PlanarLegInput], way: RouteWay) -> HashMap<EdgeKey, EdgeInfo> {
    let mut edges: HashMap<EdgeKey, EdgeInfo> = HashMap::new();
    for leg in legs.iter().filter(|l| l.way == way) {
        for (i, pair) in leg.cells.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            if a == b {
                continue;
            }
            let wk = (way == RouteWay::Boat).then(|| {
                leg.cell_water_kinds
                    .get(i)
                    .copied()
                    .unwrap_or(WaterSpanKind::OpenWater)
            });
            edges
                .entry(edge_key(a, b))
                .and_modify(|info| {
                    if leg.level > info.level {
                        info.level = leg.level;
                    }
                    if wk == Some(WaterSpanKind::OpenWater) {
                        info.water_kind = wk;
                    }
                })
                .or_insert(EdgeInfo {
                    level: leg.level,
                    water_kind: wk,
                });
        }
    }
    edges
}

fn build_adj(edges: &HashMap<EdgeKey, EdgeInfo>) -> HashMap<usize, Vec<(usize, EdgeInfo)>> {
    let mut adj: HashMap<usize, Vec<(usize, EdgeInfo)>> = HashMap::new();
    for (&(a, b), &info) in edges {
        adj.entry(a).or_default().push((b, info));
        adj.entry(b).or_default().push((a, info));
    }
    for nbs in adj.values_mut() {
        nbs.sort_unstable_by_key(|&(to, _)| to);
    }
    adj
}

fn walk_chain(
    start: usize,
    next: usize,
    adj: &HashMap<usize, Vec<(usize, EdgeInfo)>>,
    visited: &mut HashSet<EdgeKey>,
    stop: impl Fn(usize) -> bool,
) -> Vec<usize> {
    let mut cells = vec![start, next];
    let (mut prev, mut curr) = (start, next);
    while !stop(curr) {
        let Some(next_nb) = adj
            .get(&curr)
            .and_then(|nbs| nbs.iter().find(|&&(n, _)| n != prev))
        else {
            break;
        };
        if !visited.insert(edge_key(curr, next_nb.0)) {
            break;
        }
        prev = curr;
        curr = next_nb.0;
        cells.push(curr);
    }
    cells
}

fn assemble_one(ground: &Ground, leg: &PlanarLegInput, index: &StretchIndex) -> AssembledPlanar {
    if leg.cells.len() < 2 {
        let line_m = vec![
            [to_f32(leg.start_m.0), to_f32(leg.start_m.1)],
            [to_f32(leg.end_m.0), to_f32(leg.end_m.1)],
        ];
        let water_spans = if leg.way == RouteWay::Boat {
            vec![WaterSpan {
                kind: leg
                    .cell_water_kinds
                    .first()
                    .copied()
                    .unwrap_or(WaterSpanKind::OpenWater),
                start: 0,
            }]
        } else {
            Vec::new()
        };
        return AssembledPlanar {
            line_m,
            water_spans,
        };
    }

    let mut line_m: Vec<[f32; 2]> = Vec::new();
    let mut water_spans: Vec<WaterSpan> = Vec::new();
    let mut i = 0;
    while i + 1 < leg.cells.len() {
        let (a, b) = (leg.cells[i], leg.cells[i + 1]);
        if a == b {
            i += 1;
            continue;
        }
        let Some(&s_idx) = index.edge_to_stretch.get(&edge_key(a, b)) else {
            if let Some(pa) = ground.grid.cell_center_m(a)
                && line_m.is_empty()
            {
                line_m.push([to_f32(pa.0), to_f32(pa.1)]);
            }
            if let Some(pb) = ground.grid.cell_center_m(b) {
                line_m.push([to_f32(pb.0), to_f32(pb.1)]);
            }
            i += 1;
            continue;
        };
        let stretch = &index.stretches[s_idx];
        let forward = stretch.cells.first() == Some(&a);
        let start_vertex = cell_u32(line_m.len().saturating_sub(1));
        if stretch.way == RouteWay::Boat {
            let kind = stretch.water_kind.unwrap_or(WaterSpanKind::OpenWater);
            if water_spans.last().is_none_or(|s| s.kind != kind) {
                water_spans.push(WaterSpan {
                    kind,
                    start: start_vertex,
                });
            }
        }
        let skip = usize::from(!line_m.is_empty());
        if forward {
            line_m.extend(stretch.line_m.iter().skip(skip).copied());
        } else {
            line_m.extend(stretch.line_m.iter().rev().skip(skip).copied());
        }
        let step_count = stretch.cells.len().saturating_sub(1).max(1);
        i += step_count;
        if i < leg.cells.len() {
            let expected_end = if forward {
                stretch.cells.last()
            } else {
                stretch.cells.first()
            };
            if expected_end != Some(&leg.cells[i]) {
                i = i.saturating_sub(step_count) + 1;
            }
        }
    }
    AssembledPlanar {
        line_m,
        water_spans,
    }
}
