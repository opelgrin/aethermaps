//! Finds where borders run along rivers, so that they can follow the river itself.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;

use crate::realms::grid::{great_circle_km, unit_at};
use crate::realms::ground::Ground;

use super::trace::Arc;

/// Shortest stretch of a river that a border follows (`km`). Borders that only cross a river stay
/// beside it for less.
const LEAST_RUN_KM: f64 = 100.0;
/// River cells to either side of a junction where the borders that end there may meet instead.
const REACH: usize = 4;

/// Raster cells of the rivers that borders follow.
pub(super) struct Snapped {
    /// River beside every edge of every arc, where the arc follows one.
    pub(super) edges: Vec<Vec<Option<u32>>>,
    /// River at junctions of arcs that follow the same one, by corner.
    pub(super) junctions: HashMap<u32, u32>,
}

/// Which way a border follows a river.
#[derive(Clone, Copy)]
enum Flow {
    Down,
    Up,
}

/// The longest way along a river that ends at one edge.
#[derive(Clone, Copy)]
struct Run {
    river: u32,
    km: f64,
    edges: u32,
    /// Side of the river at the previous edge.
    before: Option<usize>,
}

/// A river cell near the end of an arc that follows the river.
struct Place {
    river: u32,
    /// Cells beyond the end; negative on the arc itself.
    steps: i32,
    /// Edges of the arc that lie past this place.
    edges: usize,
}

/// End of an arc that follows a river close to it.
struct End {
    arc: usize,
    is_start: bool,
    places: Vec<Place>,
}

pub(super) struct Snapper<'a> {
    pub(super) ground: &'a Ground,
    pub(super) arcs: &'a [Arc],
    /// Merged cells that no border may enter.
    pub(super) cities: &'a HashSet<usize>,
    /// River cells that borders leave alone.
    pub(super) avoid: &'a HashSet<u32>,
    /// River cells that a border follows already. Another border may only join where both end, at
    /// the given corner; otherwise the land between two borders would vanish.
    claims: HashMap<u32, Option<u32>>,
}

impl<'a> Snapper<'a> {
    pub(super) fn new(
        ground: &'a Ground,
        arcs: &'a [Arc],
        cities: &'a HashSet<usize>,
        avoid: &'a HashSet<u32>,
    ) -> Self {
        Self {
            ground,
            arcs,
            cities,
            avoid,
            claims: HashMap::new(),
        }
    }

    pub(super) fn snap(mut self) -> Snapped {
        let arcs = self.arcs;
        let mut edges: Vec<_> = arcs.iter().map(|arc| self.follow(arc)).collect();
        let mut ends: BTreeMap<u32, Vec<End>> = BTreeMap::new();
        for (i, (arc, rivers)) in arcs.iter().zip(&edges).enumerate() {
            let corners = [arc.corners[0], arc.corners[arc.corners.len() - 1]];
            for (corner, is_start) in corners.into_iter().zip([true, false]) {
                if let Some(end) = self.end(i, is_start, rivers) {
                    ends.entry(corner).or_default().push(end);
                }
            }
        }
        let mut junctions = HashMap::new();
        for (corner, ends) in ends {
            let Some(river) = self.meeting(&ends) else {
                continue;
            };
            junctions.insert(corner, river);
            for end in &ends {
                // Take back what runs past the meeting.
                let Some(place) = end.places.iter().find(|p| p.river == river) else {
                    continue;
                };
                let rivers = &mut edges[end.arc];
                let count = rivers.len();
                for k in 0..place.edges {
                    rivers[if end.is_start { k } else { count - 1 - k }] = Some(river);
                }
            }
        }
        Snapped { edges, junctions }
    }

    /// River cell where arcs that end at one junction meet: where their ways along the rivers join,
    /// so that no two of them follow the same stretch.
    fn meeting(&self, ends: &[End]) -> Option<u32> {
        let places = ends.iter().flat_map(|end| &end.places);
        let candidates: BTreeSet<u32> = places.map(|p| p.river).collect();
        candidates
            .into_iter()
            .filter_map(|river| {
                let steps = ends.iter().filter_map(|end| self.steps_to(end, river));
                let (count, steps, moved) = steps.fold((0, 0, 0), |(count, sum, moved), s| {
                    (count + 1, sum + s, moved + s.abs())
                });
                // As many arcs as possible, by the shortest way for all of them together.
                (count >= 2).then_some((Reverse(count), steps, moved, river))
            })
            .min()
            .map(|(.., river)| river)
    }

