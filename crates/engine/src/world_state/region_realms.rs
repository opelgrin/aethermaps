//! Regional political state, live projection, editing, and session undo for open regions.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::realms::{
    ProjectedWorldPolitical, RegionFocus, RegionalEdit, RegionalEditEffect, RegionalEdits,
    RegionalEndpoint, RegionalRealmSettings, RegionalSettlement, RouteLevel, RouteWay,
    SavedRegionRealms, SettlementTier, UrbanFootprint, WaterSpan, apply_regional_edit,
    edits_keeping_all, frame_for_province, frame_for_realm, generate_regional_realms,
    project_world_features, recompute_regional_realms, regional_population_grid,
    regional_realm_fills, town_footprints_for_saved, world_realms_projection_hash,
};
use crate::regional::RegionFrame;

use super::WorldState;
use super::types::{LayerId, WorldMeta};
use super::wire::{encode_f32_wire, encode_u8_wire};

/// Maximum regional realms undo steps kept per region during a session.
const MAX_REGION_REALMS_UNDO: usize = 64;
/// Maximum fill resolution (`width` or `height`) for the regional `Realms` colour texture.
const MAX_REGIONAL_FILL_SIDE: usize = 2_048;

/// Lightweight summary of a saved region's political layer on [`super::RegionMeta`].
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
    pub can_undo: bool,
    pub can_redo: bool,
}

impl RegionalRealmsMeta {
    pub(super) fn from_saved(saved: &SavedRegionRealms, can_undo: bool, can_redo: bool) -> Self {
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
            can_undo,
            can_redo,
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

/// Derived political data cached for the active open region, invalidated automatically whenever
/// the region id/revision or world political geometry hash changes.
#[derive(Debug, Default)]
pub(super) struct ActiveRegionRealmsCache {
    key: Option<(String, u64, String)>,
    projected: Option<ProjectedWorldPolitical>,
    population: Option<Grid<f32>>,
    realm_fills: Option<Grid<u8>>,
}

impl ActiveRegionRealmsCache {
    fn matches(&self, key: &(String, u64, String)) -> bool {
        self.key.as_ref() == Some(key)
    }

    fn ensure_key(&mut self, key: (String, u64, String)) {
        if self.key.as_ref() != Some(&key) {
            self.key = Some(key);
            self.projected = None;
            self.population = None;
            self.realm_fills = None;
        }
    }

    pub(super) fn seed(
        &mut self,
        key: (String, u64, String),
        projected: ProjectedWorldPolitical,
        population: Grid<f32>,
    ) {
        self.ensure_key(key);
        self.projected = Some(projected);
        self.population = Some(population);
    }
}

/// Session-local undo/redo stack for one region's settlements and roads (not saved to disk).
#[derive(Debug, Default)]
pub(super) struct RegionalRealmsHistory {
    undo: VecDeque<Option<SavedRegionRealms>>,
    redo: Vec<Option<SavedRegionRealms>>,
    /// Highest revision that this region has shown.
    revision: u64,
    next_id: u32,
}

impl RegionalRealmsHistory {
    pub(super) const fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub(super) const fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub(super) const fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    pub(super) const fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    pub(super) fn next_id_floor(&self, saved: Option<&SavedRegionRealms>) -> u32 {
        saved.map_or(self.next_id, |s| self.next_id.max(s.next_id))
    }

    pub(super) fn replace(
        &mut self,
        current: &mut Option<SavedRegionRealms>,
        next: Option<SavedRegionRealms>,
    ) {
        self.see(current.as_ref());
        self.redo.clear();
        self.undo.push_back(std::mem::replace(current, next));
        if self.undo.len() > MAX_REGION_REALMS_UNDO {
            self.undo.pop_front();
        }
        self.stamp(current);
    }

    pub(super) fn undo(&mut self, current: &mut Option<SavedRegionRealms>) -> bool {
        let Some(prev) = self.undo.pop_back() else {
            return false;
        };
        self.see(current.as_ref());
        self.redo.push(std::mem::replace(current, prev));
        self.stamp(current);
        true
    }

    pub(super) fn redo(&mut self, current: &mut Option<SavedRegionRealms>) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.see(current.as_ref());
        self.undo.push_back(std::mem::replace(current, next));
        self.stamp(current);
        true
    }

    /// Takes note of the revision on show, which a new or updated region and a loaded project set
    /// without this history.
    fn see(&mut self, shown: Option<&SavedRegionRealms>) {
        self.revision = self.revision.max(shown.map_or(0, |saved| saved.revision));
    }

    /// Gives what is now on show a revision that the region never had, so that views refresh.
    fn stamp(&mut self, current: &mut Option<SavedRegionRealms>) {
        self.revision += 1;
        if let Some(saved) = current {
            saved.revision = self.revision;
            self.next_id = self.next_id.max(saved.next_id);
            saved.next_id = self.next_id;
        }
    }
}

impl WorldState {
    /// Computes a regional frame tightly enclosing a world province or realm.
    pub fn frame_for_focus(&self, focus: RegionFocus) -> Result<RegionFrame, EngineError> {
        let realms = self.realms.as_ref().ok_or(EngineError::NoRealms)?;
        let world_cell_m = self.elevation.sculpted_grid().dy_m();
        match focus {
            RegionFocus::Province(id) => frame_for_province(realms, id, world_cell_m),
            RegionFocus::Realm(id) => frame_for_realm(realms, id, world_cell_m),
        }
    }

