//! Links places along pure-mode road and boat routes and computes trade traffic and sustenance.

use std::collections::HashMap;

use rayon::prelude::*;

use crate::d8::FloodQueue;
use crate::grid::to_f32;
use crate::math::cell_u32;

#[cfg(test)]
use super::ground::Ground;
use super::travel::{Direction, NOBODY, Search, Travel, TravelMode};
use super::{RouteLevel, RouteWay, SiteKind, WaterSpanKind};

/// Farthest that cities trade (`days`).
const TRADE_DAYS: f32 = 30.0;
/// Travel time (`days`) at which trade falls to a quarter.
const TRADE_SCALE_DAYS: f64 = 6.0;
/// Trade is measured between cities of this size.
const REFERENCE_CITY: f64 = 100_000.0;
/// Sub-linear population exponent (`alpha`) for gravity trade so large capitals do not crush
/// smaller towns and villages into purely radial star trees.
const POP_EXPONENT: f64 = 0.80;
/// How many times faster land travel becomes on the busiest links.
const BUSY_GAIN: f64 = 1.5;
/// Minimum traffic relative to the quieter endpoint's busiest link to keep a loop-closing route.
const LOCAL_KEEP_SHARE: f64 = 0.25;
/// Shortest-path detour ratio below which a loop-closing link is redundant with kept routes.
const DETOUR_RATIO: f64 = 1.55;
/// Strong detour ratio above which a direct local shortcut survives even beside a much larger hub.
const STRONG_DETOUR_RATIO: f64 = 1.85;
/// Share of links within a region's trade horizon promoted to `Main`.
const MAIN_SHARE: f64 = 0.28;
/// Minimum traffic relative to the global median for a link to qualify as `Main`.
const MIN_MAIN_RATIO: f64 = 0.15;

/// Sub-linear trade-population curve parameters:
/// `P_trade = scale * T_eff^beta / (1 + (T_eff / saturation)^beta)`.
#[derive(Debug, Clone, Copy)]
pub(super) struct TradeConfig {
    /// Population scale at unit effective trade (`people`).
    pub(super) scale: f64,
    /// Sub-linear exponent (`0.55..=0.65`) spanning coves to maritime capitals.
    pub(super) exponent: f64,
    /// Effective trade at which hub growth reaches half its asymptotic ceiling.
    pub(super) saturation: f64,
}

impl Default for TradeConfig {
    fn default() -> Self {
        Self {
            scale: 2_800.0,
            exponent: 0.60,
            saturation: 200.0,
        }
    }
}

impl TradeConfig {
    /// Trade-sustained urban population (`people`) from effective trade activity `t_eff`.
    pub(super) fn population(self, t_eff: f64) -> f64 {
        if t_eff <= 0.0 || !t_eff.is_finite() {
            return 0.0;
        }
        let num = t_eff.powf(self.exponent);
        let den = 1.0 + (t_eff / self.saturation).powf(self.exponent);
        self.scale * num / den
    }
}

/// A pure-mode way between two cities (or mixed during the exploratory bottleneck pass).
#[derive(Debug, Clone)]
pub(super) struct Link {
    /// Indices of the cities, smaller first.
    pub(super) cities: [usize; 2],
    /// Cells from the first city to the second.
    pub(super) cells: Vec<usize>,
    /// Per-cell-step water kind (length `cells.len() - 1`) for `Boat` links; empty for `Road`.
    pub(super) cell_water_kinds: Vec<WaterSpanKind>,
    pub(super) days: f64,
    /// Share of the time/distance spent on foot (1.0 for pure `Road`, 0.0 for pure `Boat`).
    land_share: f64,
    pub(super) way: RouteWay,
    pub(super) level: RouteLevel,
    pub(super) traffic: f64,
}

impl Link {
    /// Whether this boat link traverses any open water (sea or lake).
    pub(super) fn has_open_water(&self) -> bool {
        self.way == RouteWay::Boat && self.cell_water_kinds.contains(&WaterSpanKind::OpenWater)
    }

    #[cfg(test)]
    pub(super) fn road_for_test(a: usize, b: usize, traffic: f64) -> Self {
        Self {
            cities: [a, b],
            cells: vec![a, b],
            cell_water_kinds: Vec::new(),
            days: 1.0,
            land_share: 1.0,
            way: RouteWay::Road,
            level: RouteLevel::Minor,
            traffic,
        }
    }
}

