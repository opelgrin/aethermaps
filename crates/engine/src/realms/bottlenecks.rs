//! Step B trade-born settlement placement: finds port bottlenecks (land ↔ water transfers) and
//! barren-corridor bottlenecks (long unsettled land stretches such as oases and mountain passes)
//! from an exploratory trade pass, and founds normal tier settlements where trade sustains them or
//! maritime connectivity requires a port.

use std::collections::BTreeMap;

use crate::grid::to_f32;

use super::SiteKind;
use super::grid::StepKind;
use super::routes::{ExploratoryLink, TradeConfig};
use super::settlements::{self, Site};
use super::travel::{Direction, Search, Travel, TravelMode};

/// Barren land stretches longer than this multiple of `spacing_days` get intermediate waystations.
const BARREN_CORRIDOR_FACTOR: f32 = 1.5;
/// Clustering radius relative to `spacing_days` (`~2.5 days` / `75 km` on the default world grid).
const CLUSTER_SPACING_SHARE: f32 = 0.3;
/// Half-width around each corridor divider (`days`) searched for an oasis/pass/river site.
const CORRIDOR_BAND_HALF_DAYS: f32 = 0.35;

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
    pub(super) const fn world(
        spacing_days: f32,
        closest_share: f64,
        market_days: f32,
        tier_share: f64,
        min_population: f64,
        trade_cfg: TradeConfig,
    ) -> Self {
        Self {
            spacing_days,
            closest_share,
            market_days,
            tier_share,
            min_population,
            trade_cfg,
            enable_corridors: true,
        }
    }
}

struct PortHit {
    cell: usize,
    traffic: f64,
    link_idx: usize,
}

struct PortCluster {
    anchor: usize,
    /// Total deduplicated traffic across exploratory links transferring at this shore cluster.
    traffic: f64,
    links: Vec<usize>,
    /// Best buildable open port cell within `cluster_days`, if any.
    site_cell: Option<usize>,
    site_kind: SiteKind,
    site_bonus: f64,
    accepted: bool,
}

struct CorridorHit {
    cell: usize,
    traffic: f64,
    link_idx: usize,
}

