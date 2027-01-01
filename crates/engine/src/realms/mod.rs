//! Cities, routes, provinces, and realms where the simulated world makes them plausible.
//!
//! The setting is pre-industrial: people live off the land around them, and goods move by foot,
//! cart, and boat. Everything follows from the finished simulation, the settings, and what the user
//! fixed. See `docs/design/settlements-and-realms.md`.
//!
//! - `grid`, `ground`: cells, the steps between them, and what travellers find there
//! - `travel`: one model of travel time in days, which all later stages share
//! - `habitability`: how many people the land feeds
//! - `settlements`, `routes`, `provinces`, `growth`: the stages of the political map, in this order
//! - `borders`, `rivers`: the lines between provinces, and the rivers that some of them follow
//! - `names`, `colors`: what the finished map calls its cities and lands, and how it paints them
//! - `fixed`, `edit`: what the user fixed, and the changes that they make to a finished map
//! - `archive`, `display`: how the map is saved, and how it reaches the editor

mod archive;
mod borders;
#[cfg(test)]
mod bottleneck_tests;
mod bottlenecks;
mod colors;
mod display;
mod edit;
mod fixed;
mod grid;
mod ground;
mod growth;
mod habitability;
mod hash;
mod names;
mod pockets;
mod provinces;
mod rivers;
mod routes;
mod settlements;
mod stretches;
#[cfg(test)]
mod tests;
mod travel;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::climate::SimClimate;
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::hydrology::HydrologyMaps;
use crate::math::cell_u32;
use crate::params::{BoundedParam, PlanetParams};

use grid::StepKind;
use ground::{Ground, GroundRasters, yearly_ice_share};
use growth::{Borders, Decisions, OverlordRule, ProvinceLink, Realms};
use habitability::LandClimate;
use names::{Named, Namer};
use provinces::{Catchment, Division, FixedSeats, ProvincePlan};
use routes::Link;
use settlements::Site;
use travel::{NOBODY, Travel};

pub use archive::{
    BorderRecord, MAX_REALM_LINE_BYTES, REALMS_SCHEMA_VERSION, RealmsIndex, RouteRecord,
    SavedRealms,
};
pub use borders::{Border, ProvinceFinder, ProvinceRow};
pub use display::NameAnchor;
pub use edit::{MAX_NAME_CHARS, RealmEdit};
pub(crate) use fixed::ClosedLand;
pub use fixed::{FixedCity, FixedProvince, FixedRealm, OverlordChoice, RealmEdits};
pub use hash::realms_input_hash;
pub use travel::TravelConfig;

/// Share of the people of a catchment who live in its city, before trade makes it grow.
const CITY_SHARE: f64 = 0.1;
/// Most realms that the user can ask for.
pub const MAX_REALMS: u32 = 500;
/// Finished share of the work after each stage. Placing cities takes most of the time at every
/// resolution.
const HABITABILITY_DONE: f64 = 0.1;
const SETTLEMENTS_DONE: f64 = 0.82;
const ROUTES_DONE: f64 = 0.88;
const PROVINCES_DONE: f64 = 0.95;
/// Marks raster cells that belong to no province.
pub const NO_PROVINCE: u16 = u16::MAX;

/// Receives the finished share of the work (`0.0..=1.0`), and may stop it.
pub(crate) type Progress<'a> = &'a mut dyn FnMut(f64) -> Result<(), EngineError>;

/// A finished simulation to place cities in.
#[derive(Debug, Clone, Copy)]
pub struct RealmWorld<'a> {
    /// Effective elevation (`m`).
    pub elevation_m: &'a Grid<f32>,
    /// Elevation (`m`) that the climate was downscaled over, with lakes filled.
    pub surface_elevation_m: &'a Grid<f32>,
    pub hydrology: &'a HydrologyMaps,
    pub climate: &'a SimClimate,
    pub params: &'a PlanetParams,
}

/// What the user chooses before generating.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RealmSettings {
    /// How many people the land feeds, relative to the default.
    pub population: f32,
    /// Usual travel time between neighbouring cities on land (`days`).
    pub city_spacing_days: f32,
    /// Number of realms; without it, the number follows from the number of provinces.
    pub realms: Option<u32>,
    /// Share of the land in provinces that no realm claims.
    pub wilderness: f32,
    /// Another variation of the same world.
    pub seed: u64,
}

impl Default for RealmSettings {
    fn default() -> Self {
        Self {
            population: 1.0,
            city_spacing_days: 9.0,
            realms: None,
            wilderness: 0.1,
            seed: 1,
        }
    }
}

