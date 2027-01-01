//! Authoritative, transport-agnostic editor session state (`WorldState`) and binary raster
//! serialization shared by `src-tauri` and `aether-cli serve-dev`.
//!
//! Keeps `crates/engine` pure and deterministic (zero Tauri, HTTP, or UI dependencies) while
//! guaranteeing identical state management, binary layouts, and point queries across desktop and
//! browser/Playwright dev modes.

mod cache;
mod plates;
mod realms;
mod region_realms;
mod regions;
mod runner;
mod snapshot_history;
mod types;
mod wire;

#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use crate::classification::{Biome, ClimateZone, KoppenClass};
use crate::climate::{
    CLIMATE_ENGINE_25D_ID, CLIMATE_ENGINE_25D_VERSION, MONTHS_PER_YEAR, SimConfig, SimObserver,
    check_month,
};
use crate::elevation::WorldElevation;
use crate::erosion::{ErosionWeather, GlobalErosionConfig};
use crate::error::EngineError;
use crate::export::{
    CachedEditClimate, ExportBytesResult, ExportReport, ExportRequest, ExportSource,
    export_download_to_file, export_to_bytes, export_to_path,
};
use crate::grid::{Grid, wrap_lon_deg};
use crate::hydrology::{LakeKind, RiverNetwork, world_river_min_discharge_m3ps};
use crate::import::{HeightmapImportConfig, import_heightmap_png};
use crate::params::PlanetParams;
use crate::project::{
    AETHER_PROJECT_SCHEMA_VERSION, ProjectArchive, ProjectManifest, ViewportBookmark,
    decode_project_archive, encode_project_archive, load_project_file, save_project_file,
};
use crate::realms::SavedRealms;
use crate::sculpt::{
    BrushStroke, DirtyPatch, DirtyRect, TileUndoStack, apply_brush_to_grid,
    encode_dirty_patch_wire_bytes, encode_effective_rect_f32,
};
use crate::tectonics::WorldPlates;
use crate::terrain::{
    CustomTerrainParams, SyntheticWorldKind, generate_procedural_world, generate_synthetic_world,
};
use crate::world_build::NoopWorldBuildObserver;
use crate::{DEFAULT_EDIT_HEIGHT, DEFAULT_EDIT_WIDTH};

pub use plates::{PlateEditRequest, PlatePreviewRequest};
pub(crate) use plates::{build_from_plates, preview_plates_wire};
use realms::RealmsHistory;
pub(crate) use realms::{PreparedRealms, RealmsStep, RealmsTask};
pub use realms::{RealmsMeta, RealmsProgress};
pub use region_realms::{
    RegionRealmsView, RegionalRealmsMeta, RegionalRouteView, RegionalSettlementView,
};
pub(crate) use regions::PreparedRegion;
use regions::SavedRegions;
pub use regions::{RegionMap, RegionMeta, RegionProgress, RegionSpec, SavedRegion};
pub use runner::ErosionRunResult;
pub(crate) use runner::{
    BuiltWorld, ErosionOutput, ErosionSnapshot, SimulationOutput, SimulationSnapshot, build_world,
    execute_global_erosion, execute_simulation,
};
pub use types::{
    CellClimateReport, LayerId, LayoutPreviewRequest, NewWorldSpec, NewWorldTerrain,
    SimProgressEvent, SimSummary, TerrainPreviewRequest, WorldMeta, generate_layout_preview_wire,
    generate_terrain_preview_wire,
};

pub use wire::LAYER_WIRE_HEADER_BYTES;

use cache::SimulationCache;
use wire::{elevation_stats, encode_effective_f32_wire, encode_f32_wire, encode_u8_wire};

/// Authoritative in-memory world session state owned by `src-tauri` or `aether-cli serve-dev`.
#[derive(Debug)]
pub struct WorldState {
    name: String,
    elevation: WorldElevation,
    params: PlanetParams,
    sim_config: SimConfig,
    terrain_revision: u64,
    /// Monotonically increasing revision bumped on every committed simulation.
    sim_revision: u64,
    simulation_stale: bool,
    cache: Option<SimulationCache>,
    history: TileUndoStack,
    bookmarks: Vec<ViewportBookmark>,
    /// Plates the terrain was built from, or the single one of a blank ocean; `None` for worlds made
    /// in other ways.
    plates: Option<WorldPlates>,
    /// Saved regional maps and the one currently open. They keep showing the world as it was when made.
    regions: SavedRegions,
    /// Saved political map (cities, routes, provinces, realms, borders, settings, and user edits).
    realms: Option<SavedRealms>,
    realms_history: RealmsHistory,
    /// Last [`elevation_stats`] result for `meta()`, keyed on its inputs' identity. Every terrain
    /// mutation bumps `terrain_revision`; the sea level is keyed separately because committing a
    /// simulation can adopt new params without a terrain revision bump.
    elevation_stats_cache: Mutex<Option<ElevationStatsEntry>>,
}

