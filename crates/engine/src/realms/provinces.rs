//! Gives each piece of land to the city that is quickest to reach, then merges neighbouring city
//! catchments into administrative provinces around provincial seats.

use std::collections::BTreeMap;

use crate::d8::FloodQueue;
use crate::grid::to_f32;
use crate::math::cell_u32;
use crate::noise::SphericalNoise;

use super::grid::great_circle_km;
use super::growth::{Borders, Territory};
use super::pockets::Claims;
use super::routes::Link;
use super::travel::{Direction, NOBODY, Search, Travel};

/// Farthest that a city rules (`days`).
const REACH_DAYS: f32 = 20.0;
/// Distance to which provinces reach out to sea (`km`), so that borders still meet the coast after
/// the sea level changes.
const OFFSHORE_KM: f32 = 60.0;

/// Travel time (`days`) on the city graph that provincial seats try to keep apart.
const SEAT_SPACING_DAYS: f64 = 14.0;
/// Minimum great-circle distance (`km`) between non-fixed provincial seats.
const MIN_SEAT_KM: f64 = 240.0;
/// Longest travel time (`days`) from a provincial seat to an absorbed city catchment.
const MAX_PROVINCE_RADIUS_DAYS: f64 = 14.0;
/// Longest sea crossing (`days`) that a single province may span between islands.
const MAX_PROVINCE_SEA_DAYS: f64 = 4.0;
/// Maximum area (`km²`) of a multi-city merged province.
const MAX_PROVINCE_AREA_KM2: f64 = 340_000.0;
/// Maximum cities inside one merged province.
const MAX_CITIES_PER_PROVINCE: usize = 6;
/// Speed (`km/day`) across catchment borders without a direct route (ridges/barriers).
const BARRIER_KM_PER_DAY: f64 = 10.0;
/// Largest share of the last leg that strong trade and a long shared border save.
const TRADE_BONUS: f64 = 0.3;
const COMPACT_BONUS: f64 = 0.35;
/// Mild random variation in provincial seat choice across seeds.
const SEAT_CHANCE: f64 = 0.15;
const SEAT_SALT: u64 = 0x7072_6f76;

/// The nearest city of every node, with the ways that lead there.
pub(super) struct Division {
    pub(super) search: Search,
    /// Index of the nearest city of each node, or [`NOBODY`].
    pub(super) city_of: Vec<u32>,
}

impl Division {
    pub(super) fn new(travel: &Travel<'_>, city_cells: &[usize]) -> Self {
        let mut search = Search::new(travel);
        let starts = city_cells.iter().copied();
        search.run(travel, starts, Direction::RoundTrip, REACH_DAYS, |_| true);
        let mut city_at = vec![NOBODY; travel.ground.grid.len()];
        for (i, &cell) in city_cells.iter().enumerate() {
            city_at[cell] = cell_u32(i);
        }
        let mut city_of = search.origins();
        for city in city_of.iter_mut().filter(|c| **c != NOBODY) {
            *city = city_at[*city as usize];
        }
        Self { search, city_of }
    }

    /// Index of the city that rules each cell, or [`NOBODY`].
    pub(super) fn owners(&self, travel: &Travel<'_>, city_cells: &[usize]) -> Vec<u32> {
        let ground = travel.ground;
        let cells = ground.grid.len();
        let mut claims = Claims {
            city_of: self.city_of[..cells].to_vec(),
            days: (0..cells).map(|c| self.search.days(c)).collect(),
        };
        claims.close_gaps(travel);
        claims.join_detached_land(travel, city_cells);
        claims.with_waters(ground, OFFSHORE_KM)
    }
}

/// Local hinterland of a single city before catchments are merged into provinces.
#[derive(Debug, Clone)]
pub(super) struct Catchment {
    pub(super) unit: [f64; 3],
    pub(super) city_population: f64,
    pub(super) trade_population: f64,
    pub(super) population: f64,
    pub(super) area_km2: f64,
    /// Whether this catchment borders unprovinced wilderness land.
    pub(super) frontier: bool,
}

/// Provinces formed by merging city catchments around provincial seats.
pub(super) struct ProvincePlan {
    /// City index of each province's capital (seat).
    pub(super) capitals: Vec<usize>,
    /// Province index of each city (`0..capitals.len()`).
    pub(super) province_of_city: Vec<usize>,
    /// Aggregated province territories for realm growth.
    pub(super) territories: Vec<Territory>,
}

/// What the user decided about provinces, by index of city.
#[derive(Debug, Clone, Default)]
pub(super) struct FixedSeats {
    /// Cities that anchor the first provinces, in this order.
    pub(super) seats: Vec<usize>,
    /// Cities that belong to the province of one of these seats.
    pub(super) members: Vec<(usize, usize)>,
    /// Seats whose provinces take no other cities than their members.
    pub(super) closed: Vec<usize>,
}

