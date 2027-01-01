//! Regional settlements made from a copy of the world, so that they can run without it.

use std::collections::HashSet;
use std::sync::Arc;

use crate::error::EngineError;
use crate::grid::Grid;
use crate::params::PlanetParams;
use crate::realms::{
    Progress, ProjectedWorldPolitical, RegionalEdits, RegionalRealmSettings, SavedRealms,
    SavedRegionRealms, edits_keeping_all, generate_regional_realms, recompute_regional_realms,
    world_realms_projection_hash,
};
use crate::regional::Region;
use crate::world_state::WorldState;

/// Everything that making the settlements of a region needs.
#[derive(Debug)]
pub(in crate::world_state) struct PreparedRegionRealms {
    params: PlanetParams,
    world: SavedRealms,
    world_density: Arc<Grid<f32>>,
    sea_ice_share: Option<Grid<f32>>,
    settings: RegionalRealmSettings,
    /// What the user fixed, as it is saved with the settlements.
    edits: RegionalEdits,
    /// Pins for all settlements there are, if these stay. Otherwise all but the fixed ones are
    /// chosen anew.
    keep_all: Option<RegionalEdits>,
    id_floor: u32,
}

/// Data that comes with new settlements and need not be made again to show them.
#[derive(Debug)]
pub(in crate::world_state) struct DerivedRegionRealms {
    /// Fingerprint of the world's political map that this was made from.
    pub(super) world_realms_hash: String,
    pub(super) projected: ProjectedWorldPolitical,
    pub(super) people_per_km2: Grid<f32>,
}

/// Finished regional settlements and the derived data that came with them.
#[derive(Debug)]
pub(in crate::world_state) struct BuiltRegionRealms {
    pub(in crate::world_state) saved: SavedRegionRealms,
    pub(in crate::world_state) derived: DerivedRegionRealms,
}

impl PreparedRegionRealms {
    /// Makes the settlements. `progress` receives the finished share of the work and may stop it.
    pub(in crate::world_state) fn run(
        &self,
        region: &Region,
        progress: Progress<'_>,
    ) -> Result<BuiltRegionRealms, EngineError> {
        let make = if self.keep_all.is_some() {
            recompute_regional_realms
        } else {
            generate_regional_realms
        };
        let (map, next_id) = make(
            region,
            &self.params,
            &self.world,
            &self.world_density,
            self.sea_ice_share.as_ref(),
            self.settings,
            self.keep_all.as_ref().unwrap_or(&self.edits),
            self.id_floor,
            progress,
        )?;
        let world_realms_hash = world_realms_projection_hash(&self.world);
        let mut saved = SavedRegionRealms::from_generated(
            self.settings,
            self.edits.clone(),
            world_realms_hash.clone(),
            next_id,
            &map,
            1,
        );
        if self.keep_all.is_some() {
            // Being kept this time does not make a settlement fixed.
            let fixed_ids: HashSet<u32> = self.edits.settlements.iter().map(|f| f.id).collect();
            for s in &mut saved.settlements {
                s.is_fixed = fixed_ids.contains(&s.id);
            }
        }
        Ok(BuiltRegionRealms {
            saved,
            derived: DerivedRegionRealms {
                world_realms_hash,
                projected: map.projected,
                people_per_km2: map.people_per_km2,
            },
        })
    }
}

impl WorldState {
    /// Copies what new settlements of region `id` need, which is `None` for a region in the making.
    ///
    /// With `anew`, all but the fixed settlements of `saved` are chosen anew with these settings.
    /// Otherwise they all stay, and the rest is redone on the world of today. Permanent IDs go on
    /// from `saved` and from what was undone.
    pub(in crate::world_state) fn prepare_region_realms(
        &self,
        id: Option<&str>,
        saved: Option<&SavedRegionRealms>,
        anew: Option<RegionalRealmSettings>,
    ) -> Result<PreparedRegionRealms, EngineError> {
        let world = self.realms.as_ref().ok_or(EngineError::NoRealms)?;
        let history = id.and_then(|id| self.regions.realms_history.get(id));
        let saved_floor = saved.map_or(0, |s| s.next_id);
        Ok(PreparedRegionRealms {
            params: self.params,
            world: world.clone(),
            world_density: self.realms_population_grid_arc()?,
            sea_ice_share: self.yearly_sea_ice_share(),
            settings: anew.unwrap_or_else(|| saved.map_or_default(|s| s.settings)),
            edits: saved.map_or_default(|s| s.edits.clone()),
            keep_all: saved.filter(|_| anew.is_none()).map(edits_keeping_all),
            id_floor: history.map_or(saved_floor, |h| h.next_ids().max(saved_floor)),
        })
    }
}
