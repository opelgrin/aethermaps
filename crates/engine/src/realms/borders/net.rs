//! The network of all borders, which is smoothed as a whole so that lines keep meeting.

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;

use crate::grid::{to_f32, wrap_lon_deg};
use crate::math::cell_u32;
use crate::realms::grid::{lat_lon_deg_at, unit_at};
use crate::realms::ground::Ground;

use super::check::Piece;
use super::snap::Snapped;
use super::trace::{Arc, corner_lat_lon};

/// Smoothing passes. Together they average over about two raster cells to either side, enough to
/// turn the steps of the raster into a line.
const PASSES: usize = 24;
/// Farthest that smoothing moves a border, relative to the larger side of the raster cell: a
/// line through the steps of a raster is up to half a cell away from their corners.
const REACH_CELLS: f64 = 0.5;
/// Largest error of a line from leaving out points, relative to the height of a raster cell.
const LEAVE_OUT_CELLS: f64 = 0.04;
/// Every so many points, one is always kept, so that pieces stay short.
const KEEP_EVERY: usize = 16;
/// Rows next to the poles where borders stay on the raster, since longitudes change too fast.
const POLAR_ROWS: usize = 3;

/// What a border runs through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Terrain {
    Land,
    Water,
    /// Along a coast, with land on one side only.
    Coast,
}

/// A corner of the raster on a border, or the middle of an edge.
struct Node {
    raw: (f64, f64),
    smooth: (f64, f64),
    /// Share of the smoothing that is used.
    strength: f64,
    river: Option<u32>,
    /// Left out, because the line follows a river past it.
    skipped: bool,
    /// Ground that the node must stay on; nodes at a coast stay where they are.
    ground: Terrain,
}

impl Node {
    fn lat_lon(&self) -> (f64, f64) {
        let east = wrap_lon_deg(self.smooth.1 - self.raw.1);
        (
            self.raw.0 + self.strength * (self.smooth.0 - self.raw.0),
            self.raw.1 + self.strength * east,
        )
    }
}

/// A border line through the nodes of the network: corner, middle of an edge, corner, and so on.
struct Line {
    nodes: Vec<u32>,
    /// What each edge runs through.
    ground: Vec<Terrain>,
    /// Keeps every point.
    exact: bool,
}

/// A piece of a finished line.
pub(super) struct Drawn {
    pub(super) piece: Piece,
    line: u32,
    /// Nodes at its ends, as positions along the line.
    nodes: [u32; 2],
    /// Whether it must stay on land or on water.
    on_water: Option<bool>,
    rivers: [Option<u32>; 2],
}

/// A point of a finished line.
#[derive(Clone, Copy)]
struct Point {
    lat_lon: (f64, f64),
    /// Position of its node along the line.
    node: usize,
    river: Option<u32>,
    keep: bool,
}

pub(super) struct Net<'a> {
    ground: &'a Ground,
    nodes: Vec<Node>,
    lines: Vec<Line>,
}

impl<'a> Net<'a> {
    pub(super) fn new(ground: &'a Ground, arcs: &[Arc], snapped: &Snapped) -> Self {
        let mut net = Self {
            ground,
            nodes: Vec::new(),
            lines: Vec::new(),
        };
        let mut corners: HashMap<u32, u32> = HashMap::new();
        for (arc, rivers) in arcs.iter().zip(&snapped.edges) {
            net.add_line(arc, rivers, &snapped.junctions, &mut corners);
        }
        net
    }