#[derive(Clone, Copy)]
struct CatchmentNeighbor {
    city: usize,
    border_km: f64,
    days: f64,
    trade: f64,
}

/// Selects provincial seats and absorbs neighbouring city catchments into provinces.
///
/// The seats and members in `fixed` come first and ignore every limit. Every remaining city either joins a nearby provincial seat within [`MAX_PROVINCE_RADIUS_DAYS`] or becomes a
/// single-city province of its own.
pub(super) fn form_provinces(
    catchments: &[Catchment],
    borders: &Borders,
    links: &[Link],
    fixed: &FixedSeats,
    seed: u64,
) -> ProvincePlan {
    let neighbors = catchment_neighbors(catchments, borders, links);
    let mut capitals = choose_seats(catchments, &neighbors, fixed, seed);
    let mut province_of_city = vec![usize::MAX; catchments.len()];
    let mut days = vec![0.0_f64; catchments.len()];
    let mut prov_area = vec![0.0_f64; capitals.len()];
    let mut prov_cities = vec![0_usize; capitals.len()];
    for (p, &seat) in capitals.iter().enumerate() {
        province_of_city[seat] = p;
        prov_area[p] = catchments[seat].area_km2;
        prov_cities[p] = 1;
    }
    for &(city, seat) in &fixed.members {
        let prov = province_of_city[seat];
        if province_of_city[city] == usize::MAX && prov != usize::MAX {
            let km = great_circle_km(catchments[seat].unit, catchments[city].unit);
            province_of_city[city] = prov;
            days[city] = km / BARRIER_KM_PER_DAY;
            prov_area[prov] += catchments[city].area_km2;
            prov_cities[prov] += 1;
        }
    }
    for &seat in &fixed.closed {
        prov_cities[province_of_city[seat]] = MAX_CITIES_PER_PROVINCE;
    }

    while let Some((city, prov, way_days)) = best_absorption(
        catchments,
        &neighbors,
        &province_of_city,
        &days,
        &prov_area,
        &prov_cities,
    ) {
        province_of_city[city] = prov;
        days[city] = way_days;
        prov_area[prov] += catchments[city].area_km2;
        prov_cities[prov] += 1;
    }

    // Any city too isolated or large to absorb becomes its own 1-city province.
    let mut remaining: Vec<usize> = (0..catchments.len())
        .filter(|&c| province_of_city[c] == usize::MAX)
        .collect();
    remaining.sort_unstable_by(|&a, &b| {
        catchments[b]
            .city_population
            .total_cmp(&catchments[a].city_population)
            .then(a.cmp(&b))
    });
    for city in remaining {
        let p = capitals.len();
        capitals.push(city);
        province_of_city[city] = p;
    }

    let territories = aggregate_territories(catchments, &capitals, &province_of_city);
    ProvincePlan {
        capitals,
        province_of_city,
        territories,
    }
}

/// Builds adjacency between neighbouring city catchments (land borders and short sea straits).
fn catchment_neighbors(
    catchments: &[Catchment],
    borders: &Borders,
    links: &[Link],
) -> Vec<Vec<CatchmentNeighbor>> {
    let mut traffic: Vec<f64> = links.iter().map(|l| l.traffic).collect();
    traffic.sort_unstable_by(f64::total_cmp);
    let typical = traffic.get(traffic.len() / 2).copied().unwrap_or(1.0);
    let mut joined: BTreeMap<(usize, usize), (f64, f64, f64)> = BTreeMap::new();
    for (&(a, b), &km) in borders {
        let (a, b) = (a as usize, b as usize);
        let apart_km = great_circle_km(catchments[a].unit, catchments[b].unit);
        joined.insert((a, b), (km, apart_km / BARRIER_KM_PER_DAY, 0.0));
    }
    for link in links {
        let trade = link.traffic / (link.traffic + typical.max(f64::MIN_POSITIVE));
        let pair = (link.cities[0], link.cities[1]);
        if link.has_open_water() {
            if link.days > MAX_PROVINCE_SEA_DAYS {
                continue;
            }
            let slot = joined.entry(pair).or_insert((0.0, link.days, trade));
            slot.1 = slot.1.min(link.days);
            slot.2 = slot.2.max(trade);
        } else if let Some(slot) = joined.get_mut(&pair) {
            slot.1 = slot.1.min(link.days);
            slot.2 = slot.2.max(trade);
        }
    }
    let mut near: Vec<Vec<CatchmentNeighbor>> = vec![Vec::new(); catchments.len()];
    for ((a, b), (border_km, days, trade)) in joined {
        for (from, to) in [(a, b), (b, a)] {
            near[from].push(CatchmentNeighbor {
                city: to,
                border_km,
                days,
                trade,
            });
        }
    }
    near
}

