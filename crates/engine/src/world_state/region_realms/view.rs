//! What the user interface gets to know about the political layer of a region.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::error::EngineError;
use crate::realms::{
    ProjectedWorldPolitical, RegionalEndpoint, RegionalRealmSettings, RegionalRoute,
    RegionalSettlement, RouteLevel, RouteWay, SavedRealms, SavedRegionRealms, SettlementTier,
    UrbanFootprint, WaterSpan, province_at, town_footprints_for_saved,
};
use crate::regional::{Projection, Region};
use crate::world_state::WorldState;

/// Lightweight summary of a saved region's political layer on [`crate::world_state::RegionMeta`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionalRealmsMeta {
    pub settings: RegionalRealmSettings,
    pub outdated: bool,
    pub revision: u64,
    pub town_count: usize,
    pub village_count: usize,
    pub route_count: usize,
    pub fixed_count: usize,
    pub next_id: u32,
}

impl RegionalRealmsMeta {
    pub(in crate::world_state) fn from_saved(saved: &SavedRegionRealms) -> Self {
        let town_count = saved
            .settlements
            .iter()
            .filter(|s| s.tier == SettlementTier::Town)
            .count();
        let village_count = saved.settlements.len().saturating_sub(town_count);
        Self {
            settings: saved.settings,
            outdated: saved.outdated,
            revision: saved.revision,
            town_count,
            village_count,
            route_count: saved.routes.len(),
            fixed_count: saved.edits.settlements.len(),
            next_id: saved.next_id,
        }
    }
}

/// Regional route projected to planar map metres (`[east_m, north_m]`) for direct rendering.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionalRouteView {
    pub endpoints: [RegionalEndpoint; 2],
    pub way: RouteWay,
    pub level: RouteLevel,
    pub days: f64,
    pub traffic: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub water_spans: Vec<WaterSpan>,
    pub line_m: Vec<[f32; 2]>,
}

/// Regional settlement with both geographic coordinates and projected planar metres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionalSettlementView {
    #[serde(flatten)]
    pub settlement: RegionalSettlement,
    pub east_m: f64,
    pub north_m: f64,
    pub footprint: Option<UrbanFootprint>,
}

/// Full political view delivered to the regional map UI (live world projection + regional layer).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionRealmsView {
    pub projected: ProjectedWorldPolitical,
    pub settlements: Vec<RegionalSettlementView>,
    pub routes: Vec<RegionalRouteView>,
    pub settings: RegionalRealmSettings,
    pub outdated: bool,
    pub revision: u64,
    pub has_generated: bool,
    pub undo_depth: usize,
    pub redo_depth: usize,
}

impl RegionalRouteView {
    fn project(route: &RegionalRoute, projection: Projection) -> Self {
        Self {
            endpoints: route.endpoints,
            way: route.way,
            level: route.level,
            days: route.days,
            traffic: route.traffic,
            water_spans: route.water_spans.clone(),
            line_m: route.line_m(projection),
        }
    }
}

/// Places the settlements of a region on its map, in the provinces of today's world.
fn settlement_views(
    region: &Region,
    world: &SavedRealms,
    projected: &ProjectedWorldPolitical,
    saved: &SavedRegionRealms,
) -> Vec<RegionalSettlementView> {
    let mut footprints: HashMap<u32, UrbanFootprint> = town_footprints_for_saved(
        region,
        world,
        &projected.routes,
        &saved.routes,
        &saved.settlements,
    )
    .into_iter()
    .collect();
    let projection = region.projection();
    let finder = world.finder();
    saved
        .settlements
        .iter()
        .map(|s| {
            let (east_m, north_m) = projection.lat_lon_to_map(s.lat_deg, s.lon_deg);
            RegionalSettlementView {
                settlement: RegionalSettlement {
                    province: province_at(region, &finder, (east_m, north_m)),
                    ..s.clone()
                },
                east_m,
                north_m,
                footprint: footprints.remove(&s.id),
            }
        })
        .collect()
}

impl WorldState {
    /// Returns live-projected world features plus any generated regional towns, villages, and
    /// routes for the currently open region. Returns `Ok(None)` if the world has no political map.
    pub fn region_realms_view(&self) -> Result<Option<RegionRealmsView>, EngineError> {
        let Some(world) = self.realms.as_ref() else {
            return Ok(None);
        };
        let (id, region) = self.regions.active()?;
        let saved = self.regions.find(id)?.realms.as_ref();
        let projected = self.region_world_projection(world)?;
        let (undo_depth, redo_depth) = self
            .regions
            .realms_history
            .get(id)
            .map_or((0, 0), |h| (h.undo_depth(), h.redo_depth()));
        let projection = region.projection();

        Ok(Some(RegionRealmsView {
            settlements: saved.map_or_default(|s| settlement_views(region, world, &projected, s)),
            routes: saved.map_or_default(|s| {
                let project = |r| RegionalRouteView::project(r, projection);
                s.routes.iter().map(project).collect()
            }),
            settings: saved.map_or_default(|s| s.settings),
            outdated: saved.is_some_and(|s| s.outdated),
            revision: saved.map_or(0, |s| s.revision),
            has_generated: saved.is_some(),
            projected: (*projected).clone(),
            undo_depth,
            redo_depth,
        }))
    }
}
