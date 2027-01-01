//! Regional maps saved with the world, and the one that is open beside it.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::classification::{Biome, KoppenClass};
use crate::error::EngineError;
use crate::grid::{Grid, extend_f32_slice_le_bytes, wrap_lon_deg};
use crate::params::BoundedParam;
use crate::realms::{Progress, RegionFocus, SavedRegionRealms, world_realms_projection_hash};
use crate::regional::{
    Cover, DEFAULT_REGION_KM, MAX_REGION_KM, MIN_REGION_KM, MainRivers, Region, RegionDetail,
    RegionFrame, RegionSettings, RegionSnapshot, RegionTerrain, WorldClimate, build_region,
};

use super::WorldState;
use super::cache::SimulationCache;
use super::region_realms::{
    ActiveRegionRealmsCache, BuiltRegionRealms, PreparedRegionRealms, RegionalRealmsHistory,
    RegionalRealmsMeta,
};
use super::types::{CellClimateReport, LayerId, WorldMeta};
use super::wire::{encode_f32_wire, encode_u8_wire};

/// Name of a region that the user left unnamed.
const DEFAULT_NAME: &str = "Regional Map";

fn normalize_name(name: &str) -> String {
    match name.trim() {
        "" => DEFAULT_NAME.to_string(),
        trimmed => trimmed.to_string(),
    }
}

/// A region to be created.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionSpec {
    /// Name shown to the user.
    pub name: String,
    #[serde(flatten)]
    pub frame: RegionFrame,
    /// Working-cell budget that determines the cell size.
    #[serde(default)]
    pub detail: RegionDetail,
    #[serde(flatten)]
    pub settings: RegionSettings,
    /// Optional world province or realm this region was framed around (live UI highlight only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<RegionFocus>,
}

impl RegionSpec {
    /// Controls with a default and bounds of their own.
    #[must_use]
    pub fn bounded_fields() -> [BoundedParam; 3] {
        let side = |name, value| BoundedParam {
            name,
            value,
            min: MIN_REGION_KM,
            max: MAX_REGION_KM,
        };
        let [ruggedness] = RegionSettings::default().bounded_fields();
        [
            side("width_km", DEFAULT_REGION_KM.0),
            side("height_km", DEFAULT_REGION_KM.1),
            ruggedness,
        ]
    }
}

/// What the user interface needs to know about a saved region.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionMeta {
    /// Permanent identifier of this region within the project.
    pub id: String,
    #[serde(flatten)]
    pub spec: RegionSpec,
    /// Counts finished builds/updates of this region, to tell them apart.
    pub revision: u64,
    /// Cell size (`m`).
    pub cell_m: f64,
    /// Columns of its rasters.
    pub width: usize,
    /// Rows of its rasters.
    pub height: usize,
    /// Whether the world data in this region's snapshot has changed since it was made.
    #[serde(default)]
    pub outdated: bool,
    /// Summary of saved regional towns, villages, and roads, if generated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realms_meta: Option<RegionalRealmsMeta>,
}

/// Progress of a region being made.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct RegionProgress {
    /// Finished share of the work (`0.0..=1.0`).
    pub fraction: f64,
}

/// A saved region with its snapshot, finished working-grid terrain, and optional regional
/// settlements/roads.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedRegion {
    id: String,
    spec: RegionSpec,
    snapshot: Arc<RegionSnapshot>,
    terrain: Arc<RegionTerrain>,
    revision: u64,
    outdated: bool,
    pub(super) realms: Option<SavedRegionRealms>,
}

impl SavedRegion {
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    #[must_use]
    pub fn meta(&self) -> RegionMeta {
        let (cell_m, width, height) = self.snapshot.frame_meta();
        RegionMeta {
            id: self.id.clone(),
            spec: self.spec.clone(),
            revision: self.revision,
            cell_m,
            width,
            height,
            outdated: self.outdated,
            realms_meta: self.realms.as_ref().map(RegionalRealmsMeta::from_saved),
        }
    }

    pub(super) const fn revision(&self) -> u64 {
        self.revision
    }

    #[must_use]
    pub const fn snapshot(&self) -> &Arc<RegionSnapshot> {
        &self.snapshot
    }

    #[must_use]
    pub const fn realms(&self) -> Option<&SavedRegionRealms> {
        self.realms.as_ref()
    }

