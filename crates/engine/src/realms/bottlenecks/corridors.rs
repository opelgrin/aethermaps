//! Hubs along stretches of land without cities, such as oases and mountain passes.

use std::collections::HashMap;

use crate::grid::to_f32;

use super::super::SiteKind;
use super::super::routes::ExploratoryLink;
use super::super::settlements::Site;
use super::super::travel::{Direction, Travel, TravelMode};
use super::{BottleneckOrigin, Founding, Hit, cluster_hits, is_better, sort_hits};

/// Barren land stretches longer than this multiple of `spacing_days` get intermediate waystations.
const BARREN_CORRIDOR_FACTOR: f32 = 1.5;
/// Half-width around each corridor divider searched for an oasis/pass/river site: at least this
/// many `days`, and at least this share of `spacing_days`.
const CORRIDOR_BAND_HALF_DAYS: f32 = 0.35;
const CORRIDOR_BAND_SPACING_SHARE: f32 = 0.25;
/// Share of the smallest viable population that trade alone must sustain at a hub.
const LEAST_TRADE_SHARE: f64 = 0.5;

struct CorridorCluster {
    anchor: usize,
    traffic: f64,
    site_cell: usize,
    site_kind: SiteKind,
}

impl Founding<'_, '_> {
    /// Founds hubs that transit trade sustains, away from `existing` sites and new ports.
    pub(super) fn found_corridor_hubs(
        &mut self,
        exploratory: &[ExploratoryLink],
        existing: &[Site],
    ) {
        let hits = self.corridor_hits(exploratory);
        let clusters = self.cluster_corridors(&hits);
        let founded = self.spawned.iter().map(|s| &s.site);
        let mut occupied: Vec<usize> = existing.iter().chain(founded).map(|s| s.cell).collect();
        let least = self.cfg.min_population;
        for cluster in clusters {
            let cell = cluster.site_cell;
            if self.is_near_city(cell, &occupied) {
                continue;
            }
            let people = self.people_near(cell);
            let p_local = self.cfg.tier_share * people;
            // Transit cargo arrives and leaves along land.
            let p_trade = self
                .cfg
                .trade_cfg
                .city_population(2.0 * cluster.traffic, 0.0, true);
            if p_trade >= LEAST_TRADE_SHARE * least && p_local + p_trade >= least {
                let site = Site {
                    cell,
                    kind: cluster.site_kind,
                    people,
                };
                self.found(site, BottleneckOrigin::Corridor, p_trade);
                occupied.push(cell);
            }
        }
    }

    /// The best places near evenly spaced points of every long stretch of land.
    fn corridor_hits(&self, exploratory: &[ExploratoryLink]) -> Vec<Hit> {
        let spacing_days = self.cfg.spacing_days;
        let mut hits = Vec::new();
        for (link_idx, link) in exploratory.iter().enumerate() {
            let runs = link.nodes.split(|&node| self.travel.is_afloat(node));
            for run in runs.filter(|run| run.len() > 1) {
                let days = days_along(self.travel, run);
                let total_days = *days.last().unwrap_or(&0.0);
                if total_days <= BARREN_CORRIDOR_FACTOR * spacing_days {
                    continue;
                }
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "band count is a small positive integer"
                )]
                let bands = ((total_days / spacing_days).floor() as usize)
                    .saturating_sub(1)
                    .max(1);
                hits.extend((1..=bands).filter_map(|k| {
                    let target_days = total_days * (k as f32) / (bands as f32 + 1.0);
                    Some(Hit {
                        cell: self.best_in_band(run, &days, target_days)?,
                        traffic: link.traffic,
                        link_idx,
                    })
                }));
            }
        }
        sort_hits(&mut hits);
        hits
    }

    /// The best open cell of `run` that is about `target_days` from its start.
    fn best_in_band(&self, run: &[usize], days: &[f32], target_days: f32) -> Option<usize> {
        let half_days =
            CORRIDOR_BAND_HALF_DAYS.max(CORRIDOR_BAND_SPACING_SHARE * self.cfg.spacing_days);
        let mut best: Option<(f64, usize)> = None;
        for (&node, &d) in run.iter().zip(days) {
            let cell = self.travel.cell_of(node);
            if (d - target_days).abs() > half_days || !self.is_open(cell) {
                continue;
            }
            let (_, bonus) = (self.hooks.scorer)(self.travel, cell);
            if best.is_none_or(|top| is_better((bonus, cell), top)) {
                best = Some((bonus, cell));
            }
        }
        best.map(|(_, cell)| cell)
    }

    fn cluster_corridors(&mut self, hits: &[Hit]) -> Vec<CorridorCluster> {
        let cluster_days = self.cfg.cluster_days();
        // First cluster whose anchor is near each cell.
        let mut cluster_at: HashMap<usize, usize> = HashMap::new();
        let mut out: Vec<CorridorCluster> = cluster_hits(hits, |anchors, cell| {
            let found = cluster_at.get(&cell).copied();
            if found.is_none() {
                self.search_land(cell, cluster_days);
                for &node in self.land_search.reached() {
                    cluster_at.entry(node as usize).or_insert(anchors.len());
                }
            }
            found
        })
        .into_iter()
        .filter_map(|cluster| {
            let (site_cell, site_kind, _) =
                self.best_site_near(cluster.anchor, cluster_days, |_, _| true, |bonus, _| bonus)?;
            Some(CorridorCluster {
                anchor: cluster.anchor,
                traffic: cluster.traffic,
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
}

/// Days on foot from the start of `run` to each of its nodes.
fn days_along(travel: &Travel<'_>, run: &[usize]) -> Vec<f32> {
    let mut total = 0.0_f32;
    let steps = run.windows(2).map(|pair| {
        total += step_days(travel, travel.cell_of(pair[0]), travel.cell_of(pair[1]));
        total
    });
    std::iter::once(0.0).chain(steps).collect()
}

/// Days on foot between neighbouring cells, as the crow flies where no step joins them.
fn step_days(travel: &Travel<'_>, a: usize, b: usize) -> f32 {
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