/// Cached `(min_m, max_m, land_fraction)` for one `(terrain_revision, sea_level_offset_m bits)`.
#[derive(Debug, Clone, Copy)]
struct ElevationStatsEntry {
    key: (u64, u32),
    stats: (f32, f32, f64),
}

impl WorldState {
    /// Creates a new [`WorldState`] from an explicit [`WorldElevation`].
    #[must_use]
    pub fn from_elevation(name: impl Into<String>, elevation: WorldElevation) -> Self {
        Self {
            name: name.into(),
            elevation,
            params: PlanetParams::default(),
            sim_config: SimConfig::default(),
            terrain_revision: 1,
            sim_revision: 0,
            simulation_stale: true,
            cache: None,
            history: TileUndoStack::default(),
            bookmarks: Vec::new(),
            plates: None,
            regions: SavedRegions::default(),
            realms: None,
            realms_history: RealmsHistory::default(),
            elevation_stats_cache: Mutex::new(None),
        }
    }

    /// Creates a new default procedural world at `1024×512` (or custom dimensions).
    pub fn new_procedural(
        name: impl Into<String>,
        width: usize,
        height: usize,
        seed: u64,
    ) -> Result<Self, EngineError> {
        let elevation =
            generate_procedural_world(width, height, seed, &CustomTerrainParams::default())?;
        Ok(Self::from_elevation(name, elevation))
    }

    /// Creates a new synthetic fantasy test world (`supercontinent`, `archipelago`, or `cordillera`).
    pub fn new_synthetic(
        kind: SyntheticWorldKind,
        width: usize,
        height: usize,
        seed: Option<u64>,
    ) -> Result<Self, EngineError> {
        let actual_seed = seed.unwrap_or_else(|| kind.default_seed());
        let elevation = generate_synthetic_world(kind, width, height, actual_seed)?;
        Ok(Self::from_elevation(kind.display_name(), elevation))
    }

    /// Creates the default startup world (a blank ocean on a single resting plate at `1024×512`).
    pub fn new_default_demo() -> Result<Self, EngineError> {
        let spec = NewWorldSpec {
            width: DEFAULT_EDIT_WIDTH,
            height: DEFAULT_EDIT_HEIGHT,
            sim_width: None,
            sim_height: None,
            terrain: NewWorldTerrain::BlankOcean {
                name: "Blank Ocean".to_string(),
                depth_m: None,
                seed: 0,
            },
            params: None,
        };
        let built = build_world(&spec, &mut NoopWorldBuildObserver)?;
        let mut state = Self::from_elevation(built.name, built.elevation);
        state.params = built.params;
        state.sim_config = built.sim_config;
        state.plates = built.plates;
        Ok(state)
    }

    /// Human-readable name of the active world.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns lightweight metadata for the current world without allocating a full grid copy.
    #[must_use]
    pub fn meta(&self) -> WorldMeta {
        let (min_elevation_m, max_elevation_m, land_fraction) = self.elevation_stats();

        WorldMeta {
            name: self.name.clone(),
            engine_id: CLIMATE_ENGINE_25D_ID.to_string(),
            engine_version: CLIMATE_ENGINE_25D_VERSION.to_string(),
            edit_width: self.elevation.width(),
            edit_height: self.elevation.height(),
            sim_width: self.sim_config.sim_width,
            sim_height: self.sim_config.sim_height,
            params: self.params,
            has_simulation: self.cache.is_some(),
            simulation_stale: self.simulation_stale,
            terrain_revision: self.terrain_revision,
            min_elevation_m,
            max_elevation_m,
            land_fraction,
            undo_depth: self.history.undo_depth(),
            redo_depth: self.history.redo_depth(),
            bookmarks: self.bookmarks.clone(),
            has_plates: self.plates.is_some(),
            region: self.regions.active_meta(),
            regions: self.regions.all_metas(),
            realms: self.realms_meta(),
            realms_undo_depth: self.realms_history.undo_depth(),
            realms_redo_depth: self.realms_history.redo_depth(),
        }
    }