    /// Builds a [`SavedRegion`] from a decoded project archive, validating dimensions and terrain.
    pub(crate) fn from_archive(
        meta: RegionMeta,
        snapshot: RegionSnapshot,
        terrain: RegionTerrain,
        realms: Option<SavedRegionRealms>,
    ) -> Result<Self, EngineError> {
        if meta.id.trim().is_empty() {
            return Err(EngineError::InvalidProject {
                detail: "saved region id must be non-empty".to_string(),
            });
        }
        meta.spec.frame.validate()?;
        meta.spec.settings.validate()?;
        let (cell_m, width, height) = snapshot.frame_meta();
        if meta.width != width || meta.height != height || (meta.cell_m - cell_m).abs() > 1.0e-6 {
            return Err(EngineError::InvalidProject {
                detail: format!(
                    "saved region `{}` dimensions do not match snapshot",
                    meta.id
                ),
            });
        }
        terrain
            .validate(snapshot.working_cells())
            .map_err(|err| EngineError::InvalidProject {
                detail: format!("saved region `{}`: {err}", meta.id),
            })?;
        Ok(Self {
            id: meta.id,
            spec: meta.spec,
            snapshot: Arc::new(snapshot),
            terrain: Arc::new(terrain),
            revision: meta.revision,
            outdated: meta.outdated,
            realms,
        })
    }

    #[must_use]
    pub const fn terrain(&self) -> &Arc<RegionTerrain> {
        &self.terrain
    }
}

/// All regions saved with a world, plus the one currently open.
#[derive(Debug)]
pub(crate) struct SavedRegions {
    pub(super) entries: Vec<SavedRegion>,
    /// Id and rasters of the open one.
    active: Option<(String, Arc<Region>)>,
    pub(super) realms_history: HashMap<String, RegionalRealmsHistory>,
    /// Derived political rasters & projections cached for the active open region.
    pub(super) realms_cache: std::sync::Mutex<ActiveRegionRealmsCache>,
    next_id: u64,
    next_revision: u64,
}

impl Default for SavedRegions {
    fn default() -> Self {
        Self::from_loaded(Vec::new())
    }
}

impl SavedRegions {
    pub(crate) fn from_loaded(entries: Vec<SavedRegion>) -> Self {
        let max_id = entries
            .iter()
            .filter_map(|e| e.id.strip_prefix("region-")?.parse::<u64>().ok())
            .max()
            .unwrap_or(0);
        let max_rev = entries.iter().map(|e| e.revision).max().unwrap_or(0);
        Self {
            entries,
            active: None,
            realms_history: HashMap::new(),
            realms_cache: std::sync::Mutex::new(ActiveRegionRealmsCache::default()),
            next_id: max_id.saturating_add(1),
            next_revision: max_rev.saturating_add(1),
        }
    }

    fn alloc_id(&mut self) -> String {
        let id = format!("region-{}", self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    const fn alloc_revision(&mut self) -> u64 {
        let rev = self.next_revision;
        self.next_revision = self.next_revision.saturating_add(1);
        rev
    }

    pub(super) fn find(&self, id: &str) -> Result<&SavedRegion, EngineError> {
        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .ok_or_else(|| EngineError::RegionNotFound { id: id.to_string() })
    }

    fn find_mut(&mut self, id: &str) -> Result<&mut SavedRegion, EngineError> {
        self.entries
            .iter_mut()
            .find(|entry| entry.id == id)
            .ok_or_else(|| EngineError::RegionNotFound { id: id.to_string() })
    }

    /// Id and rasters of the open region.
    pub(super) fn active(&self) -> Result<(&str, &Arc<Region>), EngineError> {
        let (id, region) = self.active.as_ref().ok_or(EngineError::NoRegion)?;
        Ok((id, region))
    }

    /// The settlements of a saved region with their history.
    pub(super) fn realms_and_history_mut(
        &mut self,
        id: &str,
    ) -> Result<(&mut Option<SavedRegionRealms>, &mut RegionalRealmsHistory), EngineError> {
        let entry = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == id)
            .ok_or_else(|| EngineError::RegionNotFound { id: id.to_string() })?;
        let history = self.realms_history.entry(id.to_owned()).or_default();
        Ok((&mut entry.realms, history))
    }

    fn is_active(&self, id: &str) -> bool {
        self.active.as_ref().is_some_and(|(active, _)| active == id)
    }

    pub(crate) fn active_meta(&self) -> Option<RegionMeta> {
        let (id, _) = self.active.as_ref()?;
        Some(self.find(id).ok()?.meta())
    }

    pub(crate) fn all_metas(&self) -> Vec<RegionMeta> {
        self.entries.iter().map(SavedRegion::meta).collect()
    }
}

/// What is needed to build a region without holding up the world.
#[derive(Debug)]
pub(crate) struct PreparedRegion {
    /// The saved region to update; `None` makes a new one.
    id: Option<String>,
    spec: RegionSpec,
    snapshot: RegionSnapshot,
    realms_build: Option<PreparedRegionRealms>,
    sim_revision: u64,
}

/// A finished region with its settlements, ready to be saved.
#[derive(Debug)]
pub(crate) struct BuiltRegion {
    region: Region,
    terrain: RegionTerrain,
    realms: Option<BuiltRegionRealms>,
}

impl PreparedRegion {
    /// Builds the region. `progress` receives the finished share of the work and may stop it.
    pub(crate) fn build(&self, progress: Progress<'_>) -> Result<BuiltRegion, EngineError> {
        /// Share of the work before settlements are placed, if there are any.
        const TERRAIN_SHARE: f64 = 0.85;
        let terrain_share = if self.realms_build.is_some() {
            TERRAIN_SHARE
        } else {
            1.0
        };
        let (region, terrain) = build_region(&self.snapshot, self.spec.settings, |share| {
            progress(terrain_share * share)
        })?;
        let realms = self
            .realms_build
            .as_ref()
            .map(|realms| {
                realms.run(&region, &mut |share| {
                    progress(terrain_share + share * (1.0 - terrain_share))
                })
            })
            .transpose()?;
        Ok(BuiltRegion {
            region,
            terrain,
            realms,
        })
    }
}

/// Data captured under a short lock to reopen a saved region lock-free.
#[derive(Debug)]
pub(crate) struct PreparedOpenRegion {
    pub(crate) snapshot: Arc<RegionSnapshot>,
    pub(crate) terrain: Arc<RegionTerrain>,
}

/// A finished region with its name and settings.
#[derive(Debug)]
pub struct RegionMap {
    meta: RegionMeta,
    region: Arc<Region>,
}

impl RegionMap {
    /// Layers that regions have.
    pub const LAYERS: [LayerId; 6] = [
        LayerId::Elevation,
        LayerId::Biome,
        LayerId::Koppen,
        LayerId::Temperature,
        LayerId::Precipitation,
        LayerId::Discharge,
    ];