/// Picks well-spaced provincial seats, largest cities first after user-fixed seats.
fn choose_seats(
    catchments: &[Catchment],
    neighbors: &[Vec<CatchmentNeighbor>],
    fixed: &FixedSeats,
    seed: u64,
) -> Vec<usize> {
    let mut seats = Vec::new();
    let mut is_seat = vec![false; catchments.len()];
    for &city in &fixed.seats {
        if city < catchments.len() && !std::mem::replace(&mut is_seat[city], true) {
            seats.push(city);
        }
    }
    let mut dist = vec![f64::INFINITY; catchments.len()];
    for &seat in &seats {
        relax_seat_distances(seat, neighbors, &mut dist);
    }
    let chance = SphericalNoise::new(seed ^ SEAT_SALT);
    let worth: Vec<f64> = catchments
        .iter()
        .map(|c| {
            let luck = chance.sample_3d(9.0 * c.unit[0], 9.0 * c.unit[1], 9.0 * c.unit[2]);
            c.city_population * (SEAT_CHANCE * 2.0 * luck).exp()
        })
        .collect();
    let mut is_taken = is_seat;
    for &(city, _) in &fixed.members {
        is_taken[city] = true;
    }
    let mut order: Vec<usize> = (0..catchments.len()).filter(|&c| !is_taken[c]).collect();
    order.sort_unstable_by(|&a, &b| worth[b].total_cmp(&worth[a]).then(a.cmp(&b)));
    for city in order {
        if dist[city] < SEAT_SPACING_DAYS {
            continue;
        }
        let unit = catchments[city].unit;
        let apart = seats
            .iter()
            .all(|&s| great_circle_km(catchments[s].unit, unit) >= MIN_SEAT_KM);
        if apart {
            seats.push(city);
            relax_seat_distances(city, neighbors, &mut dist);
        }
    }
    seats
}

/// Updates shortest city-graph distances from any chosen seat up to [`SEAT_SPACING_DAYS`].
fn relax_seat_distances(seat: usize, neighbors: &[Vec<CatchmentNeighbor>], dist: &mut [f64]) {
    let mut queue = FloodQueue::default();
    dist[seat] = 0.0;
    queue.push(0.0, cell_u32(seat));
    while let Some((d, node)) = queue.pop() {
        let city = node as usize;
        let d = f64::from(d);
        if d > dist[city] {
            continue;
        }
        for n in &neighbors[city] {
            let next = d + n.days;
            if next < SEAT_SPACING_DAYS && next < dist[n.city] {
                dist[n.city] = next;
                queue.push(to_f32(next), cell_u32(n.city));
            }
        }
    }
}

/// Finds the un-owned catchment easiest to absorb into an adjacent province within limits.
fn best_absorption(
    catchments: &[Catchment],
    neighbors: &[Vec<CatchmentNeighbor>],
    province_of_city: &[usize],
    days: &[f64],
    prov_area: &[f64],
    prov_cities: &[usize],
) -> Option<(usize, usize, f64)> {
    let mut best: Option<(f64, usize, usize)> = None;
    for (city, near) in neighbors.iter().enumerate() {
        if province_of_city[city] != usize::MAX {
            continue;
        }
        let around_km: f64 = near.iter().map(|n| n.border_km).sum();
        let mut common_km: BTreeMap<usize, f64> = BTreeMap::new();
        for n in near
            .iter()
            .filter(|n| province_of_city[n.city] != usize::MAX)
        {
            *common_km.entry(province_of_city[n.city]).or_default() += n.border_km;
        }
        for n in near
            .iter()
            .filter(|n| province_of_city[n.city] != usize::MAX)
        {
            let prov = province_of_city[n.city];
            if prov_cities[prov] >= MAX_CITIES_PER_PROVINCE
                || prov_area[prov] + catchments[city].area_km2 > MAX_PROVINCE_AREA_KM2
            {
                continue;
            }
            let compact = common_km[&prov] / around_km.max(1.0);
            let step = n.days * (1.0 - TRADE_BONUS * n.trade) * (1.0 - COMPACT_BONUS * compact);
            let way = days[n.city] + step;
            if way <= MAX_PROVINCE_RADIUS_DAYS
                && best.as_ref().is_none_or(|&(least, _, _)| way < least)
            {
                best = Some((way, city, prov));
            }
        }
    }
    best.map(|(way, city, prov)| (city, prov, way))
}

fn aggregate_territories(
    catchments: &[Catchment],
    capitals: &[usize],
    province_of_city: &[usize],
) -> Vec<Territory> {
    let mut territories: Vec<Territory> = capitals
        .iter()
        .map(|&seat| Territory {
            unit: catchments[seat].unit,
            city_population: 0.0,
            population: 0.0,
            area_km2: 0.0,
            frontier: false,
        })
        .collect();
    for (city, catchment) in catchments.iter().enumerate() {
        let t = &mut territories[province_of_city[city]];
        t.city_population += catchment.city_population;
        t.population += catchment.population;
        t.area_km2 += catchment.area_km2;
        t.frontier |= catchment.frontier;
    }
    territories
}
