//! Political rasters and projections of the open region, kept until the region or the world's
//! political geometry changes.

use std::sync::Arc;

use crate::error::EngineError;
use crate::grid::Grid;
use crate::realms::{
    ProjectedWorldPolitical, SavedRealms, project_world_features, regional_population_grid,
    regional_realm_fills, world_realms_projection_hash,
};
use crate::regional::Region;
use crate::world_state::WorldState;
use crate::world_state::types::LayerId;
use crate::world_state::wire::{encode_f32_wire, encode_u8_wire};

use super::prepared::DerivedRegionRealms;

/// Maximum fill resolution (`width` or `height`) for the regional `Realms` colour texture.
const MAX_REGIONAL_FILL_SIDE: usize = 2_048;

/// What the cached data was made from, apart from the colors of realms.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheKey {
    region_id: String,
    region_revision: u64,
    world_realms_hash: String,
}

/// Derived political data cached for the active open region, invalidated automatically whenever
/// the region id/revision or world political geometry hash changes. Fills also show the colors and
/// overlords of realms, which that hash leaves out, so they last for one revision of the realms.
#[derive(Debug, Default)]
pub(in crate::world_state) struct ActiveRegionRealmsCache {
    key: Option<CacheKey>,
    /// Revision of the world's political map that `realm_fills` shows.
    realms_revision: u64,
    projected: Option<Arc<ProjectedWorldPolitical>>,
    population: Option<Arc<Grid<f32>>>,
    realm_fills: Option<Arc<Grid<u8>>>,
}

impl ActiveRegionRealmsCache {
    /// Drops everything that was not made from `key`, and fills of other realms.
    fn ensure_current(&mut self, key: &CacheKey, realms_revision: u64) {
        if self.key.as_ref() != Some(key) {
            *self = Self {
                key: Some(key.clone()),
                ..Self::default()
            };
        }
        if self.realms_revision != realms_revision {
            self.realms_revision = realms_revision;
            self.realm_fills = None;
        }
    }
}

/// Columns and rows of the realms layer of a region.
fn fill_size(region: &Region) -> (usize, usize) {
    let (w, h) = (region.elevation_m.width(), region.elevation_m.height());
    let max_side = w.max(h);
    if max_side <= MAX_REGIONAL_FILL_SIDE {
        return (w, h);
    }
    let scale = MAX_REGIONAL_FILL_SIDE as f64 / max_side as f64;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "scaled regional fill dimensions are positive and <= MAX_REGIONAL_FILL_SIDE"
    )]
    let scaled = |side: usize| ((side as f64 * scale).round() as usize).max(1);
    (scaled(w), scaled(h))
}

impl WorldState {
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
                let fills = self.cached_for_region(
                    world,
                    |cache| &mut cache.realm_fills,
                    |region| {
                        let (w, h) = fill_size(region);
                        regional_realm_fills(region, world, w, h)
                    },
                )?;
                Ok(encode_u8_wire(&fills))
            }
            LayerId::Population => {
                let world = self.realms.as_ref().ok_or(EngineError::NoRealms)?;
                let population = self.cached_for_region(
                    world,
                    |cache| &mut cache.population,
                    |region| {
                        regional_population_grid(
                            region,
                            &self.params,
                            world,
                            &*self.realms_population_grid_arc()?,
                            self.yearly_sea_ice_share().as_ref(),
                        )
                    },
                )?;
                Ok(encode_f32_wire(&population))
            }
            _ => map.layer_wire_bytes(layer, month),
        }
    }

    /// The world's political features on the map of the open region.
    pub(super) fn region_world_projection(
        &self,
        world: &SavedRealms,
    ) -> Result<Arc<ProjectedWorldPolitical>, EngineError> {
        self.cached_for_region(
            world,
            |cache| &mut cache.projected,
            |region| {
                let ice = self.yearly_sea_ice_share();
                project_world_features(region, &self.params, world, ice.as_ref())
            },
        )
    }

    /// Returns what `slot` holds for the open region, or makes it.
    fn cached_for_region<T>(
        &self,
        world: &SavedRealms,
        slot: fn(&mut ActiveRegionRealmsCache) -> &mut Option<Arc<T>>,
        make: impl FnOnce(&Region) -> Result<T, EngineError>,
    ) -> Result<Arc<T>, EngineError> {
        let (id, region) = self.regions.active()?;
        let key = CacheKey {
            region_id: id.to_owned(),
            region_revision: self.regions.find(id)?.revision(),
            world_realms_hash: world_realms_projection_hash(world),
        };
        if let Ok(mut cache) = self.regions.realms_cache.lock() {
            cache.ensure_current(&key, world.revision);
            if let Some(cached) = slot(&mut cache) {
                return Ok(Arc::clone(cached));
            }
        }
        let made = Arc::new(make(region)?);
        if let Ok(mut cache) = self.regions.realms_cache.lock() {
            cache.ensure_current(&key, world.revision);
            *slot(&mut cache) = Some(Arc::clone(&made));
        }
        Ok(made)
    }

    /// Caches what came with new settlements of the open region.
    pub(in crate::world_state) fn seed_region_realms_cache(
        &self,
        region_id: &str,
        region_revision: u64,
        derived: DerivedRegionRealms,
    ) {
        if let Ok(mut cache) = self.regions.realms_cache.lock() {
            let key = CacheKey {
                region_id: region_id.to_owned(),
                region_revision,
                world_realms_hash: derived.world_realms_hash,
            };
            let realms_revision = self.realms.as_ref().map_or(0, |realms| realms.revision);
            cache.ensure_current(&key, realms_revision);
            cache.projected = Some(Arc::new(derived.projected));
            cache.population = Some(Arc::new(derived.people_per_km2));
        }
    }
}
