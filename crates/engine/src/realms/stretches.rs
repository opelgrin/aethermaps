//! Shared route stretches: splits merged road and boat edge graphs at places, junctions, level
//! changes, and water-kind transitions, then smooths each unique stretch once with its endpoints
//! fixed and reassembles complete polylines and `water_spans` for every logical leg.
//!
//! The world map and regional maps share all of this, and differ in how they smooth a [`Chain`].

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;

use crate::grid::to_f32;
use crate::math::cell_u32;

use super::grid::{lat_lon_deg_at, mix, unit_at};
use super::ground::Ground;
use super::routes::Link;
use super::travel::NAVIGABLE_M3PS;
use super::{Route, RouteLevel, RouteWay, WaterSpan, WaterSpanKind};

/// An undirected cell edge key `(min, max)`.
type EdgeKey = (usize, usize);

/// Metadata aggregated across all legs that share one undirected cell edge.
#[derive(Clone, Copy)]
struct EdgeInfo {
    level: RouteLevel,
    water_kind: Option<WaterSpanKind>,
}

/// A way between two places, as far as stretches are concerned.
pub(super) struct Leg<'a> {
    pub(super) way: RouteWay,
    pub(super) level: RouteLevel,
    pub(super) cells: &'a [usize],
    /// Water kind of each step between `cells` of a boat leg.
    pub(super) cell_water_kinds: &'a [WaterSpanKind],
    /// Where the leg starts and ends, in the coordinates of the finished line.
    pub(super) ends: [[f32; 2]; 2],
}

/// Complete line of a [`Leg`], put together from its smoothed stretches.
pub(super) struct AssembledLeg {
    pub(super) line: Vec<[f32; 2]>,
    pub(super) water_spans: Vec<WaterSpan>,
}

/// One unique chain of cells between two split nodes.
pub(super) struct Chain {
    pub(super) way: RouteWay,
    /// Water that a boat chain runs on, which is the same all along it.
    pub(super) water_kind: Option<WaterSpanKind>,
    pub(super) cells: Vec<usize>,
}

impl Chain {
    pub(super) fn is_river(&self) -> bool {
        self.water_kind == Some(WaterSpanKind::River)
    }

    pub(super) fn ends(&self) -> [usize; 2] {
        [self.cells[0], self.cells[self.cells.len() - 1]]
    }
}

struct Stretch {
    chain: Chain,
    /// Smoothed vertices, starting at the first cell of the chain and ending at the last one.
    line: Vec<[f32; 2]>,
}

/// Builds smoothed [`Route`]s from `links`, smoothing every shared stretch once with pinned
/// endpoints so overlapping legs align identically with zero double-lines.
pub(super) fn assemble_routes(
    ground: &Ground,
    links: &[Link],
    city_cells: &[usize],
    city_lat_lon: impl Fn(usize) -> (f64, f64),
    city_id: impl Fn(usize) -> u32,
) -> Vec<Route> {
    let city_pos: HashMap<usize, (f64, f64)> = city_cells
        .iter()
        .enumerate()
        .map(|(idx, &cell)| (cell, city_lat_lon(idx)))
        .collect();
    let vertex = |(lat, lon): (f64, f64)| [to_f32(lat), to_f32(lon)];
    let legs: Vec<Leg<'_>> = links
        .iter()
        .map(|link| Leg {
            way: link.way,
            level: link.level,
            cells: &link.cells,
            cell_water_kinds: &link.cell_water_kinds,
            ends: link.cities.map(|city| vertex(city_lat_lon(city))),
        })
        .collect();
    let lines = assemble_legs(
        &legs,
        |cell| city_pos.contains_key(&cell),
        |cell| vertex(ground.grid.lat_lon_deg(cell)),
        |chain| {
            let ends = chain.ends().map(|cell| {
                let city = city_pos.get(&cell).copied();
                city.unwrap_or_else(|| ground.grid.lat_lon_deg(cell))
            });
            smooth_line_sphere(ground, chain, ends)
        },
    );
    links
        .iter()
        .zip(lines)
        .map(|(link, leg)| Route {
            cities: link.cities.map(&city_id),
            way: link.way,
            level: link.level,
            days: link.days,
            traffic: link.traffic,
            water_spans: leg.water_spans,
            line: leg.line,
        })
        .collect()
}

