//! The fastest ways between neighbouring places, strictly on foot or by boat.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use rayon::prelude::*;

use crate::grid::to_f32;

use super::super::travel::{Direction, NOBODY, Search, Travel, TravelMode};
use super::super::{RouteLevel, RouteWay, WaterSpanKind};
use super::Link;

/// Nodes that one task looks at for meetings.
const NODES_PER_TASK: usize = 1 << 16;
/// Room for rounding (`days`) when a way is traced again.
const RETRACE_DAYS: f64 = 1.0e-3;

/// Where the searches from two cities meet: days from one to the other, and the nodes on both
/// sides.
pub(super) type Meeting = (f32, u32, u32);
/// Best meeting of each pair of cities.
pub(super) type Meetings = HashMap<(u32, u32), Meeting>;

const fn mode_of(way: RouteWay) -> TravelMode {
    match way {
        RouteWay::Road => TravelMode::LandOnly,
        RouteWay::Boat => TravelMode::WaterOnly,
    }
}

/// Re-traces kept links directly on the travel grid in pure mode to remove Voronoi doglegs.
pub(super) fn tighten_links(travel: &Travel<'_>, city_cells: &[usize], links: &mut [Link]) {
    for_each_with_search(travel, links, |link, search| {
        let ends = link.cities.map(|c| city_cells[c]);
        if let Some((nodes, days)) = retrace(travel, ends, link.days, mode_of(link.way), search) {
            let traffic = link.traffic;
            *link = describe(travel, link.cities, &nodes, days, link.way);
            link.traffic = traffic;
        }
    });
}

/// Calls `visit` for all links in parallel, with one search for each thread.
pub(super) fn for_each_with_search<T: Send>(
    travel: &Travel<'_>,
    links: &mut [T],
    visit: impl Fn(&mut T, &mut Search) + Sync,
) {
    let chunk = links.len().div_ceil(rayon::current_num_threads()).max(1);
    links.par_chunks_mut(chunk).for_each(|chunk| {
        let mut search = Search::new(travel);
        for link in chunk {
            visit(link, &mut search);
        }
    });
}

/// Nodes of the fastest way between two cells that takes at most about `limit_days`, and its days.
pub(super) fn retrace(
    travel: &Travel<'_>,
    [start, goal]: [usize; 2],
    limit_days: f64,
    mode: TravelMode,
    search: &mut Search,
) -> Option<(Vec<usize>, f64)> {
    let limit = to_f32(limit_days + RETRACE_DAYS);
    search
        .run_to_with_mode(travel, start, goal, Direction::RoundTrip, mode, limit)
        .then(|| {
            let mut nodes = way_back(search, goal);
            nodes.reverse();
            (nodes, f64::from(search.days(goal)))
        })
}

/// Runs separate multi-source land-only and water-only searches and keeps the faster leg per pair.
pub(super) fn neighbor_links(
    travel: &Travel<'_>,
    city_cells: &[usize],
    is_port: &[bool],
    gate_ways: Option<&[Option<RouteWay>]>,
    trade_days: f32,
) -> Vec<Link> {
    let land_starts: Vec<usize> = city_cells
        .iter()
        .enumerate()
        .filter_map(|(i, &c)| {
            let is_boat_gate = gate_ways.is_some_and(|gw| gw[i] == Some(RouteWay::Boat));
            (!is_boat_gate && !travel.ground.water[c]).then_some(c)
        })
        .collect();
    let port_cells: Vec<usize> = city_cells
        .iter()
        .zip(is_port)
        .filter_map(|(&c, &port)| port.then_some(c))
        .collect();
    let links_from = |starts: &[usize], way| {
        if starts.len() < 2 {
            return Vec::new();
        }
        links_of_way(travel, city_cells, starts, way, trade_days)
    };
    let (land_links, boat_links) = rayon::join(
        || links_from(&land_starts, RouteWay::Road),
        || links_from(&port_cells, RouteWay::Boat),
    );
    let mut best: HashMap<[usize; 2], Link> =
        HashMap::with_capacity(land_links.len() + boat_links.len());
    for link in land_links.into_iter().chain(boat_links) {
        match best.entry(link.cities) {
            Entry::Occupied(mut slot) if link.days < slot.get().days => {
                slot.insert(link);
            }
            Entry::Occupied(_) => {}
            Entry::Vacant(slot) => {
                slot.insert(link);
            }
        }
    }
    let mut out: Vec<Link> = best.into_values().collect();
    out.sort_unstable_by_key(|l| l.cities);
    out
}

