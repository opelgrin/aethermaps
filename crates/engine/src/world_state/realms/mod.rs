//! Political map (cities, routes, provinces, realms) saved with the world.

mod history;

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::climate::SimClimate;
use crate::edit_products::EditProducts;
use crate::error::EngineError;
use crate::grid::Grid;
use crate::params::PlanetParams;
use crate::realms::{
    ClosedLand, EditEffect, Progress, RealmEdit, RealmEdits, RealmIdCounters, RealmSettings,
    RealmWorld, SavedRealms, compute_people_per_km2, generate_realms_with_ids, realms_input_hash,
    recompute_realms_with_ids,
};

use super::WorldState;
use super::cache::SimulationCache;
use super::types::WorldMeta;

pub(super) use history::RealmsHistory;

/// Columns of the realms layer for each column of the edit grid.
const FINER_FILLS: usize = 2;
/// Most columns of the realms layer.
const MAX_FILL_WIDTH: usize = 4_096;

/// Lightweight summary of a world's saved political map for [`WorldMeta`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RealmsMeta {
    pub settings: RealmSettings,
    pub input_hash: String,
    pub outdated: bool,
    pub revision: u64,
    pub city_count: usize,
    pub flooded_city_count: usize,
    pub province_count: usize,
    pub realm_count: usize,
    pub route_count: usize,
    pub border_count: usize,
    /// IDs that the next city, province, and realm of the user get.
    pub next_ids: RealmIdCounters,
    /// What the next generated map keeps, with everything that locked realms hold.
    pub fixed_city_count: usize,
    pub fixed_province_count: usize,
    pub fixed_realm_count: usize,
}

impl RealmsMeta {
    pub(crate) fn from_saved(saved: &SavedRealms) -> Self {
        let pinned = saved.pinned();
        Self {
            settings: saved.settings,
            input_hash: saved.input_hash.clone(),
            outdated: saved.outdated,
            revision: saved.revision,
            city_count: saved.cities.len(),
            flooded_city_count: saved.flooded_city_count(),
            province_count: saved.provinces.len(),
            realm_count: saved.realms.len(),
            route_count: saved.routes.len(),
            border_count: saved.borders.len(),
            next_ids: saved.next_ids,
            fixed_city_count: pinned.cities.len(),
            fixed_province_count: pinned.provinces.len(),
            fixed_realm_count: pinned.realms.len(),
        }
    }
}

/// Progress of a political map being made.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct RealmsProgress {
    /// Finished share of the work (`0.0..=1.0`).
    pub fraction: f64,
}

/// How to make the next political map.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RealmsTask {
    /// Chooses everything anew except what the user fixed. Without edits of its own, it keeps
    /// those of the current map.
    Generate(RealmSettings, Option<RealmEdits>),
    /// Keeps the cities, provinces, and realms of the current map and redoes the rest on the world
    /// of today.
    Update,
}

/// What an edit of the political map comes to.
#[derive(Debug)]
pub(crate) enum RealmsStep {
    Done(Box<WorldMeta>),
    /// Land moved, so the map has to be made once more.
    Recompute(Box<PreparedRealms>),
}

/// The finished simulation that a political map is made from, shared with the world.
#[derive(Debug, Clone)]
struct RealmSource {
    elevation_m: Arc<Grid<f32>>,
    surface_elevation_m: Arc<Grid<f32>>,
    edit_products: Arc<EditProducts>,
    climate: Arc<SimClimate>,
    params: PlanetParams,
}

impl RealmSource {
    fn new(cache: &SimulationCache, params: PlanetParams) -> Self {
        Self {
            elevation_m: Arc::clone(&cache.effective_edit),
            surface_elevation_m: Arc::clone(cache.climate_elev_m()),
            edit_products: Arc::clone(&cache.edit_products),
            climate: Arc::clone(&cache.climate),
            params,
        }
    }

    fn world(&self) -> RealmWorld<'_> {
        RealmWorld {
            elevation_m: &self.elevation_m,
            surface_elevation_m: &self.surface_elevation_m,
            hydrology: &self.edit_products.hydrology,
            climate: &self.climate,
            params: &self.params,
        }
    }
}

