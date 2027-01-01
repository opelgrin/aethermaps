//! Regional settlements, roads, borders, and organic multi-cell urban footprints.
//!
//! Shares the core travel grid, habitability, placement, routing, and naming machinery of
//! [`super`] over flat equal-area regional maps (`crates/engine/src/regional/`), while keeping
//! political data decoupled from `RegionSnapshot` and `RegionTerrain`.

mod archive;
mod banks;
mod clip;
mod edit;
mod names;
mod placement;
mod project;
mod stretches;
mod surface;
#[cfg(test)]
mod tests;
mod trace;

use std::collections::HashSet;
use std::time::Instant;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::error::EngineError;
use crate::grid::Grid;
use crate::palette::UNCLAIMED_CLASS;
use crate::params::{BoundedParam, PlanetParams};
use crate::regional::{MAX_REGION_KM, MIN_REGION_KM, Projection, Region, RegionFrame};

use super::grid::{lat_lon_deg_at, unit_at};
use super::travel::Travel;
use super::{
    NameAnchor, Progress, RouteLevel, RouteWay, SavedRealms, SiteKind, TravelConfig, WaterSpan,
};

pub use archive::{
    MAX_REGIONAL_LINE_BYTES, REGIONAL_REALMS_SCHEMA_VERSION, RegionalRealmsIndex,
    RegionalRouteRecord,
};
pub use edit::{RegionalEdit, RegionalEditEffect, apply_regional_edit, edits_keeping_all};

/// Sentinel province ID for wilderness / unprovinced regional cells.
pub(super) const NO_PROVINCE_ID: u32 = u32::MAX;
/// Population below which a regional [`SettlementTier::Village`] is displayed as a **Hamlet**.
pub const HAMLET_MAX_POPULATION: f64 = 250.0;

/// Optional world political feature that a regional map was framed around, kept purely for live
/// UI highlighting (never baked into `RegionSnapshot`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum RegionFocus {
    Province(u32),
    Realm(u32),
}

/// Tier of a region-owned settlement (below world-owned `City`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettlementTier {
    Town,
    Village,
}

/// A town or village belonging to a regional map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionalSettlement {
    pub id: u32,
    pub tier: SettlementTier,
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub name: String,
    pub population: f64,
    /// Urban population sustained by trade (`P_local = population - trade_population`).
    #[serde(default)]
    pub trade_population: f64,
    /// Live province ID at this location, or `None` in wilderness.
    pub province: Option<u32>,
    pub site: SiteKind,
    /// Weighted local rural catchment when placed.
    pub people_nearby: f64,
    pub is_port: bool,
    pub is_fixed: bool,
}

/// Endpoint of a regional road or boat route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum RegionalEndpoint {
    WorldCity(u32),
    Regional(u32),
}

/// A road, track, or waterway generated for a regional map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionalRoute {
    pub endpoints: [RegionalEndpoint; 2],
    pub way: RouteWay,
    pub level: RouteLevel,
    pub days: f64,
    pub traffic: f64,
    /// Contiguous river / open-water spans along `line` for [`RouteWay::Boat`] routes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub water_spans: Vec<WaterSpan>,
    /// Latitude and longitude (`deg`) vertices along the route.
    pub line: Vec<[f32; 2]>,
}

/// User settings for regional settlement generation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RegionalRealmSettings {
    /// Relative town density (`0.5..=2.0`, default `1.0`).
    pub town_density: f32,
    /// Relative village density (`0.5..=2.0`, default `1.0`).
    pub village_density: f32,
    /// Seed controlling non-fixed town/village variation and generated names.
    pub seed: u64,
}

impl Default for RegionalRealmSettings {
    fn default() -> Self {
        Self {
            town_density: 1.0,
            village_density: 1.0,
            seed: 1,
        }
    }
}