    /// Updates `outdated` on every saved region's regional settlements after world realms changed.
    /// Pure world renames leave the projection hash unchanged and never mark regions outdated.
    pub(super) fn refresh_region_realms_outdated(&mut self) {
        let current_hash = self.realms.as_ref().map(world_realms_projection_hash);
        for entry in &mut self.regions.entries {
            if let Some(saved) = &mut entry.realms {
                saved.outdated = current_hash
                    .as_deref()
                    .is_some_and(|h| h != saved.world_realms_hash);
            }
        }
    }

    /// Encodes a regional layer, supporting both terrain/climate layers and political layers
    /// (`Realms` and `Population`), using the open region's derived political cache.
    pub fn region_layer_wire_bytes(
        &self,
        layer: LayerId,
        month: Option<usize>,
    ) -> Result<Vec<u8>, EngineError> {
        let map = self.region()?;
        match layer {
            LayerId::Realms => {
                let world = self.realms.as_ref().ok_or(EngineError::NoRealms)?;
                let cache_key = self.active_region_realms_key(world)?;
                if let Ok(guard) = self.regions.realms_cache.lock()
                    && guard.matches(&cache_key)
                    && let Some(fills) = guard.realm_fills.as_ref()
                {
                    return Ok(encode_u8_wire(fills));
                }
                let region = map.raw_region();
                let (w, h) = (region.elevation_m.width(), region.elevation_m.height());
                let max_side = w.max(h);
                let (fw, fh) = if max_side > MAX_REGIONAL_FILL_SIDE {
                    let scale = MAX_REGIONAL_FILL_SIDE as f64 / max_side as f64;
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "scaled regional fill dimensions are positive and <= MAX_REGIONAL_FILL_SIDE"
                    )]
                    let scaled = (
                        ((w as f64 * scale).round() as usize).max(1),
                        ((h as f64 * scale).round() as usize).max(1),
                    );
                    scaled
                } else {
                    (w, h)
                };
                let fills = regional_realm_fills(region, world, fw, fh)?;
                let bytes = encode_u8_wire(&fills);
                if let Ok(mut guard) = self.regions.realms_cache.lock() {
                    guard.ensure_key(cache_key);
                    guard.realm_fills = Some(fills);
                }
                Ok(bytes)
            }
            LayerId::Population => {
                let world = self.realms.as_ref().ok_or(EngineError::NoRealms)?;
                let cache_key = self.active_region_realms_key(world)?;
                if let Ok(guard) = self.regions.realms_cache.lock()
                    && guard.matches(&cache_key)
                    && let Some(pop) = guard.population.as_ref()
                {
                    return Ok(encode_f32_wire(pop));
                }
                let world_density = self.realms_population_grid_arc()?;
                let ice = self.yearly_sea_ice_share();
                let pop = regional_population_grid(
                    map.raw_region(),
                    &self.params,
                    world,
                    &world_density,
                    ice.as_ref(),
                )?;
                let bytes = encode_f32_wire(&pop);
                if let Ok(mut guard) = self.regions.realms_cache.lock() {
                    guard.ensure_key(cache_key);
                    guard.population = Some(pop);
                }
                Ok(bytes)
            }
            _ => map.layer_wire_bytes(layer, month),
        }
    }

    fn active_region_realms_key(
        &self,
        world: &crate::realms::SavedRealms,
    ) -> Result<(String, u64, String), EngineError> {
        let (id, _) = self.regions.active.as_ref().ok_or(EngineError::NoRegion)?;
        let entry = self.regions.find(id)?;
        Ok((
            id.clone(),
            entry.meta().revision,
            world_realms_projection_hash(world),
        ))
    }

    pub(super) fn seed_region_realms_cache(
        &self,
        region_id: &str,
        region_revision: u64,
        world_hash: String,
        projected: ProjectedWorldPolitical,
        population: Grid<f32>,
    ) {
        if let Ok(mut guard) = self.regions.realms_cache.lock() {
            guard.seed(
                (region_id.to_string(), region_revision, world_hash),
                projected,
                population,
            );
        }
    }

    fn cached_world_projection(
        &self,
        id: &str,
        region_revision: u64,
        region: &crate::regional::Region,
        world: &crate::realms::SavedRealms,
    ) -> Result<ProjectedWorldPolitical, EngineError> {
        let cache_key = (
            id.to_string(),
            region_revision,
            world_realms_projection_hash(world),
        );
        if let Ok(guard) = self.regions.realms_cache.lock()
            && guard.matches(&cache_key)
            && let Some(cached) = guard.projected.as_ref()
        {
            return Ok(cached.clone());
        }
        let ice = self.yearly_sea_ice_share();
        let computed = project_world_features(region, &self.params, world, ice.as_ref())?;
        if let Ok(mut guard) = self.regions.realms_cache.lock() {
            guard.ensure_key(cache_key);
            guard.projected = Some(computed.clone());
        }
        Ok(computed)
    }

    /// Returns live-projected world features plus any generated regional towns, villages, and
    /// routes for the currently open region. Returns `Ok(None)` if the world has no political map.
    pub fn region_realms_view(&self) -> Result<Option<RegionRealmsView>, EngineError> {
        let Some(world) = self.realms.as_ref() else {
            return Ok(None);
        };
        let (id, region) = self.regions.active.as_ref().ok_or(EngineError::NoRegion)?;
        let entry = self.regions.find(id)?;
        let projected = self.cached_world_projection(id, entry.meta().revision, region, world)?;
        let proj = region.projection();
        let (undo_depth, redo_depth) = self
            .regions
            .realms_history
            .get(id)
            .map_or((0, 0), |h| (h.undo_depth(), h.redo_depth()));

        let Some(saved) = entry.realms.as_ref() else {
            return Ok(Some(RegionRealmsView {
                projected,
                settlements: Vec::new(),
                routes: Vec::new(),
                settings: RegionalRealmSettings::default(),
                outdated: false,
                revision: 0,
                has_generated: false,
                undo_depth,
                redo_depth,
            }));
        };

        let footprints: std::collections::HashMap<u32, UrbanFootprint> = town_footprints_for_saved(
            region,
            world,
            &projected.routes,
            &saved.routes,
            &saved.settlements,
        )
        .into_iter()
        .collect();
        let finder = world.finder();
        let settlements = saved
            .settlements
            .iter()
            .map(|s| {
                let (east_m, north_m) = proj.lat_lon_to_map(s.lat_deg, s.lon_deg);
                let mut settlement = s.clone();
                // Keep province assignment live against current world borders.
                let unbent = region.unbent_unit(proj.to_globe(east_m, north_m));
                let (ulat, ulon) = (
                    unbent[2].clamp(-1.0, 1.0).asin().to_degrees(),
                    unbent[1].atan2(unbent[0]).to_degrees(),
                );
                settlement.province = finder.at(ulat, ulon);
                RegionalSettlementView {
                    footprint: footprints.get(&s.id).cloned(),
                    settlement,
                    east_m,
                    north_m,
                }
            })
            .collect();
        let routes = saved
            .routes
            .iter()
            .map(|r| {
                let line_m = r
                    .line
                    .iter()
                    .map(|&[lat, lon]| {
                        let (e, n) = proj.lat_lon_to_map(f64::from(lat), f64::from(lon));
                        [to_f32(e), to_f32(n)]
                    })
                    .collect();
                RegionalRouteView {
                    endpoints: r.endpoints,
                    way: r.way,
                    level: r.level,
                    days: r.days,
                    traffic: r.traffic,
                    water_spans: r.water_spans.clone(),
                    line_m,
                }
            })
            .collect();

        Ok(Some(RegionRealmsView {
            projected,
            settlements,
            routes,
            settings: saved.settings,
            outdated: saved.outdated,
            revision: saved.revision,
            has_generated: true,
            undo_depth,
            redo_depth,
        }))
    }

    /// Generates regional towns, villages, and roads for the currently open region, keeping any
    /// user-fixed regional edits.
    pub fn generate_region_realms(
        &mut self,
        settings: RegionalRealmSettings,
    ) -> Result<WorldMeta, EngineError> {
        settings.validate()?;
        let world = self.realms.as_ref().ok_or(EngineError::NoRealms)?.clone();
        let world_density = self.realms_population_grid_arc()?;
        let ice = self.yearly_sea_ice_share();
        let (id, region) = self
            .regions
            .active
            .as_ref()
            .ok_or(EngineError::NoRegion)
            .map(|(id, r)| (id.clone(), std::sync::Arc::clone(r)))?;
        let entry = self.regions.find(&id)?;
        let region_revision = entry.meta().revision;
        let edits = entry.realms.as_ref().map_or_default(|s| s.edits.clone());
        let id_floor = self
            .regions
            .realms_history
            .get(&id)
            .map_or(0, |h| h.next_id_floor(entry.realms.as_ref()));

        let (map, next_id) = generate_regional_realms(
            &region,
            &self.params,
            &world,
            &world_density,
            ice.as_ref(),
            settings,
            &edits,
            id_floor,
            &mut |_| Ok(()),
        )?;
        let hash = world_realms_projection_hash(&world);
        let next =
            SavedRegionRealms::from_generated(settings, edits, hash.clone(), next_id, &map, 0);
        self.seed_region_realms_cache(
            &id,
            region_revision,
            hash,
            map.projected,
            map.people_per_km2,
        );
        self.replace_region_realms(&id, Some(next))?;
        Ok(self.meta())
    }

    /// Updates regional settlements for the open region after world changes, keeping all existing
    /// towns and villages while recomputing populations, footprints, and roads.
    pub fn update_region_realms(&mut self) -> Result<WorldMeta, EngineError> {
        let world = self.realms.as_ref().ok_or(EngineError::NoRealms)?.clone();
        let world_density = self.realms_population_grid_arc()?;
        let ice = self.yearly_sea_ice_share();
        let (id, region) = self
            .regions
            .active
            .as_ref()
            .ok_or(EngineError::NoRegion)
            .map(|(id, r)| (id.clone(), std::sync::Arc::clone(r)))?;
        let entry = self.regions.find(&id)?;
        let region_revision = entry.meta().revision;
        let existing = entry.realms.as_ref().ok_or(EngineError::NoRealms)?.clone();
        let keep_all = edits_keeping_all(&existing);
        let id_floor = self
            .regions
            .realms_history
            .get(&id)
            .map_or(existing.next_id, |h| h.next_id_floor(Some(&existing)));

        let (map, next_id) = recompute_regional_realms(
            &region,
            &self.params,
            &world,
            &world_density,
            ice.as_ref(),
            existing.settings,
            &keep_all,
            id_floor,
            &mut |_| Ok(()),
        )?;
        let hash = world_realms_projection_hash(&world);
        // Preserve user's saved `edits` (not `keep_all`) so future Generate still regenerates unfixed sites.
        let mut updated = SavedRegionRealms::from_generated(
            existing.settings,
            existing.edits,
            hash.clone(),
            next_id,
            &map,
            0,
        );
        let fixed_ids: std::collections::HashSet<u32> =
            updated.edits.settlements.iter().map(|f| f.id).collect();
        for s in &mut updated.settlements {
            s.is_fixed = fixed_ids.contains(&s.id);
        }
        self.seed_region_realms_cache(
            &id,
            region_revision,
            hash,
            map.projected,
            map.people_per_km2,
        );
        self.replace_region_realms(&id, Some(updated))?;
        Ok(self.meta())
    }

    /// Applies one user edit to the open region's towns or villages.
    pub fn edit_region_realms(&mut self, edit: RegionalEdit) -> Result<WorldMeta, EngineError> {
        let world = self.realms.as_ref().ok_or(EngineError::NoRealms)?.clone();
        let (id, region) = self
            .regions
            .active
            .as_ref()
            .ok_or(EngineError::NoRegion)
            .map(|(id, r)| (id.clone(), std::sync::Arc::clone(r)))?;
        let entry = self.regions.find(&id)?;
        let region_revision = entry.meta().revision;
        let mut working = entry.realms.clone().unwrap_or_else(|| SavedRegionRealms {
            settings: RegionalRealmSettings::default(),
            edits: RegionalEdits::default(),
            world_realms_hash: world_realms_projection_hash(&world),
            outdated: false,
            next_id: 0,
            settlements: Vec::new(),
            routes: Vec::new(),
            revision: 0,
        });
        let effect = apply_regional_edit(&mut working, edit)?;
        match effect {
            RegionalEditEffect::InPlace => {
                self.replace_region_realms(&id, Some(working))?;
            }
            RegionalEditEffect::Recompute => {
                let world_density = self.realms_population_grid_arc()?;
                let ice = self.yearly_sea_ice_share();
                let keep_all = edits_keeping_all(&working);
                let id_floor = self
                    .regions
                    .realms_history
                    .get(&id)
                    .map_or(working.next_id, |h| h.next_id_floor(Some(&working)));
                let (map, next_id) = recompute_regional_realms(
                    &region,
                    &self.params,
                    &world,
                    &world_density,
                    ice.as_ref(),
                    working.settings,
                    &keep_all,
                    id_floor,
                    &mut |_| Ok(()),
                )?;
                let hash = world_realms_projection_hash(&world);
                let mut updated = SavedRegionRealms::from_generated(
                    working.settings,
                    working.edits,
                    hash.clone(),
                    next_id,
                    &map,
                    0,
                );
                let fixed_ids: std::collections::HashSet<u32> =
                    updated.edits.settlements.iter().map(|f| f.id).collect();
                for s in &mut updated.settlements {
                    s.is_fixed = fixed_ids.contains(&s.id);
                }
                self.seed_region_realms_cache(
                    &id,
                    region_revision,
                    hash,
                    map.projected,
                    map.people_per_km2,
                );
                self.replace_region_realms(&id, Some(updated))?;
            }
        }
        Ok(self.meta())
    }

    /// Undoes the last regional settlement edit for the open region.
    pub fn undo_region_realms(&mut self) -> Result<WorldMeta, EngineError> {
        let id = self
            .regions
            .active
            .as_ref()
            .ok_or(EngineError::NoRegion)?
            .0
            .clone();
        let regions = &mut self.regions;
        if let Some(history) = regions.realms_history.get_mut(&id) {
            let entry = regions
                .entries
                .iter_mut()
                .find(|e| e.id() == id)
                .ok_or_else(|| EngineError::RegionNotFound { id: id.clone() })?;
            history.undo(&mut entry.realms);
        }
        Ok(self.meta())
    }

    /// Redoes an undone regional settlement edit for the open region.
    pub fn redo_region_realms(&mut self) -> Result<WorldMeta, EngineError> {
        let id = self
            .regions
            .active
            .as_ref()
            .ok_or(EngineError::NoRegion)?
            .0
            .clone();
        let regions = &mut self.regions;
        if let Some(history) = regions.realms_history.get_mut(&id) {
            let entry = regions
                .entries
                .iter_mut()
                .find(|e| e.id() == id)
                .ok_or_else(|| EngineError::RegionNotFound { id: id.clone() })?;
            history.redo(&mut entry.realms);
        }
        Ok(self.meta())
    }

    fn replace_region_realms(
        &mut self,
        id: &str,
        next: Option<SavedRegionRealms>,
    ) -> Result<(), EngineError> {
        let regions = &mut self.regions;
        let entry = regions
            .entries
            .iter_mut()
            .find(|e| e.id() == id)
            .ok_or_else(|| EngineError::RegionNotFound { id: id.to_owned() })?;
        let history = regions.realms_history.entry(id.to_owned()).or_default();
        history.replace(&mut entry.realms, next);
        Ok(())
    }

    pub(super) fn yearly_sea_ice_share(&self) -> Option<Grid<f32>> {
        let monthly = &self.cache.as_ref()?.climate.ocean.sea_ice_fraction_monthly;
        let first = monthly.first()?;
        let inv = 1.0 / monthly.len() as f64;
        Grid::from_fn(first.width(), first.height(), |x, y| {
            let sum: f64 = monthly.iter().map(|m| f64::from(*m.get(x, y))).sum();
            to_f32(sum * inv)
        })
        .ok()
    }
}

