//! What the land around each city holds, and what joins it to its neighbours.

use std::collections::BTreeMap;

use super::grid::StepKind;
use super::ground::Ground;
use super::neighbors::{Borders, Link};
use super::provinces::Catchment;
use super::routes;
use super::settlements::Site;
use super::travel::NOBODY;
use super::{CITY_SHARE, SiteKind};

/// Sum of the values of all cells that each owner has.
pub(super) fn sum_by_owner(owners: &[u32], values: &[f64], count: usize) -> Vec<f64> {
    let mut sums = vec![0.0; count];
    for (&owner, &value) in owners.iter().zip(values) {
        if owner != NOBODY {
            sums[owner as usize] += value;
        }
    }
    sums
}

/// What each city rules, and how many people its land and its trade feed.
pub(super) fn describe_catchments(
    ground: &Ground,
    owners: &[u32],
    people: &[f64],
    sites: &[Site],
    links: &[routes::Link],
    ports: &[bool],
) -> Vec<Catchment> {
    let land_km2: Vec<f64> = (0..ground.grid.len())
        .map(|c| {
            if ground.water[c] {
                0.0
            } else {
                ground.grid.area_km2(c)
            }
        })
        .collect();
    let population = sum_by_owner(owners, people, sites.len());
    let area_km2 = sum_by_owner(owners, &land_km2, sites.len());
    let mut frontier = vec![false; sites.len()];
    for cell in (0..owners.len()).filter(|&c| owners[c] != NOBODY && !ground.water[c]) {
        let owner = owners[cell] as usize;
        if frontier[owner] {
            continue;
        }
        ground.grid.for_each_step(cell, |step| {
            let to = step.to as usize;
            if step.kind == StepKind::Side && !ground.water[to] && owners[to] == NOBODY {
                frontier[owner] = true;
            }
        });
    }
    let kinds: Vec<SiteKind> = sites.iter().map(|s| s.kind).collect();
    let trade_pop =
        routes::trade_populations(links, &kinds, ports, |_| routes::TradeConfig::default());
    sites
        .iter()
        .enumerate()
        .map(|(i, site)| {
            let p_local = population[i] * CITY_SHARE;
            let p_trade = trade_pop[i];
            Catchment {
                unit: ground.grid.unit(site.cell),
                city_population: p_local + p_trade,
                trade_population: p_trade,
                // Province population = rural outside cities + sum(P_local + P_trade),
                // guaranteeing `sum(city.population) <= province.population` even for barren ports.
                population: population[i] + p_trade,
                area_km2: area_km2[i],
                frontier: frontier[i],
            }
        })
        .collect()
}

/// Every route between cities as a link between what they rule.
pub(super) fn city_links(routes: &[routes::Link]) -> Vec<Link> {
    routes
        .iter()
        .map(|route| Link {
            ends: route.cities,
            days: route.days,
            traffic: route.traffic,
            is_sea: route.has_open_water(),
        })
        .collect()
}

/// Joins links between cities into links between their provinces.
pub(super) fn province_links(links: &[Link], province_of_city: &[usize]) -> Vec<Link> {
    let mut by_pair: BTreeMap<[usize; 2], Link> = BTreeMap::new();
    for link in links {
        let mut ends = link.ends.map(|c| province_of_city[c]);
        ends.sort_unstable();
        if ends[0] == ends[1] {
            continue;
        }
        by_pair
            .entry(ends)
            .and_modify(|slot| {
                slot.days = slot.days.min(link.days);
                slot.traffic += link.traffic;
                slot.is_sea |= link.is_sea;
            })
            .or_insert(Link { ends, ..*link });
    }
    by_pair.into_values().collect()
}

/// Length of the common land border of all neighbouring territories (`km`).
pub(super) fn common_borders(ground: &Ground, owners: &[u32]) -> Borders {
    let mut borders = Borders::new();
    for cell in (0..owners.len()).filter(|&c| owners[c] != NOBODY && !ground.water[c]) {
        ground.grid.for_each_step(cell, |step| {
            let to = step.to as usize;
            let (a, b) = (owners[cell], owners[to]);
            if step.kind == StepKind::Side && !ground.water[to] && b != NOBODY && a < b {
                let side_km = ground.grid.area_km2(cell) / f64::from(step.km);
                *borders.entry((a, b)).or_default() += side_km;
            }
        });
    }
    borders
}