impl RealmSettings {
    /// Controls with a default and bounds of their own.
    #[must_use]
    pub const fn bounded_fields(&self) -> [BoundedParam; 3] {
        const fn param(name: &'static str, value: f32, min: f32, max: f32) -> BoundedParam {
            BoundedParam {
                name,
                value,
                min,
                max,
            }
        }
        [
            param("population", self.population, 0.25, 4.0),
            // Closer than this, cities crowd out their own surroundings on a map of the world.
            param("city_spacing_days", self.city_spacing_days, 4.0, 20.0),
            param("wilderness", self.wilderness, 0.0, 0.8),
        ]
    }

    /// Checks that all numeric settings are finite and within sensible bounds.
    pub fn validate(&self) -> Result<(), EngineError> {
        self.bounded_fields()
            .into_iter()
            .try_for_each(BoundedParam::check)?;
        match self.realms {
            Some(count) if !(1..=MAX_REALMS).contains(&count) => {
                Err(EngineError::InvalidParameter {
                    name: "realms",
                    value: count as f32,
                    min: 1.0,
                    max: MAX_REALMS as f32,
                })
            }
            _ => Ok(()),
        }
    }
}

/// Monotonic next-available permanent IDs so deleted entities' IDs are never reused.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RealmIdCounters {
    pub city: u32,
    pub province: u32,
    pub realm: u32,
}

impl RealmIdCounters {
    /// The later of two counters for each kind of ID.
    #[must_use]
    pub fn max(self, other: Self) -> Self {
        Self {
            city: self.city.max(other.city),
            province: self.province.max(other.province),
            realm: self.realm.max(other.realm),
        }
    }
}

/// Why a city stands where it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiteKind {
    /// Good land and nothing else.
    Plain,
    /// A low way through mountains.
    Pass,
    Coast,
    /// A coast with land on most sides.
    ShelteredCoast,
    LakeShore,
    /// The bank of a river that carries boats.
    River,
    /// The highest place that boats reach on a river.
    HeadOfNavigation,
    /// Where two rivers that carry boats meet.
    Confluence,
    RiverMouth,
    /// Where a main or regional road crosses a substantial river.
    RiverCrossing,
    /// Where two roads meet or fork.
    Crossroads,
    /// Where a road or navigable river crosses a realm or province border.
    BorderCrossing,
    /// Coaching stop along a main road between distant centres.
    Waystation,
    /// Local settlement sited along a main or regional road.
    Roadside,
    /// Where a significant stream enters or exits a lake.
    LakeOutlet,
    /// Sheltered warm coastal cove or headland suited to fishing.
    FishingCove,
    /// Arid land watered by a local river or marsh-fed pocket.
    Oasis,
    /// Dry buildable ground bordering a marsh or fen.
    MarshEdge,
    /// Piedmont site where a mountain valley opens onto flatter farmland.
    ValleyMouth,
    /// Sparse upland or steppe pasture in the herding regime.
    Pasture,
}

/// How a route is travelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteWay {
    Road,
    Boat,
}

/// Hierarchy level of a route on the unified traffic scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteLevel {
    Minor,
    Common,
    Main,
}

/// Kind of waterway crossed by a span of a [`RouteWay::Boat`] route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaterSpanKind {
    River,
    OpenWater,
}

/// Start of a contiguous water-kind span along a boat route's polyline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WaterSpan {
    pub kind: WaterSpanKind,
    /// Index of the first vertex in `line` belonging to this span.
    pub start: u32,
}

/// A city and its place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct City {
    pub id: u32,
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub name: String,
    pub population: f64,
    /// Urban population sustained by trade (`P_local = population - trade_population`).
    #[serde(default)]
    pub trade_population: f64,
    /// Id of the province containing this city.
    pub province: u32,
    pub site: SiteKind,
    /// People who brought food to this place when it was chosen, weighted by how near they are.
    pub people_nearby: f64,
    /// Whether ships can land.
    pub is_port: bool,
    /// Whether the user fixed it.
    pub is_fixed: bool,
    /// Whether the city currently sits in the sea or a lake.
    #[serde(default)]
    pub is_flooded: bool,
}

/// A pure-mode way between two cities that trade uses.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Route {
    /// Ids of the cities.
    pub cities: [u32; 2],
    pub way: RouteWay,
    pub level: RouteLevel,
    /// Mean of the days there and back.
    pub days: f64,
    /// Trade that passes along it, in arbitrary units.
    pub traffic: f64,
    /// Contiguous river / open-water spans along `line` for [`RouteWay::Boat`] routes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub water_spans: Vec<WaterSpan>,
    /// Latitudes and longitudes along the way (`deg`).
    pub line: Vec<[f32; 2]>,
}

impl Route {
    /// Whether this boat route traverses any open water (sea or lake).
    #[must_use]
    pub fn has_open_water(&self) -> bool {
        self.way == RouteWay::Boat
            && self
                .water_spans
                .iter()
                .any(|span| span.kind == WaterSpanKind::OpenWater)
    }