#[cfg(test)]
mod tests {
    use crate::climate::{NoopObserver, SimConfig};
    use crate::params::PlanetParams;
    use crate::realms::{
        RealmEdit, RealmSettings, RegionFocus, RegionalEdit, RegionalRealmSettings,
    };
    use crate::regional::{RegionDetail, RegionSettings, with_test_working_cells};
    use crate::world_state::{LayerId, RegionSpec, WorldState};

    fn build_world_with_open_region() -> (WorldState, u32, u32) {
        let mut world = WorldState::new_procedural("RegionRealmsTest", 256, 128, 7).expect("world");
        world
            .run_simulation(
                PlanetParams::default(),
                Some(SimConfig::new(36, 18)),
                &mut NoopObserver,
            )
            .expect("sim");
        world
            .generate_realms(RealmSettings::default(), None)
            .expect("world realms");
        let city = world
            .realms()
            .expect("realms")
            .cities
            .iter()
            .max_by(|a, b| a.population.total_cmp(&b.population))
            .expect("city");
        let (city_id, prov_id) = (city.id, city.province);
        let frame = world
            .frame_for_focus(RegionFocus::Province(prov_id))
            .unwrap_or(crate::regional::RegionFrame {
                center_lat_deg: city.lat_deg,
                center_lon_deg: city.lon_deg,
                width_km: 420.0,
                height_km: 320.0,
            });
        let spec = RegionSpec {
            name: "Focus Province".to_owned(),
            frame,
            detail: RegionDetail::Draft,
            settings: RegionSettings::default(),
            focus: Some(RegionFocus::Province(prov_id)),
        };
        let prep = world.prepare_region(spec).expect("prepare");
        let (region, terrain) =
            crate::regional::build_region(&prep.snapshot, prep.spec.settings, |_| Ok(()))
                .expect("build");
        let built_realms = prep
            .realms_build
            .as_ref()
            .map(|rb| rb.run(&region, &mut |_| Ok(())).expect("auto realms"));
        world
            .commit_region(prep, terrain, region, built_realms)
            .expect("commit");
        (world, city_id, prov_id)
    }