impl RegionalRealmSettings {
    #[must_use]
    pub const fn bounded_fields(&self) -> [BoundedParam; 2] {
        [
            BoundedParam {
                name: "town_density",
                value: self.town_density,
                min: 0.5,
                max: 2.0,
            },
            BoundedParam {
                name: "village_density",
                value: self.village_density,
                min: 0.5,
                max: 2.0,
            },
        ]
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        self.bounded_fields()
            .into_iter()
            .try_for_each(BoundedParam::check)
    }
}

/// A user-fixed regional town or village preserved across re-generation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FixedRegionalSettlement {
    pub id: u32,
    pub tier: SettlementTier,
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub name: Option<String>,
}

/// User edits saved with a region's political layer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RegionalEdits {
    pub settlements: Vec<FixedRegionalSettlement>,
}

/// Organic multi-cell built-up area of a world city or large regional town on the full regional grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UrbanFootprint {
    /// Actual built-up footprint area (`km²`).
    pub area_km2: f64,
    /// Number of full-resolution regional terrain cells in the footprint.
    pub cell_count: usize,
    /// Closed smoothed outer polygon rings in map metres (`[east_m, north_m]`).
    pub rings_m: Vec<Vec<[f32; 2]>>,
}

/// A world city projected and snapped onto a regional map's detailed terrain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectedWorldCity {
    pub city_id: u32,
    pub snapped_lat_deg: f64,
    pub snapped_lon_deg: f64,
    pub east_m: f64,
    pub north_m: f64,
    pub province: u32,
    pub footprint: Option<UrbanFootprint>,
}

/// A world province border bent and river-snapped into regional map metres (`[east_m, north_m]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectedBorder {
    pub provinces: [Option<u32>; 2],
    pub line_m: Vec<[f32; 2]>,
}

/// A world route bent and re-traced onto regional terrain (`[east_m, north_m]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectedWorldRoute {
    pub cities: [u32; 2],
    pub way: RouteWay,
    pub level: RouteLevel,
    pub days: f64,
    pub traffic: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub water_spans: Vec<WaterSpan>,
    pub line_m: Vec<[f32; 2]>,
}

/// Where the name of a province or realm fits best on the part of it that a regional map shows.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ProjectedName {
    /// Id of the province or realm.
    pub id: u32,
    pub anchor: NameAnchor,
}

/// Live world-derived political geometry on a regional map (never baked into `RegionSnapshot`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectedWorldPolitical {
    pub cities: Vec<ProjectedWorldCity>,
    pub borders: Vec<ProjectedBorder>,
    pub routes: Vec<ProjectedWorldRoute>,
    pub province_names: Vec<ProjectedName>,
    pub realm_names: Vec<ProjectedName>,
}

/// Per-province population accounting inside a regional frame (proving conservation).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ProvinceBudget {
    pub province_id: Option<u32>,
    pub in_frame_population: f64,
    pub world_city_population: f64,
    /// Trade-sustained portion of in-frame world cities' populations (`P_trade`).
    #[serde(default)]
    pub world_trade_population: f64,
    /// Trade-sustained portion of Step B regional towns and villages (`P_trade`).
    #[serde(default)]
    pub regional_trade_population: f64,
    pub regional_town_population: f64,
    pub regional_village_population: f64,
    pub dispersed_rural_population: f64,
}

/// Wall timings (`ms`) for regional political generation stages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct RegionalRealmTimings {
    pub surface_ms: f64,
    pub project_ms: f64,
    pub placement_ms: f64,
}

/// Complete live + generated political output for an open regional map.
#[derive(Debug, Clone)]
pub struct RegionalPoliticalMap {
    pub projected: ProjectedWorldPolitical,
    pub settlements: Vec<RegionalSettlement>,
    /// Multi-cell footprints for large regional towns (`(settlement_id, footprint)`).
    pub settlement_footprints: Vec<(u32, UrbanFootprint)>,
    pub routes: Vec<RegionalRoute>,
    /// Reconciled rural habitability (`people/km²`) on the regional travel grid.
    pub people_per_km2: Grid<f32>,
    pub budgets: Vec<ProvinceBudget>,
    /// Number of projected world route runs that fell back to the clipped straight polyline
    /// because unified `trace_leg` found no valid path.
    pub trace_fallbacks: usize,
    pub timings: RegionalRealmTimings,
}

