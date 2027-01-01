//! Step B trade-born settlement placement: finds port bottlenecks (land ↔ water transfers) and
//! barren-corridor bottlenecks (long unsettled land stretches such as oases and mountain passes)
//! from an exploratory trade pass, and founds normal tier settlements where trade sustains them or
//! maritime connectivity requires a port.

mod corridors;
mod ports;
mod spacing;

use std::collections::BTreeMap;

use crate::grid::to_f32;

use super::routes::{ExploratoryLink, TradeConfig};
use super::settlements::{self, Site};
use super::travel::{Direction, Search, Travel, TravelMode};
use super::{CITY_SHARE, SiteKind};

/// Clustering radius relative to `spacing_days` (`~2.5 days` / `75 km` on the default world grid).
const CLUSTER_SPACING_SHARE: f32 = 0.3;
/// Shortest clustering radius and port spacing (`days`).
const LEAST_RADIUS_DAYS: f32 = 0.1;

/// Speed (`km/day`) that no traveller on land exceeds. Places farther apart than this allows need
/// no search.
const MOST_LAND_KM_PER_DAY: f32 = 120.0;

/// Why a Step B trade-born settlement was founded (used to prune unused sites after final routing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BottleneckOrigin {
    Port,
    Corridor,
}

/// A settlement founded during Step B bottleneck placement.
#[derive(Debug, Clone, Copy)]
pub(super) struct BottleneckSite {
    pub(super) site: Site,
    pub(super) origin: BottleneckOrigin,
    /// Trade-sustained urban population (`P_trade`, `people`) from the exploratory bottleneck pass.
    pub(super) trade_population: f64,
}

/// Parameters controlling Step B bottleneck placement.
#[derive(Debug, Clone, Copy)]
pub(super) struct BottleneckConfig {
    pub(super) spacing_days: f32,
    pub(super) closest_share: f64,
    pub(super) market_days: f32,
    pub(super) tier_share: f64,
    /// Minimum sustainable population (`P_min = tier_share * fewest_people`).
    pub(super) min_population: f64,
    pub(super) trade_cfg: TradeConfig,
    /// Whether to spawn barren-corridor hubs (`true` on world maps; `false` on ports-only regions).
    pub(super) enable_corridors: bool,
}

impl BottleneckConfig {
    pub(super) fn world(spacing_days: f32) -> Self {
        Self {
            spacing_days,
            closest_share: settlements::CLOSEST_SHARE,
            market_days: settlements::MARKET_DAYS,
            tier_share: CITY_SHARE,
            min_population: CITY_SHARE * settlements::FEWEST_PEOPLE,
            trade_cfg: TradeConfig::default(),
            enable_corridors: true,
        }
    }

    /// Radius within which transfers of cargo count as one bottleneck (`days`).
    fn cluster_days(&self) -> f32 {
        (CLUSTER_SPACING_SHARE * self.spacing_days).max(LEAST_RADIUS_DAYS)
    }

    fn port_spacing_days(&self) -> f32 {
        (to_f32(self.closest_share) * self.spacing_days).max(LEAST_RADIUS_DAYS)
    }
}

/// Calls `(travel, cell)` for the kind of a site and what the location adds to its worth.
type Scorer<'a> = &'a (dyn Fn(&Travel<'_>, usize) -> (SiteKind, f64) + Sync);

/// What depends on the map: where settlements may stand, and what a place is worth.
#[derive(Clone, Copy)]
struct Hooks<'a> {
    is_closed: &'a (dyn Fn(usize) -> bool + Sync),
    scorer: Scorer<'a>,
    is_port_cell: &'a (dyn Fn(&Travel<'_>, usize) -> bool + Sync),
}

/// Step B at work: the land as it is now, and the settlements founded so far.
struct Founding<'a, 'g> {
    travel: &'a mut Travel<'g>,
    /// Rural people in each cell that no settlement has claimed.
    remaining: &'a mut [f64],
    hooks: Hooks<'a>,
    cfg: BottleneckConfig,
    land_search: Search,
    water_search: Search,
    spawned: Vec<BottleneckSite>,
}