    #[test]
    fn every_change_to_a_region_raises_its_revision() {
        with_test_working_cells(20_000, || {
            let (mut world, _, _) = build_world_with_open_region();
            let revision = |world: &WorldState| {
                let meta = world.meta().region.expect("region").realms_meta;
                meta.expect("settlements").revision
            };
            let town = |world: &WorldState| {
                let view = world.region_realms_view().expect("view").expect("realms");
                view.settlements[0].settlement.id
            };
            let rename = |world: &mut WorldState, name: &str| {
                let edit = RegionalEdit::Rename {
                    settlement: town(world),
                    name: name.to_owned(),
                };
                world.edit_region_realms(edit).expect("rename");
            };
            let mut shown = vec![revision(&world)];
            // The first change matters most: a new region has a revision but no history yet.
            rename(&mut world, "Millbrook");
            shown.push(revision(&world));
            world.undo_region_realms().expect("undo");
            shown.push(revision(&world));
            world.redo_region_realms().expect("redo");
            shown.push(revision(&world));
            world
                .generate_region_realms(RegionalRealmSettings::default())
                .expect("generate");
            shown.push(revision(&world));

            assert!(
                shown.is_sorted_by(|a, b| a < b),
                "a change kept an old revision: {shown:?}"
            );

            // So does the first change after opening a saved project.
            let bytes = world.save_project_bytes().expect("save");
            world.load_project_bytes(&bytes).expect("load");
            let id = world.saved_regions()[0].meta().id;
            let prepared = world.prepare_open_region(&id).expect("prepare");
            let region = crate::regional::reopen_region(&prepared.snapshot, &prepared.terrain)
                .expect("open");
            world
                .commit_open_region(&id, &prepared, region)
                .expect("commit");
            let opened = revision(&world);
            rename(&mut world, "Oakford");
            assert!(revision(&world) > opened, "opened at {opened}");
        });
    }

