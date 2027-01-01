//! What a political map is made of, and what it is made from.

use serde::{Deserialize, Serialize};

use crate::climate::SimClimate;
use crate::error::EngineError;
use crate::grid::Grid;
use crate::hydrology::HydrologyMaps;
use crate::params::{BoundedParam, PlanetParams};

use super::Border;

/// Most realms that the user can ask for.
pub const MAX_REALMS: u32 = 500;
/// Marks raster cells that belong to no province.
pub const NO_PROVINCE: u16 = u16::MAX;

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

    /// Counters that are also past all of these IDs.
    pub(super) fn past(
        self,
        cities: impl Iterator<Item = u32>,
        provinces: impl Iterator<Item = u32>,
        realms: impl Iterator<Item = u32>,
    ) -> Self {
        let after = |next: u32, id: u32| next.max(id.saturating_add(1));
        Self {
            city: cities.fold(self.city, after),
            province: provinces.fold(self.province, after),
            realm: realms.fold(self.realm, after),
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
