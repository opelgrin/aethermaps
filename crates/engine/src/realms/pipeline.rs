//! Runs the stages of the political map in their order.

use std::collections::HashSet;
use std::time::Instant;

use crate::error::EngineError;
use crate::grid::to_f32;
use crate::math::cell_u32;

use super::bottlenecks::{self, BottleneckConfig, BottleneckOrigin};
use super::catchments::{
    city_links, common_borders, describe_catchments, province_links, sum_by_owner,
};
use super::decisions::{decide, fixed_seats};
use super::grid::TravelGrid;
use super::ground::Ground;
use super::provinces::{self, Division};
use super::routes::{self, Link, RouteConfig};
use super::settlements::{self, Site};
use super::travel::{NOBODY, Travel, TravelConfig};
use super::view::{Stages, finish_political_map};
use super::{
    CITY_SHARE, ClosedLand, PoliticalMap, Progress, RealmEdits, RealmIdCounters, RealmSettings,
    RealmTimings, RouteLevel, RouteWay, growth,
};

/// Finished share of the work after each stage. Placing cities takes most of the time at every
/// resolution.
const HABITABILITY_DONE: f64 = 0.1;
const SETTLEMENTS_DONE: f64 = 0.82;
const ROUTES_DONE: f64 = 0.88;
const PROVINCES_DONE: f64 = 0.95;

pub(super) struct RunMode<'a> {
    /// When `Some`, no city, province, or realm is added to the fixed ones, and only the cities
    /// with these IDs report `is_fixed = true`.
    pub(super) existing: Option<&'a HashSet<u32>>,
    /// Land without new cities.
    pub(super) closed: Option<&'a ClosedLand>,
    pub(super) id_floor: RealmIdCounters,
}

pub(super) fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1.0e3
}

fn scale_population(grid: &TravelGrid, density: &[f32], scale: f32) -> (Vec<f32>, Vec<f64>) {
    let scale = f64::from(scale);
    let density: Vec<f32> = density
        .iter()
        .map(|&d| to_f32(f64::from(d) * scale))
        .collect();
    let people: Vec<f64> = density
        .iter()
        .enumerate()
        .map(|(cell, &d)| f64::from(d) * grid.area_km2(cell))
        .collect();
    (density, people)
}

/// Cells of the fixed cities, each with one of its own.
fn fixed_cells(grid: &TravelGrid, edits: &RealmEdits) -> Result<Vec<usize>, EngineError> {
    let cells: Vec<usize> = edits
        .cities
        .iter()
        .map(|c| settlements::cell_at(grid, c.lat_deg, c.lon_deg))
        .collect();
    if cells.iter().collect::<HashSet<_>>().len() < cells.len() {
        return Err(EngineError::InvalidRealmEdit {
            detail: "another city stands there already".to_owned(),
        });
    }
    Ok(cells)
}

/// Runs all stages after habitability. `density` holds the `people/km²` of each cell.
pub(super) fn generate(
    ground: &Ground,
    density: &[f32],
    settings: &RealmSettings,
    edits: &RealmEdits,
    run: &RunMode<'_>,
    progress: Progress<'_>,
) -> Result<(PoliticalMap, RealmIdCounters), EngineError> {
    progress(HABITABILITY_DONE)?;
    let grid = &ground.grid;
    let (density, people) = scale_population(grid, density, settings.population);
    let mut travel = Travel::new(ground, TravelConfig::default());
    let mut timings = RealmTimings::default();

    let start = Instant::now();
    let fixed = fixed_cells(grid, edits)?;
    let (mut sites, origins) = if run.existing.is_some() {
        let sites = settlements::place_at(&travel, &people, &fixed);
        for site in &sites {
            travel.harbour[site.cell] = true;
        }
        (sites, Vec::new())
    } else {
        let closed = run.closed.map(|land| land.cells(grid));
        let is_closed = |cell: usize| closed.as_ref().is_some_and(|closed| closed[cell]);
        place_all_cities(&mut travel, &people, settings, &fixed, &is_closed, progress)?
    };
    timings.settlements_ms = elapsed_ms(start);
    progress(SETTLEMENTS_DONE)?;

    let start = Instant::now();
    let Network { ports, links, .. } =
        route_and_prune_cities(&mut travel, &people, &mut sites, &origins);
    let city_cells = cells_of(&sites);
    mark_main_roads(&mut travel, &links);
    timings.routes_ms = elapsed_ms(start);
    progress(ROUTES_DONE)?;

    let start = Instant::now();
    let city_owners = Division::new(&travel, &city_cells).owners(&travel, &city_cells);
    let catchments = describe_catchments(ground, &city_owners, &people, &sites, &links, &ports);
    let city_borders = common_borders(ground, &city_owners);
    let city_links = city_links(&links);
    let plan = provinces::form_provinces(
        &catchments,
        &city_borders,
        &city_links,
        &fixed_seats(edits),
        settings.seed,
    );
    let province_owners: Vec<u32> = city_owners
        .iter()
        .map(|&c| match c {
            NOBODY => NOBODY,
            city => cell_u32(plan.province_of_city[city as usize]),
        })
        .collect();
    timings.provinces_ms = elapsed_ms(start);
    progress(PROVINCES_DONE)?;

    let start = Instant::now();
    let prov_borders = common_borders(ground, &province_owners);
    let prov_links = province_links(&city_links, &plan.province_of_city);
    let mut decisions = decide(edits, &plan);
    decisions.keep_only_capitals = run.existing.is_some();
    let realms = growth::grow(
        &plan.territories,
        &prov_borders,
        &prov_links,
        settings,
        &decisions,
    );
    timings.realms_ms = elapsed_ms(start);

    let stages = Stages {
        ground,
        sites: &sites,
        links: &links,
        catchments: &catchments,
        plan: &plan,
        ports: &ports,
        realms: &realms,
        edits,
        seed: settings.seed,
        run,
    };
    finish_political_map(&stages, &density, &province_owners, city_cells, timings)
}