    #[must_use]
    pub const fn meta(&self) -> &RegionMeta {
        &self.meta
    }

    pub(crate) fn raw_region(&self) -> &Region {
        &self.region
    }

    /// Encodes a layer like [`WorldState::layer_wire_bytes`]. Rasters are flat maps, see
    /// [`Region`]. Layers that only make sense for the whole world are unknown here, and so is
    /// [`LayerId::LakeMask`], which [`Self::cover_wire_bytes`] stands in for.
    pub fn layer_wire_bytes(
        &self,
        layer: LayerId,
        month: Option<usize>,
    ) -> Result<Vec<u8>, EngineError> {
        let region = &self.region;
        Ok(match layer {
            LayerId::Elevation => encode_f32_wire(&region.elevation_m),
            LayerId::Biome => encode_u8_wire(&region.biome),
            LayerId::Koppen => encode_u8_wire(&region.koppen),
            LayerId::Discharge => encode_f32_wire(&region.discharge_m3ps),
            LayerId::Temperature => encode_f32_wire(&*region.temp_c(month)?),
            LayerId::Precipitation => encode_f32_wire(&*region.precip_mm(month)?),
            _ => {
                return Err(EngineError::UnknownLayer {
                    name: format!("{} of a region", layer.as_str()),
                });
            }
        })
    }

    /// Encodes the [`Cover`] of every cell.
    #[must_use]
    pub fn cover_wire_bytes(&self) -> Vec<u8> {
        encode_u8_wire(&self.region.cover)
    }

    /// Encodes the rivers as `[lines: u32, points: u32, points per line: u32...]`, followed by the
    /// map position (`m` east, `m` north) and discharge (`m³/s`) of every point as `f32`.
    #[must_use]
    pub fn rivers_wire_bytes(&self) -> Vec<u8> {
        let rivers = &self.region.rivers;
        let points: usize = rivers.iter().map(|river| river.points.len()).sum();
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes();
        let mut out = Vec::with_capacity(8 + 4 * rivers.len() + 12 * points);
        out.extend_from_slice(&count(rivers.len()));
        out.extend_from_slice(&count(points));
        for river in rivers {
            out.extend_from_slice(&count(river.points.len()));
        }
        for point in rivers.iter().flat_map(|river| &river.points) {
            extend_f32_slice_le_bytes(&mut out, point);
        }
        out
    }