    /// Cells that an arc has to go on beyond its end to get to `river`.
    fn steps_to(&self, end: &End, river: u32) -> Option<i32> {
        if let Some(place) = end.places.iter().find(|p| p.river == river) {
            return Some(place.steps);
        }
        let last = end.places.first()?.river;
        let mut at = river;
        for steps in (1..).take(REACH) {
            at = self.ground.rivers.next(at)?;
            if at == last {
                return Some(steps);
            }
        }
        None
    }

    /// Places on the river around one end of an arc, if it follows a river close to it.
    fn end(&self, arc: usize, is_start: bool, rivers: &[Option<u32>]) -> Option<End> {
        let count = rivers.len();
        let inward = |k: usize| {
            let from_end = count.checked_sub(k + 1)?;
            rivers[if is_start { k } else { from_end }]
        };
        // A border that comes down one river cannot go up another for the last edges.
        let (bare, last) = (0..=REACH).find_map(|k| Some((k, inward(k)?)))?;
        let mut places = vec![Place {
            river: last,
            steps: 0,
            edges: bare,
        }];
        let (mut before, mut edge) = (last, bare + 1);
        while let Some(river) = inward(edge).filter(|_| places.len() <= REACH) {
            let way = self.way_down(before, river).or_else(|| {
                let mut up = self.way_down(river, before)?;
                up.pop();
                up.reverse();
                up.push(river);
                Some(up)
            });
            for river in way.unwrap_or_default() {
                places.push(Place {
                    river,
                    steps: -i32::try_from(places.len()).ok()?,
                    edges: edge,
                });
            }
            (before, edge) = (river, edge + 1);
        }
        // Go on down the river, unless the arc comes from there.
        let mut at = last;
        for steps in 1..=REACH {
            let Some(next) = self.ground.rivers.next(at) else {
                break;
            };
            if places.iter().any(|p| p.river == next) || self.avoid.contains(&next) {
                break;
            }
            places.push(Place {
                river: next,
                steps: i32::try_from(steps).ok()?,
                edges: bare,
            });
            at = next;
        }
        Some(End {
            arc,
            is_start,
            places,
        })
    }

    fn way_down(&self, from: u32, to: u32) -> Option<Vec<u32>> {
        self.ground
            .rivers
            .way_down(&self.ground.grid.geom, from, to)
    }

    /// River beside every edge of `arc`, on the stretches that are long enough.
    fn follow(&mut self, arc: &Arc) -> Vec<Option<u32>> {
        let mut rivers = vec![None; arc.beside.len()];
        let mut open = Vec::from([(0, arc.beside.len())]);
        while let Some((start, end)) = open.pop() {
            let Some((first, run)) = self.longest_run(arc, start..end) else {
                continue;
            };
            self.claim(arc, first, &run);
            for (slot, &river) in rivers[first..].iter_mut().zip(&run) {
                *slot = Some(river);
            }
            open.push((start, first));
            open.push((first + run.len(), end));
        }
        rivers
    }

    /// River on the left and on the right of an edge.
    fn beside(&self, arc: &Arc, edge: usize) -> [Option<u32>; 2] {
        arc.beside[edge].map(|raster| {
            let cell = self.ground.grid.geom.cell_at(raster as usize).0;
            if self.cities.contains(&cell) || self.ground.water[cell] {
                return None;
            }
            let river = self.ground.rivers.largest_in(cell)?;
            self.is_free(arc, river).then_some(river)
        })
    }

    fn is_free(&self, arc: &Arc, river: u32) -> bool {
        if self.avoid.contains(&river) {
            return false;
        }
        match self.claims.get(&river) {
            None => true,
            Some(None) => false,
            Some(Some(corner)) => {
                arc.corners.first() == Some(corner) || arc.corners.last() == Some(corner)
            }
        }
    }

