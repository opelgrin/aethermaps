//! Gravity trade between places, its load on every way, and the people who live off it.

use rayon::prelude::*;

use crate::d8::FloodQueue;
use crate::grid::to_f32;
use crate::math::cell_u32;

use super::super::{RouteWay, SiteKind};
use super::{Edge, Link, RouteConfig, median};

/// Travel time (`days`) at which trade falls to a quarter.
const TRADE_SCALE_DAYS: f64 = 6.0;
/// Trade is measured between cities of this size.
const REFERENCE_CITY: f64 = 100_000.0;
/// Sub-linear population exponent (`alpha`) for gravity trade so large capitals do not crush
/// smaller towns and villages into purely radial star trees.
const POP_EXPONENT: f64 = 0.80;
/// How many times faster land travel becomes on the busiest links.
const BUSY_GAIN: f64 = 1.5;
/// How much more cargo that changes between road and boat feeds a city than cargo in transit.
const TRANSSHIP_WEIGHT: f64 = 2.0;
/// Weight of trade at a dead end or plain stop, relative to a place that serves transit.
const PLAIN_STOP_WEIGHT: f64 = 0.25;
/// Spacing of places (`days`) for which [`TradeConfig::default`] holds: that of world cities.
const REFERENCE_SPACING_DAYS: f64 = 9.0;

/// Sub-linear trade-population curve parameters:
/// `P_trade = scale * T_eff^beta / (1 + (T_eff / saturation)^beta)`.
#[derive(Debug, Clone, Copy)]
pub(in crate::realms) struct TradeConfig {
    /// Population scale at unit effective trade (`people`).
    pub(in crate::realms) scale: f64,
    /// Sub-linear exponent (`0.55..=0.65`) spanning coves to maritime capitals.
    pub(in crate::realms) exponent: f64,
    /// Effective trade at which hub growth reaches half its asymptotic ceiling.
    pub(in crate::realms) saturation: f64,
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
    /// Trade of places that stand `spacing_days` apart. The same cargo passes more of them on its
    /// way when they are closer together, and each serves and feeds on a smaller part of the trip.
    pub(in crate::realms) fn for_spacing(spacing_days: f32) -> Self {
        let world = Self::default();
        Self {
            scale: world.scale * f64::from(spacing_days) / REFERENCE_SPACING_DAYS,
            ..world
        }
    }

    /// Trade-sustained urban population (`people`) from effective trade activity `t_eff`.
    fn population(self, t_eff: f64) -> f64 {
        if t_eff <= 0.0 || !t_eff.is_finite() {
            return 0.0;
        }
        let num = t_eff.powf(self.exponent);
        let den = 1.0 + (t_eff / self.saturation).powf(self.exponent);
        self.scale * num / den
    }

    /// Trade-sustained urban population (`people`) of a city with this traffic on its roads and
    /// boat routes, which `is_transit` if it serves those who pass through.
    pub(in crate::realms) fn city_population(self, road: f64, boat: f64, is_transit: bool) -> f64 {
        let transshipped = 2.0 * road.min(boat);
        let rest = (road + boat) - transshipped;
        let rest_weight = if is_transit { 1.0 } else { PLAIN_STOP_WEIGHT };
        self.population(TRANSSHIP_WEIGHT * transshipped + rest_weight * rest)
    }
}

/// Traffic on each of `edges` from the trade of all places, of which some passes along the
/// `existing` edges. Busy roads are faster and so attract more; `land_share` is how much of each
/// edge is on foot.
pub(super) fn busy_traffic(
    mut edges: Vec<Edge>,
    land_share: &[f64],
    existing: &[Edge],
    population: &[f64],
    cfg: RouteConfig,
) -> Vec<f64> {
    let count = edges.len();
    edges.extend_from_slice(existing);
    let first = traffic(&edges, population, cfg);
    let typical = median(&first[..count]).max(f64::MIN_POSITIVE);
    for (((_, days), &share), &t) in edges.iter_mut().zip(land_share).zip(&first) {
        let busy = t / (t + typical);
        *days *= 1.0 - share * busy * (1.0 - 1.0 / BUSY_GAIN);
    }
    let mut second = traffic(&edges, population, cfg);
    second.truncate(count);
    second
}

/// Trade of all pairs of places along the fastest ways, summed on every edge.
fn traffic(edges: &[Edge], population: &[f64], cfg: RouteConfig) -> Vec<f64> {
    let near = edges_by_place(edges.iter().map(|&(places, _)| places), population.len());
    let days: Vec<f64> = edges.iter().map(|&(_, d)| d).collect();
    let mass: Vec<f64> = population
        .iter()
        .map(|p| (p.max(0.0) / REFERENCE_CITY).powf(POP_EXPONENT))
        .collect();
    let loads: Vec<Vec<(usize, f64)>> = (0..population.len())
        .into_par_iter()
        .map(|from| trade_of(from, &near, &days, &mass, cfg))
        .collect();
    let mut total = vec![0.0; edges.len()];
    for (edge, load) in loads.into_iter().flatten() {
        total[edge] += load;
    }
    total
}

/// Edges of each place, as the place at the other end and the index of the edge.
pub(super) fn edges_by_place(
    edges: impl Iterator<Item = [usize; 2]>,
    places: usize,
) -> Vec<Vec<(usize, usize)>> {
    let mut near = vec![Vec::new(); places];
    for (i, [a, b]) in edges.enumerate() {
        near[a].push((b, i));
        near[b].push((a, i));
    }
    near
}

/// Load on each edge from the trade of one place with all others, whose weight in trade is `mass`.
fn trade_of(
    from: usize,
    near: &[Vec<(usize, usize)>],
    days: &[f64],
    mass: &[f64],
    cfg: RouteConfig,
) -> Vec<(usize, f64)> {
    let (time, order, by) = fastest(from, near, days, f64::from(cfg.trade_days));
    let mut carried = vec![0.0; near.len()];
    let mut loads = Vec::new();
    for &place in order.iter().rev().filter(|&&p| p != from) {
        let load = carried[place]
            + mass[from] * mass[place] / (1.0 + time[place] / TRADE_SCALE_DAYS).powi(2);
        let (edge, before) = by[place];
        loads.push((edge, load));
        carried[before] += load;
    }
    loads
}

/// Days to every city within `max_days`, the cities in the order they are reached, and the link
/// and city before each.
pub(super) fn fastest(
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

/// Trade-sustained urban population (`P_trade`) for every city based on its kept routes.
///
/// Mode-changing trade at ports carries full transshipment weight (`2×`); transit trade through
/// junctions (`degree >= 3`), passes, river mouths, confluences, crossings, and oases carries
/// `1×`; simple dead-end or plain stops carry `0.25×`. `cfg` is how trade feeds each city.
pub(in crate::realms) fn trade_populations(
    links: &[Link],
    sites: &[SiteKind],
    is_port: &[bool],
    cfg: impl Fn(usize) -> TradeConfig,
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
            cfg(c).city_population(road_t[c], boat_t[c], is_transit)
        })
        .collect()
}