fn cells_of(sites: &[Site]) -> Vec<usize> {
    sites.iter().map(|s| s.cell).collect()
}

fn mark_main_roads(travel: &mut Travel<'_>, links: &[Link]) {
    for link in links {
        if link.way == RouteWay::Road && link.level == RouteLevel::Main {
            for pair in link.cells.windows(2) {
                travel.mark_main_road_step(pair[0], pair[1]);
            }
        }
    }
}

/// People of each city whom the land around it feeds.
fn local_population(travel: &Travel<'_>, cells: &[usize], people: &[f64]) -> Vec<f64> {
    let owners = Division::new(travel, cells).owners(travel, cells);
    let mut population = sum_by_owner(&owners, people, cells.len());
    for p in &mut population {
        *p *= CITY_SHARE;
    }
    population
}

fn find_ports(travel: &Travel<'_>, cells: &[usize]) -> Vec<bool> {
    let is_port = |&cell: &usize| bottlenecks::is_port_cell(travel, cell);
    cells.iter().map(is_port).collect()
}

/// New cities, and why Step B founded some of them, by their index.
type PlacedCities = (Vec<Site>, Vec<(usize, BottleneckOrigin)>);

/// Places cities where the land feeds them (Step A), then where trade needs them (Step B).
fn place_all_cities(
    travel: &mut Travel<'_>,
    people: &[f64],
    settings: &RealmSettings,
    fixed: &[usize],
    is_closed: &(dyn Fn(usize) -> bool + Sync),
    progress: Progress<'_>,
) -> Result<PlacedCities, EngineError> {
    let mut remaining = people.to_vec();
    let mut told =
        |share| progress(HABITABILITY_DONE + (SETTLEMENTS_DONE - HABITABILITY_DONE) * share);
    let mut sites = settlements::place(
        travel,
        &mut remaining,
        settings,
        fixed,
        is_closed,
        &mut told,
    )?;
    for site in &sites {
        travel.harbour[site.cell] = true;
    }
    if sites.is_empty() {
        return Ok((sites, Vec::new()));
    }
    let cells = cells_of(&sites);
    let exploratory = routes::exploratory_pass_with_config(
        travel,
        &cells,
        &local_population(travel, &cells, people),
        settings.city_spacing_days,
        RouteConfig::world(),
    );
    let spawned = bottlenecks::place_bottlenecks(
        travel,
        &mut remaining,
        &sites,
        &find_ports(travel, &cells),
        &exploratory,
        BottleneckConfig::world(settings.city_spacing_days),
        is_closed,
        &settlements::site_kind,
        &bottlenecks::is_port_cell,
    );
    let origins = (sites.len()..)
        .zip(&spawned)
        .map(|(i, s)| (i, s.origin))
        .collect();
    sites.extend(spawned.iter().map(|s| s.site));
    Ok((sites, origins))
}

/// Routes between cities, with what they depend on for each city.
struct Network {
    ports: Vec<bool>,
    local_population: Vec<f64>,
    links: Vec<Link>,
}

impl Network {
    fn new(travel: &Travel<'_>, sites: &[Site], people: &[f64]) -> Self {
        let cells = cells_of(sites);
        let ports = find_ports(travel, &cells);
        let (local_population, candidates) = rayon::join(
            || local_population(travel, &cells, people),
            || routes::find_candidates(travel, &cells, &ports),
        );
        let links = routes::connect(travel, &cells, candidates, &local_population);
        Self {
            ports,
            local_population,
            links,
        }
    }
}

/// Connects all cities, and removes those from Step B (`origins`) that neither kept the role they
/// were founded for nor can live off their land.
fn route_and_prune_cities(
    travel: &mut Travel<'_>,
    people: &[f64],
    sites: &mut Vec<Site>,
    origins: &[(usize, BottleneckOrigin)],
) -> Network {
    let least_population = CITY_SHARE * settlements::FEWEST_PEOPLE;
    let network = Network::new(travel, sites, people);
    let mut routes_of = vec![(0_usize, false); sites.len()];
    for link in &network.links {
        for &city in &link.cities {
            let (count, has_boat) = &mut routes_of[city];
            *count += 1;
            *has_boat |= link.way == RouteWay::Boat;
        }
    }
    let dropped: HashSet<usize> = origins
        .iter()
        .filter(|&&(city, origin)| {
            let (count, has_boat) = routes_of[city];
            let keeps_role = match origin {
                BottleneckOrigin::Port => has_boat,
                BottleneckOrigin::Corridor => count >= 2,
            };
            !keeps_role && network.local_population[city] < least_population
        })
        .map(|&(city, _)| sites[city].cell)
        .collect();
    if dropped.is_empty() {
        return network;
    }
    for &cell in &dropped {
        travel.harbour[cell] = false;
    }
    sites.retain(|site| !dropped.contains(&site.cell));
    Network::new(travel, sites, people)
}