    /// Way along the river from `from` to `to` in one step of a border (`km`).
    fn step_km(&self, arc: &Arc, flow: Flow, from: u32, to: u32) -> Option<f64> {
        if from == to {
            return Some(0.0);
        }
        let (top, bottom) = match flow {
            Flow::Down => (from, to),
            Flow::Up => (to, from),
        };
        let way = self.way_down(top, bottom)?;
        let mut km = 0.0;
        let mut last = self.unit(top)?;
        for (i, &river) in way.iter().enumerate() {
            if i + 1 < way.len() && !self.is_free(arc, river) {
                return None;
            }
            let here = self.unit(river)?;
            km += great_circle_km(last, here);
            last = here;
        }
        Some(km)
    }

    fn unit(&self, river: u32) -> Option<[f64; 3]> {
        self.ground.rivers.lat_lon(river).map(unit_at)
    }

    /// First edge and rivers of the longest stretch in `range` that follows a river one way.
    fn longest_run(&self, arc: &Arc, range: Range<usize>) -> Option<(usize, Vec<u32>)> {
        let beside: Vec<_> = range.clone().map(|edge| self.beside(arc, edge)).collect();
        let mut best: Option<(f64, usize, Vec<u32>)> = None;
        for flow in [Flow::Down, Flow::Up] {
            let runs = self.runs(arc, flow, &beside);
            let ends = runs.iter().enumerate().flat_map(|(edge, sides)| {
                (0..2).filter_map(move |side| sides[side].map(|run| (edge, side, run)))
            });
            let Some((end, mut side, run)) = ends.max_by(|(a_edge, _, a), (b_edge, _, b)| {
                a.km.total_cmp(&b.km)
                    .then(a.edges.cmp(&b.edges))
                    .then(b_edge.cmp(a_edge))
            }) else {
                continue;
            };
            if run.km < LEAST_RUN_KM || best.as_ref().is_some_and(|b| b.0 >= run.km) {
                continue;
            }
            let mut rivers = Vec::new();
            let mut edge = end;
            while let Some(run) = runs[edge][side] {
                rivers.push(run.river);
                let Some(before) = run.before else { break };
                (edge, side) = (edge - 1, before);
            }
            rivers.reverse();
            best = Some((run.km, edge, rivers));
        }
        let (_, first, mut rivers) = best?;
        // An edge across the river has it on both sides. At the ends, stay on the near side.
        let last = rivers.len() - 1;
        for (end, inner) in [(0, 1), (last, last.saturating_sub(1))] {
            if inner <= last && beside[first + end].contains(&Some(rivers[inner])) {
                rivers[end] = rivers[inner];
            }
        }
        Some((range.start + first, rivers))
    }

    /// Longest run that ends at each edge with the river on either side.
    fn runs(&self, arc: &Arc, flow: Flow, beside: &[[Option<u32>; 2]]) -> Vec<[Option<Run>; 2]> {
        let mut runs: Vec<[Option<Run>; 2]> = Vec::with_capacity(beside.len());
        for sides in beside {
            let last = runs.last().copied().unwrap_or([None; 2]);
            runs.push(sides.map(|river| {
                let river = river?;
                let mut run = Run {
                    river,
                    km: 0.0,
                    edges: 1,
                    before: None,
                };
                for (side, before) in last.iter().enumerate() {
                    let Some(before) = before else { continue };
                    let Some(km) = self.step_km(arc, flow, before.river, river) else {
                        continue;
                    };
                    let (km, edges) = (before.km + km, before.edges + 1);
                    if km > run.km || (edges > run.edges && km >= run.km) {
                        run = Run {
                            river,
                            km,
                            edges,
                            before: Some(side),
                        };
                    }
                }
                Some(run)
            }));
        }
        runs
    }

    fn claim(&mut self, arc: &Arc, first: usize, run: &[u32]) {
        let mut cells: Vec<u32> = run.to_vec();
        for pair in run.windows(2) {
            let way = self
                .way_down(pair[0], pair[1])
                .or_else(|| self.way_down(pair[1], pair[0]));
            cells.extend(way.unwrap_or_default());
        }
        for cell in cells {
            self.claims.insert(cell, None);
        }
        let ends = [
            (first == 0, run.first(), arc.corners.first()),
            (
                first + run.len() == arc.beside.len(),
                run.last(),
                arc.corners.last(),
            ),
        ];
        for (is_end, river, corner) in ends {
            if let (true, Some(&river), Some(&corner)) = (is_end, river, corner) {
                self.claims.insert(river, Some(corner));
            }
        }
    }
}