fn links_of_way(
    travel: &Travel<'_>,
    city_cells: &[usize],
    starts: &[usize],
    way: RouteWay,
    trade_days: f32,
) -> Vec<Link> {
    let mode = mode_of(way);
    let mut search = Search::new(travel);
    search.run_with_mode(
        travel,
        starts.iter().copied(),
        Direction::RoundTrip,
        mode,
        trade_days,
        |_| true,
    );
    let city_of = search.nearest_city(city_cells);
    let meetings = fastest_meetings(&search, |node, best| {
        let from = node as usize;
        // Never bridge across a reached land port back into water.
        if search.ends_leg(travel, mode, from) {
            return;
        }
        let a = city_of[from];
        travel.for_each_way_with_mode(from, Direction::RoundTrip, mode, |to, days| {
            let b = city_of[to as usize];
            if b == NOBODY || a == b {
                return;
            }
            let total = search.days(from) + days + search.days(to as usize);
            if total <= trade_days {
                if a < b {
                    keep_faster(best, (a, b), (total, node, to));
                } else {
                    keep_faster(best, (b, a), (total, to, node));
                }
            }
        });
    });
    meetings
        .into_par_iter()
        .map(|((a, b), meeting)| {
            let nodes = joined_ways(&search, meeting);
            let cities = [a as usize, b as usize];
            describe(travel, cities, &nodes, f64::from(meeting.0), way)
        })
        .collect()
}

/// The best meetings that `scan` finds at each reached node, in the order of the pairs.
pub(super) fn fastest_meetings(
    search: &Search,
    scan: impl Fn(u32, &mut Meetings) + Sync,
) -> Vec<((u32, u32), Meeting)> {
    let best = search
        .reached()
        .par_chunks(NODES_PER_TASK)
        .map(|nodes| {
            let mut best = Meetings::new();
            for &node in nodes {
                scan(node, &mut best);
            }
            best
        })
        .reduce(Meetings::new, |mut all, part| {
            for (pair, meeting) in part {
                keep_faster(&mut all, pair, meeting);
            }
            all
        });
    let mut meetings: Vec<_> = best.into_iter().collect();
    meetings.sort_unstable_by_key(|&(pair, _)| pair);
    meetings
}

/// Keeps the faster of two meetings, and the one with the lower nodes among equals.
pub(super) fn keep_faster(best: &mut Meetings, pair: (u32, u32), meeting: Meeting) {
    let slot = best.entry(pair).or_insert(meeting);
    let order = meeting.0.total_cmp(&slot.0);
    if order
        .then((meeting.1, meeting.2).cmp(&(slot.1, slot.2)))
        .is_lt()
    {
        *slot = meeting;
    }
}

/// Nodes from the city on one side of a meeting to the one on the other.
pub(super) fn joined_ways(search: &Search, (_, from, to): Meeting) -> Vec<usize> {
    let mut nodes = way_to(search, from as usize);
    nodes.extend(way_back(search, to as usize));
    nodes
}

/// Nodes from `node` to the start that it was reached from.
fn way_back(search: &Search, mut node: usize) -> Vec<usize> {
    let mut nodes = vec![node];
    while search.parent(node) != node {
        node = search.parent(node);
        nodes.push(node);
    }
    nodes
}

fn describe(
    travel: &Travel<'_>,
    cities: [usize; 2],
    nodes: &[usize],
    days: f64,
    way: RouteWay,
) -> Link {
    let (cells, cell_water_kinds) = cells_along(travel, nodes, way);
    Link {
        cities,
        cells,
        cell_water_kinds,
        days,
        way,
        level: RouteLevel::Common,
        traffic: 0.0,
    }
}

/// Nodes from the start of a search to `node`.
pub(in crate::realms) fn way_to(search: &Search, node: usize) -> Vec<usize> {
    let mut nodes = way_back(search, node);
    nodes.reverse();
    nodes
}

/// Cells along a way through `nodes`, and for boats the kind of water between each two of them.
pub(in crate::realms) fn cells_along(
    travel: &Travel<'_>,
    nodes: &[usize],
    way: RouteWay,
) -> (Vec<usize>, Vec<WaterSpanKind>) {
    let ground = travel.ground;
    let mut cells = vec![travel.cell_of(nodes[0])];
    let mut cell_water_kinds = Vec::new();
    for pair in nodes.windows(2) {
        let (a, b) = (travel.cell_of(pair[0]), travel.cell_of(pair[1]));
        if a == b {
            continue;
        }
        cells.push(b);
        if way == RouteWay::Boat {
            let kind = if ground.water[a] || ground.water[b] {
                WaterSpanKind::OpenWater
            } else {
                WaterSpanKind::River
            };
            cell_water_kinds.push(kind);
        }
    }
    (cells, cell_water_kinds)
}