    fn add_line(
        &mut self,
        arc: &Arc,
        rivers: &[Option<u32>],
        junctions: &HashMap<u32, u32>,
        corners: &mut HashMap<u32, u32>,
    ) {
        let geom = &self.ground.grid.geom;
        let (w, h) = (geom.w, geom.h);
        let terrain =
            |cells: [u32; 2]| match cells.map(|c| self.ground.water[geom.cell_at(c as usize).0]) {
                [true, true] => Terrain::Water,
                [false, false] => Terrain::Land,
                _ => Terrain::Coast,
            };
        let edges: Vec<Terrain> = arc.beside.iter().map(|&cells| terrain(cells)).collect();
        let polar = |corner: u32| {
            let y = corner as usize / w;
            y < POLAR_ROWS || y + POLAR_ROWS > h
        };
        let mut nodes = Vec::with_capacity(2 * edges.len() + 1);
        for (i, &corner) in arc.corners.iter().enumerate() {
            let around = [i.checked_sub(1), (i < edges.len()).then_some(i)];
            let mut around = around.into_iter().flatten().map(|e| edges[e]);
            let first = around.next().unwrap_or(Terrain::Coast);
            let mut ground = if around.all(|g| g == first) {
                first
            } else {
                Terrain::Coast
            };
            if polar(corner) {
                ground = Terrain::Coast;
            }
            let raw = corner_lat_lon(corner, w, h);
            let node = *corners.entry(corner).or_insert_with(|| {
                let river = junctions.get(&corner).copied();
                self.nodes.push(Node {
                    raw,
                    smooth: raw,
                    strength: 1.0,
                    river,
                    skipped: false,
                    ground,
                });
                cell_u32(self.nodes.len() - 1)
            });
            let shared = &mut self.nodes[node as usize];
            if shared.ground != ground {
                shared.ground = Terrain::Coast;
            }
            let is_inside = i > 0 && i < edges.len();
            shared.skipped |= is_inside && rivers[i - 1].is_some() && rivers[i].is_some();
            nodes.push(node);
            if let Some(&next) = arc.corners.get(i + 1) {
                let end = corner_lat_lon(next, w, h);
                let middle = (
                    f64::midpoint(raw.0, end.0),
                    raw.1 + 0.5 * wrap_lon_deg(end.1 - raw.1),
                );
                self.nodes.push(Node {
                    raw: middle,
                    smooth: middle,
                    strength: 1.0,
                    river: rivers[i],
                    skipped: false,
                    ground: if polar(corner) || polar(next) {
                        Terrain::Coast
                    } else {
                        edges[i]
                    },
                });
                nodes.push(cell_u32(self.nodes.len() - 1));
            }
        }
        for node in &nodes {
            let node = &mut self.nodes[*node as usize];
            if let Some(place) = node.river.and_then(|r| self.ground.rivers.lat_lon(r)) {
                (node.raw, node.smooth) = (place, place);
            }
        }
        self.lines.push(Line {
            nodes,
            ground: edges,
            exact: false,
        });
    }

    /// Moves every node towards the middle of those next to it. Coasts and rivers stay, no node
    /// changes between land and water, and none enters the cell of a city.
    pub(super) fn smooth(&mut self, cities: &HashSet<usize>) {
        let mut near: Vec<Vec<u32>> = vec![Vec::new(); self.nodes.len()];
        for line in &self.lines {
            for pair in line.nodes.windows(2) {
                near[pair[0] as usize].push(pair[1]);
                near[pair[1] as usize].push(pair[0]);
            }
        }
        let grid = &self.ground.grid;
        let row_rad = std::f64::consts::PI / grid.geom.h as f64;
        let raw: Vec<[f64; 3]> = self.nodes.iter().map(|n| unit_at(n.raw)).collect();
        let mut places = raw.clone();
        for _ in 0..PASSES {
            places = (0..places.len())
                .into_par_iter()
                .map(|i| {
                    let (node, here) = (&self.nodes[i], places[i]);
                    if node.river.is_some() || node.skipped || node.ground == Terrain::Coast {
                        return here;
                    }
                    let share = 1.0 / near[i].len() as f64;
                    let mut middle = [0.0; 3];
                    for &n in &near[i] {
                        for (m, p) in middle.iter_mut().zip(places[n as usize]) {
                            *m += share * p;
                        }
                    }
                    let moved = [0, 1, 2].map(|k| f64::midpoint(here[k], middle[k]));
                    // Merged cells are up to √2 times as wide as they are high.
                    let moved = pull_back(raw[i], moved, REACH_CELLS * row_rad);
                    let cell = grid.cell_containing(moved);
                    let on_water = node.ground == Terrain::Water;
                    if self.ground.water[cell] != on_water || cities.contains(&cell) {
                        here
                    } else {
                        moved
                    }
                })
                .collect();
        }
        for (node, place) in self.nodes.iter_mut().zip(places) {
            if node.river.is_none() && node.ground != Terrain::Coast {
                node.smooth = lat_lon_deg_at(place);
            }
        }
    }