struct CorridorCluster {
    anchor: usize,
    traffic: f64,
    site_cell: usize,
    site_kind: SiteKind,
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
    scorer: &(dyn Fn(&Travel<'_>, usize) -> (SiteKind, f64) + Sync),
    is_port_cell: &(dyn Fn(&Travel<'_>, usize) -> bool + Sync),
) -> Vec<BottleneckSite> {
    if exploratory.is_empty() || cfg.spacing_days <= 0.0 {
        return Vec::new();
    }
    let cluster_days = (CLUSTER_SPACING_SHARE * cfg.spacing_days).max(0.1);
    let port_spacing_days = (to_f32(cfg.closest_share) * cfg.spacing_days).max(0.1);
    let mut existing_ports: Vec<usize> = existing_sites
        .iter()
        .zip(existing_is_port)
        .filter_map(|(s, &p)| p.then_some(s.cell))
        .collect();
    let existing_all: Vec<usize> = existing_sites.iter().map(|s| s.cell).collect();

    let mut land_search = Search::new(travel);
    let mut water_search = Search::new(travel);

    let port_hits = collect_port_hits(travel, exploratory, &existing_ports);
    let mut port_clusters = cluster_ports(
        travel,
        &port_hits,
        cluster_days,
        &existing_ports,
        is_closed,
        scorer,
        is_port_cell,
        &mut land_search,
        &mut water_search,
    );
    let mut spawned = Vec::new();
    let mut accepted_ports = existing_ports.clone();
    accept_trade_ports(
        travel,
        remaining,
        &mut port_clusters,
        &mut accepted_ports,
        port_spacing_days,
        cfg,
        &mut spawned,
        &mut land_search,
        &mut water_search,
    );
    accept_connectivity_ports(
        travel,
        remaining,
        existing_sites.len(),
        exploratory,
        &mut port_clusters,
        &existing_ports,
        &mut accepted_ports,
        port_spacing_days,
        cfg,
        &mut spawned,
        &mut land_search,
        &mut water_search,
    );
    if !cfg.enable_corridors {
        return spawned;
    }
    let corridor_hits =
        collect_corridor_hits(travel, exploratory, cfg.spacing_days, is_closed, scorer);
    let corridor_clusters = cluster_corridors(
        travel,
        &corridor_hits,
        cluster_days,
        is_closed,
        scorer,
        &mut land_search,
    );
    let mut occupied: Vec<usize> = existing_all;
    occupied.extend(spawned.iter().map(|s| s.site.cell));
    existing_ports.extend(
        spawned
            .iter()
            .filter(|s| s.origin == BottleneckOrigin::Port)
            .map(|s| s.site.cell),
    );
    accept_corridor_hubs(
        travel,
        remaining,
        corridor_clusters,
        &mut occupied,
        cfg,
        &mut spawned,
        &mut land_search,
    );
    spawned
}

#[expect(
    clippy::too_many_arguments,
    reason = "accepts trade-viable port clusters while maintaining shared search buffers"
)]
fn accept_trade_ports(
    travel: &mut Travel<'_>,
    remaining: &mut [f64],
    port_clusters: &mut [PortCluster],
    accepted_ports: &mut Vec<usize>,
    port_spacing_days: f32,
    cfg: BottleneckConfig,
    spawned: &mut Vec<BottleneckSite>,
    land_search: &mut Search,
    water_search: &mut Search,
) {
    for cluster in port_clusters.iter_mut() {
        let Some(site_cell) = cluster.site_cell else {
            continue;
        };
        if too_close_port(
            travel,
            site_cell,
            accepted_ports,
            port_spacing_days,
            land_search,
            water_search,
        ) {
            cluster.accepted = true;
            continue;
        }
        let p_local = cfg.tier_share
            * settlements::people_near(travel, site_cell, remaining, cfg.market_days, land_search);
        // Mode-changing cargo arrives by land and leaves by boat: 2x transshipment weight on
        // `2 * traffic` = `4 * traffic` on the unified effective-trade scale.
        let p_trade = cfg.trade_cfg.population(4.0 * cluster.traffic);
        // Step B only bypasses Step A spacing when trade itself contributes substantially, not
        // purely on unconsumed rural leftovers from a neighbouring city's market catchment.
        if p_trade >= cfg.min_population && p_local + p_trade >= cfg.min_population {
            let people =
                take_and_measure(travel, site_cell, remaining, cfg.market_days, land_search);
            accepted_ports.push(site_cell);
            travel.harbour[site_cell] = true;
            cluster.accepted = true;
            spawned.push(BottleneckSite {
                site: Site {
                    cell: site_cell,
                    kind: cluster.site_kind,
                    people,
                },
                origin: BottleneckOrigin::Port,
                trade_population: p_trade,
            });
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Kruskal-style maritime connectivity pass over exploratory links"
)]
fn accept_connectivity_ports(
    travel: &mut Travel<'_>,
    remaining: &mut [f64],
    city_count: usize,
    exploratory: &[ExploratoryLink],
    port_clusters: &mut [PortCluster],
    existing_ports: &[usize],
    accepted_ports: &mut Vec<usize>,
    port_spacing_days: f32,
    cfg: BottleneckConfig,
    spawned: &mut Vec<BottleneckSite>,
    land_search: &mut Search,
    water_search: &mut Search,
) {
    let mut links_clusters: Vec<Vec<usize>> = vec![Vec::new(); exploratory.len()];
    for (ci, cluster) in port_clusters.iter().enumerate() {
        for &li in &cluster.links {
            links_clusters[li].push(ci);
        }
    }
    for cluster in port_clusters.iter_mut().filter(|c| !c.accepted) {
        if too_close_port(
            travel,
            cluster.anchor,
            existing_ports,
            port_spacing_days,
            land_search,
            water_search,
        ) {
            cluster.accepted = true;
        }
    }
    let mut group: Vec<usize> = (0..city_count).collect();
    let mut link_order: Vec<usize> = (0..exploratory.len()).collect();
    link_order.sort_unstable_by(|&a, &b| {
        exploratory[b]
            .traffic
            .total_cmp(&exploratory[a].traffic)
            .then(a.cmp(&b))
    });
    for &li in &link_order {
        let link = &exploratory[li];
        let all_covered = !link.has_water
            || links_clusters[li]
                .iter()
                .all(|&ci| port_clusters[ci].accepted);
        if all_covered {
            let [ga, gb] = link.cities.map(|c| find_group(&mut group, c));
            if ga != gb {
                group[ga] = gb;
            }
        }
    }
    for &li in &link_order {
        let link = &exploratory[li];
        if !link.has_water {
            continue;
        }
        let [ga, gb] = link.cities.map(|c| find_group(&mut group, c));
        if ga == gb {
            continue;
        }
        let missing: Vec<usize> = links_clusters[li]
            .iter()
            .copied()
            .filter(|&ci| !port_clusters[ci].accepted)
            .collect();
        if missing.is_empty() {
            group[ga] = gb;
            continue;
        }
        if !missing
            .iter()
            .all(|&ci| port_clusters[ci].site_cell.is_some())
        {
            continue;
        }
        for ci in missing {
            let cluster = &mut port_clusters[ci];
            let Some(site_cell) = cluster.site_cell else {
                continue;
            };
            if !too_close_port(
                travel,
                site_cell,
                accepted_ports,
                port_spacing_days,
                land_search,
                water_search,
            ) {
                let people =
                    take_and_measure(travel, site_cell, remaining, cfg.market_days, land_search);
                accepted_ports.push(site_cell);
                travel.harbour[site_cell] = true;
                let p_trade = cfg.trade_cfg.population(4.0 * cluster.traffic);
                spawned.push(BottleneckSite {
                    site: Site {
                        cell: site_cell,
                        kind: cluster.site_kind,
                        people,
                    },
                    origin: BottleneckOrigin::Port,
                    trade_population: p_trade,
                });
            }
            cluster.accepted = true;
        }
        group[ga] = gb;
    }
}

fn accept_corridor_hubs(
    travel: &mut Travel<'_>,
    remaining: &mut [f64],
    corridor_clusters: Vec<CorridorCluster>,
    occupied: &mut Vec<usize>,
    cfg: BottleneckConfig,
    spawned: &mut Vec<BottleneckSite>,
    land_search: &mut Search,
) {
    for cluster in corridor_clusters {
        if too_close_land(
            travel,
            cluster.site_cell,
            occupied,
            cfg.spacing_days,
            cfg.closest_share,
            land_search,
        ) {
            continue;
        }
        let p_local = cfg.tier_share
            * settlements::people_near(
                travel,
                cluster.site_cell,
                remaining,
                cfg.market_days,
                land_search,
            );
        // Transit cargo arrives and leaves along land: 1x transit weight on `2 * traffic`.
        let p_trade = cfg.trade_cfg.population(2.0 * cluster.traffic);
        if p_trade >= 0.5 * cfg.min_population && p_local + p_trade >= cfg.min_population {
            let people = take_and_measure(
                travel,
                cluster.site_cell,
                remaining,
                cfg.market_days,
                land_search,
            );
            occupied.push(cluster.site_cell);
            travel.harbour[cluster.site_cell] = true;
            spawned.push(BottleneckSite {
                site: Site {
                    cell: cluster.site_cell,
                    kind: cluster.site_kind,
                    people,
                },
                origin: BottleneckOrigin::Corridor,
                trade_population: p_trade,
            });
        }
    }
}

fn take_and_measure(
    travel: &Travel<'_>,
    cell: usize,
    remaining: &mut [f64],
    market_days: f32,
    search: &mut Search,
) -> f64 {
    let people = settlements::people_near(travel, cell, remaining, market_days, search);
    settlements::take_people(travel, cell, remaining, market_days, search);
    people
}

fn collect_port_hits(
    travel: &Travel<'_>,
    exploratory: &[ExploratoryLink],
    existing_ports: &[usize],
) -> Vec<PortHit> {
    let mut is_existing_port = vec![false; travel.ground.grid.len()];
    for &c in existing_ports {
        is_existing_port[c] = true;
    }
    let mut hits = Vec::new();
    for (link_idx, link) in exploratory.iter().enumerate() {
        if !link.has_water {
            continue;
        }
        for pair in link.nodes.windows(2) {
            let (u, v) = (pair[0], pair[1]);
            let (au, av) = (travel.is_afloat(u), travel.is_afloat(v));
            if au == av {
                continue;
            }
            let land_cell = if au {
                travel.cell_of(v)
            } else {
                travel.cell_of(u)
            };
            if !is_existing_port[land_cell] {
                hits.push(PortHit {
                    cell: land_cell,
                    traffic: link.traffic,
                    link_idx,
                });
            }
        }
    }
    hits.sort_unstable_by(|a, b| {
        b.traffic
            .total_cmp(&a.traffic)
            .then(a.cell.cmp(&b.cell))
            .then(a.link_idx.cmp(&b.link_idx))
    });
    hits
}

#[expect(
    clippy::too_many_arguments,
    reason = "clusters port hits using land and water proximity and selects physical site"
)]
fn cluster_ports(
    travel: &mut Travel<'_>,
    hits: &[PortHit],
    cluster_days: f32,
    existing_ports: &[usize],
    is_closed: &(dyn Fn(usize) -> bool + Sync),
    scorer: &(dyn Fn(&Travel<'_>, usize) -> (SiteKind, f64) + Sync),
    is_port_cell: &(dyn Fn(&Travel<'_>, usize) -> bool + Sync),
    land_search: &mut Search,
    water_search: &mut Search,
) -> Vec<PortCluster> {
    let mut clusters: Vec<(usize, BTreeMap<usize, f64>)> = Vec::new();
    for hit in hits {
        let mut merged = false;
        for (anchor, by_link) in &mut clusters {
            if within_land_and_water(
                travel,
                *anchor,
                hit.cell,
                cluster_days,
                land_search,
                water_search,
            ) {
                by_link
                    .entry(hit.link_idx)
                    .and_modify(|t| *t = t.max(hit.traffic))
                    .or_insert(hit.traffic);
                merged = true;
                break;
            }
        }
        if !merged {
            let mut by_link = BTreeMap::new();
            by_link.insert(hit.link_idx, hit.traffic);
            clusters.push((hit.cell, by_link));
        }
    }

    let mut out: Vec<PortCluster> = clusters
        .into_iter()
        .map(|(anchor, by_link)| {
            let traffic: f64 = by_link.values().sum();
            let links: Vec<usize> = by_link.keys().copied().collect();
            let chosen = best_port_near(
                travel,
                anchor,
                cluster_days,
                existing_ports,
                is_closed,
                scorer,
                is_port_cell,
                land_search,
            );
            let (site_cell, site_kind, site_bonus) = match chosen {
                Some((c, k, b)) => (Some(c), k, b),
                None => (None, SiteKind::Coast, 0.0),
            };
            PortCluster {
                anchor,
                traffic,
                links,
                site_cell,
                site_kind,
                site_bonus,
                accepted: false,
            }
        })
        .collect();
    out.sort_unstable_by(|a, b| {
        b.traffic
            .total_cmp(&a.traffic)
            .then(b.site_bonus.total_cmp(&a.site_bonus))
            .then(a.anchor.cmp(&b.anchor))
    });
    out
}

#[expect(
    clippy::too_many_arguments,
    reason = "selects best open buildable port cell within cluster radius"
)]
fn best_port_near(
    travel: &Travel<'_>,
    anchor: usize,
    cluster_days: f32,
    existing_ports: &[usize],
    is_closed: &(dyn Fn(usize) -> bool + Sync),
    scorer: &(dyn Fn(&Travel<'_>, usize) -> (SiteKind, f64) + Sync),
    is_port_cell: &(dyn Fn(&Travel<'_>, usize) -> bool + Sync),
    search: &mut Search,
) -> Option<(usize, SiteKind, f64)> {
    search.run_with_mode(
        travel,
        [anchor],
        Direction::RoundTrip,
        TravelMode::LandOnly,
        cluster_days,
        |_| true,
    );
    let mut best: Option<(f64, usize, SiteKind)> = None;
    for &node in search.reached() {
        let cell = travel.cell_of(node as usize);
        if travel.ground.water[cell]
            || !travel.ground.buildable[cell]
            || is_closed(cell)
            || existing_ports.contains(&cell)
            || !is_port_cell(travel, cell)
        {
            continue;
        }
        let (kind, bonus) = scorer(travel, cell);
        let dist_penalty = 1.0 - 0.15 * f64::from(search.days(cell) / cluster_days.max(0.1));
        let score = bonus * dist_penalty;
        if best.is_none_or(|(b, c, _)| score > b || (score.to_bits() == b.to_bits() && cell < c)) {
            best = Some((score, cell, kind));
        }
    }
    best.map(|(score, cell, kind)| (cell, kind, score))
}

fn collect_corridor_hits(
    travel: &Travel<'_>,
    exploratory: &[ExploratoryLink],
    spacing_days: f32,
    is_closed: &(dyn Fn(usize) -> bool + Sync),
    scorer: &(dyn Fn(&Travel<'_>, usize) -> (SiteKind, f64) + Sync),
) -> Vec<CorridorHit> {
    let min_run_days = BARREN_CORRIDOR_FACTOR * spacing_days;
    let mut hits = Vec::new();
    let mut step_search = Search::new(travel);
    for (link_idx, link) in exploratory.iter().enumerate() {
        let mut run_start = 0;
        while run_start + 1 < link.nodes.len() {
            if travel.is_afloat(link.nodes[run_start]) {
                run_start += 1;
                continue;
            }
            let mut run_end = run_start;
            while run_end + 1 < link.nodes.len() && !travel.is_afloat(link.nodes[run_end + 1]) {
                run_end += 1;
            }
            if run_end > run_start {
                let run = &link.nodes[run_start..=run_end];
                let mut cum_days = Vec::with_capacity(run.len());
                cum_days.push(0.0_f32);
                for pair in run.windows(2) {
                    let (a, b) = (travel.cell_of(pair[0]), travel.cell_of(pair[1]));
                    let step = step_days_approx(travel, a, b, &mut step_search);
                    cum_days.push(*cum_days.last().unwrap_or(&0.0) + step);
                }
                let total_days = *cum_days.last().unwrap_or(&0.0);
                if total_days > min_run_days {
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "band count is a small positive integer"
                    )]
                    let n_bands = ((total_days / spacing_days).floor() as usize)
                        .saturating_sub(1)
                        .max(1);
                    for k in 1..=n_bands {
                        let target = total_days * (k as f32) / (n_bands as f32 + 1.0);
                        let mut best: Option<(f64, usize)> = None;
                        for (&node, &d) in run.iter().zip(&cum_days) {
                            if (d - target).abs() > CORRIDOR_BAND_HALF_DAYS.max(0.25 * spacing_days)
                            {
                                continue;
                            }
                            let cell = travel.cell_of(node);
                            if travel.ground.water[cell]
                                || !travel.ground.buildable[cell]
                                || is_closed(cell)
                            {
                                continue;
                            }
                            let (_, bonus) = scorer(travel, cell);
                            if best.is_none_or(|(b, c)| {
                                bonus > b || (bonus.to_bits() == b.to_bits() && cell < c)
                            }) {
                                best = Some((bonus, cell));
                            }
                        }
                        if let Some((_, cell)) = best {
                            hits.push(CorridorHit {
                                cell,
                                traffic: link.traffic,
                                link_idx,
                            });
                        }
                    }
                }
            }
            run_start = run_end + 1;
        }
    }
    hits.sort_unstable_by(|a, b| {
        b.traffic
            .total_cmp(&a.traffic)
            .then(a.cell.cmp(&b.cell))
            .then(a.link_idx.cmp(&b.link_idx))
    });
    hits
}

fn step_days_approx(travel: &Travel<'_>, a: usize, b: usize, _search: &mut Search) -> f32 {
    if a == b {
        return 0.0;
    }
    let mut found = None;
    travel.for_each_way_with_mode(a, Direction::RoundTrip, TravelMode::LandOnly, |to, days| {
        if to as usize == b {
            found = Some(days);
        }
    });
    found.unwrap_or_else(|| {
        to_f32(travel.ground.grid.distance_km(a, b)) / travel.land_km_per_day().max(1.0)
    })
}

fn cluster_corridors(
    travel: &Travel<'_>,
    hits: &[CorridorHit],
    cluster_days: f32,
    is_closed: &(dyn Fn(usize) -> bool + Sync),
    scorer: &(dyn Fn(&Travel<'_>, usize) -> (SiteKind, f64) + Sync),
    land_search: &mut Search,
) -> Vec<CorridorCluster> {
    let mut clusters: Vec<(usize, BTreeMap<usize, f64>)> = Vec::new();
    for hit in hits {
        let mut merged = false;
        for (anchor, by_link) in &mut clusters {
            if land_search.run_to_with_mode(
                travel,
                *anchor,
                hit.cell,
                Direction::RoundTrip,
                TravelMode::LandOnly,
                cluster_days,
            ) {
                by_link
                    .entry(hit.link_idx)
                    .and_modify(|t| *t = t.max(hit.traffic))
                    .or_insert(hit.traffic);
                merged = true;
                break;
            }
        }
        if !merged {
            let mut by_link = BTreeMap::new();
            by_link.insert(hit.link_idx, hit.traffic);
            clusters.push((hit.cell, by_link));
        }
    }
    let mut out: Vec<CorridorCluster> = clusters
        .into_iter()
        .filter_map(|(anchor, by_link)| {
            let traffic: f64 = by_link.values().sum();
            land_search.run_with_mode(
                travel,
                [anchor],
                Direction::RoundTrip,
                TravelMode::LandOnly,
                cluster_days,
                |_| true,
            );
            let mut best: Option<(f64, usize, SiteKind)> = None;
            for &node in land_search.reached() {
                let cell = travel.cell_of(node as usize);
                if travel.ground.water[cell] || !travel.ground.buildable[cell] || is_closed(cell) {
                    continue;
                }
                let (kind, bonus) = scorer(travel, cell);
                if best.is_none_or(|(b, c, _)| {
                    bonus > b || (bonus.to_bits() == b.to_bits() && cell < c)
                }) {
                    best = Some((bonus, cell, kind));
                }
            }
            let (_, site_cell, site_kind) = best?;
            Some(CorridorCluster {
                anchor,
                traffic,
                site_cell,
                site_kind,
            })
        })
        .collect();
    out.sort_unstable_by(|a, b| {
        b.traffic
            .total_cmp(&a.traffic)
            .then(a.anchor.cmp(&b.anchor))
    });
    out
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
    let grid = &travel.ground.grid;
    let max_km = f64::from(max_days * 120.0);
    if grid.distance_km(a, b) > max_km {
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

fn too_close_port(
    travel: &mut Travel<'_>,
    cell: usize,
    ports: &[usize],
    port_spacing_days: f32,
    land_search: &mut Search,
    water_search: &mut Search,
) -> bool {
    let max_km = f64::from(port_spacing_days * travel.land_km_per_day() * 1.6);
    for &p in ports {
        if travel.ground.grid.distance_km(cell, p) > max_km {
            continue;
        }
        if within_land_and_water(
            travel,
            cell,
            p,
            port_spacing_days,
            land_search,
            water_search,
        ) {
            return true;
        }
    }
    false
}

fn too_close_land(
    travel: &Travel<'_>,
    cell: usize,
    existing: &[usize],
    spacing_days: f32,
    closest_share: f64,
    land_search: &mut Search,
) -> bool {
    let max_km = f64::from(spacing_days * travel.land_km_per_day());
    let min_km = closest_share * max_km;
    for &e in existing {
        let km = travel.ground.grid.distance_km(cell, e);
        if km < min_km {
            return true;
        }
        if km < max_km
            && land_search.run_to_with_mode(
                travel,
                cell,
                e,
                Direction::RoundTrip,
                TravelMode::LandOnly,
                spacing_days,
            )
        {
            return true;
        }
    }
    false
}

const fn find_group(group: &mut [usize], mut x: usize) -> usize {
    while group[x] != x {
        group[x] = group[group[x]];
        x = group[x];
    }
    x
}

/// Checks whether a cell borders open water via a cardinal `StepKind::Side` step or lies on a
/// navigable river.
pub(super) fn is_port_cell(travel: &Travel<'_>, cell: usize) -> bool {
    if travel.is_navigable(cell) {
        return true;
    }
    let mut on_water = false;
    travel.ground.grid.for_each_step(cell, |step| {
        on_water |= step.kind == StepKind::Side && travel.ground.water[step.to as usize];
    });
    on_water
}