/// An exploratory mixed-mode link used to discover port and barren-corridor bottlenecks.
#[derive(Debug, Clone)]
pub(super) struct ExploratoryLink {
    pub(super) cities: [usize; 2],
    /// Full travel-node path (land cells + river boat nodes) from `cities[0]` to `cities[1]`.
    pub(super) nodes: Vec<usize>,
    pub(super) days: f64,
    pub(super) traffic: f64,
    pub(super) has_water: bool,
    pub(super) land_share: f64,
}

/// Parameters controlling route network trade sharing and hierarchy.
#[derive(Debug, Clone, Copy)]
pub(super) struct RouteConfig {
    pub(super) trade_days: f32,
    pub(super) trade_scale_days: f64,
    pub(super) reference_population: f64,
    pub(super) pop_exponent: f64,
    pub(super) main_share: f64,
    pub(super) min_main_ratio: f64,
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

impl RouteConfig {
    pub(super) const fn world() -> Self {
        Self {
            trade_days: TRADE_DAYS,
            trade_scale_days: TRADE_SCALE_DAYS,
            reference_population: REFERENCE_CITY,
            pop_exponent: POP_EXPONENT,
            main_share: MAIN_SHARE,
            min_main_ratio: MIN_MAIN_RATIO,
        }
    }

    pub(super) const fn regional_towns() -> Self {
        Self {
            trade_days: 22.0,
            trade_scale_days: TRADE_SCALE_DAYS,
            reference_population: REFERENCE_CITY,
            pop_exponent: POP_EXPONENT,
            main_share: 0.35,
            min_main_ratio: 0.15,
        }
    }