    /// Finished lines (`deg`), and all their pieces.
    pub(super) fn draw(&self) -> (Vec<Vec<[f32; 2]>>, Vec<Drawn>) {
        let drawn: Vec<_> = self
            .lines
            .par_iter()
            .enumerate()
            .map(|(i, line)| self.draw_line(cell_u32(i), line))
            .collect();
        let (lines, pieces): (Vec<_>, Vec<_>) = drawn.into_iter().unzip();
        (lines, pieces.into_iter().flatten().collect())
    }

    fn draw_line(&self, index: u32, line: &Line) -> (Vec<[f32; 2]>, Vec<Drawn>) {
        let row_deg = 180.0 / self.ground.grid.geom.h as f64;
        let mut points = self.points(line);
        if !line.exact {
            leave_out(&mut points, LEAVE_OUT_CELLS * row_deg);
        }
        let places: Vec<[f32; 2]> = points
            .iter()
            .map(|p| [to_f32(p.lat_lon.0), to_f32(wrap_lon_deg(p.lat_lon.1))])
            .collect();
        let pieces = points
            .windows(2)
            .zip(places.windows(2))
            .map(|(ends, places)| {
                let (a, b) = (ends[0], ends[1]);
                let follows_river = a.river.is_some() && b.river.is_some();
                let on_water = match line.ground[(a.node / 2).min(line.ground.len() - 1)] {
                    Terrain::Coast => None,
                    _ if follows_river => None,
                    ground => Some(ground == Terrain::Water),
                };
                Drawn {
                    piece: Piece::new([places[0], places[1]]),
                    line: index,
                    nodes: [cell_u32(a.node), cell_u32(b.node)],
                    on_water,
                    rivers: [a.river, b.river],
                }
            })
            .collect();
        (places, pieces)
    }

    /// Points of a line at its nodes, and between them along rivers.
    fn points(&self, line: &Line) -> Vec<Point> {
        let mut points: Vec<Point> = Vec::with_capacity(line.nodes.len());
        let last = line.nodes.len() - 1;
        for (i, &index) in line.nodes.iter().enumerate() {
            let node = &self.nodes[index as usize];
            if node.skipped {
                continue;
            }
            let before = points.last().and_then(|p| p.river);
            if let (Some(from), Some(to)) = (before, node.river) {
                if from == to && i != last {
                    continue;
                }
                points.extend(self.along_river(from, to, i));
            }
            points.push(Point {
                lat_lon: node.lat_lon(),
                node: i,
                river: node.river,
                keep: i == 0
                    || i == last
                    || i.is_multiple_of(KEEP_EVERY)
                    || node.ground == Terrain::Coast
                    || before.is_some() != node.river.is_some(),
            });
        }
        points.dedup_by(|b, a| {
            let is_same = a.river.is_some() && a.river == b.river;
            a.keep |= is_same && b.keep;
            is_same
        });
        points
    }

