//! Which ways between places stay, and how important they are.

use std::collections::HashMap;

use rayon::prelude::*;

use crate::d8::FloodQueue;
use crate::grid::to_f32;
use crate::math::cell_u32;

use super::super::{RouteLevel, RouteWay};
use super::trade::{edges_by_place, fastest};
use super::{Leg, LevelAnchor, Link, LockedLeg, RouteConfig, median, quantile};

/// Minimum traffic relative to the quieter endpoint's busiest link to keep a loop-closing route.
const LOCAL_KEEP_SHARE: f64 = 0.25;
/// Shortest-path detour ratio below which a loop-closing link is redundant with kept routes.
const DETOUR_RATIO: f64 = 1.55;
/// Strong detour ratio above which a direct local shortcut survives even beside a much larger hub.
pub(super) const STRONG_DETOUR_RATIO: f64 = 1.85;
/// Minimum traffic relative to the global median for a link to get the higher level.
const MIN_MAIN_RATIO: f64 = 0.15;

/// Drops links that close a loop without much traffic or a much shorter way. `locked` legs are
/// there already. With `strong_detour`, quiet links stay if the way around is that many times
/// longer.
pub(super) fn drop_quiet<T: Leg>(
    links: &mut Vec<T>,
    locked: &[LockedLeg],
    cities: usize,
    strong_detour: Option<f64>,
) {
    let mut busiest = vec![0.0_f64; cities];
    for link in links.iter() {
        for city in link.edge().0 {
            busiest[city] = busiest[city].max(link.traffic());
        }
    }
    let mut order: Vec<usize> = (0..links.len()).collect();
    order.sort_unstable_by(|&a, &b| {
        links[b]
            .traffic()
            .total_cmp(&links[a].traffic())
            .then(a.cmp(&b))
    });
    let mut network = Network {
        group: (0..cities).collect(),
        near: vec![Vec::new(); cities],
    };
    for leg in locked {
        if leg.nodes.iter().all(|&node| node < cities) {
            network.join(leg.nodes, leg.days);
        }
    }
    let mut kept = vec![false; links.len()];
    for idx in order {
        let (ends, days) = links[idx].edge();
        let traffic = links[idx].traffic();
        let joins_groups = !network.is_joined(ends);
        let local_floor = LOCAL_KEEP_SHARE * busiest[ends[0]].min(busiest[ends[1]]);
        let has_detour = |ratio: f64| reachable_within(&network.near, ends, ratio * days);
        let shortens_loop = || {
            traffic > 0.0
                && ((traffic >= local_floor && !has_detour(DETOUR_RATIO))
                    || strong_detour.is_some_and(|ratio| !has_detour(ratio)))
        };
        if joins_groups || shortens_loop() {
            kept[idx] = true;
            network.join(ends, days);
        }
    }
    let mut kept = kept.into_iter();
    links.retain(|_| kept.next().unwrap_or(false));
}

/// The links kept so far.
struct Network {
    /// A city that stands for all cities joined to each city.
    group: Vec<usize>,
    /// Neighbours of each city, and the days to them.
    near: Vec<Vec<(usize, f64)>>,
}

impl Network {
    fn is_joined(&mut self, [u, v]: [usize; 2]) -> bool {
        find_group(&mut self.group, u) == find_group(&mut self.group, v)
    }

    fn join(&mut self, [u, v]: [usize; 2], days: f64) {
        let [gu, gv] = [u, v].map(|city| find_group(&mut self.group, city));
        self.group[gu] = gv;
        self.near[u].push((v, days));
        self.near[v].push((u, days));
    }
}

/// Whether `goal` can already be reached from `start` within `limit_days` on kept links.
fn reachable_within(
    near: &[Vec<(usize, f64)>],
    [start, goal]: [usize; 2],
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
pub(in crate::realms) const fn find_group(group: &mut [usize], mut city: usize) -> usize {
    while group[city] != city {
        group[city] = group[group[city]];
        city = group[city];
    }
    city
}

/// Gives the first of `levels` to the busiest roads and boat routes within each city's trade
/// horizon, and to those as busy as the `anchor` asks for, and the second to all others.
pub(super) fn rank_levels(
    links: &mut [Link],
    cities: usize,
    cfg: RouteConfig,
    [higher, lower]: [RouteLevel; 2],
    anchor: Option<LevelAnchor>,
) {
    const WAYS: [RouteWay; 2] = [RouteWay::Road, RouteWay::Boat];
    let near = edges_by_place(links.iter().map(|l| l.cities), cities);
    let days: Vec<f64> = links.iter().map(|l| l.days).collect();
    let mut links_from: Vec<Vec<&Link>> = vec![Vec::new(); cities];
    for link in links.iter() {
        links_from[link.cities[0]].push(link);
    }
    // Traffic that makes a road and a boat route stand out around each city.
    let prominent: Vec<[f64; 2]> = (0..cities)
        .into_par_iter()
        .map(|city| {
            let (_, around, _) = fastest(city, &near, &days, f64::from(cfg.trade_days));
            WAYS.map(|way| {
                let local = around.iter().flat_map(|&c| &links_from[c]);
                let traffic = local.filter(|l| l.way == way).map(|l| l.traffic);
                quantile(traffic, 1.0 - cfg.main_share)
            })
        })
        .collect();
    for (k, way) in WAYS.into_iter().enumerate() {
        let of_way = links.iter().filter(|l| l.way == way);
        let way_traffic: Vec<f64> = of_way.map(|l| l.traffic).collect();
        let least = MIN_MAIN_RATIO * median(&way_traffic);
        let anchored = anchor.map_or(0.0, |a| match way {
            RouteWay::Road => a.road_floor,
            RouteWay::Boat => a.boat_floor,
        });
        for link in links.iter_mut().filter(|l| l.way == way) {
            let [a, b] = link.cities;
            let local = prominent[a][k].min(prominent[b][k]).max(least);
            let stands_out = (link.traffic > 0.0 && link.traffic >= local)
                || (anchored > 0.0 && link.traffic >= anchored);
            link.level = if stands_out { higher } else { lower };
        }
    }
}
