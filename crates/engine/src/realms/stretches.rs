//! Shared route stretches: splits merged road and boat edge graphs at places, junctions, level
//! changes, and water-kind transitions, then smooths each unique stretch once with its endpoints
//! fixed and reassembles complete polylines and `water_spans` for every logical [`Route`].

use std::collections::{HashMap, HashSet};

use crate::grid::to_f32;
use crate::math::cell_u32;
use crate::noise::SphericalNoise;

use super::ground::Ground;
use super::routes::Link;
use super::{Route, RouteLevel, RouteWay, WaterSpan, WaterSpanKind};

/// An undirected cell edge key `(min, max)`.
type EdgeKey = (usize, usize);

/// Metadata aggregated across all logical links that share one undirected cell edge.
#[derive(Clone, Copy)]
struct EdgeInfo {
    level: RouteLevel,
    water_kind: Option<WaterSpanKind>,
}

/// One unique smoothed chain of cells between two split nodes.
struct Stretch {
    way: RouteWay,
    water_kind: Option<WaterSpanKind>,
    cells: Vec<usize>,
    /// Smoothed `[lat_deg, lon_deg]` vertices, starting at `cells[0]` and ending at `cells.last()`.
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
    let mut city_pos: HashMap<usize, (f64, f64)> = HashMap::with_capacity(city_cells.len());
    let mut place_cells: HashSet<usize> = HashSet::with_capacity(city_cells.len());
    for (idx, &cell) in city_cells.iter().enumerate() {
        city_pos.insert(cell, city_lat_lon(idx));
        place_cells.insert(cell);
    }

    // Build separate stretch indices for Road and Boat so road/boat never merge at a port cell.
    let road_index = build_stretches(ground, links, RouteWay::Road, &place_cells, &city_pos);
    let boat_index = build_stretches(ground, links, RouteWay::Boat, &place_cells, &city_pos);

    links
        .iter()
        .map(|link| {
            let index = match link.way {
                RouteWay::Road => &road_index,
                RouteWay::Boat => &boat_index,
            };
            let (line, water_spans) = assemble_link(ground, link, index, &city_lat_lon);
            Route {
                cities: link.cities.map(&city_id),
                way: link.way,
                level: link.level,
                days: link.days,
                traffic: link.traffic,
                water_spans,
                line,
            }
        })
        .collect()
}

struct StretchIndex {
    stretches: Vec<Stretch>,
    /// Maps `(a, b)` undirected edge to `(stretch_idx, forward_matches_a_to_b)`.
    edge_to_stretch: HashMap<EdgeKey, (usize, bool)>,
}

const fn edge_key(a: usize, b: usize) -> EdgeKey {
    if a < b { (a, b) } else { (b, a) }
}

fn build_stretches(
    ground: &Ground,
    links: &[Link],
    way: RouteWay,
    place_cells: &HashSet<usize>,
    city_pos: &HashMap<usize, (f64, f64)>,
) -> StretchIndex {
    let edges = collect_edges(links, way);
    let adj = build_edge_adj(&edges);
    let is_split = |cell: usize| -> bool {
        if place_cells.contains(&cell) {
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
    let mut stretches = Vec::new();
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
                push_stretch(
                    ground,
                    way,
                    info.water_kind,
                    cells,
                    city_pos,
                    &mut stretches,
                    &mut edge_to_stretch,
                );
            }
        }
    }
    StretchIndex {
        stretches,
        edge_to_stretch,
    }
}

