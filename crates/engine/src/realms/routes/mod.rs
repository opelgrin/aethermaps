//! Links places along pure-mode road and boat routes and computes trade traffic and sustenance.
//!
//! - `legs`: the fastest ways between neighbouring places
//! - `exploratory`: the same with free landing, to find where ports and hubs are missing
//! - `trade`: how much trade passes along each way, and how many people live off it
//! - `select`: which ways stay, and how important they are

mod exploratory;
mod legs;
mod select;
mod trade;

use std::collections::HashSet;

#[cfg(test)]
use crate::grid::to_f32;

#[cfg(test)]
use super::ground::Ground;
use super::travel::Travel;
use super::{RouteLevel, RouteWay, WaterSpanKind};

pub(super) use exploratory::{ExploratoryLink, exploratory_pass_with_config};
pub(super) use select::find_group;
pub(super) use trade::{TradeConfig, trade_populations};

/// A pure-mode way between two cities.
#[derive(Debug, Clone)]
pub(super) struct Link {
    /// Indices of the cities, smaller first.
    pub(super) cities: [usize; 2],
    /// Cells from the first city to the second.
    pub(super) cells: Vec<usize>,
    /// Per-cell-step water kind (length `cells.len() - 1`) for `Boat` links; empty for `Road`.
    pub(super) cell_water_kinds: Vec<WaterSpanKind>,
    pub(super) days: f64,
    pub(super) way: RouteWay,
    pub(super) level: RouteLevel,
    pub(super) traffic: f64,
}

impl Link {
    /// Whether this boat link traverses any open water (sea or lake).
    pub(super) fn has_open_water(&self) -> bool {
        self.way == RouteWay::Boat && self.cell_water_kinds.contains(&WaterSpanKind::OpenWater)
    }

    /// Share of the way spent on foot.
    const fn land_share(&self) -> f64 {
        match self.way {
            RouteWay::Road => 1.0,
            RouteWay::Boat => 0.0,
        }
    }

    #[cfg(test)]
    pub(super) fn road_for_test(a: usize, b: usize, traffic: f64) -> Self {
        Self {
            cities: [a, b],
            cells: vec![a, b],
            cell_water_kinds: Vec::new(),
            days: 1.0,
            way: RouteWay::Road,
            level: RouteLevel::Minor,
            traffic,
        }
    }
}

/// What a way between two places needs for choosing the ones to keep.
trait Leg {
    /// Indices of the places, and the days between them.
    fn edge(&self) -> Edge;
    fn traffic(&self) -> f64;
}

/// Two places and the days between them.
type Edge = ([usize; 2], f64);

impl Leg for Link {
    fn edge(&self) -> Edge {
        (self.cities, self.days)
    }

    fn traffic(&self) -> f64 {
        self.traffic
    }
}

/// How far trade reaches in a tier of settlements, and how many of its routes stand out.
#[derive(Debug, Clone, Copy)]
pub(super) struct RouteConfig {
    /// Farthest that places trade (`days`).
    pub(super) trade_days: f32,
    /// Share of links within a region's trade horizon that get the higher level.
    pub(super) main_share: f64,
}

impl RouteConfig {
    pub(super) const fn world() -> Self {
        Self {
            trade_days: 30.0,
            main_share: 0.28,
        }
    }

    pub(super) const fn regional_towns() -> Self {
        Self {
            trade_days: 22.0,
            main_share: 0.35,
        }
    }

    pub(super) const fn regional_villages() -> Self {
        Self {
            trade_days: 12.0,
            main_share: 0.28,
        }
    }
}

/// A node passed to unified [`connect_network`].
#[derive(Debug, Clone, Copy)]
pub(super) struct PlaceNode {
    pub(super) cell: usize,
    pub(super) population: f64,
    pub(super) is_port: bool,
    /// When `Some(way)`, this gate node only accepts steps of that mode.
    pub(super) gate_way: Option<RouteWay>,
}

/// A pre-existing higher-tier leg locked into the network during a regional pass.
#[derive(Debug, Clone)]
pub(super) struct LockedLeg {
    pub(super) nodes: [usize; 2],
    pub(super) days: f64,
}

/// Virtual edge linking a frame-edge gate node to an external world city node.
#[derive(Debug, Clone, Copy)]
pub(super) struct VirtualEdge {
    pub(super) gate_node: usize,
    pub(super) external_node: usize,
    pub(super) days: f64,
}