/// Persisted region-owned political state stored in `regions/<id>/realms.*`.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedRegionRealms {
    pub settings: RegionalRealmSettings,
    pub edits: RegionalEdits,
    /// Fingerprint of the world's geometric political map (cities/positions/pops/borders/routes).
    /// Pure world renames do not alter this hash.
    pub world_realms_hash: String,
    pub outdated: bool,
    pub next_id: u32,
    pub settlements: Vec<RegionalSettlement>,
    pub routes: Vec<RegionalRoute>,
    pub revision: u64,
}

impl SavedRegionRealms {
    #[must_use]
    pub fn from_generated(
        settings: RegionalRealmSettings,
        edits: RegionalEdits,
        world_realms_hash: String,
        next_id: u32,
        map: &RegionalPoliticalMap,
        revision: u64,
    ) -> Self {
        Self {
            settings,
            edits,
            world_realms_hash,
            outdated: false,
            next_id,
            settlements: map.settlements.clone(),
            routes: map.routes.clone(),
            revision,
        }
    }
}

/// Deterministic fingerprint of world political geometry/populations (ignoring pure renames so
/// renaming a world city, province, or realm never marks regional settlements outdated).
#[must_use]
pub fn world_realms_projection_hash(world: &SavedRealms) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    mix(&(world.cities.len() as u64).to_le_bytes());
    for c in &world.cities {
        mix(&c.id.to_le_bytes());
        mix(&norm_f64_bits(c.lat_deg).to_le_bytes());
        mix(&norm_f64_bits(c.lon_deg).to_le_bytes());
        mix(&norm_f64_bits(c.population).to_le_bytes());
        mix(&c.province.to_le_bytes());
    }
    mix(&(world.provinces.len() as u64).to_le_bytes());
    for p in &world.provinces {
        mix(&p.id.to_le_bytes());
        mix(&p.realm.unwrap_or(u32::MAX).to_le_bytes());
        mix(&norm_f64_bits(p.population).to_le_bytes());
    }
    mix(&(world.routes.len() as u64).to_le_bytes());
    for r in &world.routes {
        mix(&r.cities[0].to_le_bytes());
        mix(&r.cities[1].to_le_bytes());
        mix(&(r.line.len() as u64).to_le_bytes());
    }
    mix(&(world.borders.len() as u64).to_le_bytes());
    for b in &world.borders {
        mix(&b.provinces[0].unwrap_or(u32::MAX).to_le_bytes());
        mix(&b.provinces[1].unwrap_or(u32::MAX).to_le_bytes());
        mix(&(b.line.len() as u64).to_le_bytes());
    }
    format!("{h:016x}")
}

fn norm_f64_bits(v: f64) -> u64 {
    if v == 0.0 {
        0.0_f64.to_bits()
    } else {
        v.to_bits()
    }
}

/// Computes a [`RegionFrame`] neatly framing a single province (with margin), rejecting provinces
/// wider or taller than [`MAX_REGION_KM`].
pub fn frame_for_province(
    world: &SavedRealms,
    province_id: u32,
    world_cell_m: f64,
) -> Result<RegionFrame, EngineError> {
    if !world.provinces.iter().any(|p| p.id == province_id) {
        return Err(EngineError::InvalidRealmEdit {
            detail: format!("province {province_id} does not exist"),
        });
    }
    let set = HashSet::from([province_id]);
    frame_for_provinces(world, &set, world_cell_m, "province")
}

