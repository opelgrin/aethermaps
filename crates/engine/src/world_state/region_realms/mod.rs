//! Regional political state, live projection, editing, and session undo for open regions.
//!
//! - `prepared`: makes settlements from a copy of the world
//! - `cache`: derived rasters and projections of the open region
//! - `view`: what the user interface shows

mod cache;
mod prepared;
#[cfg(test)]
mod tests;
mod view;

use crate::error::EngineError;
use crate::grid::Grid;
use crate::realms::{
    RegionFocus, RegionalEdit, RegionalEditEffect, RegionalEdits, RegionalRealmSettings,
    SavedRegionRealms, apply_regional_edit, frame_for_province, frame_for_realm,
    world_realms_projection_hash,
};
use crate::regional::RegionFrame;

use super::WorldState;
use super::snapshot_history::SnapshotHistory;
use super::types::WorldMeta;

pub(super) use cache::ActiveRegionRealmsCache;
pub(super) use prepared::{BuiltRegionRealms, PreparedRegionRealms};
pub use view::{RegionRealmsView, RegionalRealmsMeta, RegionalRouteView, RegionalSettlementView};

/// Undo and redo of one region's settlements and roads.
pub(super) type RegionalRealmsHistory = SnapshotHistory<SavedRegionRealms>;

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

    /// Updates `outdated` on every saved region's regional settlements after these or world realms
    /// changed.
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

    /// Generates regional towns, villages, and roads for the currently open region, keeping any
    /// user-fixed regional edits.
    pub fn generate_region_realms(
        &mut self,
        settings: RegionalRealmSettings,
    ) -> Result<WorldMeta, EngineError> {
        settings.validate()?;
        let (id, _) = self.regions.active()?;
        let id = id.to_owned();
        let saved = self.regions.find(&id)?.realms.as_ref();
        let prepared = self.prepare_region_realms(Some(&id), saved, Some(settings))?;
        self.run_region_realms(&id, &prepared)
    }

    /// Updates regional settlements for the open region after world changes, keeping all existing
    /// towns and villages while recomputing populations, footprints, and roads.
    pub fn update_region_realms(&mut self) -> Result<WorldMeta, EngineError> {
        let (id, _) = self.regions.active()?;
        let id = id.to_owned();
        let saved = self.regions.find(&id)?.realms.as_ref();
        let saved = saved.ok_or(EngineError::NoRealms)?;
        let prepared = self.prepare_region_realms(Some(&id), Some(saved), None)?;
        self.run_region_realms(&id, &prepared)
    }

    /// Applies one user edit to the open region's towns or villages.
    pub fn edit_region_realms(&mut self, edit: RegionalEdit) -> Result<WorldMeta, EngineError> {
        let world = self.realms.as_ref().ok_or(EngineError::NoRealms)?;
        let (id, _) = self.regions.active()?;
        let id = id.to_owned();
        let saved = self.regions.find(&id)?.realms.clone();
        let mut working = saved.unwrap_or_else(|| SavedRegionRealms {
            settings: RegionalRealmSettings::default(),
            edits: RegionalEdits::default(),
            world_realms_hash: world_realms_projection_hash(world),
            outdated: false,
            next_id: 0,
            settlements: Vec::new(),
            routes: Vec::new(),
            revision: 0,
        });
        match apply_regional_edit(&mut working, edit)? {
            RegionalEditEffect::InPlace => {
                let (current, history) = self.regions.realms_and_history_mut(&id)?;
                history.replace(current, Some(working));
                Ok(self.meta())
            }
            RegionalEditEffect::Recompute => {
                let prepared = self.prepare_region_realms(Some(&id), Some(&working), None)?;
                self.run_region_realms(&id, &prepared)
            }
        }
    }

    /// Makes the settlements of the open region and saves them in one undo step.
    fn run_region_realms(
        &mut self,
        id: &str,
        prepared: &PreparedRegionRealms,
    ) -> Result<WorldMeta, EngineError> {
        let (_, region) = self.regions.active()?;
        let built = prepared.run(region, &mut |_| Ok(()))?;
        let revision = self.regions.find(id)?.revision();
        self.seed_region_realms_cache(id, revision, built.derived);
        let (current, history) = self.regions.realms_and_history_mut(id)?;
        history.replace(current, Some(built.saved));
        Ok(self.meta())
    }

    /// Undoes the last regional settlement edit for the open region.
    pub fn undo_region_realms(&mut self) -> Result<WorldMeta, EngineError> {
        self.step_region_realms(RegionalRealmsHistory::undo)
    }

    /// Redoes an undone regional settlement edit for the open region.
    pub fn redo_region_realms(&mut self) -> Result<WorldMeta, EngineError> {
        self.step_region_realms(RegionalRealmsHistory::redo)
    }

    fn step_region_realms(
        &mut self,
        step: fn(&mut RegionalRealmsHistory, &mut Option<SavedRegionRealms>) -> bool,
    ) -> Result<WorldMeta, EngineError> {
        let (id, _) = self.regions.active()?;
        let id = id.to_owned();
        let (current, history) = self.regions.realms_and_history_mut(&id)?;
        if step(history, current) {
            // The world may have changed since these settlements were last on show.
            self.refresh_region_realms_outdated();
        }
        Ok(self.meta())
    }

    fn yearly_sea_ice_share(&self) -> Option<Grid<f32>> {
        let cache = self.cache.as_ref()?;
        Some(cache.climate.ocean.annual_mean_sea_ice_fraction())
    }
}