/// World-anchored traffic thresholds for regional `Common` vs `Minor` promotion.
#[derive(Debug, Clone, Copy)]
pub(super) struct LevelAnchor {
    pub(super) road_floor: f64,
    pub(super) boat_floor: f64,
}

/// Fastest pure-mode road or boat legs between neighbouring cities (boarding only at ports).
pub(super) fn find_candidates(
    travel: &Travel<'_>,
    city_cells: &[usize],
    is_port: &[bool],
) -> Vec<Link> {
    let trade_days = RouteConfig::world().trade_days;
    legs::neighbor_links(travel, city_cells, is_port, None, trade_days)
}

/// Keeps the links that trade uses among all `links` between cities, and ranks them.
pub(super) fn connect(
    travel: &Travel<'_>,
    city_cells: &[usize],
    mut links: Vec<Link>,
    population: &[f64],
) -> Vec<Link> {
    let cfg = RouteConfig::world();
    let cities = population.len();
    share_traffic(&mut links, &[], population, cfg);
    select::drop_quiet(&mut links, &[], cities, Some(select::STRONG_DETOUR_RATIO));
    legs::tighten_links(travel, city_cells, &mut links);
    let levels = [RouteLevel::Main, RouteLevel::Common];
    select::rank_levels(&mut links, cities, cfg, levels, None);
    links
}

/// Unified pure-mode network builder used for regional town and village passes.
///
/// Pre-existing `locked_legs` stay intact in connectivity and traffic; `external_pops` and
/// `virtual_edges` model outside world cities beyond frame-edge gates without double-counting.
/// Returned links are ONLY the newly added regional legs (tightened in pure mode).
pub(super) fn connect_network(
    travel: &Travel<'_>,
    places: &[PlaceNode],
    locked_legs: &[LockedLeg],
    external_pops: &[f64],
    virtual_edges: &[VirtualEdge],
    cfg: RouteConfig,
) -> Vec<Link> {
    if places.len() < 2 {
        return Vec::new();
    }
    let cells: Vec<usize> = places.iter().map(|p| p.cell).collect();
    let is_port: Vec<bool> = places
        .iter()
        .map(|p| p.is_port && p.gate_way != Some(RouteWay::Road))
        .collect();
    let gate_ways: Vec<Option<RouteWay>> = places.iter().map(|p| p.gate_way).collect();
    let mut links =
        legs::neighbor_links(travel, &cells, &is_port, Some(&gate_ways), cfg.trade_days);

    // Avoid proposing a duplicate new leg between a pair already joined by a locked leg.
    let locked_pairs: HashSet<[usize; 2]> = locked_legs
        .iter()
        .map(|l| {
            let [a, b] = l.nodes;
            if a < b { [a, b] } else { [b, a] }
        })
        .collect();
    links.retain(|l| !locked_pairs.contains(&l.cities));
    if links.is_empty() {
        return links;
    }

    let place_count = places.len();
    let populations: Vec<f64> = places
        .iter()
        .map(|p| p.population)
        .chain(external_pops.iter().copied())
        .collect();
    let locked = locked_legs.iter().map(|l| (l.nodes, l.days));
    let outside = virtual_edges
        .iter()
        .map(|e| ([e.gate_node, place_count + e.external_node], e.days));
    let existing: Vec<Edge> = locked.chain(outside).collect();
    share_traffic(&mut links, &existing, &populations, cfg);
    select::drop_quiet(
        &mut links,
        locked_legs,
        place_count,
        Some(select::STRONG_DETOUR_RATIO),
    );
    legs::tighten_links(travel, &cells, &mut links);
    links
}

/// Assigns `RouteLevel::Common` vs `RouteLevel::Minor` across all regional town and village legs
/// together using a world-anchored traffic floor combined with local prominence.
pub(super) fn assign_regional_levels(
    links: &mut [Link],
    place_count: usize,
    cfg: RouteConfig,
    anchor: LevelAnchor,
) {
    let levels = [RouteLevel::Common, RouteLevel::Minor];
    select::rank_levels(links, place_count, cfg, levels, Some(anchor));
}

