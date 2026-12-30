//! The regional map that is open beside the world.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::classification::{Biome, KoppenClass};
use crate::error::EngineError;
use crate::grid::{Grid, extend_f32_slice_le_bytes, wrap_lon_deg};
use crate::params::BoundedParam;
use crate::regional::{
    Cover, DEFAULT_REGION_KM, MAX_REGION_KM, MIN_REGION_KM, Region, RegionDetail, RegionFrame,
    RegionSettings, RegionSnapshot, RegionTerrain, WorldClimate,
};

use super::WorldState;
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
}

/// Progress of a region being made.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct RegionProgress {
    /// Finished share of the work (`0.0..=1.0`).
    pub fraction: f64,
}

/// A saved region with its snapshot and finished working-grid terrain.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedRegion {
    id: String,
    spec: RegionSpec,
    snapshot: Arc<RegionSnapshot>,
    terrain: Arc<RegionTerrain>,
    revision: u64,
    cell_m: f64,
    width: usize,
    height: usize,
    outdated: bool,
}

impl SavedRegion {
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    #[must_use]
    pub fn meta(&self) -> RegionMeta {
        RegionMeta {
            id: self.id.clone(),
            spec: self.spec.clone(),
            revision: self.revision,
            cell_m: self.cell_m,
            width: self.width,
            height: self.height,
            outdated: self.outdated,
        }
    }

    #[must_use]
    pub const fn snapshot(&self) -> &Arc<RegionSnapshot> {
        &self.snapshot
    }