    /// Effective-elevation `(min_m, max_m, land_fraction)`, rescanning the grid only after the
    /// terrain or sea level changed.
    fn elevation_stats(&self) -> (f32, f32, f64) {
        let sea_offset = self.params.sea_level_offset_m;
        let key = (self.terrain_revision, sea_offset.to_bits());
        let mut slot = self
            .elevation_stats_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = *slot
            && entry.key == key
        {
            return entry.stats;
        }
        let stats = elevation_stats(self.elevation.sculpted_grid(), sea_offset);
        *slot = Some(ElevationStatsEntry { key, stats });
        stats
    }

    /// Updates the authoritative planetary parameters and optional simulation grid configuration
    /// without running a full simulation yet, marking any cached simulation as stale when changed.
    pub fn set_planet_params(
        &mut self,
        params: PlanetParams,
        sim_config: Option<SimConfig>,
    ) -> Result<WorldMeta, EngineError> {
        params.validate()?;
        let next_sim = if let Some(cfg) = sim_config {
            cfg.validate()?;
            cfg
        } else {
            self.sim_config
        };

        let sea_changed =
            self.params.sea_level_offset_m.to_bits() != params.sea_level_offset_m.to_bits();
        let changed = self.params != params || self.sim_config != next_sim;

        self.params = params;
        self.sim_config = next_sim;
        if sea_changed {
            self.terrain_revision = self.terrain_revision.saturating_add(1);
        }
        if changed {
            self.mark_simulation_stale();
        }
        Ok(self.meta())
    }

    /// Generates a world from `spec` and replaces the active one, clearing simulation caches and undo
    /// history.
    pub fn create_world(&mut self, spec: &NewWorldSpec) -> Result<WorldMeta, EngineError> {
        Ok(self.commit_world(build_world(spec, &mut NoopWorldBuildObserver)?))
    }

    /// Replaces the active world with one from [`build_world`].
    pub(crate) fn commit_world(&mut self, built: BuiltWorld) -> WorldMeta {
        self.replace_elevation(built.name, built.elevation);
        self.params = built.params;
        self.sim_config = built.sim_config;
        self.plates = built.plates;
        self.meta()
    }

    /// Imports an 8-bit or 16-bit PNG heightmap with sea-level calibration and optional
    /// auto-bathymetry, replacing the active world.
    pub fn import_heightmap(
        &mut self,
        png_bytes: &[u8],
        cfg: &HeightmapImportConfig,
    ) -> Result<WorldMeta, EngineError> {
        let elevation = import_heightmap_png(png_bytes, cfg)?;
        let title = if cfg.name.trim().is_empty() {
            "Imported Heightmap".to_string()
        } else {
            cfg.name.trim().to_string()
        };
        self.replace_elevation(title, elevation);
        Ok(self.meta())
    }

    /// Updates the human-readable project name.
    pub fn rename_world(&mut self, name: impl Into<String>) -> WorldMeta {
        let trimmed = name.into().trim().to_string();
        if !trimmed.is_empty() {
            self.name = trimmed;
        }
        self.meta()
    }

    /// Replaces the saved viewport bookmarks / regional crops for this project.
    pub fn set_bookmarks(
        &mut self,
        bookmarks: Vec<ViewportBookmark>,
    ) -> Result<WorldMeta, EngineError> {
        for bm in &bookmarks {
            bm.validate()?;
        }
        self.bookmarks = bookmarks;
        Ok(self.meta())
    }

    /// Builds the serializable [`ProjectManifest`] for the current world state.
    #[must_use]
    pub fn project_manifest(&self) -> ProjectManifest {
        ProjectManifest {
            schema_version: AETHER_PROJECT_SCHEMA_VERSION,
            name: self.name.clone(),
            engine_id: CLIMATE_ENGINE_25D_ID.to_string(),
            engine_version: CLIMATE_ENGINE_25D_VERSION.to_string(),
            edit_width: self.elevation.width(),
            edit_height: self.elevation.height(),
            sim_width: self.sim_config.sim_width,
            sim_height: self.sim_config.sim_height,
            params: self.params,
            bookmarks: self.bookmarks.clone(),
        }
    }

    /// Encodes the current world into `.aether` archive bytes.
    pub fn save_project_bytes(&self) -> Result<Vec<u8>, EngineError> {
        let manifest = self.project_manifest();
        encode_project_archive(
            &manifest,
            &self.elevation,
            self.plates.as_ref(),
            self.saved_regions(),
            self.realms.as_ref(),
        )
    }

    /// Saves the current world to a `.aether` file on disk, returning the archive size in bytes.
    pub fn save_project_path(&self, path: &Path) -> Result<usize, EngineError> {
        let manifest = self.project_manifest();
        save_project_file(
            path,
            &manifest,
            &self.elevation,
            self.plates.as_ref(),
            self.saved_regions(),
            self.realms.as_ref(),
        )
    }