/// What a new political map starts from.
#[derive(Debug)]
enum Base {
    /// What stays on a map that is otherwise new, and the land that gets no new cities.
    Pins(Box<RealmEdits>, Option<ClosedLand>),
    /// The map whose cities, provinces, and realms stay.
    Map(Box<SavedRealms>),
}

/// Everything that making a political map needs, so that it can run without the world.
#[derive(Debug)]
pub(crate) struct PreparedRealms {
    source: RealmSource,
    settings: RealmSettings,
    /// What the user fixed, as it is saved with the map.
    edits: RealmEdits,
    base: Base,
    id_floor: RealmIdCounters,
    input_hash: String,
}

impl PreparedRealms {
    /// Makes the map. `progress` receives the finished share of the work and may stop it.
    pub(crate) fn run(self, progress: Progress<'_>) -> Result<SavedRealms, EngineError> {
        let world = self.source.world();
        let (map, next_ids) = match &self.base {
            Base::Map(previous) => {
                recompute_realms_with_ids(&world, previous, self.id_floor, progress)?
            }
            Base::Pins(pins, closed) => generate_realms_with_ids(
                &world,
                &self.settings,
                pins,
                closed.as_ref(),
                self.id_floor,
                progress,
            )?,
        };
        progress(1.0)?;
        // The world counts its revisions when the map is saved.
        let revision = 0;
        Ok(SavedRealms::from_generated(
            self.settings,
            self.edits,
            self.input_hash,
            next_ids,
            map,
            revision,
        ))
    }
}

impl WorldState {
    /// The political map saved with this world, if any.
    #[must_use]
    pub const fn realms(&self) -> Option<&SavedRealms> {
        self.realms.as_ref()
    }

    pub(crate) fn realms_meta(&self) -> Option<RealmsMeta> {
        self.realms.as_ref().map(RealmsMeta::from_saved)
    }

    /// Takes what a new political map needs from the world, whose simulation has to be up to date.
    ///
    /// Permanent ID counters go on from the current map, so that the IDs of what is gone are never
    /// used again.
    pub(crate) fn prepare_realms(&self, task: RealmsTask) -> Result<PreparedRealms, EngineError> {
        match task {
            RealmsTask::Generate(settings, edits) => {
                settings.validate()?;
                let (edits, base) = match (edits, self.realms.as_ref()) {
                    (Some(edits), _) => (edits.clone(), Base::Pins(Box::new(edits), None)),
                    (None, Some(saved)) => {
                        let base = Base::Pins(Box::new(saved.pinned()), saved.closed_land());
                        (saved.edits.clone(), base)
                    }
                    (None, None) => {
                        let none = RealmEdits::default();
                        (none.clone(), Base::Pins(Box::new(none), None))
                    }
                };
                self.prepare_from(settings, edits, base)
            }
            RealmsTask::Update => {
                let previous = self.realms.as_ref().ok_or(EngineError::NoRealms)?;
                self.prepare_recompute(previous.clone())
            }
        }
    }

    fn prepare_recompute(&self, map: SavedRealms) -> Result<PreparedRealms, EngineError> {
        let (settings, edits) = (map.settings, map.edits.clone());
        self.prepare_from(settings, edits, Base::Map(Box::new(map)))
    }

    fn prepare_from(
        &self,
        settings: RealmSettings,
        edits: RealmEdits,
        base: Base,
    ) -> Result<PreparedRealms, EngineError> {
        Ok(PreparedRealms {
            source: RealmSource::new(self.region_source()?, self.params),
            settings,
            edits,
            base,
            id_floor: self.realms_history.next_ids(),
            input_hash: realms_input_hash(&self.elevation, &self.params, self.sim_config),
        })
    }

    /// Applies an edit of the user to the political map, or prepares to if land moves with it.
    ///
    /// Only the latter needs an up-to-date simulation.
    pub(crate) fn begin_realm_edit(&mut self, edit: &RealmEdit) -> Result<RealmsStep, EngineError> {
        let current = self.realms.as_ref().ok_or(EngineError::NoRealms)?;
        let mut map = current.clone();
        match map.apply_edit(edit, |lat, lon| self.is_dry(lat, lon))? {
            EditEffect::Done if map == *current => Ok(RealmsStep::Done(Box::new(self.meta()))),
            EditEffect::Done => Ok(RealmsStep::Done(Box::new(self.commit_realms(map)))),
            EditEffect::MovesLand => {
                let prepared = self.prepare_recompute(map)?;
                Ok(RealmsStep::Recompute(Box::new(prepared)))
            }
        }
    }