    pub(super) const fn regional_villages() -> Self {
        Self {
            trade_days: 12.0,
            trade_scale_days: TRADE_SCALE_DAYS,
            reference_population: REFERENCE_CITY,
            pop_exponent: POP_EXPONENT,
            main_share: 0.28,
            min_main_ratio: 0.15,
        }
    }
}

/// Links neighbouring cities strictly by pure-mode road or boat legs (boarding only at ports).
pub(super) fn connect(
    travel: &Travel<'_>,
    city_cells: &[usize],
    is_port: &[bool],
    population: &[f64],
) -> Vec<Link> {
    let cfg = RouteConfig::world();
    let mut links = neighbor_links_pure(travel, city_cells, is_port, None, cfg.trade_days);
    share_and_select(travel, city_cells, &mut links, population, cfg);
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
    let mut links = neighbor_links_pure(travel, &cells, &is_port, Some(&gate_ways), cfg.trade_days);

    // Avoid proposing a duplicate new leg between a pair already joined by a locked leg.
    let locked_pairs: std::collections::HashSet<[usize; 2]> = locked_legs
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

    let mut all_pops: Vec<f64> = places.iter().map(|p| p.population).collect();
    all_pops.extend_from_slice(external_pops);
    let place_count = places.len();

    let build_edges = |cand_days: &[f64]| -> Vec<([usize; 2], f64)> {
        let mut edges = Vec::with_capacity(links.len() + locked_legs.len() + virtual_edges.len());
        for (l, &d) in links.iter().zip(cand_days) {
            edges.push((l.cities, d));
        }
        for l in locked_legs {
            edges.push((l.nodes, l.days));
        }
        for ve in virtual_edges {
            edges.push(([ve.gate_node, place_count + ve.external_node], ve.days));
        }
        edges
    };

    let base_days: Vec<f64> = links.iter().map(|l| l.days).collect();
    let first = traffic_pairs(&build_edges(&base_days), &all_pops, cfg);
    let typical = median(&first[..links.len()]);
    let faster_days: Vec<f64> = links
        .iter()
        .zip(&first[..links.len()])
        .map(|(link, &t)| {
            let busy = t / (t + typical.max(f64::MIN_POSITIVE));
            link.days * (1.0 - link.land_share * busy * (1.0 - 1.0 / BUSY_GAIN))
        })
        .collect();
    let link_count = links.len();
    let second = traffic_pairs(&build_edges(&faster_days), &all_pops, cfg);
    for (link, &t) in links.iter_mut().zip(&second[..link_count]) {
        link.traffic = t;
    }

    drop_quiet_with_locked(&mut links, locked_legs, place_count);
    tighten_links(travel, &cells, &mut links);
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
    if links.is_empty() {
        return;
    }
    let near = links_by_city(links, place_count);
    let days: Vec<f64> = links.iter().map(|l| l.days).collect();
    for way in [RouteWay::Road, RouteWay::Boat] {
        let floor = match way {
            RouteWay::Road => anchor.road_floor,
            RouteWay::Boat => anchor.boat_floor,
        };
        let way_traffic: Vec<f64> = links
            .iter()
            .filter(|l| l.way == way)
            .map(|l| l.traffic)
            .collect();
        if way_traffic.is_empty() {
            continue;
        }
        let local_min = cfg.min_main_ratio * median(&way_traffic);
        let thresholds: Vec<f64> = (0..place_count)
            .into_par_iter()
            .map(|city| {
                let (_, order, _) = fastest(city, &near, &days, f64::from(cfg.trade_days));
                let mut local = Vec::new();
                for &c in &order {
                    for &(_, link_idx) in &near[c] {
                        let link = &links[link_idx];
                        if link.way == way && link.cities[0] == c {
                            local.push(link.traffic);
                        }
                    }
                }
                quantile(local.into_iter(), 1.0 - cfg.main_share)
            })
            .collect();
        for link in links.iter_mut().filter(|l| l.way == way) {
            let [a, b] = link.cities;
            let local_prominent = link.traffic > 0.0
                && link.traffic >= thresholds[a].min(thresholds[b]).max(local_min);
            let world_anchored = floor > 0.0 && link.traffic >= floor;
            link.level = if world_anchored || local_prominent {
                RouteLevel::Common
            } else {
                RouteLevel::Minor
            };
        }
    }
}

fn share_and_select(
    travel: &Travel<'_>,
    city_cells: &[usize],
    links: &mut Vec<Link>,
    population: &[f64],
    cfg: RouteConfig,
) {
    let days: Vec<f64> = links.iter().map(|l| l.days).collect();
    let first = traffic(links, &days, population, cfg);
    let typical = median(&first);
    let faster: Vec<f64> = links
        .iter()
        .zip(&first)
        .map(|(link, &t)| {
            let busy = t / (t + typical.max(f64::MIN_POSITIVE));
            link.days * (1.0 - link.land_share * busy * (1.0 - 1.0 / BUSY_GAIN))
        })
        .collect();
    let second = traffic(links, &faster, population, cfg);
    for (link, t) in links.iter_mut().zip(second) {
        link.traffic = t;
    }
    drop_quiet_links(links, population.len());
    tighten_links(travel, city_cells, links);
    choose_levels(links, population.len(), cfg);
}

/// Runs the exploratory mixed-mode trade pass (allowing free landing on unbuilt shores) used to
/// locate port and barren-corridor bottlenecks before Step B placement.
pub(super) fn exploratory_pass(
    travel: &Travel<'_>,
    city_cells: &[usize],
    population: &[f64],
    spacing_days: f32,
) -> Vec<ExploratoryLink> {
    exploratory_pass_with_config(
        travel,
        city_cells,
        population,
        spacing_days,
        RouteConfig::world(),
    )
}

/// Like [`exploratory_pass`], parameterized by [`RouteConfig`] for regional tiers.
pub(super) fn exploratory_pass_with_config(
    travel: &Travel<'_>,
    city_cells: &[usize],
    population: &[f64],
    spacing_days: f32,
    cfg: RouteConfig,
) -> Vec<ExploratoryLink> {
    let mut search = Search::new(travel);
    search.run_with_mode(
        travel,
        city_cells.iter().copied(),
        Direction::RoundTrip,
        TravelMode::Mixed,
        cfg.trade_days,
        |_| true,
    );
    let mut city_at = vec![NOBODY; travel.ground.grid.len()];
    for (i, &cell) in city_cells.iter().enumerate() {
        city_at[cell] = cell_u32(i);
    }
    let mut city_of = search.origins();
    for city in city_of.iter_mut().filter(|c| **c != NOBODY) {
        *city = city_at[*city as usize];
    }
    let mut links = exploratory_meetings(travel, &search, &city_of, cfg.trade_days);
    if links.is_empty() {
        return links;
    }
    let pairs_days: Vec<([usize; 2], f64)> = links.iter().map(|l| (l.cities, l.days)).collect();
    let first = traffic_pairs(&pairs_days, population, cfg);
    let typical = median(&first);
    let faster: Vec<([usize; 2], f64)> = links
        .iter()
        .zip(&first)
        .map(|(link, &t)| {
            let busy = t / (t + typical.max(f64::MIN_POSITIVE));
            let d = link.days * (1.0 - link.land_share * busy * (1.0 - 1.0 / BUSY_GAIN));
            (link.cities, d)
        })
        .collect();
    let second = traffic_pairs(&faster, population, cfg);
    for (link, t) in links.iter_mut().zip(second) {
        link.traffic = t;
    }
    drop_quiet_generic(&mut links, population.len(), |l| {
        (l.cities, l.days, l.traffic)
    });

    // Tighten only mixed or long land links to stay within the performance budget.
    let long_land_days = f64::from(1.5 * spacing_days);
    let chunk = links.len().div_ceil(rayon::current_num_threads()).max(1);
    links.par_chunks_mut(chunk).for_each(|chunk| {
        let mut search = Search::new(travel);
        for link in chunk {
            let needs_tighten = link.has_water || link.days > long_land_days;
            if !needs_tighten {
                continue;
            }
            let [a, b] = link.cities;
            let (start, goal) = (city_cells[a], city_cells[b]);
            let limit = to_f32(link.days + 1.0e-3);
            if search.run_to_with_mode(
                travel,
                start,
                goal,
                Direction::RoundTrip,
                TravelMode::Mixed,
                limit,
            ) {
                let mut nodes = way_back(&search, goal);
                nodes.reverse();
                let (has_water, land_share) = summarize_nodes(travel, &nodes);
                link.nodes = nodes;
                link.days = f64::from(search.days(goal));
                link.has_water = has_water;
                link.land_share = land_share;
            }
        }
    });
    links
}

fn exploratory_meetings(
    travel: &Travel<'_>,
    search: &Search,
    city_of: &[u32],
    trade_days: f32,
) -> Vec<ExploratoryLink> {
    let meetings = search
        .reached()
        .par_chunks(1 << 16)
        .map(|nodes| {
            let mut best: HashMap<(u32, u32), (f32, u32, u32)> = HashMap::new();
            for &node in nodes {
                let from = node as usize;
                travel.for_each_way(from, Direction::RoundTrip, |to, days| {
                    let (a, b) = (city_of[from], city_of[to as usize]);
                    if b == NOBODY || a >= b {
                        return;
                    }
                    let total = search.days(from) + days + search.days(to as usize);
                    if total <= trade_days {
                        keep_faster(&mut best, (a, b), (total, node, to));
                    }
                });
            }
            best
        })
        .reduce(HashMap::new, |mut all, part| {
            for (pair, meeting) in part {
                keep_faster(&mut all, pair, meeting);
            }
            all
        });
    let mut meetings: Vec<_> = meetings.into_iter().collect();
    meetings.sort_unstable_by_key(|&(pair, _)| pair);
    meetings
        .into_par_iter()
        .map(|((a, b), (days, from, to))| {
            let mut nodes = way_back(search, from as usize);
            nodes.reverse();
            nodes.extend(way_back(search, to as usize));
            let (has_water, land_share) = summarize_nodes(travel, &nodes);
            ExploratoryLink {
                cities: [a as usize, b as usize],
                nodes,
                days: f64::from(days),
                traffic: 0.0,
                has_water,
                land_share,
            }
        })
        .collect()
}

fn summarize_nodes(travel: &Travel<'_>, nodes: &[usize]) -> (bool, f64) {
    let ground = travel.ground;
    let (mut land_km, mut water_km) = (0.0_f64, 0.0_f64);
    let mut has_water = false;
    for pair in nodes.windows(2) {
        let (a, b) = (travel.cell_of(pair[0]), travel.cell_of(pair[1]));
        if a == b {
            continue;
        }
        let km = ground.grid.distance_km(a, b);
        let wet = ground.water[a]
            || ground.water[b]
            || (travel.is_afloat(pair[0]) && travel.is_afloat(pair[1]));
        if wet {
            has_water = true;
            water_km += km;
        } else {
            land_km += km;
        }
    }
    (has_water, land_km / (land_km + water_km).max(1.0))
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

/// Re-traces kept links directly on the travel grid in pure mode to remove Voronoi doglegs.
fn tighten_links(travel: &Travel<'_>, city_cells: &[usize], links: &mut [Link]) {
    let chunk = links.len().div_ceil(rayon::current_num_threads()).max(1);
    links.par_chunks_mut(chunk).for_each(|chunk| {
        let mut search = Search::new(travel);
        for link in chunk {
            let [a, b] = link.cities;
            let (start, goal) = (city_cells[a], city_cells[b]);
            let mode = match link.way {
                RouteWay::Road => TravelMode::LandOnly,
                RouteWay::Boat => TravelMode::WaterOnly,
            };
            let limit = to_f32(link.days + 1.0e-3);
            if search.run_to_with_mode(travel, start, goal, Direction::RoundTrip, mode, limit) {
                let mut nodes = way_back(&search, goal);
                nodes.reverse();
                let traffic = link.traffic;
                *link = describe_pure(
                    travel,
                    link.cities,
                    &nodes,
                    f64::from(search.days(goal)),
                    link.way,
                );
                link.traffic = traffic;
            }
        }
    });
}

/// Runs separate multi-source land-only and water-only searches and keeps the faster leg per pair.
fn neighbor_links_pure(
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
    let land_links = if land_starts.len() >= 2 {
        mode_meetings_subset(
            travel,
            city_cells,
            &land_starts,
            TravelMode::LandOnly,
            RouteWay::Road,
            trade_days,
        )
    } else {
        Vec::new()
    };
    let port_cells: Vec<usize> = city_cells
        .iter()
        .zip(is_port)
        .filter_map(|(&c, &port)| port.then_some(c))
        .collect();
    let boat_links = if port_cells.len() >= 2 {
        mode_meetings_subset(
            travel,
            city_cells,
            &port_cells,
            TravelMode::WaterOnly,
            RouteWay::Boat,
            trade_days,
        )
    } else {
        Vec::new()
    };
    let mut best: HashMap<[usize; 2], Link> =
        HashMap::with_capacity(land_links.len() + boat_links.len());
    for link in land_links.into_iter().chain(boat_links) {
        best.entry(link.cities)
            .and_modify(|slot| {
                if link.days < slot.days {
                    *slot = link.clone();
                }
            })
            .or_insert(link);
    }
    let mut out: Vec<Link> = best.into_values().collect();
    out.sort_unstable_by_key(|l| l.cities);
    out
}

fn mode_meetings_subset(
    travel: &Travel<'_>,
    all_city_cells: &[usize],
    starts: &[usize],
    mode: TravelMode,
    way: RouteWay,
    trade_days: f32,
) -> Vec<Link> {
    let mut search = Search::new(travel);
    search.run_with_mode(
        travel,
        starts.iter().copied(),
        Direction::RoundTrip,
        mode,
        trade_days,
        |_| true,
    );
    let mut city_at = vec![NOBODY; travel.ground.grid.len()];
    for (i, &cell) in all_city_cells.iter().enumerate() {
        city_at[cell] = cell_u32(i);
    }
    let mut city_of = search.origins();
    for city in city_of.iter_mut().filter(|c| **c != NOBODY) {
        *city = city_at[*city as usize];
    }
    let meetings = search
        .reached()
        .par_chunks(1 << 16)
        .map(|nodes| {
            let mut best: HashMap<(u32, u32), (f32, u32, u32)> = HashMap::new();
            for &node in nodes {
                let from = node as usize;
                // In WaterOnly, never bridge across a reached land port back into water.
                if mode == TravelMode::WaterOnly
                    && search.parent(from) != from
                    && !travel.is_afloat(from)
                {
                    continue;
                }
                let a = city_of[from];
                if a == NOBODY {
                    continue;
                }
                travel.for_each_way_with_mode(from, Direction::RoundTrip, mode, |to, days| {
                    let b = city_of[to as usize];
                    if b == NOBODY || a == b {
                        return;
                    }
                    let total = search.days(from) + days + search.days(to as usize);
                    if total <= trade_days {
                        let (pair, f, t) = if a < b {
                            ((a, b), node, to)
                        } else {
                            ((b, a), to, node)
                        };
                        keep_faster(&mut best, pair, (total, f, t));
                    }
                });
            }
            best
        })
        .reduce(HashMap::new, |mut all, part| {
            for (pair, meeting) in part {
                keep_faster(&mut all, pair, meeting);
            }
            all
        });
    let mut meetings: Vec<_> = meetings.into_iter().collect();
    meetings.sort_unstable_by_key(|&(pair, _)| pair);
    meetings
        .into_par_iter()
        .map(|((a, b), (days, from, to))| {
            let mut nodes = way_back(&search, from as usize);
            nodes.reverse();
            nodes.extend(way_back(&search, to as usize));
            describe_pure(
                travel,
                [a as usize, b as usize],
                &nodes,
                f64::from(days),
                way,
            )
        })
        .collect()
}

/// Keeps the faster of two meetings, and the one with the lower nodes among equals.
fn keep_faster(
    best: &mut HashMap<(u32, u32), (f32, u32, u32)>,
    pair: (u32, u32),
    meeting: (f32, u32, u32),
) {
    let slot = best.entry(pair).or_insert(meeting);
    let order = meeting.0.total_cmp(&slot.0);
    if order
        .then((meeting.1, meeting.2).cmp(&(slot.1, slot.2)))
        .is_lt()
    {
        *slot = meeting;
    }
}

/// Nodes from `node` to the start that it was reached from.
pub(super) fn way_back(search: &Search, mut node: usize) -> Vec<usize> {
    let mut nodes = vec![node];
    while search.parent(node) != node {
        node = search.parent(node);
        nodes.push(node);
    }
    nodes
}

fn describe_pure(
    travel: &Travel<'_>,
    cities: [usize; 2],
    nodes: &[usize],
    days: f64,
    way: RouteWay,
) -> Link {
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
    Link {
        cities,
        cells,
        cell_water_kinds,
        days,
        land_share: if way == RouteWay::Road { 1.0 } else { 0.0 },
        way,
        level: RouteLevel::Common,
        traffic: 0.0,
    }
}

/// Links of each city, as the city at the other end and the index of the link.
fn links_by_city(links: &[Link], cities: usize) -> Vec<Vec<(usize, usize)>> {
    let mut near = vec![Vec::new(); cities];
    for (i, link) in links.iter().enumerate() {
        let [a, b] = link.cities;
        near[a].push((b, i));
        near[b].push((a, i));
    }
    near
}

/// Trade of all pairs of cities along the fastest ways, summed on every link.
fn traffic(links: &[Link], days: &[f64], population: &[f64], cfg: RouteConfig) -> Vec<f64> {
    let pairs_days: Vec<([usize; 2], f64)> = links
        .iter()
        .zip(days)
        .map(|(l, &d)| (l.cities, d))
        .collect();
    traffic_pairs(&pairs_days, population, cfg)
}

fn traffic_pairs(
    pairs_days: &[([usize; 2], f64)],
    population: &[f64],
    cfg: RouteConfig,
) -> Vec<f64> {
    let mut near = vec![Vec::new(); population.len()];
    for (i, &(cities, _)) in pairs_days.iter().enumerate() {
        near[cities[0]].push((cities[1], i));
        near[cities[1]].push((cities[0], i));
    }
    let days: Vec<f64> = pairs_days.iter().map(|&(_, d)| d).collect();
    let loads: Vec<Vec<(usize, f64)>> = (0..population.len())
        .into_par_iter()
        .map(|from| trade_of(from, &near, &days, population, cfg))
        .collect();
    let mut total = vec![0.0; pairs_days.len()];
    for (link, load) in loads.into_iter().flatten() {
        total[link] += load;
    }
    total
}

/// Load on each link from the trade of one city with all others.
fn trade_of(
    from: usize,
    near: &[Vec<(usize, usize)>],
    days: &[f64],
    population: &[f64],
    cfg: RouteConfig,
) -> Vec<(usize, f64)> {
    let (time, order, by) = fastest(from, near, days, f64::from(cfg.trade_days));
    let mut carried = vec![0.0; near.len()];
    let mut loads = Vec::new();
    let reference = cfg.reference_population.max(1.0);
    let from_factor = (population[from].max(0.0) / reference).powf(cfg.pop_exponent);
    for &city in order.iter().rev().filter(|&&c| c != from) {
        let city_factor = (population[city].max(0.0) / reference).powf(cfg.pop_exponent);
        let load = carried[city]
            + from_factor * city_factor / (1.0 + time[city] / cfg.trade_scale_days).powi(2);
        let (link, before) = by[city];
        loads.push((link, load));
        carried[before] += load;
    }
    loads
}

/// Days to every city within `max_days`, the cities in the order they are reached, and the link
/// and city before each.
fn fastest(
    from: usize,
    near: &[Vec<(usize, usize)>],
    days: &[f64],
    max_days: f64,
) -> (Vec<f64>, Vec<usize>, Vec<(usize, usize)>) {
    let mut time = vec![f64::INFINITY; near.len()];
    let mut by = vec![(usize::MAX, usize::MAX); near.len()];
    let mut done = vec![false; near.len()];
    let mut order = Vec::new();
    let mut queue = FloodQueue::default();
    time[from] = 0.0;
    queue.push(0.0, cell_u32(from));
    while let Some((_, city)) = queue.pop() {
        let city = city as usize;
        if std::mem::replace(&mut done[city], true) {
            continue;
        }
        order.push(city);
        for &(other, link) in &near[city] {
            let total = time[city] + days[link];
            if !done[other] && total < time[other] && total <= max_days {
                time[other] = total;
                by[other] = (link, city);
                queue.push(to_f32(total), cell_u32(other));
            }
        }
    }
    (time, order, by)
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

fn drop_quiet_links(links: &mut Vec<Link>, cities: usize) {
    drop_quiet_with_locked(links, &[], cities);
}

fn drop_quiet_with_locked(links: &mut Vec<Link>, locked: &[LockedLeg], cities: usize) {
    let mut busiest = vec![0.0_f64; cities];
    for link in links.iter() {
        for city in link.cities {
            busiest[city] = busiest[city].max(link.traffic);
        }
    }
    let mut order: Vec<usize> = (0..links.len()).collect();
    order.sort_unstable_by(|&a, &b| {
        links[b]
            .traffic
            .total_cmp(&links[a].traffic)
            .then(a.cmp(&b))
    });
    let mut group: Vec<usize> = (0..cities).collect();
    let mut kept_near: Vec<Vec<(usize, f64)>> = vec![Vec::new(); cities];
    for leg in locked {
        let [u, v] = leg.nodes;
        if u < cities && v < cities {
            let [ga, gb] = [find_group(&mut group, u), find_group(&mut group, v)];
            if ga != gb {
                group[ga] = gb;
            }
            kept_near[u].push((v, leg.days));
            kept_near[v].push((u, leg.days));
        }
    }
    let mut kept = vec![false; links.len()];
    for idx in order {
        let link = &links[idx];
        let [u, v] = link.cities;
        let [ga, gb] = [find_group(&mut group, u), find_group(&mut group, v)];
        let local_floor = LOCAL_KEEP_SHARE * busiest[u].min(busiest[v]);
        let keep = ga != gb
            || (link.traffic > 0.0
                && ((link.traffic >= local_floor
                    && !reachable_within(&kept_near, u, v, DETOUR_RATIO * link.days))
                    || !reachable_within(&kept_near, u, v, STRONG_DETOUR_RATIO * link.days)));
        if keep {
            kept[idx] = true;
            group[ga] = gb;
            kept_near[u].push((v, link.days));
            kept_near[v].push((u, link.days));
        }
    }
    let mut kept = kept.into_iter();
    links.retain(|_| kept.next().unwrap_or(false));
}

fn drop_quiet_generic<T>(
    links: &mut Vec<T>,
    cities: usize,
    fields: impl Fn(&T) -> ([usize; 2], f64, f64),
) {
    let mut busiest = vec![0.0_f64; cities];
    for link in links.iter() {
        let (pair, _, t) = fields(link);
        for city in pair {
            busiest[city] = busiest[city].max(t);
        }
    }
    let mut order: Vec<usize> = (0..links.len()).collect();
    order.sort_unstable_by(|&a, &b| {
        let ta = fields(&links[a]).2;
        let tb = fields(&links[b]).2;
        tb.total_cmp(&ta).then(a.cmp(&b))
    });
    let mut group: Vec<usize> = (0..cities).collect();
    let mut kept_near: Vec<Vec<(usize, f64)>> = vec![Vec::new(); cities];
    let mut kept = vec![false; links.len()];
    for idx in order {
        let ([u, v], d, t) = fields(&links[idx]);
        let [ga, gb] = [find_group(&mut group, u), find_group(&mut group, v)];
        let local_floor = LOCAL_KEEP_SHARE * busiest[u].min(busiest[v]);
        let keep = ga != gb
            || (t > 0.0
                && t >= local_floor
                && !reachable_within(&kept_near, u, v, DETOUR_RATIO * d));
        if keep {
            kept[idx] = true;
            group[ga] = gb;
            kept_near[u].push((v, d));
            kept_near[v].push((u, d));
        }
    }
    let mut kept = kept.into_iter();
    links.retain(|_| kept.next().unwrap_or(false));
}

/// Whether `goal` can already be reached from `start` within `limit_days` on kept links.
fn reachable_within(
    near: &[Vec<(usize, f64)>],
    start: usize,
    goal: usize,
    limit_days: f64,
) -> bool {
    let mut best = HashMap::from([(start, 0.0_f64)]);
    let mut queue = FloodQueue::default();
    queue.push(0.0, cell_u32(start));
    while let Some((days, node)) = queue.pop() {
        let city = node as usize;
        let days = f64::from(days);
        if city == goal {
            return true;
        }
        if days > best.get(&city).copied().unwrap_or(f64::INFINITY) {
            continue;
        }
        for &(other, step_days) in &near[city] {
            let total = days + step_days;
            if total <= limit_days && total < best.get(&other).copied().unwrap_or(f64::INFINITY) {
                best.insert(other, total);
                queue.push(to_f32(total), cell_u32(other));
            }
        }
    }
    false
}

/// City that stands for the group of `city`; shortens the way there for the next time.
const fn find_group(group: &mut [usize], mut city: usize) -> usize {
    while group[city] != city {
        group[city] = group[group[city]];
        city = group[city];
    }
    city
}

/// Promotes the busiest roads and boat routes within each city's trade horizon to `Main`.
fn choose_levels(links: &mut [Link], cities: usize, cfg: RouteConfig) {
    let near = links_by_city(links, cities);
    let days: Vec<f64> = links.iter().map(|l| l.days).collect();
    for way in [RouteWay::Road, RouteWay::Boat] {
        let way_traffic: Vec<f64> = links
            .iter()
            .filter(|l| l.way == way)
            .map(|l| l.traffic)
            .collect();
        let global_floor = cfg.min_main_ratio * median(&way_traffic);
        let thresholds: Vec<f64> = (0..cities)
            .into_par_iter()
            .map(|city| {
                let (_, order, _) = fastest(city, &near, &days, f64::from(cfg.trade_days));
                let mut local = Vec::new();
                for &c in &order {
                    for &(_, link_idx) in &near[c] {
                        let link = &links[link_idx];
                        if link.way == way && link.cities[0] == c {
                            local.push(link.traffic);
                        }
                    }
                }
                quantile(local.into_iter(), 1.0 - cfg.main_share)
            })
            .collect();
        for link in links.iter_mut().filter(|l| l.way == way) {
            let [a, b] = link.cities;
            let busy = thresholds[a].min(thresholds[b]).max(global_floor);
            link.level = if link.traffic > 0.0 && link.traffic >= busy {
                RouteLevel::Main
            } else {
                RouteLevel::Common
            };
        }
    }
}

/// Trade-sustained urban population (`P_trade`) for every city based on its kept routes.
///
/// Mode-changing trade at ports carries full transshipment weight (`2×`); transit trade through
/// junctions (`degree >= 3`), passes, river mouths, confluences, crossings, and oases carries
/// `1×`; simple dead-end or plain stops carry `0.25×`.
pub(super) fn trade_populations(
    links: &[Link],
    sites: &[SiteKind],
    is_port: &[bool],
    cfg: TradeConfig,
) -> Vec<f64> {
    let mut road_t = vec![0.0_f64; sites.len()];
    let mut boat_t = vec![0.0_f64; sites.len()];
    let mut degree = vec![0_usize; sites.len()];
    for link in links {
        for &c in &link.cities {
            degree[c] += 1;
            match link.way {
                RouteWay::Road => road_t[c] += link.traffic,
                RouteWay::Boat => boat_t[c] += link.traffic,
            }
        }
    }
    (0..sites.len())
        .map(|c| {
            let through_transship = 2.0 * road_t[c].min(boat_t[c]);
            let through_rest = (road_t[c] + boat_t[c]) - through_transship;
            let is_transit = is_port[c]
                || degree[c] >= 3
                || matches!(
                    sites[c],
                    SiteKind::Pass
                        | SiteKind::RiverCrossing
                        | SiteKind::BorderCrossing
                        | SiteKind::Oasis
                        | SiteKind::Confluence
                        | SiteKind::RiverMouth
                        | SiteKind::HeadOfNavigation
                        | SiteKind::LakeOutlet
                        | SiteKind::Waystation
                );
            let transit_w = if is_transit { 1.0 } else { 0.25 };
            let t_eff = 2.0 * through_transship + transit_w * through_rest;
            cfg.population(t_eff)
        })
        .collect()
}