    /// Terrain and climate of the cell nearest to a point.
    pub fn inspect_point(
        &self,
        lat_deg: f64,
        lon_deg: f64,
    ) -> Result<CellClimateReport, EngineError> {
        if !lat_deg.is_finite() || !lon_deg.is_finite() {
            return Err(EngineError::NonFiniteValue {
                context: "RegionMap::inspect_point",
            });
        }
        let lat_deg = lat_deg.clamp(-90.0, 90.0);
        let region = &self.region;
        let (x, y) = region.nearest_cell(lat_deg, lon_deg);
        let at = |grid: &Grid<f32>| *grid.get(x, y);
        let koppen = KoppenClass::from_id(*region.koppen.get(x, y)).unwrap_or(KoppenClass::Ocean);
        let biome = Biome::from_id(*region.biome.get(x, y)).unwrap_or(Biome::Ocean);
        let cover = region.cover_at(x, y);
        let (monthly_temp_c, monthly_precip_mm) = region.months_at(x, y);
        let ground_kind = match cover {
            Cover::Marsh => Some("marsh"),
            Cover::Pan => Some("dry_pan"),
            Cover::Land | Cover::Sea | Cover::Lake | Cover::ClosedLake => None,
        };
        Ok(CellClimateReport {
            lat_deg,
            lon_deg: wrap_lon_deg(lon_deg),
            elevation_m: at(&region.elevation_m),
            is_land: cover != Cover::Sea,
            has_simulation: true,
            koppen_code: Some(koppen.code().to_string()),
            zone_code: Some(koppen.zone().code().to_string()),
            biome_code: Some(biome.code().to_string()),
            lake_kind: Some(cover.lake_kind().as_str().to_string()),
            ground_kind: ground_kind.map(str::to_string),
            discharge_m3ps: Some(at(&region.discharge_m3ps)),
            annual_precip_mm: Some(at(&region.annual_precip_mm)),
            annual_runoff_mm: None,
            mean_soil_moisture: None,
            mean_temp_c: Some(at(&region.annual_temp_c)),
            monthly_temp_c: Some(monthly_temp_c),
            monthly_precip_mm: Some(monthly_precip_mm),
        })
    }
}

impl SimulationCache {
    fn main_rivers(&self) -> Result<MainRivers, EngineError> {
        MainRivers::trace(&self.effective_edit, &self.edit_products.hydrology)
    }
}

fn take_snapshot(
    cache: &SimulationCache,
    spec: &RegionSpec,
    rivers: &MainRivers,
) -> Result<RegionSnapshot, EngineError> {
    RegionSnapshot::take_with_rivers(
        spec.frame,
        spec.detail,
        &cache.effective_edit,
        &cache.edit_products.hydrology,
        &WorldClimate {
            climate: &cache.climate,
            surface_elevation_m: cache.climate_elev_m(),
            orographic_budget: &cache.edit_products.orographic_budget,
        },
        rivers,
    )
}

impl WorldState {
    /// Simulation that regions can be made from, which has to be up to date.
    pub(super) fn region_source(&self) -> Result<&SimulationCache, EngineError> {
        let cache = self.cache.as_ref().ok_or(EngineError::SimulationRequired)?;
        if self.simulation_stale {
            return Err(EngineError::SimulationOutdated);
        }
        Ok(cache)
    }

    fn prepare(&self, id: Option<String>, spec: RegionSpec) -> Result<PreparedRegion, EngineError> {
        spec.frame.validate()?;
        spec.settings.validate()?;
        let cache = self.region_source()?;
        let snapshot = take_snapshot(cache, &spec, &cache.main_rivers()?)?;
        let saved = id
            .as_deref()
            .and_then(|id| self.regions.find(id).ok()?.realms.as_ref());
        let realms_build = self
            .realms
            .is_some()
            .then(|| self.prepare_region_realms(id.as_deref(), saved, None))
            .transpose()?;
        Ok(PreparedRegion {
            id,
            spec,
            snapshot,
            realms_build,
            sim_revision: self.sim_revision,
        })
    }

    /// Copies what a new region needs from the world, whose simulation has to be up to date.
    pub(crate) fn prepare_region(
        &self,
        mut spec: RegionSpec,
    ) -> Result<PreparedRegion, EngineError> {
        spec.name = normalize_name(&spec.name);
        self.prepare(None, spec)
    }

    /// Copies what updating an existing region needs, keeping its saved settings and name.
    pub(crate) fn prepare_region_update(&self, id: &str) -> Result<PreparedRegion, EngineError> {
        self.prepare(Some(id.to_string()), self.regions.find(id)?.spec.clone())
    }