    /// Whether a place (`deg`) lies above the sea and outside of the lakes that are known.
    fn is_dry(&self, lat_deg: f64, lon_deg: f64) -> bool {
        let (x, y) = self
            .elevation
            .sculpted_grid()
            .nearest_cell(lat_deg, lon_deg);
        let sea_offset = self.params.sea_level_offset_m;
        self.elevation.effective_elevation_m(x, y, sea_offset) >= 0.0
            && self
                .cache
                .as_ref()
                .is_none_or(|c| *c.edit_products.hydrology.lake_mask.get(x, y) == 0)
    }

    /// Saves a finished political map in place of the current one, which can be undone. The world
    /// may have changed while it was made, which leaves it outdated.
    pub(crate) fn commit_realms(&mut self, map: SavedRealms) -> WorldMeta {
        self.realms_history.replace(&mut self.realms, Some(map));
        self.refresh_realms_outdated();
        self.refresh_region_realms_outdated();
        self.meta()
    }

    /// Goes back to the political map before the last change to it, if there is one.
    pub fn undo_realms(&mut self) -> WorldMeta {
        if self.realms_history.undo(&mut self.realms) {
            self.refresh_realms_outdated();
            self.refresh_region_realms_outdated();
        }
        self.meta()
    }

    /// Takes back one [`Self::undo_realms`], if there is one.
    pub fn redo_realms(&mut self) -> WorldMeta {
        if self.realms_history.redo(&mut self.realms) {
            self.refresh_realms_outdated();
            self.refresh_region_realms_outdated();
        }
        self.meta()
    }

    /// Applies one edit of the user to the political map and pins what it concerns.
    pub fn edit_realms(&mut self, edit: &RealmEdit) -> Result<WorldMeta, EngineError> {
        match self.begin_realm_edit(edit)? {
            RealmsStep::Done(meta) => Ok(*meta),
            RealmsStep::Recompute(prepared) => {
                let map = prepared.run(&mut |_| Ok(()))?;
                Ok(self.commit_realms(map))
            }
        }
    }

    /// Generates a fresh political map from the current up-to-date simulation.
    ///
    /// When `edits` is `None`, keeps the current user-fixed edits (if a map exists).
    pub fn generate_realms(
        &mut self,
        settings: RealmSettings,
        edits: Option<RealmEdits>,
    ) -> Result<WorldMeta, EngineError> {
        let prepared = self.prepare_realms(RealmsTask::Generate(settings, edits))?;
        let map = prepared.run(&mut |_| Ok(()))?;
        Ok(self.commit_realms(map))
    }

    /// Recomputes populations, routes, and borders on the current up-to-date simulation while
    /// keeping all existing cities, provinces, and realms.
    ///
    /// Flooded cities are flagged rather than moved or deleted. The saved user-fixed [`RealmEdits`]
    /// are left untouched so a subsequent [`Self::generate_realms`] still discards unfixed items.
    pub fn update_realms(&mut self) -> Result<WorldMeta, EngineError> {
        let map = self
            .prepare_realms(RealmsTask::Update)?
            .run(&mut |_| Ok(()))?;
        Ok(self.commit_realms(map))
    }

    /// Removes the political map from this world.
    pub fn clear_realms(&mut self) -> WorldMeta {
        if self.realms.is_some() {
            self.realms_history.replace(&mut self.realms, None);
            self.refresh_region_realms_outdated();
        }
        self.meta()
    }

    /// Classes of the realms layer, finer than the edit grid so that fills end near the border
    /// lines.
    pub(super) fn realms_class_grid(&self) -> Result<Grid<u8>, EngineError> {
        let saved = self.realms.as_ref().ok_or(EngineError::NoRealms)?;
        let sculpted = self.elevation.sculpted_grid();
        let (width, height) = (sculpted.width(), sculpted.height());
        let scale = if FINER_FILLS * width <= MAX_FILL_WIDTH {
            FINER_FILLS
        } else {
            1
        };
        saved.class_grid((
            (scale * width).min(MAX_FILL_WIDTH),
            (scale * height).min(MAX_FILL_WIDTH / 2),
        ))
    }