    /// Builds a [`SavedRegion`] from a decoded project archive, validating dimensions and terrain.
    pub(crate) fn from_archive(
        meta: RegionMeta,
        snapshot: RegionSnapshot,
        terrain: RegionTerrain,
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
        let expected_cells = snapshot.working_cells();
        if terrain.elevation_m.len() != expected_cells || terrain.cover.len() != expected_cells {
            return Err(EngineError::InvalidProject {
                detail: format!("saved region `{}` terrain length mismatch", meta.id),
            });
        }
        if terrain.elevation_m.iter().any(|e| !e.is_finite()) {
            return Err(EngineError::InvalidProject {
                detail: format!("saved region `{}` contains non-finite elevation", meta.id),
            });
        }
        if terrain.cover.iter().any(|&id| Cover::from_id(id).is_none()) {
            return Err(EngineError::InvalidProject {
                detail: format!("saved region `{}` contains unknown cover id", meta.id),
            });
        }
        Ok(Self {
            id: meta.id,
            spec: meta.spec,
            snapshot: Arc::new(snapshot),
            terrain: Arc::new(terrain),
            revision: meta.revision,
            cell_m,
            width,
            height,
            outdated: meta.outdated,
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
    entries: Vec<SavedRegion>,
    active: Option<Arc<RegionMap>>,
    next_id: u64,
    next_revision: u64,
}

impl Default for SavedRegions {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            active: None,
            next_id: 1,
            next_revision: 1,
        }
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
            next_id: max_id.saturating_add(1),
            next_revision: max_rev.saturating_add(1),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.active = None;
        self.next_id = 1;
        self.next_revision = 1;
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

    fn find(&self, id: &str) -> Result<&SavedRegion, EngineError> {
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

    pub(crate) fn active(&self) -> Option<Arc<RegionMap>> {
        self.active.clone()
    }

    pub(crate) fn active_meta(&self) -> Option<RegionMeta> {
        self.active.as_ref().map(|map| map.meta().clone())
    }

    pub(crate) fn all_metas(&self) -> Vec<RegionMeta> {
        self.entries.iter().map(SavedRegion::meta).collect()
    }

    fn sync_active_meta(&mut self) {
        let Some(active) = &self.active else {
            return;
        };
        let Some(entry) = self.entries.iter().find(|e| e.id == active.meta.id) else {
            self.active = None;
            return;
        };
        let meta = entry.meta();
        if active.meta != meta {
            self.active = Some(Arc::new(active.with_meta(meta)));
        }
    }
}

/// Snapshot metadata captured when preparing to create or update a region.
#[derive(Debug)]
pub(crate) struct PreparedRegion {
    pub(crate) spec: RegionSpec,
    pub(crate) snapshot: RegionSnapshot,
    pub(crate) sim_revision: u64,
}

/// Data captured under a short lock to reopen a saved region lock-free.
#[derive(Debug)]
pub(crate) struct PreparedOpenRegion {
    pub(crate) id: String,
    pub(crate) revision: u64,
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

    pub(crate) fn new(meta: RegionMeta, region: Region) -> Self {
        Self {
            meta,
            region: Arc::new(region),
        }
    }

    fn with_meta(&self, meta: RegionMeta) -> Self {
        Self {
            meta,
            region: Arc::clone(&self.region),
        }
    }

    #[must_use]
    pub const fn meta(&self) -> &RegionMeta {
        &self.meta
    }

    pub(crate) fn raw_region(&self) -> &Region {
        &self.region
    }

    /// Exports this region to disk (PNG, heightmap, categorical masks, or game data bundle).
    pub fn export_file(
        &self,
        req: &crate::export::ExportRequest,
    ) -> Result<crate::export::ExportReport, EngineError> {
        crate::export::export_region_to_path(self, req)
    }

    /// Exports this region into memory for testing or download.
    pub fn export_to_bytes(
        &self,
        req: &crate::export::ExportRequest,
    ) -> Result<crate::export::ExportBytesResult, EngineError> {
        crate::export::export_region_to_bytes(self, req)
    }

    /// Streams this region's export download artifact directly to `dest_path`.
    pub fn export_download_to_file(
        &self,
        req: &crate::export::ExportRequest,
        dest_path: &std::path::Path,
    ) -> Result<(String, &'static str), EngineError> {
        crate::export::export_region_download_to_file(self, req, dest_path)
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
        Ok(match (layer, month) {
            (LayerId::Elevation, _) => encode_f32_wire(&region.elevation_m),
            (LayerId::Biome, _) => encode_u8_wire(&region.biome),
            (LayerId::Koppen, _) => encode_u8_wire(&region.koppen),
            (LayerId::Discharge, _) => encode_f32_wire(&region.discharge_m3ps),
            (LayerId::Temperature, None) => encode_f32_wire(&region.annual_temp_c),
            (LayerId::Temperature, Some(month)) => encode_f32_wire(&region.month_temp_c(month)?),
            (LayerId::Precipitation, None) => encode_f32_wire(&region.annual_precip_mm),
            (LayerId::Precipitation, Some(month)) => {
                encode_f32_wire(&region.month_precip_mm(month)?)
            }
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

impl WorldState {
    fn take_region_snapshot(&self, spec: &RegionSpec) -> Result<RegionSnapshot, EngineError> {
        spec.frame.validate()?;
        spec.settings.validate()?;
        let cache = self.cache.as_ref().ok_or(EngineError::SimulationRequired)?;
        if self.simulation_stale {
            return Err(EngineError::SimulationOutdated);
        }
        RegionSnapshot::take(
            spec.frame,
            spec.detail,
            &cache.effective_edit,
            &cache.edit_products.hydrology,
            &WorldClimate {
                climate: &cache.climate,
                surface_elevation_m: cache.climate_elev_m(),
                orographic_budget: &cache.edit_products.orographic_budget,
            },
        )
    }

    fn snapshot_is_outdated(
        &self,
        spec: &RegionSpec,
        snapshot: &RegionSnapshot,
        taken_at_sim_revision: u64,
    ) -> bool {
        if self.cache.is_none() || self.simulation_stale {
            return false;
        }
        if self.sim_revision == taken_at_sim_revision {
            return false;
        }
        self.take_region_snapshot(spec)
            .is_ok_and(|fresh| fresh != *snapshot)
    }

    /// Copies what a new region needs from the world, whose simulation has to be up to date.
    pub(crate) fn prepare_region(
        &self,
        mut spec: RegionSpec,
    ) -> Result<PreparedRegion, EngineError> {
        spec.name = normalize_name(&spec.name);
        let snapshot = self.take_region_snapshot(&spec)?;
        Ok(PreparedRegion {
            spec,
            snapshot,
            sim_revision: self.sim_revision,
        })
    }

    /// Copies what updating an existing region needs, keeping its saved settings and name.
    pub(crate) fn prepare_region_update(&self, id: &str) -> Result<PreparedRegion, EngineError> {
        let entry = self.regions.find(id)?;
        let snapshot = self.take_region_snapshot(&entry.spec)?;
        Ok(PreparedRegion {
            spec: entry.spec.clone(),
            snapshot,
            sim_revision: self.sim_revision,
        })
    }

    /// Saves a newly built region with a fresh permanent ID and opens it.
    pub(crate) fn commit_region(
        &mut self,
        prepared: PreparedRegion,
        terrain: RegionTerrain,
        region: Region,
    ) -> WorldMeta {
        let outdated =
            self.snapshot_is_outdated(&prepared.spec, &prepared.snapshot, prepared.sim_revision);
        let id = self.regions.alloc_id();
        let revision = self.regions.alloc_revision();
        let entry = SavedRegion {
            id,
            spec: prepared.spec,
            snapshot: Arc::new(prepared.snapshot),
            terrain: Arc::new(terrain),
            revision,
            cell_m: region.cell_m,
            width: region.elevation_m.width(),
            height: region.elevation_m.height(),
            outdated,
        };
        let meta = entry.meta();
        self.regions.entries.push(entry);
        self.regions.active = Some(Arc::new(RegionMap::new(meta, region)));
        self.meta()
    }

    /// Replaces a saved region's snapshot and terrain, keeping its permanent ID and current name.
    pub(crate) fn commit_region_update(
        &mut self,
        id: &str,
        prepared: PreparedRegion,
        terrain: RegionTerrain,
        region: Region,
    ) -> Result<WorldMeta, EngineError> {
        let outdated =
            self.snapshot_is_outdated(&prepared.spec, &prepared.snapshot, prepared.sim_revision);
        let revision = self.regions.alloc_revision();
        let entry = self.regions.find_mut(id)?;
        entry.snapshot = Arc::new(prepared.snapshot);
        entry.terrain = Arc::new(terrain);
        entry.revision = revision;
        entry.cell_m = region.cell_m;
        entry.width = region.elevation_m.width();
        entry.height = region.elevation_m.height();
        entry.outdated = outdated;
        let meta = entry.meta();
        if self
            .regions
            .active
            .as_ref()
            .is_some_and(|active| active.meta.id == id)
        {
            self.regions.active = Some(Arc::new(RegionMap::new(meta, region)));
        }
        Ok(self.meta())
    }

    /// Captures immutable references to reopen a saved region lock-free.
    pub(crate) fn prepare_open_region(&self, id: &str) -> Result<PreparedOpenRegion, EngineError> {
        let entry = self.regions.find(id)?;
        Ok(PreparedOpenRegion {
            id: entry.id.clone(),
            revision: entry.revision,
            snapshot: Arc::clone(&entry.snapshot),
            terrain: Arc::clone(&entry.terrain),
        })
    }

    /// Opens a recalculated region if the saved entry still exists at the same revision.
    pub(crate) fn commit_open_region(
        &mut self,
        id: &str,
        expected_revision: u64,
        region: Region,
    ) -> Result<WorldMeta, EngineError> {
        let entry = self.regions.find(id)?;
        if entry.revision != expected_revision {
            return Err(EngineError::Cancelled);
        }
        let meta = entry.meta();
        self.regions.active = Some(Arc::new(RegionMap::new(meta, region)));
        Ok(self.meta())
    }

    /// Renames a saved region, updating the active view if it is open.
    pub fn rename_region(&mut self, id: &str, name: &str) -> Result<WorldMeta, EngineError> {
        let entry = self.regions.find_mut(id)?;
        entry.spec.name = normalize_name(name);
        self.regions.sync_active_meta();
        Ok(self.meta())
    }

    /// Deletes a saved region, closing it if it is currently open.
    pub fn delete_region(&mut self, id: &str) -> Result<WorldMeta, EngineError> {
        let Some(pos) = self.regions.entries.iter().position(|entry| entry.id == id) else {
            return Err(EngineError::RegionNotFound { id: id.to_string() });
        };
        self.regions.entries.remove(pos);
        if self
            .regions
            .active
            .as_ref()
            .is_some_and(|active| active.meta.id == id)
        {
            self.regions.active = None;
        }
        Ok(self.meta())
    }

    /// Recomputes `outdated` for every saved region against the current simulation.
    pub(crate) fn refresh_regions_outdated(&mut self) {
        let Some(cache) = self.cache.as_ref() else {
            return;
        };
        if self.simulation_stale {
            return;
        }
        let world_climate = WorldClimate {
            climate: &cache.climate,
            surface_elevation_m: cache.climate_elev_m(),
            orographic_budget: &cache.edit_products.orographic_budget,
        };
        for entry in &mut self.regions.entries {
            if let Ok(fresh) = RegionSnapshot::take(
                entry.spec.frame,
                entry.spec.detail,
                &cache.effective_edit,
                &cache.edit_products.hydrology,
                &world_climate,
            ) {
                entry.outdated = fresh != *entry.snapshot;
            }
        }
        self.regions.sync_active_meta();
    }

    /// Metadata of every saved region, in creation order.
    #[must_use]
    pub fn regions_meta(&self) -> Vec<RegionMeta> {
        self.regions.all_metas()
    }

    /// Metadata of a single saved region.
    pub fn region_meta(&self, id: &str) -> Result<RegionMeta, EngineError> {
        Ok(self.regions.find(id)?.meta())
    }

    /// The region currently open from this world.
    pub fn region(&self) -> Result<Arc<RegionMap>, EngineError> {
        self.regions.active().ok_or(EngineError::NoRegion)
    }

    /// Every saved region with its snapshot and working-grid terrain.
    #[must_use]
    pub fn saved_regions(&self) -> &[SavedRegion] {
        &self.regions.entries
    }
}