/// Computes a [`RegionFrame`] neatly framing a realm, returning an informative error if the realm
/// exceeds [`MAX_REGION_KM`] (`2000 km`) so the UI can offer framing one of its provinces instead.
pub fn frame_for_realm(
    world: &SavedRealms,
    realm_id: u32,
    world_cell_m: f64,
) -> Result<RegionFrame, EngineError> {
    if !world.realms.iter().any(|r| r.id == realm_id) {
        return Err(EngineError::InvalidRealmEdit {
            detail: format!("realm {realm_id} does not exist"),
        });
    }
    let set: HashSet<u32> = world
        .provinces
        .iter()
        .filter(|p| p.realm == Some(realm_id))
        .map(|p| p.id)
        .collect();
    if set.is_empty() {
        return Err(EngineError::InvalidRealmEdit {
            detail: format!("realm {realm_id} has no provinces"),
        });
    }
    frame_for_provinces(world, &set, world_cell_m, "realm")
}

fn frame_for_provinces(
    world: &SavedRealms,
    province_ids: &HashSet<u32>,
    world_cell_m: f64,
    label: &str,
) -> Result<RegionFrame, EngineError> {
    let mut pts: Vec<[f64; 3]> = Vec::new();
    for border in &world.borders {
        let touches = border
            .provinces
            .iter()
            .flatten()
            .any(|id| province_ids.contains(id));
        if touches {
            for &[lat, lon] in &border.line {
                pts.push(unit_at((f64::from(lat), f64::from(lon))));
            }
        }
    }
    for city in &world.cities {
        if province_ids.contains(&city.province) {
            pts.push(unit_at((city.lat_deg, city.lon_deg)));
        }
    }
    if pts.is_empty() {
        return Err(EngineError::InvalidRealmEdit {
            detail: format!("selected {label} has no border geometry"),
        });
    }
    let mut mean = [0.0_f64; 3];
    for p in &pts {
        for k in 0..3 {
            mean[k] += p[k];
        }
    }
    let norm = mean[0].hypot(mean[1]).hypot(mean[2]).max(1.0e-9);
    let center = mean.map(|v| v / norm);
    let (center_lat_deg, center_lon_deg) = lat_lon_deg_at(center);
    let proj = Projection::new(center_lat_deg, center_lon_deg);

    let (mut min_e, mut max_e) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_n, mut max_n) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in &pts {
        let (e, n) = proj.to_map(*p);
        min_e = min_e.min(e);
        max_e = max_e.max(e);
        min_n = min_n.min(n);
        max_n = max_n.max(n);
    }
    let raw_w_km = (max_e - min_e) * 1.0e-3;
    let raw_h_km = (max_n - min_n) * 1.0e-3;
    let margin_km = (world_cell_m * 1.0e-3).max(20.0);
    let width_km = (raw_w_km * 1.15).max(raw_w_km + 2.0 * margin_km);
    let height_km = (raw_h_km * 1.15).max(raw_h_km + 2.0 * margin_km);
    if width_km > f64::from(MAX_REGION_KM) || height_km > f64::from(MAX_REGION_KM) {
        return Err(EngineError::InvalidRealmEdit {
            detail: format!(
                "This {label} spans {:.0} × {:.0} km, which exceeds the {MAX_REGION_KM:.0} km regional map limit; create a regional map of one province or a custom frame instead",
                width_km.round(),
                height_km.round(),
            ),
        });
    }
    let mid_e = f64::midpoint(min_e, max_e);
    let mid_n = f64::midpoint(min_n, max_n);
    let (final_lat, final_lon) = proj.map_to_lat_lon(mid_e, mid_n);
    let min_km = f64::from(MIN_REGION_KM);
    let frame = RegionFrame {
        center_lat_deg: final_lat,
        center_lon_deg: final_lon,
        width_km: width_km.clamp(min_km, f64::from(MAX_REGION_KM)).round(),
        height_km: height_km.clamp(min_km, f64::from(MAX_REGION_KM)).round(),
    };
    frame.validate()?;
    Ok(frame)
}