    /// Whether this boat route is purely on rivers.
    #[must_use]
    pub fn is_pure_river(&self) -> bool {
        self.way == RouteWay::Boat
            && !self.water_spans.is_empty()
            && self
                .water_spans
                .iter()
                .all(|span| span.kind == WaterSpanKind::River)
    }
}

/// An administrative region anchored at a provincial capital, holding one or more cities.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Province {
    pub id: u32,
    /// Id of its provincial capital city.
    pub capital: u32,
    pub name: String,
    /// Id of its realm.
    pub realm: Option<u32>,
    pub area_km2: f64,
    /// Everyone in the province, its cities included.
    pub population: f64,
}

/// Provinces under one capital, optionally sworn to an imperial overlord.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Realm {
    pub id: u32,
    /// Id of the capital city.
    pub capital: u32,
    pub name: String,
    /// Id of the overlord realm, if this realm is a vassal.
    pub overlord: Option<u32>,
    /// Index into [`crate::palette::REALM_COLORS`]. Vassals have the color of their overlord.
    pub color: u8,
}

/// Wall time (`ms`) of each stage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct RealmTimings {
    pub habitability_ms: f64,
    pub settlements_ms: f64,
    pub routes_ms: f64,
    pub provinces_ms: f64,
    pub realms_ms: f64,
    pub borders_ms: f64,
}

/// The finished political map.
#[derive(Debug, Clone)]
pub struct PoliticalMap {
    /// People that each piece of land feeds (`people/km²`).
    pub people_per_km2: Grid<f32>,
    pub cities: Vec<City>,
    pub routes: Vec<Route>,
    pub provinces: Vec<Province>,
    pub realms: Vec<Realm>,
    /// Index into [`Self::provinces`] of each raster cell, or [`NO_PROVINCE`]. Provinces include
    /// the waters along their coasts.
    pub province_of: Grid<u16>,
    /// Lines around all provinces and the waters along their coasts.
    pub borders: Vec<Border>,
    pub timings: RealmTimings,
}

impl PartialEq for PoliticalMap {
    /// Compares everything except the timings.
    fn eq(&self, other: &Self) -> bool {
        self.people_per_km2 == other.people_per_km2
            && self.cities == other.cities
            && self.routes == other.routes
            && self.provinces == other.provinces
            && self.realms == other.realms
            && self.province_of == other.province_of
            && self.borders == other.borders
    }
}

/// Builds physical terrain/hydrology ground and unscaled habitability density (`people/km²`) on
/// the travel grid.
fn build_ground_and_density(world: &RealmWorld<'_>) -> Result<(Ground, Vec<f32>), EngineError> {
    let climate = LandClimate::new(world.climate, world.surface_elevation_m, world.params)?;
    let ice_share = yearly_ice_share(&world.climate.ocean.sea_ice_fraction_monthly)?;
    let rasters = GroundRasters {
        elevation_m: world.elevation_m,
        discharge_m3ps: &world.hydrology.discharge_m3ps,
        flow_dir: &world.hydrology.flow_dir,
        lake_mask: &world.hydrology.lake_mask,
        drag: &climate.drag,
        ice_share: &ice_share,
    };
    let ground = Ground::new(&rasters)?;
    let density = habitability::people_per_km2(&ground, &climate);
    Ok((ground, density))
}

/// Computes the population density grid (`people/km²`) on demand without running placement.
pub fn compute_people_per_km2(
    world: &RealmWorld<'_>,
    population_scale: f32,
) -> Result<Grid<f32>, EngineError> {
    if !population_scale.is_finite() || population_scale <= 0.0 || population_scale > 100.0 {
        return Err(EngineError::InvalidParameter {
            name: "population",
            value: population_scale,
            min: 0.01,
            max: 100.0,
        });
    }
    let (ground, density) = build_ground_and_density(world)?;
    let scale = f64::from(population_scale);
    let geom = &ground.grid.geom;
    let (w, h) = (geom.w, geom.h);
    Grid::from_par_fn(w, h, |x, y| {
        to_f32(f64::from(density[geom.cell_at(y * w + x).0]) * scale)
    })
}

/// Makes the political map of a simulated world.
pub fn generate_realms(
    world: &RealmWorld<'_>,
    settings: &RealmSettings,
    edits: &RealmEdits,
) -> Result<PoliticalMap, EngineError> {
    let (map, _) = generate_realms_with_ids(
        world,
        settings,
        edits,
        None,
        RealmIdCounters::default(),
        &mut |_| Ok(()),
    )?;
    Ok(map)
}