    /// Encodes the political map for the editor: borders, routes, cities, provinces, and realms.
    ///
    /// The frame is `[line bytes: u32, info bytes: u32]`, all lines, and JSON for the rest. Each
    /// line is a point count (`u32`) and as many `[latitude, longitude]` pairs (`f32`, `deg`);
    /// borders come before routes.
    pub fn realms_wire_bytes(&self) -> Result<Vec<u8>, EngineError> {
        let saved = self.realms.as_ref().ok_or(EngineError::NoRealms)?;
        let sea_offset = self.params.sea_level_offset_m;
        saved.encode_frame(|lat, lon| {
            let (x, y) = self.elevation.sculpted_grid().nearest_cell(lat, lon);
            self.elevation.effective_elevation_m(x, y, sea_offset) >= 0.0
        })
    }

    /// Computes (or returns cached) world population density (`people/km²`) on demand without
    /// storing it in the project archive.
    pub fn realms_population_grid(&self) -> Result<Grid<f32>, EngineError> {
        Ok((*self.realms_population_grid_arc()?).clone())
    }

    /// Cached shared world population density (`people/km²`) for the active simulation and scale.
    pub(super) fn realms_population_grid_arc(&self) -> Result<Arc<Grid<f32>>, EngineError> {
        let scale = self.realms.as_ref().map_or_else(
            || RealmSettings::default().population,
            |r| r.settings.population,
        );
        let cache = self.cache.as_ref().ok_or(EngineError::SimulationRequired)?;
        let scale_bits = scale.to_bits();
        if let Ok(guard) = cache.world_population.lock()
            && let Some((cached_bits, grid)) = guard.as_ref()
            && *cached_bits == scale_bits
        {
            return Ok(Arc::clone(grid));
        }
        let computed = Arc::new(compute_people_per_km2(
            &RealmSource::new(cache, self.params).world(),
            scale,
        )?);
        if let Ok(mut guard) = cache.world_population.lock() {
            *guard = Some((scale_bits, Arc::clone(&computed)));
        }
        Ok(computed)
    }

    /// Updates `outdated` and city `is_flooded` flags against the current terrain, sea level, and
    /// climate settings. No-op if the world has no political map.
    pub(crate) fn refresh_realms_outdated(&mut self) {
        self.refresh_realms_state(false);
    }

    /// Checks `outdated` right after loading a project, preserving saved `is_flooded` flags when
    /// the loaded world matches the map's `input_hash` (since no simulation is cached on load).
    pub(crate) fn refresh_realms_on_load(&mut self) {
        self.refresh_realms_state(true);
    }

    fn refresh_realms_state(&mut self, preserve_if_fresh_without_sim: bool) {
        if self.realms.is_none() {
            return;
        }
        let current_hash = realms_input_hash(&self.elevation, &self.params, self.sim_config);
        let fresh_lakes = self
            .cache
            .as_ref()
            .filter(|_| !self.simulation_stale)
            .map(|c| &c.edit_products.hydrology.lake_mask);
        let sea_offset = self.params.sea_level_offset_m;
        let Some(saved) = self.realms.as_mut() else {
            return;
        };
        let outdated = saved.input_hash != current_hash;
        saved.outdated = outdated;
        if preserve_if_fresh_without_sim && fresh_lakes.is_none() && !outdated {
            return;
        }
        for city in &mut saved.cities {
            let (ex, ey) = self
                .elevation
                .sculpted_grid()
                .nearest_cell(city.lat_deg, city.lon_deg);
            let in_sea = self.elevation.effective_elevation_m(ex, ey, sea_offset) < 0.0;
            city.is_flooded = match fresh_lakes {
                Some(lakes) => in_sea || *lakes.get(ex, ey) != 0,
                None => in_sea,
            };
        }
    }
}

#[cfg(test)]
mod edit_tests;
#[cfg(test)]
mod tests;