    #[test]
    fn regional_realms_persist_roundtrip_undo_and_sync_world_renames() {
        with_test_working_cells(40_000, || {
            let (mut world, city_id, prov_id) = build_world_with_open_region();
            // Creating a region on a world with realms auto-generates regional settlements.
            let initial_meta = world.meta();
            let reg_meta = initial_meta.region.as_ref().expect("open region");
            assert_eq!(reg_meta.spec.focus, Some(RegionFocus::Province(prov_id)));
            assert!(
                reg_meta.realms_meta.is_some(),
                "expected settlements auto-generated on region creation"
            );

            // Regenerating with explicit settings also works and updates the region.
            let meta = world
                .generate_region_realms(RegionalRealmSettings::default())
                .expect("gen regional realms");
            let reg_meta = meta.region.as_ref().expect("open region");
            assert!(reg_meta.realms_meta.is_some());

            let view = world.region_realms_view().expect("view").expect("realms");
            assert!(view.has_generated);
            assert!(
                !view.settlements.is_empty(),
                "expected regional settlements"
            );
            assert!(
                !world
                    .region_layer_wire_bytes(LayerId::Realms, None)
                    .expect("fills")
                    .is_empty(),
                "expected regional realms fills"
            );
            assert!(
                !world
                    .region_layer_wire_bytes(LayerId::Population, None)
                    .expect("pop")
                    .is_empty(),
                "expected regional population layer"
            );

            let first_id = view.settlements[0].settlement.id;
            let orig_name = view.settlements[0].settlement.name.clone();
            world
                .edit_region_realms(RegionalEdit::Rename {
                    settlement: first_id,
                    name: "Millbrook".to_owned(),
                })
                .expect("rename town");
            let renamed = world.region_realms_view().expect("view").expect("realms");
            assert_eq!(renamed.settlements[0].settlement.name, "Millbrook");
            assert!(renamed.undo_depth > 0);
            world.undo_region_realms().expect("undo");
            assert_eq!(
                world
                    .region_realms_view()
                    .expect("view")
                    .expect("realms")
                    .settlements[0]
                    .settlement
                    .name,
                orig_name
            );
            world.redo_region_realms().expect("redo");

            world
                .edit_realms(&RealmEdit::RenameCity {
                    id: city_id,
                    name: "Grand Capital".to_owned(),
                })
                .expect("rename world city");
            let reg_after = world.meta().region.expect("region");
            assert!(!reg_after.outdated);
            assert!(!reg_after.realms_meta.expect("meta").outdated);

            let bytes = world.save_project_bytes().expect("save");
            let mut reloaded = WorldState::new_procedural("Empty", 256, 128, 1).expect("empty");
            reloaded.load_project_bytes(&bytes).expect("load");
            let saved = &reloaded.saved_regions()[0];
            assert_eq!(
                saved.meta().spec.focus,
                Some(RegionFocus::Province(prov_id))
            );
            let loaded_realms = saved.realms().expect("saved regional realms");
            assert_eq!(loaded_realms.settlements[0].name, "Millbrook");
            assert!(!loaded_realms.outdated);
        });
    }
}