/// Sets the traffic of `links` from the trade of all places, which also passes along `existing`.
fn share_traffic(links: &mut [Link], existing: &[Edge], population: &[f64], cfg: RouteConfig) {
    let edges = links.iter().map(Leg::edge).collect();
    let land_share: Vec<f64> = links.iter().map(Link::land_share).collect();
    let traffic = trade::busy_traffic(edges, &land_share, existing, population, cfg);
    for (link, t) in links.iter_mut().zip(traffic) {
        link.traffic = t;
    }
}

pub(super) fn median(values: &[f64]) -> f64 {
    quantile(values.iter().copied().filter(|&v| v > 0.0), 0.5)
}

/// Value below which a share `q` of all values lie.
fn quantile(values: impl Iterator<Item = f64>, q: f64) -> f64 {
    let mut sorted: Vec<f64> = values.collect();
    sorted.sort_unstable_by(f64::total_cmp);
    let index = super::grid::floor_index(q * sorted.len() as f64, sorted.len().max(1));
    sorted.get(index).copied().unwrap_or(0.0)
}

/// Gently smooths a planar route polyline (`m` east and north of centre) without crossing coasts.
#[cfg(test)]
pub(super) fn smooth_line_planar_m(
    ground: &Ground,
    cells: &[usize],
    way: RouteWay,
    is_pure_river: bool,
    start_m: (f64, f64),
    end_m: (f64, f64),
) -> Vec<[f32; 2]> {
    let mut points: Vec<((f64, f64), bool)> = cells
        .iter()
        .enumerate()
        .filter_map(|(i, &cell)| {
            let p = if i == 0 {
                start_m
            } else if i + 1 == cells.len() {
                end_m
            } else {
                ground.grid.cell_center_m(cell)?
            };
            Some((p, ground.water[cell]))
        })
        .collect();
    if points.len() >= 3 {
        let (passes, corner) = if way == RouteWay::Boat && is_pure_river {
            (1, 0.18)
        } else {
            (2, 0.25)
        };
        for _ in 0..passes {
            points = chaikin_planar(ground, &points, corner);
        }
    }
    points
        .into_iter()
        .map(|((e, n), _)| [to_f32(e), to_f32(n)])
        .collect()
}

/// Minimum river discharge (`m³/s`) that planar road smoothing avoids cutting across when
/// neither endpoint of a segment already lies on a river crossing.
#[cfg(test)]
const RIVER_SMOOTH_GUARD_M3PS: f32 = 15.0;

#[cfg(test)]
fn chaikin_planar(
    ground: &Ground,
    points: &[((f64, f64), bool)],
    corner: f64,
) -> Vec<((f64, f64), bool)> {
    let mut out = Vec::with_capacity(points.len() * 2);
    out.push(points[0]);
    for pair in points.windows(2) {
        let ((a, wa), (b, wb)) = (pair[0], pair[1]);
        if wa != wb {
            if out.last().is_none_or(|&(last, _)| last != a) {
                out.push((a, wa));
            }
            out.push((b, wb));
            continue;
        }
        let mix = |t: f64| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        let q0 = mix(corner);
        let q1 = mix(1.0 - corner);
        let cell_a = ground.grid.cell_at_map(a.0, a.1);
        let cell_b = ground.grid.cell_at_map(b.0, b.1);
        let both_buildable = cell_a.is_some_and(|c| ground.buildable[c])
            && cell_b.is_some_and(|c| ground.buildable[c]);
        let both_off_river = !wa
            && cell_a.is_some_and(|c| ground.discharge_m3ps[c] < RIVER_SMOOTH_GUARD_M3PS)
            && cell_b.is_some_and(|c| ground.discharge_m3ps[c] < RIVER_SMOOTH_GUARD_M3PS);
        let safe = |p: (f64, f64), w: bool| {
            ground.grid.cell_at_map(p.0, p.1).is_some_and(|c| {
                ground.water[c] == w
                    && (!both_buildable || ground.buildable[c])
                    && (!both_off_river || ground.discharge_m3ps[c] < RIVER_SMOOTH_GUARD_M3PS)
            })
        };
        out.push((if safe(q0, wa) { q0 } else { a }, wa));
        out.push((if safe(q1, wb) { q1 } else { b }, wb));
    }
    out.push(*points.last().unwrap_or(&points[0]));
    out
}