/// A place where cargo of one exploratory link stops.
struct Hit {
    cell: usize,
    traffic: f64,
    link_idx: usize,
}

/// Hits near one another, which one settlement can serve.
struct HitCluster {
    anchor: usize,
    /// Traffic of all links that stop here, each counted once.
    traffic: f64,
    links: Vec<usize>,
}

/// Detects trade bottlenecks in `exploratory` and founds viable port and corridor settlements.
///
/// Updates `remaining` in place as new settlements claim local rural carrying capacity.
#[expect(
    clippy::too_many_arguments,
    reason = "cohesive Step B stage sharing travel graph, remaining budget, and hooks"
)]
pub(super) fn place_bottlenecks(
    travel: &mut Travel<'_>,
    remaining: &mut [f64],
    existing_sites: &[Site],
    existing_is_port: &[bool],
    exploratory: &[ExploratoryLink],
    cfg: BottleneckConfig,
    is_closed: &(dyn Fn(usize) -> bool + Sync),
    scorer: Scorer<'_>,
    is_port_cell: &(dyn Fn(&Travel<'_>, usize) -> bool + Sync),
) -> Vec<BottleneckSite> {
    if exploratory.is_empty() || cfg.spacing_days <= 0.0 {
        return Vec::new();
    }
    let existing_ports: Vec<usize> = existing_sites
        .iter()
        .zip(existing_is_port)
        .filter_map(|(s, &p)| p.then_some(s.cell))
        .collect();
    let mut founding = Founding {
        land_search: Search::new(travel),
        water_search: Search::new(travel),
        travel,
        remaining,
        hooks: Hooks {
            is_closed,
            scorer,
            is_port_cell,
        },
        cfg,
        spawned: Vec::new(),
    };
    founding.found_ports(exploratory, &existing_ports, existing_sites.len());
    if cfg.enable_corridors {
        founding.found_corridor_hubs(exploratory, existing_sites);
    }
    founding.spawned
}

impl Founding<'_, '_> {
    /// People who would bring food to `cell`. [`Self::found`] hands them out.
    fn people_near(&mut self, cell: usize) -> f64 {
        settlements::people_near(
            self.travel,
            cell,
            self.remaining,
            self.cfg.market_days,
            &mut self.land_search,
        )
    }

    /// Founds a settlement at `site`, right after [`Self::people_near`] counted its people.
    fn found(&mut self, site: Site, origin: BottleneckOrigin, trade_population: f64) {
        settlements::take_reached(&self.land_search, self.remaining, self.cfg.market_days);
        self.travel.harbour[site.cell] = true;
        self.spawned.push(BottleneckSite {
            site,
            origin,
            trade_population,
        });
    }

    /// Whether the ground at `cell` can hold a new settlement.
    fn is_open(&self, cell: usize) -> bool {
        let ground = self.travel.ground;
        !ground.water[cell] && ground.buildable[cell] && !(self.hooks.is_closed)(cell)
    }

    /// Finds all land within `max_days` of `cell`.
    fn search_land(&mut self, cell: usize, max_days: f32) {
        self.land_search.run_with_mode(
            self.travel,
            [cell],
            Direction::RoundTrip,
            TravelMode::LandOnly,
            max_days,
            |_| true,
        );
    }

    /// The best place among those that `suits` accepts within `max_days` on land of `anchor`, with
    /// its kind and its worth: `weigh(bonus, days)`.
    fn best_site_near(
        &mut self,
        anchor: usize,
        max_days: f32,
        suits: impl Fn(&Travel<'_>, usize) -> bool,
        weigh: impl Fn(f64, f32) -> f64,
    ) -> Option<(usize, SiteKind, f64)> {
        self.search_land(anchor, max_days);
        let mut best: Option<(f64, usize, SiteKind)> = None;
        for &node in self.land_search.reached() {
            let cell = self.travel.cell_of(node as usize);
            if !self.is_open(cell) || !suits(self.travel, cell) {
                continue;
            }
            let (kind, bonus) = (self.hooks.scorer)(self.travel, cell);
            let worth = weigh(bonus, self.land_search.days(cell));
            if best.is_none_or(|(top, at, _)| is_better((worth, cell), (top, at))) {
                best = Some((worth, cell, kind));
            }
        }
        best.map(|(worth, cell, kind)| (cell, kind, worth))
    }
}

/// Whether the first worth and cell beat the second. The lower cell wins among equals.
fn is_better((worth, cell): (f64, usize), (top, at): (f64, usize)) -> bool {
    worth > top || (worth.to_bits() == top.to_bits() && cell < at)
}

/// Puts the busiest hits first.
fn sort_hits(hits: &mut [Hit]) {
    hits.sort_unstable_by(|a, b| {
        b.traffic
            .total_cmp(&a.traffic)
            .then(a.cell.cmp(&b.cell))
            .then(a.link_idx.cmp(&b.link_idx))
    });
}

/// Adds each hit to the cluster that `find(anchors, cell)` picks, or makes it the anchor of a new
/// one.
fn cluster_hits(
    hits: &[Hit],
    mut find: impl FnMut(&[usize], usize) -> Option<usize>,
) -> Vec<HitCluster> {
    let mut anchors: Vec<usize> = Vec::new();
    let mut traffic_by_link: Vec<BTreeMap<usize, f64>> = Vec::new();
    for hit in hits {
        let index = find(&anchors, hit.cell).unwrap_or_else(|| {
            anchors.push(hit.cell);
            traffic_by_link.push(BTreeMap::new());
            anchors.len() - 1
        });
        traffic_by_link[index]
            .entry(hit.link_idx)
            .and_modify(|t| *t = t.max(hit.traffic))
            .or_insert(hit.traffic);
    }
    anchors
        .into_iter()
        .zip(traffic_by_link)
        .map(|(anchor, by_link)| HitCluster {
            anchor,
            traffic: by_link.values().sum(),
            links: by_link.into_keys().collect(),
        })
        .collect()
}

/// Returns whether `a` and `b` are within `max_days` BOTH by land AND by water.
pub(super) fn within_land_and_water(
    travel: &mut Travel<'_>,
    a: usize,
    b: usize,
    max_days: f32,
    land_search: &mut Search,
    water_search: &mut Search,
) -> bool {
    if a == b {
        return true;
    }
    if travel.ground.grid.distance_km(a, b) > f64::from(max_days * MOST_LAND_KM_PER_DAY) {
        return false;
    }
    if !land_search.run_to_with_mode(
        travel,
        a,
        b,
        Direction::RoundTrip,
        TravelMode::LandOnly,
        max_days,
    ) {
        return false;
    }
    let prev_a = std::mem::replace(&mut travel.harbour[a], true);
    let prev_b = std::mem::replace(&mut travel.harbour[b], true);
    // Subtract fixed port boarding/landing turnaround so same-river or same-shore ports on
    // regional maps are compared by actual sailing distance instead of failing when
    // `max_days < 2 * boarding_days`.
    let water_limit = max_days + travel.port_turnaround_days(a) + travel.port_turnaround_days(b);
    let close_water = water_search.run_to_with_mode(
        travel,
        a,
        b,
        Direction::RoundTrip,
        TravelMode::WaterOnly,
        water_limit,
    );
    travel.harbour[a] = prev_a;
    travel.harbour[b] = prev_b;
    close_water
}

/// Checks whether a cell borders open water via a cardinal `StepKind::Side` step or lies on a
/// navigable river.
pub(super) fn is_port_cell(travel: &Travel<'_>, cell: usize) -> bool {
    travel.is_navigable(cell) || travel.ground.touches_water(cell)
}