    /// Points between two places on the same river.
    fn along_river(&self, from: u32, to: u32, node: usize) -> Vec<Point> {
        let rivers = &self.ground.rivers;
        let geom = &self.ground.grid.geom;
        let down = rivers.way_down(geom, from, to);
        let mut way = down.unwrap_or_else(|| {
            let mut up = rivers.way_down(geom, to, from).unwrap_or_default();
            up.reverse();
            up
        });
        way.retain(|&r| r != from && r != to);
        way.into_iter()
            .filter_map(|river| {
                Some(Point {
                    lat_lon: rivers.lat_lon(river)?,
                    node,
                    river: Some(river),
                    keep: false,
                })
            })
            .collect()
    }

    /// Whether a piece leaves the land or the water that it belongs to.
    pub(super) fn strays(&self, drawn: &Drawn) -> bool {
        drawn
            .on_water
            .is_some_and(|on_water| !drawn.piece.stays(self.ground, on_water))
    }

    /// Brings a piece closer to the edges of the raster. Returns `false` if it is there already.
    pub(super) fn relax(&mut self, drawn: &Drawn) -> bool {
        /// Smoothing below this share is not worth another attempt.
        const LEAST: f64 = 0.2;
        let line = &mut self.lines[drawn.line as usize];
        let mut changed = !std::mem::replace(&mut line.exact, true);
        for i in drawn.nodes[0]..=drawn.nodes[1] {
            let node = &mut self.nodes[line.nodes[i as usize] as usize];
            if node.river.is_some() || node.strength <= 0.0 || node.smooth == node.raw {
                continue;
            }
            node.strength *= 0.5;
            if node.strength < LEAST {
                node.strength = 0.0;
            }
            changed = true;
        }
        changed
    }
}

impl Drawn {
    /// River cells at its ends.
    pub(super) fn rivers(&self) -> impl Iterator<Item = u32> {
        self.rivers.into_iter().flatten()
    }
}

/// `place` or the closest point to it within `reach_rad` of `raw`, on the unit sphere.
fn pull_back(raw: [f64; 3], place: [f64; 3], reach_rad: f64) -> [f64; 3] {
    let off = [0, 1, 2].map(|k| place[k] - raw[k]);
    let far = off[0].hypot(off[1]).hypot(off[2]);
    let share = (reach_rad / far.max(f64::MIN_POSITIVE)).min(1.0);
    let kept = [0, 1, 2].map(|k| raw[k] + share * off[k]);
    let norm = kept[0].hypot(kept[1]).hypot(kept[2]);
    kept.map(|v| v / norm)
}

/// Leaves out points that lie within `error_deg` of the line through the others.
fn leave_out(points: &mut Vec<Point>, error_deg: f64) {
    let mut keep: Vec<bool> = points.iter().map(|p| p.keep).collect();
    let fixed: Vec<usize> = (0..points.len()).filter(|&i| keep[i]).collect();
    let mut open: Vec<(usize, usize)> = fixed.windows(2).map(|p| (p[0], p[1])).collect();
    while let Some((first, last)) = open.pop() {
        let farthest = (first + 1..last)
            .map(|i| {
                let ends = [points[first].lat_lon, points[last].lat_lon];
                (i, distance_deg(points[i].lat_lon, ends))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, deg)) = farthest
            && deg > error_deg
        {
            keep[i] = true;
            open.extend([(first, i), (i, last)]);
        }
    }
    let mut kept = keep.into_iter();
    points.retain(|_| kept.next().unwrap_or(true));
}

/// Distance of a place from the straight line between two others nearby (`deg`).
fn distance_deg(place: (f64, f64), [a, b]: [(f64, f64); 2]) -> f64 {
    let narrow = place.0.to_radians().cos();
    let flat = |p: (f64, f64)| (narrow * wrap_lon_deg(p.1 - a.1), p.0 - a.0);
    let (p, b) = (flat(place), flat(b));
    let along = (p.0 * b.0 + p.1 * b.1) / (b.0 * b.0 + b.1 * b.1).max(f64::MIN_POSITIVE);
    let along = along.clamp(0.0, 1.0);
    (p.0 - along * b.0).hypot(p.1 - along * b.1)
}