/// Live-projects world borders, cities + urban footprints, and world routes onto `region`.
pub fn project_world_features(
    region: &Region,
    params: &PlanetParams,
    world: &SavedRealms,
    sea_ice_share: Option<&Grid<f32>>,
) -> Result<ProjectedWorldPolitical, EngineError> {
    let surface = surface::RegionalSurface::build(region, params, sea_ice_share)?;
    let mut travel = Travel::new(
        &surface.ground,
        TravelConfig::regional(surface.relief_reach_m),
    );
    travel.set_bank_discharge(surface.coarse_bank_discharge.clone());
    let projected = project::project_world(region, &surface, &mut travel, world);
    Ok(projected.political)
}

/// Generates regional towns, villages, urban footprints, and regional/minor roads for `region`,
/// conserving every province's in-frame world population budget.
#[expect(
    clippy::too_many_arguments,
    reason = "public entry point matching world realms generator inputs plus regional settings"
)]
pub fn generate_regional_realms(
    region: &Region,
    params: &PlanetParams,
    world: &SavedRealms,
    world_density: &Grid<f32>,
    sea_ice_share: Option<&Grid<f32>>,
    settings: RegionalRealmSettings,
    edits: &RegionalEdits,
    id_floor: u32,
    progress: Progress<'_>,
) -> Result<(RegionalPoliticalMap, u32), EngineError> {
    run_regional_realms(
        region,
        params,
        world,
        world_density,
        sea_ice_share,
        settings,
        edits,
        false,
        id_floor,
        progress,
    )
}

/// Recomputes populations, footprints, and roads while keeping only the settlements listed in
/// `edits` (used for incremental regional edits and **Update** after world changes).
#[expect(
    clippy::too_many_arguments,
    reason = "public entry point matching generate_regional_realms"
)]
pub fn recompute_regional_realms(
    region: &Region,
    params: &PlanetParams,
    world: &SavedRealms,
    world_density: &Grid<f32>,
    sea_ice_share: Option<&Grid<f32>>,
    settings: RegionalRealmSettings,
    edits: &RegionalEdits,
    id_floor: u32,
    progress: Progress<'_>,
) -> Result<(RegionalPoliticalMap, u32), EngineError> {
    run_regional_realms(
        region,
        params,
        world,
        world_density,
        sea_ice_share,
        settings,
        edits,
        true,
        id_floor,
        progress,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "shared implementation for generate and recompute"
)]
fn run_regional_realms(
    region: &Region,
    params: &PlanetParams,
    world: &SavedRealms,
    world_density: &Grid<f32>,
    sea_ice_share: Option<&Grid<f32>>,
    settings: RegionalRealmSettings,
    edits: &RegionalEdits,
    keep_only_fixed: bool,
    id_floor: u32,
    progress: Progress<'_>,
) -> Result<(RegionalPoliticalMap, u32), EngineError> {
    settings.validate()?;
    let mut timings = RegionalRealmTimings::default();

    let t0 = Instant::now();
    let surface = surface::RegionalSurface::build(region, params, sea_ice_share)?;
    timings.surface_ms = t0.elapsed().as_secs_f64() * 1.0e3;
    progress(0.1)?;

    let t1 = Instant::now();
    let mut travel = Travel::new(
        &surface.ground,
        TravelConfig::regional(surface.relief_reach_m),
    );
    travel.set_bank_discharge(surface.coarse_bank_discharge.clone());
    let mut projected = project::project_world(region, &surface, &mut travel, world);
    timings.project_ms = t1.elapsed().as_secs_f64() * 1.0e3;
    progress(0.2)?;

    let t2 = Instant::now();
    let (reconciled_people, people_per_km2, province_budgets) = placement::reconcile_habitability(
        region,
        &surface,
        &projected.province_of_coarse,
        world_density,
    )?
    .into_parts();
    let placed = placement::place_and_route(
        region,
        &surface,
        &mut travel,
        &mut projected,
        world,
        &reconciled_people,
        people_per_km2,
        &province_budgets,
        settings,
        edits,
        keep_only_fixed,
        id_floor,
        progress,
    )?;
    timings.placement_ms = t2.elapsed().as_secs_f64() * 1.0e3;

    let map = RegionalPoliticalMap {
        projected: projected.political,
        settlements: placed.settlements,
        settlement_footprints: placed.settlement_footprints,
        routes: placed.routes,
        people_per_km2: placed.people_per_km2,
        budgets: placed.budgets,
        trace_fallbacks: projected.trace_fallbacks,
        timings,
    };
    Ok((map, placed.next_id))
}