    /// Loads a `.aether` archive from memory bytes, replacing the active world session.
    pub fn load_project_bytes(&mut self, bytes: &[u8]) -> Result<WorldMeta, EngineError> {
        self.apply_loaded_project(decode_project_archive(bytes)?);
        Ok(self.meta())
    }

    /// Loads a `.aether` archive from disk, replacing the active world session.
    pub fn load_project_path(&mut self, path: &Path) -> Result<WorldMeta, EngineError> {
        self.apply_loaded_project(load_project_file(path)?);
        Ok(self.meta())
    }

    fn apply_loaded_project(&mut self, archive: ProjectArchive) {
        let ProjectArchive {
            manifest,
            elevation,
            plates,
            regions,
            realms,
        } = archive;
        self.name = manifest.name;
        self.elevation = elevation;
        self.params = manifest.params;
        self.sim_config = SimConfig::new(manifest.sim_width, manifest.sim_height);
        self.bookmarks = manifest.bookmarks;
        self.plates = plates;
        self.regions = SavedRegions::from_loaded(regions);
        self.realms_history = RealmsHistory::of_loaded(realms.as_ref());
        self.realms = realms;
        self.terrain_revision = self.terrain_revision.saturating_add(1);
        self.sim_revision = self.sim_revision.saturating_add(1);
        self.simulation_stale = true;
        self.cache = None;
        self.history.clear();
        self.refresh_realms_on_load();
    }

    fn replace_elevation(&mut self, name: String, elevation: WorldElevation) {
        self.name = name;
        self.elevation = elevation;
        self.params = PlanetParams::default();
        self.terrain_revision = self.terrain_revision.saturating_add(1);
        self.simulation_stale = true;
        self.cache = None;
        self.history.clear();
        self.bookmarks.clear();
        self.plates = None;
        self.regions = SavedRegions::default();
        self.realms = None;
        self.realms_history = RealmsHistory::default();
        self.sim_revision = self.sim_revision.saturating_add(1);
    }

    /// Records that the newest undo step changed the terrain apart from its plates.
    fn mark_sculpted(&mut self) {
        if let Some(plates) = &mut self.plates {
            let before = plates.clone();
            plates.sculpted = true;
            self.history.tie_plates(before, plates.clone());
        }
    }

    /// Takes back the newest step in the terrain and its plates.
    fn undo_step(&mut self) -> Option<(usize, usize, usize, usize)> {
        if let Some(plates) = self.history.plates_after_undo() {
            self.plates = Some(plates);
        }
        self.history.undo(self.elevation.sculpted_grid_mut())
    }

    fn redo_step(&mut self) -> Option<(usize, usize, usize, usize)> {
        if let Some(plates) = self.history.plates_after_redo() {
            self.plates = Some(plates);
        }
        self.history.redo(self.elevation.sculpted_grid_mut())
    }

    /// Snapshots immutable terrain and optional cached weather so [`execute_global_erosion`] can run
    /// without holding any lock on `self`.
    pub(crate) fn prepare_global_erosion(
        &self,
        config: GlobalErosionConfig,
    ) -> Result<ErosionSnapshot, EngineError> {
        config.validate()?;
        let sculpted_m = self.elevation.sculpted_grid().clone();
        let weather = self
            .cache
            .as_ref()
            .filter(|_| config.use_simulated_weather)
            .map(|cache| {
                ErosionWeather::new(
                    &cache.edit_products.hydrology.annual_runoff_mm,
                    &cache.climate.atmosphere,
                )
            });
        Ok(ErosionSnapshot {
            sculpted_m,
            sea_level_offset_m: self.params.sea_level_offset_m,
            config,
            weather,
            terrain_revision: self.terrain_revision,
        })
    }

    /// Commits a completed [`ErosionOutput`] into `self`, recording a single tile-diff Undo step
    /// and marking any cached simulation as stale.
    pub(crate) fn commit_global_erosion(
        &mut self,
        output: ErosionOutput,
    ) -> Result<ErosionRunResult, EngineError> {
        if self.terrain_revision != output.terrain_revision {
            return Err(EngineError::Cancelled);
        }
        let changed = self
            .history
            .record_grid_diff(self.elevation.sculpted_grid(), &output.eroded_sculpted_m);
        if changed {
            self.mark_sculpted();
            self.elevation = WorldElevation::new(output.eroded_sculpted_m)?;
            self.terrain_revision = self.terrain_revision.saturating_add(1);
            self.mark_simulation_stale();
        }
        Ok(ErosionRunResult {
            meta: self.meta(),
            summary: output.summary,
        })
    }

