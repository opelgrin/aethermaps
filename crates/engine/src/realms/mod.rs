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
//! - `neighbors`, `shortest`: which lands are neighbours, and travel times between them
//! - `names`, `colors`: what the finished map calls its cities and lands, and how it paints them
//! - `fixed`, `edit`: what the user fixed, and the changes that they make to a finished map
//! - `pipeline`, `catchments`, `decisions`, `view`: run the stages, and carry results between them
//! - `archive`, `display`: how the map is saved, and how it reaches the editor

mod archive;
mod borders;
#[cfg(test)]
mod bottleneck_tests;
mod bottlenecks;
mod catchments;
mod colors;
mod decisions;
mod display;
mod edit;
mod fixed;
mod grid;
mod ground;
mod growth;
mod habitability;
mod hash;
mod names;
mod neighbors;
mod pipeline;
mod pockets;
mod provinces;
pub mod regional;
mod rivers;
mod routes;
mod settlements;
mod shortest;
mod stretches;
#[cfg(test)]
mod tests;
mod travel;
mod types;
mod view;

use std::collections::HashSet;
use std::time::Instant;

use crate::error::EngineError;
use crate::grid::{Grid, to_f32};

use ground::{Ground, GroundRasters};
use habitability::LandClimate;
use pipeline::{RunMode, elapsed_ms, generate};

pub use archive::{
    BorderRecord, MAX_REALM_LINE_BYTES, REALMS_SCHEMA_VERSION, RealmsIndex, RouteRecord,
    SavedRealms,
};
pub use borders::{Border, ProvinceFinder, ProvinceRow};
pub use display::NameAnchor;
pub(crate) use edit::EditEffect;
pub use edit::{MAX_NAME_CHARS, RealmEdit};
pub(crate) use fixed::ClosedLand;
pub use fixed::{FixedCity, FixedProvince, FixedRealm, OverlordChoice, RealmEdits};
pub use hash::realms_input_hash;
pub(crate) use regional::province_at;
pub use regional::{
    FixedRegionalSettlement, HAMLET_MAX_POPULATION, MAX_REGIONAL_LINE_BYTES, ProjectedBorder,
    ProjectedName, ProjectedWorldCity, ProjectedWorldPolitical, ProjectedWorldRoute,
    ProvinceBudget, REGIONAL_REALMS_SCHEMA_VERSION, RegionFocus, RegionalEdit, RegionalEditEffect,
    RegionalEdits, RegionalEndpoint, RegionalPoliticalMap, RegionalRealmSettings,
    RegionalRealmTimings, RegionalRealmsIndex, RegionalRoute, RegionalRouteRecord,
    RegionalSettlement, SavedRegionRealms, SettlementTier, UrbanFootprint, apply_regional_edit,
    edits_keeping_all, frame_for_province, frame_for_realm, generate_regional_realms,
    project_world_features, recompute_regional_realms, regional_population_grid,
    regional_realm_fills, town_footprints_for_saved, world_realms_projection_hash,
};
pub use travel::TravelConfig;
pub use types::{
    City, MAX_REALMS, NO_PROVINCE, PoliticalMap, Province, Realm, RealmIdCounters, RealmSettings,
    RealmTimings, RealmWorld, Route, RouteLevel, RouteWay, SiteKind, WaterSpan, WaterSpanKind,
};

/// Share of the people of a catchment who live in its city, before trade makes it grow.
const CITY_SHARE: f64 = 0.1;

/// Receives the finished share of the work (`0.0..=1.0`), and may stop it.
pub(crate) type Progress<'a> = &'a mut dyn FnMut(f64) -> Result<(), EngineError>;

/// Builds physical terrain/hydrology ground and unscaled habitability density (`people/km²`) on
/// the travel grid.
fn build_ground_and_density(world: &RealmWorld<'_>) -> Result<(Ground, Vec<f32>), EngineError> {
    let climate = LandClimate::new(world.climate, world.surface_elevation_m, world.params)?;
    let ice_share = world.climate.ocean.annual_mean_sea_ice_fraction();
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
        existing: None,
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
        existing: Some(&user_fixed),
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