/// Generates a political map with no new cities on `closed` land, allocating unfixed IDs at or
/// above `id_floor` and returning the updated permanent ID counters.
pub(crate) fn generate_realms_with_ids(
    world: &RealmWorld<'_>,
    settings: &RealmSettings,
    edits: &RealmEdits,
    closed: Option<&ClosedLand>,
    id_floor: RealmIdCounters,
    progress: Progress<'_>,
) -> Result<(PoliticalMap, RealmIdCounters), EngineError> {
    settings.validate()?;
    let start = Instant::now();
    let (ground, density) = build_ground_and_density(world)?;
    let habitability_ms = elapsed_ms(start);
    let run = RunMode {
        keep_only_existing: false,
        user_fixed_cities: None,
        closed,
        id_floor,
    };
    let (mut map, next_ids) = generate(&ground, &density, settings, edits, &run, progress)?;
    map.timings.habitability_ms = habitability_ms;
    Ok((map, next_ids))
}

/// Recomputes populations, routes, and borders while keeping all existing cities, provinces, and
/// realms, after the world changed or the user moved land.
pub(crate) fn recompute_realms_with_ids(
    world: &RealmWorld<'_>,
    previous: &SavedRealms,
    id_floor: RealmIdCounters,
    progress: Progress<'_>,
) -> Result<(PoliticalMap, RealmIdCounters), EngineError> {
    previous.settings.validate()?;
    let start = Instant::now();
    let (ground, density) = build_ground_and_density(world)?;
    let habitability_ms = elapsed_ms(start);

    let keep_edits = previous.everything_pinned();
    let user_fixed: HashSet<u32> = previous.pinned().cities.iter().map(|c| c.id).collect();
    let run = RunMode {
        keep_only_existing: true,
        user_fixed_cities: Some(&user_fixed),
        closed: None,
        id_floor,
    };
    let (mut map, next_ids) = generate(
        &ground,
        &density,
        &previous.settings,
        &keep_edits,
        &run,
        progress,
    )?;
    map.timings.habitability_ms = habitability_ms;
    Ok((map, next_ids))
}

struct RunMode<'a> {
    keep_only_existing: bool,
    /// When `Some`, only these city IDs report `is_fixed = true` (even if others were kept for update).
    user_fixed_cities: Option<&'a HashSet<u32>>,
    /// Land without new cities.
    closed: Option<&'a ClosedLand>,
    id_floor: RealmIdCounters,
}

fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1.0e3
}