fn collect_edges(links: &[Link], way: RouteWay) -> HashMap<EdgeKey, EdgeInfo> {
    let mut edges: HashMap<EdgeKey, EdgeInfo> = HashMap::new();
    for link in links.iter().filter(|l| l.way == way) {
        for (i, pair) in link.cells.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            if a == b {
                continue;
            }
            let wk = (way == RouteWay::Boat).then(|| {
                link.cell_water_kinds
                    .get(i)
                    .copied()
                    .unwrap_or(WaterSpanKind::OpenWater)
            });
            edges
                .entry(edge_key(a, b))
                .and_modify(|info| {
                    if link.level > info.level {
                        info.level = link.level;
                    }
                    if wk == Some(WaterSpanKind::OpenWater) {
                        info.water_kind = wk;
                    }
                })
                .or_insert(EdgeInfo {
                    level: link.level,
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

fn push_stretch(
    ground: &Ground,
    way: RouteWay,
    water_kind: Option<WaterSpanKind>,
    cells: Vec<usize>,
    city_pos: &HashMap<usize, (f64, f64)>,
    stretches: &mut Vec<Stretch>,
    edge_to_stretch: &mut HashMap<EdgeKey, (usize, bool)>,
) {
    let idx = stretches.len();
    for pair in cells.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        edge_to_stretch.insert(edge_key(a, b), (idx, a < b));
    }
    let pos = |cell: usize| {
        city_pos
            .get(&cell)
            .copied()
            .unwrap_or_else(|| ground.grid.lat_lon_deg(cell))
    };
    let start_ll = pos(cells[0]);
    let end_ll = pos(*cells.last().unwrap_or(&cells[0]));
    let is_pure_river = way == RouteWay::Boat && water_kind == Some(WaterSpanKind::River);
    let line = smooth_line_sphere(ground, &cells, way, is_pure_river, start_ll, end_ll);
    stretches.push(Stretch {
        way,
        water_kind,
        cells,
        line,
    });
}

fn assemble_link(
    ground: &Ground,
    link: &Link,
    index: &StretchIndex,
    city_lat_lon: &impl Fn(usize) -> (f64, f64),
) -> (Vec<[f32; 2]>, Vec<WaterSpan>) {
    if link.cells.len() < 2 {
        let start = city_lat_lon(link.cities[0]);
        let end = city_lat_lon(link.cities[1]);
        let line = vec![
            [to_f32(start.0), to_f32(start.1)],
            [to_f32(end.0), to_f32(end.1)],
        ];
        let spans = if link.way == RouteWay::Boat {
            let kind = link
                .cell_water_kinds
                .first()
                .copied()
                .unwrap_or(WaterSpanKind::OpenWater);
            vec![WaterSpan { kind, start: 0 }]
        } else {
            Vec::new()
        };
        return (line, spans);
    }

    let mut line: Vec<[f32; 2]> = Vec::new();
    let mut water_spans: Vec<WaterSpan> = Vec::new();
    let mut i = 0;
    while i + 1 < link.cells.len() {
        let (a, b) = (link.cells[i], link.cells[i + 1]);
        if a == b {
            i += 1;
            continue;
        }
        let Some(&(s_idx, _)) = index.edge_to_stretch.get(&edge_key(a, b)) else {
            // Fallback single point if somehow unindexed.
            let (lat, lon) = ground.grid.lat_lon_deg(a);
            if line.is_empty() {
                line.push([to_f32(lat), to_f32(lon)]);
            }
            let (lat2, lon2) = ground.grid.lat_lon_deg(b);
            line.push([to_f32(lat2), to_f32(lon2)]);
            i += 1;
            continue;
        };
        let stretch = &index.stretches[s_idx];
        let forward = stretch.cells.first() == Some(&a);
        let start_vertex = cell_u32(if line.is_empty() { 0 } else { line.len() - 1 });
        if stretch.way == RouteWay::Boat {
            let kind = stretch.water_kind.unwrap_or(WaterSpanKind::OpenWater);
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
        // Advance past all edges belonging to this stretch in the link.
        let step_count = stretch.cells.len().saturating_sub(1);
        i += step_count.max(1);
        // Guard against a link entering/leaving mid-stretch (shouldn't happen because places split).
        if i < link.cells.len() {
            let expected_end = if forward {
                stretch.cells.last()
            } else {
                stretch.cells.first()
            };
            if expected_end != Some(&link.cells[i]) {
                // Re-sync conservatively.
                i = i.saturating_sub(step_count.max(1)) + 1;
            }
        }
    }
    (line, water_spans)
}

/// Endpoint-preserving Chaikin smoothing on the unit sphere with endpoint + midpoint coast guard.
pub(super) fn smooth_line_sphere(
    ground: &Ground,
    cells: &[usize],
    way: RouteWay,
    is_pure_river: bool,
    start_lat_lon: (f64, f64),
    end_lat_lon: (f64, f64),
) -> Vec<[f32; 2]> {
    let unit =
        |(lat, lon): (f64, f64)| SphericalNoise::unit_sphere(lat.to_radians(), lon.to_radians());
    let mut points: Vec<([f64; 3], bool)> = cells
        .iter()
        .enumerate()
        .map(|(i, &cell)| {
            let p = if i == 0 {
                unit(start_lat_lon)
            } else if i + 1 == cells.len() {
                unit(end_lat_lon)
            } else {
                ground.grid.unit(cell)
            };
            (p, ground.water[cell])
        })
        .collect();
    if points.len() >= 3 {
        let (passes, corner) = if way == RouteWay::Boat && is_pure_river {
            (1, 0.18)
        } else {
            (2, 0.25)
        };
        for _ in 0..passes {
            points = chaikin_sphere(ground, &points, corner, is_pure_river);
        }
    }
    points
        .into_iter()
        .map(|([x, y, z], _)| {
            let lat = z.clamp(-1.0, 1.0).asin().to_degrees();
            let lon = y.atan2(x).to_degrees();
            [to_f32(lat), to_f32(lon)]
        })
        .collect()
}

/// One pass of endpoint-preserving Chaikin smoothing checking both corner points and midpoints
/// so sea legs never clip capes and road legs never dip into bays.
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
        let q0 = mix_unit(a, b, corner);
        let q1 = mix_unit(a, b, 1.0 - corner);
        let mid = mix_unit(a, b, 0.5);
        let navigable = super::TravelConfig::default().navigable_m3ps;
        let ok = |p: [f64; 3], w: bool| {
            let cell = ground.grid.cell_containing(p);
            if is_pure_river {
                ground.water[cell] || ground.discharge_m3ps[cell] >= navigable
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

fn mix_unit(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    let p = [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
    let norm = p[0].hypot(p[1]).hypot(p[2]).max(f64::MIN_POSITIVE);
    p.map(|v| v / norm)
}
