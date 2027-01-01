//! Ways between neighbouring places where boats can land anywhere, which show where ports and hubs
//! are missing.

use rayon::prelude::*;

use super::super::travel::{Direction, NOBODY, Search, Travel, TravelMode};
use super::legs::{fastest_meetings, for_each_with_search, joined_ways, keep_faster, retrace};
use super::select::drop_quiet;
use super::trade::busy_traffic;
use super::{Edge, Leg, RouteConfig};

/// Land links longer than this multiple of the city spacing are traced again.
const LONG_LAND_FACTOR: f32 = 1.5;

/// An exploratory mixed-mode link used to discover port and barren-corridor bottlenecks.
#[derive(Debug, Clone)]
pub(in crate::realms) struct ExploratoryLink {
    pub(in crate::realms) cities: [usize; 2],
    /// Full travel-node path (land cells + river boat nodes) from `cities[0]` to `cities[1]`.
    pub(in crate::realms) nodes: Vec<usize>,
    pub(in crate::realms) days: f64,
    pub(in crate::realms) traffic: f64,
    pub(in crate::realms) has_water: bool,
    pub(in crate::realms) land_share: f64,
}

impl Leg for ExploratoryLink {
    fn edge(&self) -> Edge {
        (self.cities, self.days)
    }

    fn traffic(&self) -> f64 {
        self.traffic
    }
}

/// Runs the exploratory mixed-mode trade pass (allowing free landing on unbuilt shores) used to
/// locate port and barren-corridor bottlenecks before Step B placement.
pub(in crate::realms) fn exploratory_pass_with_config(
    travel: &Travel<'_>,
    city_cells: &[usize],
    population: &[f64],
    spacing_days: f32,
    cfg: RouteConfig,
) -> Vec<ExploratoryLink> {
    let mut links = neighbor_links(travel, city_cells, cfg.trade_days);
    if links.is_empty() {
        return links;
    }
    let edges = links.iter().map(Leg::edge).collect();
    let land_share: Vec<f64> = links.iter().map(|l| l.land_share).collect();
    let traffic = busy_traffic(edges, &land_share, &[], population, cfg);
    for (link, t) in links.iter_mut().zip(traffic) {
        link.traffic = t;
    }
    drop_quiet(&mut links, &[], population.len(), None);

    // Tighten only mixed or long land links to stay within the performance budget.
    let long_land_days = f64::from(LONG_LAND_FACTOR * spacing_days);
    for_each_with_search(travel, &mut links, |link, search| {
        if !link.has_water && link.days <= long_land_days {
            return;
        }
        let ends = link.cities.map(|c| city_cells[c]);
        if let Some((nodes, days)) = retrace(travel, ends, link.days, TravelMode::Mixed, search) {
            (link.has_water, link.land_share) = summarize_nodes(travel, &nodes);
            link.nodes = nodes;
            link.days = days;
        }
    });
    links
}

fn neighbor_links(
    travel: &Travel<'_>,
    city_cells: &[usize],
    trade_days: f32,
) -> Vec<ExploratoryLink> {
    let mut search = Search::new(travel);
    let starts = city_cells.iter().copied();
    search.run(travel, starts, Direction::RoundTrip, trade_days, |_| true);
    let city_of = search.nearest_city(city_cells);
    let meetings = fastest_meetings(&search, |node, best| {
        let from = node as usize;
        travel.for_each_way(from, Direction::RoundTrip, |to, days| {
            let (a, b) = (city_of[from], city_of[to as usize]);
            if b == NOBODY || a >= b {
                return;
            }
            let total = search.days(from) + days + search.days(to as usize);
            if total <= trade_days {
                keep_faster(best, (a, b), (total, node, to));
            }
        });
    });
    meetings
        .into_par_iter()
        .map(|((a, b), meeting)| {
            let nodes = joined_ways(&search, meeting);
            let (has_water, land_share) = summarize_nodes(travel, &nodes);
            ExploratoryLink {
                cities: [a as usize, b as usize],
                nodes,
                days: f64::from(meeting.0),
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