    /// Saves a finished region. A new one gets a permanent ID and is opened; an update keeps the ID
    /// and current name of the region, and shows if that is open.
    pub(crate) fn commit_region(
        &mut self,
        prepared: PreparedRegion,
        built: BuiltRegion,
    ) -> Result<WorldMeta, EngineError> {
        let revision = self.regions.alloc_revision();
        let snapshot = Arc::new(prepared.snapshot);
        let terrain = Arc::new(built.terrain);
        let mut built_realms = built.realms;
        if let (Some(built), Some(world)) = (built_realms.as_mut(), self.realms.as_ref()) {
            built.saved.outdated =
                world_realms_projection_hash(world) != built.saved.world_realms_hash;
        }
        let (saved_realms, derived_realms) = built_realms
            .map(|built| (built.saved, built.derived))
            .unzip();
        let (id, opens) = if let Some(id) = prepared.id {
            let entry = self.regions.find_mut(&id)?;
            entry.snapshot = snapshot;
            entry.terrain = terrain;
            entry.revision = revision;
            entry.outdated = false;
            if let Some(mut next_realms) = saved_realms {
                let prev_rev = entry.realms.as_ref().map_or(0, |r| r.revision);
                next_realms.revision = prev_rev.saturating_add(1).max(1);
                entry.realms = Some(next_realms);
            }
            let is_open = self.regions.is_active(&id);
            (id, is_open)
        } else {
            let id = self.regions.alloc_id();
            self.regions.entries.push(SavedRegion {
                id: id.clone(),
                spec: prepared.spec,
                snapshot,
                terrain,
                revision,
                outdated: false,
                realms: saved_realms,
            });
            (id, true)
        };
        if opens {
            self.regions.active = Some((id.clone(), Arc::new(built.region)));
            if let Some(derived) = derived_realms {
                self.seed_region_realms_cache(&id, revision, derived);
            }
        }
        if self.sim_revision != prepared.sim_revision {
            self.refresh_regions_outdated();
        }
        Ok(self.meta())
    }

    /// Captures immutable references to reopen a saved region lock-free.
    pub(crate) fn prepare_open_region(&self, id: &str) -> Result<PreparedOpenRegion, EngineError> {
        let entry = self.regions.find(id)?;
        Ok(PreparedOpenRegion {
            snapshot: Arc::clone(&entry.snapshot),
            terrain: Arc::clone(&entry.terrain),
        })
    }

    /// Opens a region recalculated from `prepared`, if that is still what the entry holds. IDs and
    /// revisions cannot tell: they start over in every world, and another one may be open by now.
    pub(crate) fn commit_open_region(
        &mut self,
        id: &str,
        prepared: &PreparedOpenRegion,
        region: Region,
    ) -> Result<WorldMeta, EngineError> {
        let entry = self.regions.find(id)?;
        if !Arc::ptr_eq(&entry.snapshot, &prepared.snapshot) {
            return Err(EngineError::Cancelled);
        }
        self.regions.active = Some((id.to_string(), Arc::new(region)));
        Ok(self.meta())
    }

    /// Renames a saved region.
    pub fn rename_region(&mut self, id: &str, name: &str) -> Result<WorldMeta, EngineError> {
        self.regions.find_mut(id)?.spec.name = normalize_name(name);
        Ok(self.meta())
    }

    /// Deletes a saved region, closing it if it is currently open.
    pub fn delete_region(&mut self, id: &str) -> Result<WorldMeta, EngineError> {
        let Some(pos) = self.regions.entries.iter().position(|entry| entry.id == id) else {
            return Err(EngineError::RegionNotFound { id: id.to_string() });
        };
        self.regions.entries.remove(pos);
        self.regions.realms_history.remove(id);
        if self.regions.is_active(id) {
            self.regions.active = None;
        }
        Ok(self.meta())
    }

    /// Recomputes `outdated` for every saved region against the current simulation, if that is up to
    /// date.
    pub(crate) fn refresh_regions_outdated(&mut self) {
        if self.simulation_stale || self.regions.entries.is_empty() {
            return;
        }
        let Some(cache) = self.cache.as_ref() else {
            return;
        };
        let Ok(rivers) = cache.main_rivers() else {
            return;
        };
        for entry in &mut self.regions.entries {
            if let Ok(fresh) = take_snapshot(cache, &entry.spec, &rivers) {
                entry.outdated = fresh != *entry.snapshot;
            }
        }
    }

    /// The region currently open from this world.
    pub fn region(&self) -> Result<RegionMap, EngineError> {
        let (id, region) = self.regions.active.as_ref().ok_or(EngineError::NoRegion)?;
        Ok(RegionMap {
            meta: self.regions.find(id)?.meta(),
            region: Arc::clone(region),
        })
    }

    /// Every saved region with its snapshot and working-grid terrain.
    #[must_use]
    pub fn saved_regions(&self) -> &[SavedRegion] {
        &self.regions.entries
    }
}