    /// Snapshots immutable terrain and configuration inputs so [`execute_simulation`] can run
    /// without holding any lock on `self`.
    pub(crate) fn prepare_simulation(
        &self,
        params: PlanetParams,
        sim_config: Option<SimConfig>,
    ) -> Result<SimulationSnapshot, EngineError> {
        params.validate()?;
        let config = sim_config.unwrap_or(self.sim_config);
        config.validate()?;
        Ok(SimulationSnapshot {
            elevation: self.elevation.clone(),
            params,
            sim_config: config,
            terrain_revision: self.terrain_revision,
            world_settings: (self.params, self.sim_config),
        })
    }

    /// Commits a completed [`SimulationOutput`] into `self`, returning its [`SimSummary`].
    ///
    /// The run's params and sim grid become the world's settings, unless the user changed the
    /// world's settings while it was running: those newer edits are kept and the freshly cached
    /// result is marked stale instead of silently reverting them.
    pub(crate) fn commit_simulation(&mut self, output: SimulationOutput) -> SimSummary {
        if (self.params, self.sim_config) == output.world_settings {
            self.params = output.params;
            self.sim_config = output.sim_config;
        }
        self.simulation_stale = self.terrain_revision != output.terrain_revision
            || self.params != output.params
            || self.sim_config != output.sim_config;
        self.cache = Some(output.cache);
        self.sim_revision = self.sim_revision.saturating_add(1);
        self.refresh_regions_outdated();
        self.refresh_realms_outdated();
        output.summary
    }

    /// Runs the full 5-stage climate, classification, and hydrology simulation, caching the
    /// results inside `self`.
    pub fn run_simulation(
        &mut self,
        params: PlanetParams,
        sim_config: Option<SimConfig>,
        observer: &mut dyn SimObserver,
    ) -> Result<SimSummary, EngineError> {
        let snapshot = self.prepare_simulation(params, sim_config)?;
        let output = execute_simulation(&snapshot, observer)?;
        Ok(self.commit_simulation(output))
    }

    /// Encodes a raster layer into the binary IPC frame `[width:u32, height:u32, raster bytes...]`
    /// (little-endian `f32` or `u8` cells, see [`LAYER_WIRE_HEADER_BYTES`]).
    ///
    /// Monthly edit-grid temperature/precipitation downscales come from the simulation's cache
    /// (pre-filled up to `1024×512`); larger grids compute and cache them on first access.
    pub fn layer_wire_bytes(
        &mut self,
        layer: LayerId,
        month: Option<usize>,
    ) -> Result<Vec<u8>, EngineError> {
        if let Some(m) = month {
            check_month(m)?;
        }

        if layer == LayerId::Elevation {
            let sculpted = self.elevation.sculpted_grid();
            return Ok(encode_effective_f32_wire(
                sculpted,
                self.params.sea_level_offset_m,
            ));
        }

        if layer == LayerId::Realms {
            return Ok(encode_u8_wire(&self.realms_class_grid()?));
        }

        let cache = self.cache.as_mut().ok_or(EngineError::SimulationRequired)?;
        let bytes = match layer {
            LayerId::Elevation | LayerId::Realms => unreachable!("encoded above"),
            LayerId::Population => {
                return Ok(encode_f32_wire(&*self.realms_population_grid_arc()?));
            }
            LayerId::Biome => encode_u8_wire(&cache.edit_products.classification.biome),
            LayerId::Koppen => encode_u8_wire(&cache.edit_products.classification.koppen),
            LayerId::Zone => encode_u8_wire(&cache.edit_products.classification.zone),
            LayerId::LakeMask => encode_u8_wire(&cache.edit_products.hydrology.lake_mask),
            LayerId::Temperature => {
                let grid = match month {
                    Some(m) => cache.temp_month_c(m)?,
                    None => cache.annual_temp_c()?,
                };
                encode_f32_wire(grid)
            }
            LayerId::Precipitation => {
                let grid = match month {
                    Some(m) => cache.precip_month_mm(m)?,
                    None => &cache.edit_products.hydrology.annual_precip_mm,
                };
                encode_f32_wire(grid)
            }
            LayerId::SoilMoisture => {
                encode_f32_wire(&cache.edit_products.hydrology.mean_soil_moisture)
            }
            LayerId::Runoff => encode_f32_wire(&cache.edit_products.hydrology.annual_runoff_mm),
            LayerId::Discharge => encode_f32_wire(&cache.edit_products.hydrology.discharge_m3ps),
            LayerId::Sst => {
                if let Some(m) = month {
                    encode_f32_wire(&cache.climate.ocean.sst_monthly_c[m])
                } else {
                    let mean = cache.climate.ocean.annual_mean_sst_c();
                    encode_f32_wire(&mean)
                }
            }
            LayerId::OceanCurrentU => encode_f32_wire(&cache.climate.ocean.current_u_mps),
            LayerId::OceanCurrentV => encode_f32_wire(&cache.climate.ocean.current_v_mps),
            LayerId::WindU => {
                let atmosphere = &cache.climate.atmosphere;
                match month {
                    Some(m) => encode_f32_wire(&atmosphere.wind_u_monthly_mps[m]),
                    None => encode_f32_wire(&atmosphere.annual_mean_wind_u_mps()),
                }
            }
            LayerId::WindV => {
                let atmosphere = &cache.climate.atmosphere;
                match month {
                    Some(m) => encode_f32_wire(&atmosphere.wind_v_monthly_mps[m]),
                    None => encode_f32_wire(&atmosphere.annual_mean_wind_v_mps()),
                }
            }
            LayerId::Pressure => {
                let atmosphere = &cache.climate.atmosphere;
                match month {
                    Some(m) => encode_f32_wire(&atmosphere.pressure_monthly_pa[m]),
                    None => encode_f32_wire(&atmosphere.annual_mean_pressure_pa()),
                }
            }
        };
        Ok(bytes)
    }