fn scale_population(grid: &grid::TravelGrid, density: &[f32], scale: f32) -> (Vec<f32>, Vec<f64>) {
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

fn finish_political_map(
    stages: &Stages<'_>,
    density: &[f32],
    province_owners: &[u32],
    city_cells: Vec<usize>,
    mut timings: RealmTimings,
) -> Result<(PoliticalMap, RealmIdCounters), EngineError> {
    let grid = &stages.ground.grid;
    let (w, h) = (grid.geom.w, grid.geom.h);
    let province_of = Grid::from_par_fn(w, h, |x, y| {
        u16::try_from(province_owners[grid.geom.cell_at(y * w + x).0]).unwrap_or(NO_PROVINCE)
    })?;
    let start = Instant::now();
    let city_cells: HashSet<usize> = city_cells.into_iter().collect();
    let borders = borders::draw(stages.ground, &province_of, &city_cells, |i| {
        stages.province_id(i)
    });
    timings.borders_ms = elapsed_ms(start);
    // Names of cities come first, so that they stay the same when provinces or realms change.
    let mut namer = stages.namer();
    let cities = stages.cities(&mut namer);
    let provinces = stages.provinces(&mut namer);
    let realm_list = stages.realms(&mut namer, &stages.colors(province_owners));
    let next_ids = stages.next_ids(&cities, &provinces, &realm_list);
    Ok((
        PoliticalMap {
            cities,
            routes: stages.routes(),
            provinces,
            realms: realm_list,
            people_per_km2: Grid::from_par_fn(w, h, |x, y| {
                density[grid.geom.cell_at(y * w + x).0]
            })?,
            province_of,
            borders,
            timings,
        },
        next_ids,
    ))
}

/// Cells of the fixed cities, each with one of its own.
fn fixed_cells(grid: &grid::TravelGrid, edits: &RealmEdits) -> Result<Vec<usize>, EngineError> {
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
fn generate(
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
    let is_closed = |cell: usize| {
        let land = run.closed;
        land.is_some_and(|land| land.holds(grid.lat_lon_deg(cell)))
    };
    let (mut sites, step_b_origins) = place_all_cities(
        &mut travel,
        &people,
        settings,
        &fixed,
        run.keep_only_existing,
        &is_closed,
        progress,
    )?;
    timings.settlements_ms = elapsed_ms(start);
    progress(SETTLEMENTS_DONE)?;

    let start = Instant::now();
    let (ports, links) = route_and_prune_cities(
        &mut travel,
        &people,
        &mut sites,
        step_b_origins,
        CITY_SHARE * settlements::FEWEST_PEOPLE,
    );
    let city_cells: Vec<usize> = sites.iter().map(|s| s.cell).collect();
    for link in links
        .iter()
        .filter(|l| l.way == RouteWay::Road && l.level == RouteLevel::Main)
    {
        for pair in link.cells.windows(2) {
            travel.mark_main_road_step(pair[0], pair[1]);
        }
    }
    timings.routes_ms = elapsed_ms(start);
    progress(ROUTES_DONE)?;

    let start = Instant::now();
    let city_owners = Division::new(&travel, &city_cells).owners(&travel, &city_cells);
    let catchments = describe_catchments(ground, &city_owners, &people, &sites, &links, &ports);
    let city_borders = common_borders(ground, &city_owners);
    let plan = provinces::form_provinces(
        &catchments,
        &city_borders,
        &links,
        &fixed_seats(edits),
        settings.seed,
    );
    let province_owners: Vec<u32> = city_owners
        .iter()
        .map(|&c| {
            if c == NOBODY {
                NOBODY
            } else {
                cell_u32(plan.province_of_city[c as usize])
            }
        })
        .collect();
    timings.provinces_ms = elapsed_ms(start);
    progress(PROVINCES_DONE)?;

    let start = Instant::now();
    let prov_borders = common_borders(ground, &province_owners);
    let prov_links = province_links(&links, &plan.province_of_city);
    let mut decisions = decide(edits, &plan);
    decisions.keep_only_capitals = run.keep_only_existing;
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

type PlacedCities = (Vec<Site>, Vec<(usize, bottlenecks::BottleneckOrigin)>);

fn place_all_cities(
    travel: &mut Travel<'_>,
    people: &[f64],
    settings: &RealmSettings,
    fixed: &[usize],
    keep_only_existing: bool,
    is_closed: &(dyn Fn(usize) -> bool + Sync),
    progress: Progress<'_>,
) -> Result<PlacedCities, EngineError> {
    let mut remaining = people.to_vec();
    let mut sites = if keep_only_existing {
        settlements::place_at(travel, people, fixed)
    } else {
        settlements::place(
            travel,
            &mut remaining,
            settings,
            fixed,
            is_closed,
            &mut |share| {
                progress(HABITABILITY_DONE + (SETTLEMENTS_DONE - HABITABILITY_DONE) * share)
            },
        )?
    };
    for site in &sites {
        travel.harbour[site.cell] = true;
    }
    let mut step_b_origins = Vec::new();
    if !keep_only_existing && !sites.is_empty() {
        let step_a_cells: Vec<usize> = sites.iter().map(|s| s.cell).collect();
        let step_a_ports: Vec<bool> = step_a_cells
            .iter()
            .map(|&c| bottlenecks::is_port_cell(travel, c))
            .collect();
        let step_a_div = Division::new(travel, &step_a_cells);
        let step_a_rural = sum_by_owner(
            &step_a_div.owners(travel, &step_a_cells),
            people,
            sites.len(),
        );
        let step_a_pop: Vec<f64> = step_a_rural.iter().map(|p| p * CITY_SHARE).collect();
        let exploratory = routes::exploratory_pass(
            travel,
            &step_a_cells,
            &step_a_pop,
            settings.city_spacing_days,
        );
        let bn_cfg = bottlenecks::BottleneckConfig::world(
            settings.city_spacing_days,
            settlements::CLOSEST_SHARE,
            settlements::MARKET_DAYS,
            CITY_SHARE,
            CITY_SHARE * settlements::FEWEST_PEOPLE,
            routes::TradeConfig::default(),
        );
        let spawned = bottlenecks::place_bottlenecks(
            travel,
            &mut remaining,
            &sites,
            &step_a_ports,
            &exploratory,
            bn_cfg,
            is_closed,
            &settlements::site_kind,
            &bottlenecks::is_port_cell,
        );
        for item in spawned {
            let idx = sites.len();
            sites.push(item.site);
            travel.harbour[item.site.cell] = true;
            step_b_origins.push((idx, item.origin));
        }
    }
    Ok((sites, step_b_origins))
}

fn route_and_prune_cities(
    travel: &mut Travel<'_>,
    people: &[f64],
    sites: &mut Vec<Site>,
    step_b_origins: Vec<(usize, bottlenecks::BottleneckOrigin)>,
    min_city_pop: f64,
) -> (Vec<bool>, Vec<Link>) {
    let connect_all = |travel: &Travel<'_>, sites: &[Site]| {
        let cells: Vec<usize> = sites.iter().map(|s| s.cell).collect();
        let ports: Vec<bool> = cells
            .iter()
            .map(|&c| bottlenecks::is_port_cell(travel, c))
            .collect();
        let div = Division::new(travel, &cells);
        let rural = sum_by_owner(&div.owners(travel, &cells), people, sites.len());
        let p_local: Vec<f64> = rural.iter().map(|p| p * CITY_SHARE).collect();
        let links = routes::connect(travel, &cells, &ports, &p_local);
        (ports, p_local, links)
    };
    let (ports, p_local, links) = connect_all(travel, sites);
    if step_b_origins.is_empty() {
        return (ports, links);
    }
    let mut has_boat = vec![false; sites.len()];
    let mut degree = vec![0_usize; sites.len()];
    for link in &links {
        for &c in &link.cities {
            degree[c] += 1;
            has_boat[c] |= link.way == RouteWay::Boat;
        }
    }
    let mut drop_mask = vec![false; sites.len()];
    let mut dropped_any = false;
    for (idx, origin) in step_b_origins {
        let keeps_role = match origin {
            bottlenecks::BottleneckOrigin::Port => has_boat[idx],
            bottlenecks::BottleneckOrigin::Corridor => degree[idx] >= 2,
        };
        if !keeps_role && p_local[idx] < min_city_pop {
            drop_mask[idx] = true;
            travel.harbour[sites[idx].cell] = false;
            dropped_any = true;
        }
    }
    if !dropped_any {
        return (ports, links);
    }
    let mut keep = drop_mask.into_iter();
    sites.retain(|_| !keep.next().unwrap_or(false));
    let (ports, _, links) = connect_all(travel, sites);
    (ports, links)
}

fn sum_by_owner(owners: &[u32], values: &[f64], count: usize) -> Vec<f64> {
    let mut sums = vec![0.0; count];
    for (&owner, &value) in owners.iter().zip(values) {
        if owner != NOBODY {
            sums[owner as usize] += value;
        }
    }
    sums
}

fn describe_catchments(
    ground: &Ground,
    owners: &[u32],
    people: &[f64],
    sites: &[Site],
    links: &[Link],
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
    let trade_pop = routes::trade_populations(links, &kinds, ports, routes::TradeConfig::default());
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

/// Aggregates city-level routes into province-level travel and trade links.
fn province_links(links: &[Link], province_of_city: &[usize]) -> Vec<ProvinceLink> {
    let mut by_pair: BTreeMap<(usize, usize), ProvinceLink> = BTreeMap::new();
    for link in links {
        let [pa, pb] = link.cities.map(|c| province_of_city[c]);
        if pa == pb {
            continue;
        }
        let pair = if pa < pb { (pa, pb) } else { (pb, pa) };
        let is_sea = link.has_open_water();
        by_pair
            .entry(pair)
            .and_modify(|slot| {
                slot.days = slot.days.min(link.days);
                slot.traffic += link.traffic;
                slot.is_sea |= is_sea;
            })
            .or_insert(ProvinceLink {
                provinces: [pair.0, pair.1],
                days: link.days,
                traffic: link.traffic,
                is_sea,
            });
    }
    by_pair.into_values().collect()
}

/// Length of the common land border of all neighbouring territories (`km`).
fn common_borders(ground: &Ground, owners: &[u32]) -> Borders {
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

/// Turns the ids of the user's province decisions into city indices. Fixed provincial capitals and
/// fixed realm capitals anchor provinces.
fn fixed_seats(edits: &RealmEdits) -> FixedSeats {
    let index_of: HashMap<u32, usize> = edits.cities.iter().map(|c| c.id).zip(0..).collect();
    let city = |id: u32| index_of.get(&id).copied();
    let mut seats = Vec::new();
    for prov in &edits.provinces {
        if let Some(c) = city(prov.capital)
            && !seats.contains(&c)
        {
            seats.push(c);
        }
    }
    for realm in &edits.realms {
        if let Some(c) = city(realm.capital)
            && !seats.contains(&c)
        {
            seats.push(c);
        }
    }
    let seat_of: HashMap<u32, usize> = edits
        .provinces
        .iter()
        .filter_map(|p| Some((p.id, city(p.capital)?)))
        .collect();
    let members = edits
        .city_provinces
        .iter()
        .filter_map(|(&c, p)| Some((city(c)?, *seat_of.get(p)?)))
        .collect();
    let closed = edits
        .province_realms
        .iter()
        .filter(|(_, realm)| realm.is_some_and(|id| edits.locked.contains(&id)))
        .filter_map(|(p, _)| seat_of.get(p).copied())
        .collect();
    FixedSeats {
        seats,
        members,
        closed,
    }
}

/// Turns the ids of the user's realm decisions into province and realm indices.
fn decide(edits: &RealmEdits, plan: &ProvincePlan) -> Decisions {
    let city = |id: u32| edits.cities.iter().position(|c| c.id == id);
    let mut decisions = Decisions::default();
    let mut realm_ids = Vec::new();
    let mut fixed_realm_list = Vec::new();
    for realm in &edits.realms {
        if let Some(c) = city(realm.capital) {
            let prov = plan.province_of_city[c];
            decisions.capitals.push(prov);
            decisions.closed.push(edits.locked.contains(&realm.id));
            realm_ids.push(realm.id);
            fixed_realm_list.push(realm);
        }
    }
    for realm in fixed_realm_list {
        let rule = match realm.overlord {
            OverlordChoice::Auto => OverlordRule::Auto,
            OverlordChoice::Independent => OverlordRule::Independent,
            OverlordChoice::VassalOf(id) => realm_ids
                .iter()
                .position(|&r| r == id)
                .map_or(OverlordRule::Auto, OverlordRule::VassalOf),
        };
        decisions.overlords.push(rule);
    }
    let mut fixed_prov_index = BTreeMap::new();
    for prov in &edits.provinces {
        if let Some(c) = city(prov.capital) {
            fixed_prov_index.insert(prov.id, plan.province_of_city[c]);
        }
    }
    for (&prov_id, realm) in &edits.province_realms {
        let realm = realm.and_then(|id| realm_ids.iter().position(|&r| r == id));
        if let Some(&prov_idx) = fixed_prov_index.get(&prov_id) {
            decisions.provinces.insert(prov_idx, realm);
        }
    }
    decisions
}

/// Results of all stages, by index of city, province, and realm.
struct Stages<'a> {
    ground: &'a Ground,
    sites: &'a [Site],
    links: &'a [Link],
    catchments: &'a [Catchment],
    plan: &'a ProvincePlan,
    ports: &'a [bool],
    realms: &'a Realms,
    edits: &'a RealmEdits,
    seed: u64,
    run: &'a RunMode<'a>,
}

impl Stages<'_> {
    /// Id of the city at `index`: its own if it is fixed, or one that is not taken.
    fn city_id(&self, index: usize) -> u32 {
        let fixed = &self.edits.cities;
        fixed.get(index).map_or_else(
            || {
                let base = fixed
                    .iter()
                    .map(|c| c.id + 1)
                    .max()
                    .unwrap_or(0)
                    .max(self.run.id_floor.city);
                base + cell_u32(index - fixed.len())
            },
            |c| c.id,
        )
    }

    fn fixed_province_for_seat(&self, seat_city_id: u32) -> Option<&FixedProvince> {
        self.edits
            .provinces
            .iter()
            .find(|p| p.capital == seat_city_id)
    }

    fn province_id(&self, index: usize) -> u32 {
        let seat_id = self.city_id(self.plan.capitals[index]);
        self.fixed_province_for_seat(seat_id).map_or_else(
            || {
                let base = self
                    .edits
                    .provinces
                    .iter()
                    .map(|p| p.id + 1)
                    .max()
                    .unwrap_or(0)
                    .max(self.run.id_floor.province);
                base + cell_u32(index)
            },
            |p| p.id,
        )
    }

    /// The user's realm at `index`. Realms without a capital are left out.
    fn fixed_realm(&self, index: usize) -> Option<&FixedRealm> {
        let has_capital = |r: &&FixedRealm| self.edits.cities.iter().any(|c| c.id == r.capital);
        self.edits.realms.iter().filter(has_capital).nth(index)
    }

    fn realm_id(&self, index: usize) -> u32 {
        let fixed = &self.edits.realms;
        self.fixed_realm(index).map_or_else(
            || {
                let base = fixed
                    .iter()
                    .map(|r| r.id + 1)
                    .max()
                    .unwrap_or(0)
                    .max(self.run.id_floor.realm);
                base + cell_u32(index)
            },
            |r| r.id,
        )
    }

    fn next_ids(
        &self,
        cities: &[City],
        provinces: &[Province],
        realms: &[Realm],
    ) -> RealmIdCounters {
        let next = |ids: &mut dyn Iterator<Item = u32>, floor: u32| {
            ids.fold(floor, |acc, id| acc.max(id.saturating_add(1)))
        };
        RealmIdCounters {
            city: next(&mut cities.iter().map(|c| c.id), self.run.id_floor.city),
            province: next(
                &mut provinces.iter().map(|p| p.id),
                self.run.id_floor.province,
            ),
            realm: next(&mut realms.iter().map(|r| r.id), self.run.id_floor.realm),
        }
    }

    /// Gives names to everything that has none from the user.
    fn namer(&self) -> Namer {
        let cities = self.edits.cities.iter().map(|c| &c.name);
        let provinces = self.edits.provinces.iter().map(|p| &p.name);
        let realms = self.edits.realms.iter().map(|r| &r.name);
        let chosen = cities.chain(provinces).chain(realms);
        Namer::new(self.seed, chosen.filter_map(Option::as_deref))
    }

    fn cities(&self, namer: &mut Namer) -> Vec<City> {
        let city = |(i, site): (usize, &Site)| {
            let fixed = self.edits.cities.get(i);
            let id = self.city_id(i);
            let (lat_deg, lon_deg) = fixed.map_or_else(
                || self.ground.city_lat_lon_deg(site.cell),
                |c| (c.lat_deg, c.lon_deg),
            );
            let is_fixed = self
                .run
                .user_fixed_cities
                .map_or(fixed.is_some(), |ids| ids.contains(&id));
            City {
                id,
                lat_deg,
                lon_deg,
                name: fixed
                    .and_then(|c| c.name.clone())
                    .unwrap_or_else(|| namer.name(Named::City, (lat_deg, lon_deg))),
                population: self.catchments[i].city_population,
                trade_population: self.catchments[i].trade_population,
                province: self.province_id(self.plan.province_of_city[i]),
                site: site.kind,
                people_nearby: site.people,
                is_port: self.ports[i],
                is_fixed,
                is_flooded: self.ground.water[site.cell],
            }
        };
        self.sites.iter().enumerate().map(city).collect()
    }

    fn city_lat_lon(&self, index: usize) -> (f64, f64) {
        self.edits.cities.get(index).map_or_else(
            || self.ground.city_lat_lon_deg(self.sites[index].cell),
            |c| (c.lat_deg, c.lon_deg),
        )
    }

    fn routes(&self) -> Vec<Route> {
        let city_cells: Vec<usize> = self.sites.iter().map(|s| s.cell).collect();
        stretches::assemble_routes(
            self.ground,
            self.links,
            &city_cells,
            |i| self.city_lat_lon(i),
            |i| self.city_id(i),
        )
    }

    fn provinces(&self, namer: &mut Namer) -> Vec<Province> {
        let realm = |index: u32| (index != NOBODY).then(|| self.realm_id(index as usize));
        let province = |(i, territory): (usize, &growth::Territory)| {
            let capital = self.city_id(self.plan.capitals[i]);
            let fixed = self.fixed_province_for_seat(capital);
            Province {
                id: self.province_id(i),
                capital,
                name: fixed.and_then(|p| p.name.clone()).unwrap_or_else(|| {
                    namer.name(Named::Province, self.city_lat_lon(self.plan.capitals[i]))
                }),
                realm: realm(self.realms.realm_of[i]),
                area_km2: territory.area_km2,
                population: territory.population,
            }
        };
        self.plan
            .territories
            .iter()
            .enumerate()
            .map(province)
            .collect()
    }

    /// Index of the realm at the top of each realm's chain of overlords, or of itself.
    fn sovereigns(&self) -> Vec<usize> {
        let overlord_of = &self.realms.overlord_of;
        let top = |realm: usize| {
            std::iter::successors(Some(realm), |&r| overlord_of[r])
                .take(overlord_of.len())
                .last()
                .unwrap_or(realm)
        };
        (0..overlord_of.len()).map(top).collect()
    }

    /// Color of each realm, by its index.
    fn colors(&self, province_owners: &[u32]) -> Vec<u8> {
        let sovereigns = self.sovereigns();
        let mut domains = sovereigns.clone();
        domains.sort_unstable();
        domains.dedup();
        let domain_of = |realm: usize| domains.partition_point(|&d| d < sovereigns[realm]);
        let domain_of_province: Vec<u32> = self
            .realms
            .realm_of
            .iter()
            .map(|&r| {
                if r == NOBODY {
                    r
                } else {
                    cell_u32(domain_of(r as usize))
                }
            })
            .collect();
        let domain_at: Vec<u32> = province_owners
            .iter()
            .map(|&p| {
                if p == NOBODY {
                    p
                } else {
                    domain_of_province[p as usize]
                }
            })
            .collect();
        let kept: Vec<Option<u8>> = domains
            .iter()
            .map(|&d| self.fixed_realm(d).and_then(|r| r.color))
            .collect();
        let colors = colors::assign(self.ground, &domain_at, &kept);
        (0..sovereigns.len())
            .map(|r| {
                let chosen = self.fixed_realm(r).and_then(|r| r.color);
                chosen.unwrap_or(colors[domain_of(r)])
            })
            .collect()
    }

    fn realms(&self, namer: &mut Namer, colors: &[u8]) -> Vec<Realm> {
        let realm = |(i, &capital_prov): (usize, &usize)| {
            let capital = self.plan.capitals[capital_prov];
            Realm {
                id: self.realm_id(i),
                capital: self.city_id(capital),
                name: self
                    .fixed_realm(i)
                    .and_then(|r| r.name.clone())
                    .unwrap_or_else(|| namer.name(Named::Realm, self.city_lat_lon(capital))),
                overlord: self.realms.overlord_of[i].map(|o| self.realm_id(o)),
                color: colors[i],
            }
        };
        self.realms.capitals.iter().enumerate().map(realm).collect()
    }
}