/// Smooths every stretch that `legs` share once, and puts the line of each leg together from them,
/// in the same order.
///
/// `vertex` is the plain position of a cell, and `smooth` draws a chain between its two ends.
pub(super) fn assemble_legs(
    legs: &[Leg<'_>],
    is_place: impl Fn(usize) -> bool,
    vertex: impl Fn(usize) -> [f32; 2],
    smooth: impl Fn(&Chain) -> Vec<[f32; 2]> + Sync,
) -> Vec<AssembledLeg> {
    // Roads and boats have their own stretches, so that they never merge at a port.
    let roads = build_stretches(legs, RouteWay::Road, &is_place, &smooth);
    let boats = build_stretches(legs, RouteWay::Boat, &is_place, &smooth);
    legs.iter()
        .map(|leg| {
            let index = match leg.way {
                RouteWay::Road => &roads,
                RouteWay::Boat => &boats,
            };
            assemble_leg(leg, index, &vertex)
        })
        .collect()
}

struct StretchIndex {
    stretches: Vec<Stretch>,
    edge_to_stretch: HashMap<EdgeKey, usize>,
}

const fn edge_key(a: usize, b: usize) -> EdgeKey {
    if a < b { (a, b) } else { (b, a) }
}

fn build_stretches(
    legs: &[Leg<'_>],
    way: RouteWay,
    is_place: &impl Fn(usize) -> bool,
    smooth: &(impl Fn(&Chain) -> Vec<[f32; 2]> + Sync),
) -> StretchIndex {
    let edges = collect_edges(legs, way);
    let adj = build_edge_adj(&edges);
    let is_split = |cell: usize| -> bool {
        if is_place(cell) {
            return true;
        }
        let Some(neighbors) = adj.get(&cell) else {
            return true;
        };
        if neighbors.len() != 2 {
            return true;
        }
        let (a, b) = (neighbors[0].1, neighbors[1].1);
        a.level != b.level || a.water_kind != b.water_kind
    };

    let mut visited: HashSet<EdgeKey> = HashSet::with_capacity(edges.len());
    let mut chains = Vec::new();
    let mut edge_to_stretch = HashMap::with_capacity(edges.len());
    let mut nodes: Vec<usize> = adj.keys().copied().collect();
    nodes.sort_unstable();

    for splits_only in [true, false] {
        for &start in &nodes {
            if splits_only && !is_split(start) {
                continue;
            }
            let Some(neighbors) = adj.get(&start) else {
                continue;
            };
            for &(next, info) in neighbors {
                if !visited.insert(edge_key(start, next)) {
                    continue;
                }
                let cells = walk_chain(start, next, &adj, &mut visited, |c| {
                    if splits_only { is_split(c) } else { c == start }
                });
                for pair in cells.windows(2) {
                    edge_to_stretch.insert(edge_key(pair[0], pair[1]), chains.len());
                }
                chains.push(Chain {
                    way,
                    water_kind: info.water_kind,
                    cells,
                });
            }
        }
    }
    let stretches = chains
        .into_par_iter()
        .map(|chain| Stretch {
            line: smooth(&chain),
            chain,
        })
        .collect();
    StretchIndex {
        stretches,
        edge_to_stretch,
    }
}

fn collect_edges(legs: &[Leg<'_>], way: RouteWay) -> HashMap<EdgeKey, EdgeInfo> {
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

fn build_edge_adj(edges: &HashMap<EdgeKey, EdgeInfo>) -> HashMap<usize, Vec<(usize, EdgeInfo)>> {
    let mut adj: HashMap<usize, Vec<(usize, EdgeInfo)>> = HashMap::new();
    for (&(a, b), &info) in edges {
        adj.entry(a).or_default().push((b, info));
        adj.entry(b).or_default().push((a, info));
    }
    for neighbors in adj.values_mut() {
        neighbors.sort_unstable_by_key(|&(to, _)| to);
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

fn assemble_leg(
    leg: &Leg<'_>,
    index: &StretchIndex,
    vertex: &impl Fn(usize) -> [f32; 2],
) -> AssembledLeg {
    if leg.cells.len() < 2 {
        let line = leg.ends.to_vec();
        let spans = if leg.way == RouteWay::Boat {
            let kind = leg
                .cell_water_kinds
                .first()
                .copied()
                .unwrap_or(WaterSpanKind::OpenWater);
            vec![WaterSpan { kind, start: 0 }]
        } else {
            Vec::new()
        };
        return AssembledLeg {
            line,
            water_spans: spans,
        };
    }

    let mut line: Vec<[f32; 2]> = Vec::new();
    let mut water_spans: Vec<WaterSpan> = Vec::new();
    let mut i = 0;
    while i + 1 < leg.cells.len() {
        let (a, b) = (leg.cells[i], leg.cells[i + 1]);
        if a == b {
            i += 1;
            continue;
        }
        let Some(&s_idx) = index.edge_to_stretch.get(&edge_key(a, b)) else {
            // Fallback single point if somehow unindexed.
            if line.is_empty() {
                line.push(vertex(a));
            }
            line.push(vertex(b));
            i += 1;
            continue;
        };
        let stretch = &index.stretches[s_idx];
        let chain = &stretch.chain;
        let forward = chain.cells.first() == Some(&a);
        let start_vertex = cell_u32(if line.is_empty() { 0 } else { line.len() - 1 });
        if leg.way == RouteWay::Boat {
            let kind = chain.water_kind.unwrap_or(WaterSpanKind::OpenWater);
            if water_spans.last().is_none_or(|s| s.kind != kind) {
                water_spans.push(WaterSpan {
                    kind,
                    start: start_vertex,
                });
            }
        }
        let skip = usize::from(!line.is_empty());
        if forward {
            line.extend(stretch.line.iter().skip(skip).copied());
        } else {
            line.extend(stretch.line.iter().rev().skip(skip).copied());
        }
        // Advance past all edges belonging to this stretch in the leg.
        let step_count = chain.cells.len().saturating_sub(1);
        i += step_count.max(1);
        // Guard against a leg entering/leaving mid-stretch (shouldn't happen because places split).
        if i < leg.cells.len() {
            let expected_end = if forward {
                chain.cells.last()
            } else {
                chain.cells.first()
            };
            if expected_end != Some(&leg.cells[i]) {
                // Re-sync conservatively.
                i = i.saturating_sub(step_count.max(1)) + 1;
            }
        }
    }
    AssembledLeg { line, water_spans }
}

/// Endpoint-preserving Chaikin smoothing on the unit sphere with endpoint + midpoint coast guard.
fn smooth_line_sphere(
    ground: &Ground,
    chain: &Chain,
    [start_lat_lon, end_lat_lon]: [(f64, f64); 2],
) -> Vec<[f32; 2]> {
    let (cells, is_pure_river) = (&chain.cells, chain.is_river());
    let mut points: Vec<([f64; 3], bool)> = cells
        .iter()
        .enumerate()
        .map(|(i, &cell)| {
            let p = if i == 0 {
                unit_at(start_lat_lon)
            } else if i + 1 == cells.len() {
                unit_at(end_lat_lon)
            } else {
                ground.grid.unit(cell)
            };
            (p, ground.water[cell])
        })
        .collect();
    if points.len() >= 3 {
        let (passes, corner) = if is_pure_river { (1, 0.18) } else { (2, 0.25) };
        for _ in 0..passes {
            points = chaikin_sphere(ground, &points, corner, is_pure_river);
        }
    }
    points
        .into_iter()
        .map(|(p, _)| {
            let (lat_deg, lon_deg) = lat_lon_deg_at(p);
            [to_f32(lat_deg), to_f32(lon_deg)]
        })
        .collect()
}

fn push_unique_point(out: &mut Vec<([f64; 3], bool)>, point: [f64; 3], water: bool) {
    let same = out.last().is_some_and(|&(last, _)| {
        [0, 1, 2]
            .iter()
            .all(|&i| last[i].to_bits() == point[i].to_bits())
    });
    if !same {
        out.push((point, water));
    }
}

/// One pass of endpoint-preserving Chaikin smoothing checking both corner points and midpoints
/// so sea legs never clip capes and road legs never dip into bays.
fn chaikin_sphere(
    ground: &Ground,
    points: &[([f64; 3], bool)],
    corner: f64,
    is_pure_river: bool,
) -> Vec<([f64; 3], bool)> {
    let mut out = Vec::with_capacity(points.len() * 2);
    out.push(points[0]);
    for pair in points.windows(2) {
        let ((a, wa), (b, wb)) = (pair[0], pair[1]);
        if wa != wb {
            push_unique_point(&mut out, a, wa);
            out.push((b, wb));
            continue;
        }
        let q0 = mix(a, b, corner);
        let q1 = mix(a, b, 1.0 - corner);
        let mid = mix(a, b, 0.5);
        let ok = |p: [f64; 3], w: bool| {
            let cell = ground.grid.cell_containing(p);
            if is_pure_river {
                ground.water[cell] || ground.discharge_m3ps[cell] >= NAVIGABLE_M3PS
            } else {
                ground.water[cell] == w
            }
        };
        let seg_safe = ok(q0, wa) && ok(q1, wb) && ok(mid, wa);
        push_unique_point(&mut out, if seg_safe { q0 } else { a }, wa);
        push_unique_point(&mut out, if seg_safe { q1 } else { b }, wb);
    }
    if let Some(&(last, lw)) = points.last() {
        push_unique_point(&mut out, last, lw);
    }
    out
}