    /// Extracts vector river polylines above `min_discharge_m3ps` (`m³/s`, default
    /// [`world_river_min_discharge_m3ps`] for the edit grid width).
    pub fn river_network(
        &self,
        min_discharge_m3ps: Option<f32>,
    ) -> Result<RiverNetwork, EngineError> {
        let cache = self.cache.as_ref().ok_or(EngineError::SimulationRequired)?;
        let products = &cache.edit_products;
        let threshold = min_discharge_m3ps.unwrap_or_else(|| {
            world_river_min_discharge_m3ps(products.hydrology.discharge_m3ps.width())
        });
        if !threshold.is_finite() || threshold < 0.0 {
            return Err(EngineError::InvalidParameter {
                name: "min_discharge_m3ps",
                value: threshold,
                min: 0.0,
                max: f32::MAX,
            });
        }
        Ok(products
            .hydrology
            .extract_river_polylines(&products.classification.koppen, threshold))
    }

    /// Queries elevation, biome, Köppen class, hydrology, and 12-month climograph data at
    /// `(lat_deg, lon_deg)` in `O(1)` time without materializing full-grid monthly rasters.
    pub fn inspect_point(
        &self,
        lat_deg: f64,
        lon_deg: f64,
    ) -> Result<CellClimateReport, EngineError> {
        if !lat_deg.is_finite() || !lon_deg.is_finite() {
            return Err(EngineError::NonFiniteValue {
                context: "WorldState::inspect_point",
            });
        }
        let clamped_lat = lat_deg.clamp(-90.0, 90.0);
        let wrapped_lon = wrap_lon_deg(lon_deg);

        let (ex, ey) = self
            .elevation
            .sculpted_grid()
            .nearest_cell(clamped_lat, wrapped_lon);
        let elevation_m =
            self.elevation
                .effective_elevation_m(ex, ey, self.params.sea_level_offset_m);
        let is_land = elevation_m >= 0.0;

        let Some(cache) = self.cache.as_ref() else {
            return Ok(CellClimateReport {
                lat_deg: clamped_lat,
                lon_deg: wrapped_lon,
                elevation_m,
                is_land,
                has_simulation: false,
                koppen_code: None,
                zone_code: None,
                biome_code: None,
                lake_kind: None,
                ground_kind: None,
                discharge_m3ps: None,
                annual_precip_mm: None,
                annual_runoff_mm: None,
                mean_soil_moisture: None,
                mean_temp_c: None,
                monthly_temp_c: None,
                monthly_precip_mm: None,
            });
        };

        let koppen = KoppenClass::from_id(*cache.edit_products.classification.koppen.get(ex, ey))
            .unwrap_or(KoppenClass::Ocean);
        let zone = ClimateZone::from_id(*cache.edit_products.classification.zone.get(ex, ey))
            .unwrap_or(ClimateZone::Ocean);
        let biome = Biome::from_id(*cache.edit_products.classification.biome.get(ex, ey))
            .unwrap_or(Biome::Ocean);
        let lake = LakeKind::from_id(*cache.edit_products.hydrology.lake_mask.get(ex, ey))
            .unwrap_or(LakeKind::None);

        let discharge_m3ps = *cache.edit_products.hydrology.discharge_m3ps.get(ex, ey);
        let annual_precip_mm = *cache.edit_products.hydrology.annual_precip_mm.get(ex, ey);
        let annual_runoff_mm = *cache.edit_products.hydrology.annual_runoff_mm.get(ex, ey);
        let mean_soil_moisture = *cache.edit_products.hydrology.mean_soil_moisture.get(ex, ey);

        // Over a lake the air sits on the water surface, not on the submerged terrain.
        let climate_elev_m = cache.climate_elev_m();
        let lake_rise_m = climate_elev_m.get(ex, ey) - cache.effective_edit.get(ex, ey);
        let air_elevation_m = elevation_m + lake_rise_m;

        let mut monthly_temp_c = [0.0_f32; MONTHS_PER_YEAR];
        let mut monthly_precip_mm = [0.0_f32; MONTHS_PER_YEAR];
        let mut temp_sum = 0.0_f64;

        for m in 0..MONTHS_PER_YEAR {
            let t = cache.climate.temperature.sample_point_c(
                m,
                clamped_lat,
                wrapped_lon,
                air_elevation_m,
            );
            monthly_temp_c[m] = t;
            temp_sum += f64::from(t);

            monthly_precip_mm[m] = cache.climate.moisture.sample_precip_point_mm(
                m,
                (ex, ey),
                climate_elev_m,
                &cache.edit_products.orographic_budget,
            )?;
        }

        #[expect(
            clippy::cast_possible_truncation,
            reason = "annual mean temperature reported as f32"
        )]
        let mean_temp_c = (temp_sum / MONTHS_PER_YEAR as f64) as f32;

        Ok(CellClimateReport {
            lat_deg: clamped_lat,
            lon_deg: wrapped_lon,
            elevation_m,
            is_land,
            has_simulation: true,
            koppen_code: Some(koppen.code().to_string()),
            zone_code: Some(zone.code().to_string()),
            biome_code: Some(biome.code().to_string()),
            lake_kind: Some(lake.as_str().to_string()),
            ground_kind: None,
            discharge_m3ps: Some(discharge_m3ps),
            annual_precip_mm: Some(annual_precip_mm),
            annual_runoff_mm: Some(annual_runoff_mm),
            mean_soil_moisture: Some(mean_soil_moisture),
            mean_temp_c: Some(mean_temp_c),
            monthly_temp_c: Some(monthly_temp_c),
            monthly_precip_mm: Some(monthly_precip_mm),
        })
    }

    /// Notes that the terrain or climate settings changed, which the simulation and the political
    /// map made from it do not know yet.
    fn mark_simulation_stale(&mut self) {
        self.simulation_stale = true;
        self.refresh_realms_outdated();
    }

    fn finish_terrain_patch(
        &mut self,
        (x, y, width, height): (usize, usize, usize, usize),
    ) -> DirtyPatch {
        self.terrain_revision = self.terrain_revision.saturating_add(1);
        self.mark_simulation_stale();
        let rect = DirtyRect {
            x,
            y,
            width,
            height,
            terrain_revision: self.terrain_revision,
        };
        let elevation_bytes = encode_effective_rect_f32(
            self.elevation.sculpted_grid(),
            self.params.sea_level_offset_m,
            rect,
        );
        DirtyPatch {
            rect,
            elevation_bytes,
            can_undo: self.history.can_undo(),
            can_redo: self.history.can_redo(),
        }
    }

    fn finish_terrain_wire(
        &mut self,
        (x, y, width, height): (usize, usize, usize, usize),
    ) -> Vec<u8> {
        self.terrain_revision = self.terrain_revision.saturating_add(1);
        self.mark_simulation_stale();
        let rect = DirtyRect {
            x,
            y,
            width,
            height,
            terrain_revision: self.terrain_revision,
        };
        encode_dirty_patch_wire_bytes(
            self.elevation.sculpted_grid(),
            self.params.sea_level_offset_m,
            rect,
            self.history.can_undo(),
            self.history.can_redo(),
        )
    }

    /// Applies a terrain sculpting brush stroke and encodes its [`DirtyPatch`] wire frame directly
    /// in a single allocation.
    pub fn apply_brush_wire_bytes(&mut self, stroke: BrushStroke) -> Result<Vec<u8>, EngineError> {
        let sea_offset = self.params.sea_level_offset_m;
        let bounds = apply_brush_to_grid(
            self.elevation.sculpted_grid_mut(),
            sea_offset,
            stroke,
            &mut self.history,
        )?;
        self.mark_sculpted();
        Ok(self.finish_terrain_wire(bounds))
    }

    /// Undoes the most recent terrain sculpting stroke, returning its encoded [`DirtyPatch`] wire
    /// frame in a single allocation if history was non-empty.
    pub fn undo_wire_bytes(&mut self) -> Option<Vec<u8>> {
        let bounds = self.undo_step()?;
        Some(self.finish_terrain_wire(bounds))
    }

    /// Reapplies the most recently undone sculpting stroke, returning its encoded [`DirtyPatch`]
    /// wire frame in a single allocation if history was non-empty.
    pub fn redo_wire_bytes(&mut self) -> Option<Vec<u8>> {
        let bounds = self.redo_step()?;
        Some(self.finish_terrain_wire(bounds))
    }

    /// Applies a terrain sculpting brush stroke, recording a tile-diff undo entry and returning
    /// the incremental [`DirtyPatch`] for direct GPU `texSubImage2D` upload.
    pub fn apply_brush_patch(&mut self, stroke: BrushStroke) -> Result<DirtyPatch, EngineError> {
        let sea_offset = self.params.sea_level_offset_m;
        let bounds = apply_brush_to_grid(
            self.elevation.sculpted_grid_mut(),
            sea_offset,
            stroke,
            &mut self.history,
        )?;
        self.mark_sculpted();
        Ok(self.finish_terrain_patch(bounds))
    }

    /// Undoes the most recent terrain sculpting stroke, returning its incremental [`DirtyPatch`]
    /// if history was non-empty.
    pub fn undo_patch(&mut self) -> Option<DirtyPatch> {
        let bounds = self.undo_step()?;
        Some(self.finish_terrain_patch(bounds))
    }

    /// Reapplies the most recently undone sculpting stroke, returning its incremental [`DirtyPatch`].
    pub fn redo_patch(&mut self) -> Option<DirtyPatch> {
        let bounds = self.redo_step()?;
        Some(self.finish_terrain_patch(bounds))
    }

    fn with_export_source<T>(&self, f: impl FnOnce(&ExportSource<'_>) -> T) -> T {
        let owned_effective: Option<Grid<f32>> = match self.cache.as_ref() {
            Some(c)
                if !self.simulation_stale
                    && c.effective_edit.width() == self.elevation.width()
                    && c.effective_edit.height() == self.elevation.height() =>
            {
                None
            }
            _ => Some(
                self.elevation
                    .effective_grid(self.params.sea_level_offset_m),
            ),
        };
        let effective_edit = owned_effective.as_ref().unwrap_or_else(|| {
            &self
                .cache
                .as_ref()
                .expect("cache present when reusing effective_edit")
                .effective_edit
        });
        // Cached downscales are only valid over the cache's own effective grid.
        let cached = match self.cache.as_ref() {
            Some(c) if owned_effective.is_none() => c.cached_edit_climate(),
            _ => CachedEditClimate::default(),
        };
        let climate_elev_m = match self.cache.as_ref() {
            Some(c) if owned_effective.is_none() => c.climate_elev_m(),
            _ => effective_edit,
        };
        let src = ExportSource {
            name: &self.name,
            engine_id: CLIMATE_ENGINE_25D_ID,
            engine_version: CLIMATE_ENGINE_25D_VERSION,
            params: self.params,
            effective_edit,
            climate_elev_m,
            climate: self.cache.as_ref().map(|c| &*c.climate),
            edit_products: self.cache.as_ref().map(|c| &*c.edit_products),
            cached,
        };
        f(&src)
    }

    /// Exports map renders, 16-bit heightmaps, categorical masks, or a Game Data Bundle to disk.
    pub fn export_file(&self, req: &ExportRequest) -> Result<ExportReport, EngineError> {
        self.with_export_source(|src| export_to_path(src, req))
    }

    /// Exports map renders, heightmaps, masks, or a Game Data Bundle into memory bytes for
    /// browser download.
    pub fn export_to_bytes(&self, req: &ExportRequest) -> Result<ExportBytesResult, EngineError> {
        self.with_export_source(|src| export_to_bytes(src, req))
    }

    /// Streams an export download artifact (single PNG or `.zip`) directly to `dest_path`,
    /// returning `(suggested_filename, content_type)` without buffering large ZIP archives in RAM.
    pub fn export_download_to_file(
        &self,
        req: &ExportRequest,
        dest_path: &Path,
    ) -> Result<(String, &'static str), EngineError> {
        self.with_export_source(|src| export_download_to_file(src, req, dest_path))
    }
}