/// Computes urban footprints for saved regional settlements on `region` (used when reopening a
/// region with saved settlements without re-running placement).
#[must_use]
pub fn town_footprints_for_saved(
    region: &Region,
    world: &SavedRealms,
    world_routes: &[ProjectedWorldRoute],
    regional_routes: &[RegionalRoute],
    settlements: &[RegionalSettlement],
) -> Vec<(u32, UrbanFootprint)> {
    let finder = world.finder();
    let projection = region.projection();
    let road_mask = project::RoadMask::from_routes(region, world_routes, regional_routes);
    let banks = banks::WettedChannelMask::build(region, TravelConfig::default().navigable_m3ps);
    let mut out = Vec::new();
    for s in settlements {
        let (e, n) = projection.lat_lon_to_map(s.lat_deg, s.lon_deg);
        let (fx, fy) = project::fine_cell_clamped(region, e, n);
        let (fp, _) = project::grow_urban_footprint(
            region,
            (fx, fy),
            s.population,
            s.province,
            &finder,
            Some(&road_mask),
            Some(&banks),
        );
        if let Some(fp) = fp {
            out.push((s.id, fp));
        }
    }
    out
}

/// Fills of the regional **Realms** layer as classes in [`crate::palette::REALM_CLASS_COLORS`],
/// the same as on the world map.
pub fn regional_realm_fills(
    region: &Region,
    world: &SavedRealms,
    width: usize,
    height: usize,
) -> Result<Grid<u8>, EngineError> {
    let finder = world.finder();
    let projection = region.projection();
    let class_of_province = world.class_of_province();
    let west_m = -0.5 * region.frame.width_km * 1.0e3;
    let north_m = 0.5 * region.frame.height_km * 1.0e3;
    let dx_m = (region.frame.width_km * 1.0e3) / width.max(1) as f64;
    let dy_m = (region.frame.height_km * 1.0e3) / height.max(1) as f64;

    Grid::from_par_fn(width, height, |x, y| {
        let east_m = west_m + (x as f64 + 0.5) * dx_m;
        let north = north_m - (y as f64 + 0.5) * dy_m;
        let unbent = region.unbent_unit(projection.to_globe(east_m, north));
        let (lat, lon) = lat_lon_deg_at(unbent);
        finder
            .at(lat, lon)
            .and_then(|pid| class_of_province.get(&pid).copied())
            .unwrap_or(UNCLAIMED_CLASS)
    })
}

/// Computes reconciled regional `people/km²` on demand for the regional **Population** layer.
pub fn regional_population_grid(
    region: &Region,
    params: &PlanetParams,
    world: &SavedRealms,
    world_density: &Grid<f32>,
    sea_ice_share: Option<&Grid<f32>>,
) -> Result<Grid<f32>, EngineError> {
    let surface = surface::RegionalSurface::build_for_population(region, params, sea_ice_share)?;
    let finder = world.finder();
    let grid = &surface.ground.grid;
    let province_of_coarse: Vec<u32> = (0..grid.len())
        .into_par_iter()
        .map(|c| {
            let unbent = region.unbent_unit(grid.unit(c));
            let (lat, lon) = lat_lon_deg_at(unbent);
            finder.at(lat, lon).unwrap_or(NO_PROVINCE_ID)
        })
        .collect();
    let (_, people_per_km2, _) =
        placement::reconcile_habitability(region, &surface, &province_of_coarse, world_density)?
            .into_parts();
    Ok(people_per_km2)
}
