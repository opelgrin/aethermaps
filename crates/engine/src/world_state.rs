//! Authoritative, transport-agnostic editor session state (`WorldState`) and binary raster
//! serialization shared by `src-tauri` and `aether-cli serve-dev`.
//!
//! Keeps `crates/engine` pure and deterministic (zero Tauri, HTTP, or UI dependencies) while
//! guaranteeing identical state management, binary layouts, and point queries across desktop and
//! browser/Playwright dev modes.

use std::collections::VecDeque;
use std::fmt;
use std::path::Path;
use std::str::FromStr;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::classification::{Biome, ClimateZone, KoppenClass};
use crate::climate::{
    CLIMATE_ENGINE_25D_ID, CLIMATE_ENGINE_25D_VERSION, MONTHS_PER_YEAR, SimClimate, SimConfig,
    SimObserver, SimProgress, SimStage, check_month,
};
use crate::climate_25d::simulate_climate;
use crate::edit_products::{
    DownscaledMonths, EditProducts, stream_edit_climate, stream_edit_climate_keeping_months,
};
use crate::elevation::WorldElevation;
use crate::erosion::{ErosionObserver, GlobalErosionConfig, GlobalErosionSummary, erode_global};
use crate::error::EngineError;
use crate::export::{
    CachedEditClimate, ExportBytesResult, ExportReport, ExportRequest, ExportSource,
    export_download_to_file, export_to_bytes, export_to_path,
};
use crate::grid::{
    Grid, extend_f32_slice_le_bytes, f32_slice_to_le_bytes, f32_to_le_bytes, wrap_lon_deg,
};
use crate::hydrology::{DEFAULT_RIVER_MIN_DISCHARGE_M3PS, HydrologyConfig, LakeKind, RiverNetwork};
use crate::import::{HeightmapImportConfig, import_heightmap_png};
use crate::params::PlanetParams;
use crate::project::{
    AETHER_PROJECT_SCHEMA_VERSION, ProjectManifest, ViewportBookmark, decode_project_archive,
    encode_project_archive, load_project_file, save_project_file,
};
use crate::sculpt::{
    BrushStroke, DirtyPatch, DirtyRect, TileUndoStack, apply_brush_to_grid,
    encode_dirty_patch_wire_bytes, encode_effective_rect_f32,
};
use crate::terrain::{
    CustomTerrainParams, SyntheticWorldKind, generate_procedural_world, generate_synthetic_world,
};
use crate::{DEFAULT_EDIT_HEIGHT, DEFAULT_EDIT_WIDTH};

/// Raster data type for binary IPC transfer (`Float32Array` or `Uint8Array`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerDtype {
    /// 32-bit IEEE 754 little-endian floats (`4` bytes per cell).
    F32,
    /// Unsigned 8-bit categorical codes (`1` byte per cell).
    U8,
}

impl LayerDtype {
    /// Wire header string (`"f32"` or `"u8"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::U8 => "u8",
        }
    }
}

/// Which grid resolution a transferred raster lives on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerGridKind {
    /// High-resolution edit/render grid (e.g. `1024×512`).
    Edit,
    /// Climate simulation grid (e.g. `180×90`).
    Sim,
}

impl LayerGridKind {
    /// Wire header string (`"edit"` or `"sim"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Edit => "edit",
            Self::Sim => "sim",
        }
    }
}

/// Identifiers for all raster layers exposed over binary IPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerId {
    /// Effective elevation in meters (`sculpted - sea_level_offset_m`, edit grid, `f32`).
    Elevation,
    /// 14-class ecological biome ID (`0..=14`, edit grid, `u8`).
    Biome,
    /// 30-class Köppen-Geiger climate ID (`0..=30`, edit grid, `u8`).
    Koppen,
    /// 14-class simplified climate zone ID (`0..=14`, edit grid, `u8`).
    Zone,
    /// Downscaled surface temperature (`°C`, edit grid, `f32`; monthly or annual mean).
    Temperature,
    /// Downscaled precipitation (`mm/month` for monthly or `mm/yr` for annual, edit grid, `f32`).
    Precipitation,
    /// Annual mean normalized soil moisture (`0..=1`, edit grid, `f32`).
    SoilMoisture,
    /// Annual local runoff (`mm/yr`, edit grid, `f32`).
    Runoff,
    /// Volumetric river discharge (`m³/s`, edit grid, `f32`).
    Discharge,
    /// Lake classification mask (`0 = None, 1 = Freshwater, 2 = Endorheic`, edit grid, `u8`).
    LakeMask,
    /// Sea surface temperature (`°C`, sim grid, `f32`; monthly or annual mean).
    Sst,
    /// Eastward ocean surface current (`m/s`, sim grid, `f32`).
    OceanCurrentU,
    /// Northward ocean surface current (`m/s`, sim grid, `f32`).
    OceanCurrentV,
    /// Eastward near-surface wind (`m/s`, sim grid, `f32`; monthly).
    WindU,
    /// Northward near-surface wind (`m/s`, sim grid, `f32`; monthly).
    WindV,
    /// Sea-level-equivalent surface pressure (`Pa`, sim grid, `f32`; monthly).
    Pressure,
}

impl LayerId {
    /// Every layer, in declaration order.
    pub const ALL: [Self; 16] = [
        Self::Elevation,
        Self::Biome,
        Self::Koppen,
        Self::Zone,
        Self::Temperature,
        Self::Precipitation,
        Self::SoilMoisture,
        Self::Runoff,
        Self::Discharge,
        Self::LakeMask,
        Self::Sst,
        Self::OceanCurrentU,
        Self::OceanCurrentV,
        Self::WindU,
        Self::WindV,
        Self::Pressure,
    ];

    /// Wire identifier string matching serde `snake_case`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Elevation => "elevation",
            Self::Biome => "biome",
            Self::Koppen => "koppen",
            Self::Zone => "zone",
            Self::Temperature => "temperature",
            Self::Precipitation => "precipitation",
            Self::SoilMoisture => "soil_moisture",
            Self::Runoff => "runoff",
            Self::Discharge => "discharge",
            Self::LakeMask => "lake_mask",
            Self::Sst => "sst",
            Self::OceanCurrentU => "ocean_current_u",
            Self::OceanCurrentV => "ocean_current_v",
            Self::WindU => "wind_u",
            Self::WindV => "wind_v",
            Self::Pressure => "pressure",
        }
    }

    /// Data type of this raster layer.
    #[must_use]
    pub const fn dtype(self) -> LayerDtype {
        match self {
            Self::Biome | Self::Koppen | Self::Zone | Self::LakeMask => LayerDtype::U8,
            Self::Elevation
            | Self::Temperature
            | Self::Precipitation
            | Self::SoilMoisture
            | Self::Runoff
            | Self::Discharge
            | Self::Sst
            | Self::OceanCurrentU
            | Self::OceanCurrentV
            | Self::WindU
            | Self::WindV
            | Self::Pressure => LayerDtype::F32,
        }
    }

    /// Whether this raster lives on the edit grid or the sim grid.
    #[must_use]
    pub const fn grid_kind(self) -> LayerGridKind {
        match self {
            Self::Sst
            | Self::OceanCurrentU
            | Self::OceanCurrentV
            | Self::WindU
            | Self::WindV
            | Self::Pressure => LayerGridKind::Sim,
            Self::Elevation
            | Self::Biome
            | Self::Koppen
            | Self::Zone
            | Self::Temperature
            | Self::Precipitation
            | Self::SoilMoisture
            | Self::Runoff
            | Self::Discharge
            | Self::LakeMask => LayerGridKind::Edit,
        }
    }
}

impl fmt::Display for LayerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for LayerId {
    type Err = EngineError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|layer| layer.as_str() == s)
            .ok_or_else(|| EngineError::UnknownLayer {
                name: s.to_string(),
            })
    }
}

/// Raw binary raster payload returned by [`WorldState::layer_binary`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerBinary {
    /// Requested layer identifier.
    pub layer: LayerId,
    /// Raster width in cells.
    pub width: usize,
    /// Raster height in cells.
    pub height: usize,
    /// Element storage format (`f32` little-endian or `u8`).
    pub dtype: LayerDtype,
    /// Resolution domain (`edit` or `sim`).
    pub grid: LayerGridKind,
    /// Optional month index (`0..12`) for seasonal layers.
    pub month: Option<usize>,
    /// Row-major flat little-endian bytes (`width * height * element_size`).
    pub bytes: Vec<u8>,
}

impl LayerBinary {
    /// Size of the little-endian `[width:u32, height:u32]` header prefixed by
    /// [`Self::to_wire_bytes`].
    pub const WIRE_HEADER_BYTES: usize = 8;

    /// Binary IPC frame `[width:u32, height:u32, raster bytes...]` so receivers never have to infer
    /// a raster's dimensions (e.g. sim-grid layers after the sim resolution setting changed).
    #[must_use]
    pub fn to_wire_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::WIRE_HEADER_BYTES + self.bytes.len());
        #[expect(
            clippy::cast_possible_truncation,
            reason = "grid dimensions fit comfortably in u32"
        )]
        {
            out.extend_from_slice(&(self.width as u32).to_le_bytes());
            out.extend_from_slice(&(self.height as u32).to_le_bytes());
        }
        out.extend_from_slice(&self.bytes);
        out
    }
}

/// Lightweight metadata describing the active world session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldMeta {
    /// Human-readable world name.
    pub name: String,
    /// Active climate solver identifier (e.g. `"aether-2.5d"`).
    pub engine_id: String,
    /// Active climate solver semantic version.
    pub engine_version: String,
    /// Edit/render grid width in cells.
    pub edit_width: usize,
    /// Edit/render grid height in cells.
    pub edit_height: usize,
    /// Climate simulation grid width in cells.
    pub sim_width: usize,
    /// Climate simulation grid height in cells.
    pub sim_height: usize,
    /// Current planetary parameters.
    pub params: PlanetParams,
    /// Whether a completed simulation result is currently cached.
    pub has_simulation: bool,
    /// Whether terrain or parameters changed since the last completed simulation.
    pub simulation_stale: bool,
    /// Monotonically increasing revision bumped on every terrain edit or world replacement.
    pub terrain_revision: u64,
    /// Minimum effective elevation (`m`).
    pub min_elevation_m: f32,
    /// Maximum effective elevation (`m`).
    pub max_elevation_m: f32,
    /// Area-weighted land fraction (`0.0..=1.0`).
    pub land_fraction: f64,
    /// Number of recorded Undo steps (`> 0` means undo is available).
    pub undo_depth: usize,
    /// Number of recorded Redo steps (`> 0` means redo is available).
    pub redo_depth: usize,
    /// Saved camera bookmarks and regional export crops.
    pub bookmarks: Vec<ViewportBookmark>,
}

/// Request specification for creating a fresh world in the editor.
///
/// Wire shape: the [`NewWorldTerrain`] variant fields (tagged by `mode`) flattened alongside the
/// shared grid and planet fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewWorldSpec {
    /// Terrain source for the new world.
    #[serde(flatten)]
    pub terrain: NewWorldTerrain,
    /// Edit grid width (e.g. `1024`, `2048`, `4096`).
    pub width: usize,
    /// Edit grid height (e.g. `512`, `1024`, `2048`).
    pub height: usize,
    /// Optional initial simulation grid width (must be paired with `sim_height`).
    #[serde(default)]
    pub sim_width: Option<usize>,
    /// Optional initial simulation grid height (must be paired with `sim_width`).
    #[serde(default)]
    pub sim_height: Option<usize>,
    /// Optional initial planetary parameters preset.
    #[serde(default)]
    pub params: Option<PlanetParams>,
}

/// Terrain source of a [`NewWorldSpec`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum NewWorldTerrain {
    /// Uniform ocean basin ready to sculpt from scratch.
    BlankOcean {
        /// Human-readable world name.
        name: String,
        /// Initial seabed depth (`m`, defaults to `-2500.0`).
        #[serde(default)]
        depth_m: Option<f32>,
    },
    /// Deterministic FBM + ridged multifractal procedural planet.
    Procedural {
        /// Human-readable world name.
        name: String,
        /// Deterministic terrain seed.
        seed: u64,
        /// Optional intuitive customization parameters. When `None`, uses
        /// [`CustomTerrainParams::default`].
        #[serde(default)]
        custom: Option<CustomTerrainParams>,
    },
    /// Named synthetic fantasy preset.
    Synthetic {
        /// Preset archetype (`"cordillera"`, `"supercontinent"`, or `"archipelago"`).
        preset: SyntheticWorldKind,
        /// Optional custom project name (defaults to preset display name).
        #[serde(default)]
        name: Option<String>,
        /// Optional deterministic seed override.
        #[serde(default)]
        seed: Option<u64>,
    },
}

/// Request specification for a fast, non-mutating low-resolution terrain preview.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerrainPreviewRequest {
    /// Terrain source to preview (`Procedural` or `Synthetic`; `BlankOcean` returns flat seabed).
    #[serde(flatten)]
    pub terrain: NewWorldTerrain,
    /// Preview grid width (default `256`, bounded to `16..=512`).
    #[serde(default = "default_preview_width")]
    pub width: usize,
    /// Preview grid height (default `128`, bounded to `8..=256`).
    #[serde(default = "default_preview_height")]
    pub height: usize,
}

const fn default_preview_width() -> usize {
    256
}

const fn default_preview_height() -> usize {
    128
}

/// Generates a low-resolution terrain preview encoded in the standard `[width:u32, height:u32,
/// f32 LE...]` binary wire frame without mutating any active [`WorldState`].
pub fn generate_terrain_preview_wire(req: &TerrainPreviewRequest) -> Result<Vec<u8>, EngineError> {
    if !(16..=512).contains(&req.width) || !(8..=256).contains(&req.height) {
        return Err(EngineError::InvalidParameter {
            name: "preview_size",
            value: req.width as f32,
            min: 16.0,
            max: 512.0,
        });
    }
    let elev = build_terrain_elevation(&req.terrain, req.width, req.height)?;
    Ok(encode_f32_wire(elev.sculpted_grid()))
}

fn build_terrain_elevation(
    terrain: &NewWorldTerrain,
    width: usize,
    height: usize,
) -> Result<WorldElevation, EngineError> {
    match terrain {
        NewWorldTerrain::BlankOcean { depth_m, .. } => {
            let depth = depth_m.unwrap_or(-2_500.0);
            if !depth.is_finite() || !(-9_500.0..0.0).contains(&depth) {
                return Err(EngineError::InvalidParameter {
                    name: "depth_m",
                    value: depth,
                    min: -9_500.0,
                    max: -1.0,
                });
            }
            let grid = Grid::new(width, height, depth)?;
            WorldElevation::new(grid)
        }
        NewWorldTerrain::Procedural { seed, custom, .. } => {
            generate_procedural_world(width, height, *seed, &custom.unwrap_or_default())
        }
        NewWorldTerrain::Synthetic { preset, seed, .. } => {
            let actual_seed = seed.unwrap_or_else(|| preset.default_seed());
            generate_synthetic_world(*preset, width, height, actual_seed)
        }
    }
}

/// Serializable progress event emitted during [`WorldState::run_simulation`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SimProgressEvent {
    /// Currently executing physical stage.
    pub stage: SimStage,
    /// Human-readable stage label.
    pub stage_label: String,
    /// Overall progress fraction in `[0.0, 1.0]`.
    pub fraction: f32,
    /// Concise sub-step status text.
    pub message: String,
}

impl From<SimProgress> for SimProgressEvent {
    fn from(value: SimProgress) -> Self {
        Self {
            stage: value.stage,
            stage_label: value.stage.label().to_string(),
            fraction: value.fraction,
            message: value.message.to_string(),
        }
    }
}

/// Summary metrics returned after a full climate + hydrology simulation completes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SimSummary {
    /// Simulation grid width used for the run.
    pub sim_width: usize,
    /// Simulation grid height used for the run.
    pub sim_height: usize,
    /// Edit grid width used for classification & hydrology.
    pub edit_width: usize,
    /// Edit grid height used for classification & hydrology.
    pub edit_height: usize,
    /// Total wall-clock elapsed time (`ms`).
    pub elapsed_ms: f64,
    /// Global area-weighted annual mean surface temperature (`°C`).
    pub temp_mean_c: f64,
    /// Global area-weighted annual mean synoptic precipitation (`mm/yr`).
    pub global_mean_precip_mm_yr: f64,
    /// Count of exorheic freshwater lakes.
    pub freshwater_lake_count: usize,
    /// Count of closed-basin endorheic lakes.
    pub endorheic_lake_count: usize,
    /// Peak volumetric river discharge (`m³/s`).
    pub max_discharge_m3ps: f32,
    /// Distinct non-ocean Köppen-Geiger classes present on the edit grid.
    pub koppen_class_count: usize,
    /// Distinct non-ocean ecological biomes present on the edit grid.
    pub biome_class_count: usize,
}

/// Point climate & terrain inspection payload returned for hover/click climograph panels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CellClimateReport {
    /// Queried latitude (`deg`, clamped to `[-90, 90]`).
    pub lat_deg: f64,
    /// Queried longitude (`deg`, normalized to `[-180, 180)`).
    pub lon_deg: f64,
    /// Effective elevation at the queried location (`m`).
    pub elevation_m: f32,
    /// Whether the queried cell is land (`effective_elevation_m >= 0.0`).
    pub is_land: bool,
    /// Whether a simulation result is currently available.
    pub has_simulation: bool,
    /// Modeled Köppen-Geiger code (e.g. `"CFB"`, `"BWH"`, `"OCEAN"`).
    pub koppen_code: Option<String>,
    /// Modeled simplified climate zone code.
    pub zone_code: Option<String>,
    /// Modeled ecological biome code.
    pub biome_code: Option<String>,
    /// Lake classification (`"none"`, `"freshwater"`, `"endorheic"`).
    pub lake_kind: Option<String>,
    /// River volumetric discharge (`m³/s`).
    pub discharge_m3ps: Option<f32>,
    /// Annual downscaled precipitation (`mm/yr`).
    pub annual_precip_mm: Option<f32>,
    /// Annual local runoff (`mm/yr`).
    pub annual_runoff_mm: Option<f32>,
    /// Mean annual normalized soil moisture (`0..=1`).
    pub mean_soil_moisture: Option<f32>,
    /// Annual mean downscaled surface temperature (`°C`).
    pub mean_temp_c: Option<f32>,
    /// 12-month downscaled surface temperatures (`°C`, `Jan..Dec`).
    pub monthly_temp_c: Option<[f32; MONTHS_PER_YEAR]>,
    /// 12-month downscaled precipitation (`mm/month`, `Jan..Dec`).
    pub monthly_precip_mm: Option<[f32; MONTHS_PER_YEAR]>,
}

/// Maximum edit-grid cell count (`1024×512`) that caches all 12 monthly downscaled rasters.
/// Above this threshold (`2K`/`4K`), monthly downscale caches are bounded to 2 entries so peak
/// RAM stays well under 100 MB instead of growing to ~800 MB.
///
/// At or below it, [`execute_simulation`] keeps the months its streaming pass downscales anyway
/// and seeds the caches with them (plus the annual mean temperature), so the first monthly
/// layer view or export does not downscale them again under the session lock.
const FULL_MONTHLY_CACHE_CELL_LIMIT: usize = 524_288;

const fn caches_all_months(edit_cells: usize) -> bool {
    edit_cells <= FULL_MONTHLY_CACHE_CELL_LIMIT
}

/// Small LRU cache of monthly edit-grid `f32` rasters bounded to `max_entries`.
#[derive(Debug)]
struct MonthlyGridLru {
    entries: VecDeque<(usize, Grid<f32>)>,
    max_entries: usize,
}

impl MonthlyGridLru {
    fn new(max_entries: usize) -> Self {
        let cap = max_entries.max(1);
        Self {
            entries: VecDeque::with_capacity(cap),
            max_entries: cap,
        }
    }

    /// Fills the cache with `grids[month]` for each month, oldest first, keeping at most
    /// `max_entries` (the latest months).
    fn seed(&mut self, grids: Vec<Grid<f32>>) {
        for (month, grid) in grids.into_iter().enumerate() {
            if self.entries.len() >= self.max_entries {
                self.entries.pop_front();
            }
            self.entries.push_back((month, grid));
        }
    }

    /// Cached grid for `month`, without touching LRU order.
    fn peek(&self, month: usize) -> Option<&Grid<f32>> {
        self.entries
            .iter()
            .find_map(|(m, g)| (*m == month).then_some(g))
    }

    fn get_or_compute(
        &mut self,
        month: usize,
        compute: impl FnOnce() -> Result<Grid<f32>, EngineError>,
    ) -> Result<&Grid<f32>, EngineError> {
        if let Some(pos) = self.entries.iter().position(|(m, _)| *m == month) {
            if pos + 1 != self.entries.len()
                && let Some(item) = self.entries.remove(pos)
            {
                self.entries.push_back(item);
            }
            return self
                .entries
                .back()
                .map(|(_, g)| g)
                .ok_or(EngineError::SimulationRequired);
        }
        let grid = compute()?;
        if self.entries.len() >= self.max_entries {
            self.entries.pop_front();
        }
        self.entries.push_back((month, grid));
        self.entries
            .back()
            .map(|(_, g)| g)
            .ok_or(EngineError::SimulationRequired)
    }
}

/// Cached climate, classification, and hydrology outputs for the active world.
#[derive(Debug)]
struct SimulationCache {
    climate: SimClimate,
    edit_products: EditProducts,
    effective_edit: Grid<f32>,
    /// Bounded LRU cache of monthly downscaled edit-grid temperature rasters (`°C`).
    downscaled_temp_monthly_c: MonthlyGridLru,
    /// Bounded LRU cache of monthly downscaled edit-grid precipitation rasters (`mm/month`).
    downscaled_precip_monthly_mm: MonthlyGridLru,
    /// On-demand cached annual mean edit-grid temperature raster (`°C`).
    annual_temp_edit_c: Option<Grid<f32>>,
}

impl SimulationCache {
    /// `downscaled_months` and `annual_temp_edit_c` must have been downscaled from `climate` over
    /// `effective_edit`; they pre-fill the on-demand caches.
    fn new(
        climate: SimClimate,
        edit_products: EditProducts,
        effective_edit: Grid<f32>,
        downscaled_months: Option<DownscaledMonths>,
        annual_temp_edit_c: Option<Grid<f32>>,
    ) -> Self {
        let max_monthly = if caches_all_months(effective_edit.len()) {
            MONTHS_PER_YEAR
        } else {
            2
        };
        let mut downscaled_temp_monthly_c = MonthlyGridLru::new(max_monthly);
        let mut downscaled_precip_monthly_mm = MonthlyGridLru::new(max_monthly);
        if let Some(months) = downscaled_months {
            downscaled_temp_monthly_c.seed(months.temp_c);
            downscaled_precip_monthly_mm.seed(months.precip_mm);
        }
        Self {
            climate,
            edit_products,
            effective_edit,
            downscaled_temp_monthly_c,
            downscaled_precip_monthly_mm,
            annual_temp_edit_c,
        }
    }

    /// Borrows every cached downscaled edit-grid raster for the export pipeline.
    fn cached_edit_climate(&self) -> CachedEditClimate<'_> {
        CachedEditClimate {
            temp_monthly_c: std::array::from_fn(|m| self.downscaled_temp_monthly_c.peek(m)),
            precip_monthly_mm: std::array::from_fn(|m| self.downscaled_precip_monthly_mm.peek(m)),
            annual_temp_c: self.annual_temp_edit_c.as_ref(),
        }
    }

    fn temp_month_c(&mut self, month: usize) -> Result<&Grid<f32>, EngineError> {
        check_month(month)?;
        let temperature = &self.climate.temperature;
        let effective_edit = &self.effective_edit;
        self.downscaled_temp_monthly_c.get_or_compute(month, || {
            temperature.downscale_month_c(month, effective_edit)
        })
    }

    fn precip_month_mm(&mut self, month: usize) -> Result<&Grid<f32>, EngineError> {
        check_month(month)?;
        let moisture = &self.climate.moisture;
        let effective_edit = &self.effective_edit;
        self.downscaled_precip_monthly_mm.get_or_compute(month, || {
            moisture.downscale_precip_month_mm(month, effective_edit)
        })
    }

    fn annual_temp_c(&mut self) -> Result<&Grid<f32>, EngineError> {
        if self.annual_temp_edit_c.is_none() {
            let annual = self
                .climate
                .temperature
                .downscale_annual_mean_c(&self.effective_edit)?;
            self.annual_temp_edit_c = Some(annual);
        }
        self.annual_temp_edit_c
            .as_ref()
            .ok_or(EngineError::SimulationRequired)
    }
}

/// Immutable inputs snapshotted from [`WorldState`] so a climate + hydrology simulation can run
/// on a worker thread without holding the session lock.
#[derive(Debug, Clone)]
pub struct SimulationSnapshot {
    elevation: WorldElevation,
    params: PlanetParams,
    sim_config: SimConfig,
    terrain_revision: u64,
    /// The world's own params/config when the snapshot was taken, to detect edits made mid-run.
    world_settings: (PlanetParams, SimConfig),
}

/// Completed climate + hydrology outputs produced by [`execute_simulation`] ready to commit back
/// into [`WorldState::commit_simulation`].
#[derive(Debug)]
pub struct SimulationOutput {
    summary: SimSummary,
    params: PlanetParams,
    sim_config: SimConfig,
    terrain_revision: u64,
    world_settings: (PlanetParams, SimConfig),
    cache: SimulationCache,
}

/// Immutable inputs snapshotted from [`WorldState`] so [`execute_global_erosion`] runs lock-free.
#[derive(Debug, Clone)]
pub struct ErosionSnapshot {
    sculpted_m: Grid<f32>,
    sea_level_offset_m: f32,
    config: GlobalErosionConfig,
    rainfall_mm: Option<Grid<f32>>,
    terrain_revision: u64,
}

/// Completed lock-free global erosion outputs ready to commit into [`WorldState`].
#[derive(Debug)]
pub struct ErosionOutput {
    eroded_sculpted_m: Grid<f32>,
    summary: GlobalErosionSummary,
    terrain_revision: u64,
}

/// Combined result returned to the editor after a global erosion pass commits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErosionRunResult {
    /// Updated world metadata (bumped `terrain_revision`, `can_undo = true`, `simulation_stale = true`).
    pub meta: WorldMeta,
    /// Diagnostic erosion summary (incision/deposition/timing/rain-weighting).
    pub summary: GlobalErosionSummary,
}

/// Executes [`erode_global`] on an immutable [`ErosionSnapshot`] without holding any session lock.
pub fn execute_global_erosion(
    snapshot: &ErosionSnapshot,
    observer: &mut dyn ErosionObserver,
) -> Result<ErosionOutput, EngineError> {
    let mut eroded_sculpted_m = snapshot.sculpted_m.clone();
    let summary = erode_global(
        &mut eroded_sculpted_m,
        snapshot.sea_level_offset_m,
        &snapshot.config,
        snapshot.rainfall_mm.as_ref(),
        observer,
    )?;
    Ok(ErosionOutput {
        eroded_sculpted_m,
        summary,
        terrain_revision: snapshot.terrain_revision,
    })
}

/// Executes the full 5-stage climate, classification, and hydrology simulation on an immutable
/// [`SimulationSnapshot`] without holding any shared state lock.
pub fn execute_simulation(
    snapshot: &SimulationSnapshot,
    observer: &mut dyn SimObserver,
) -> Result<SimulationOutput, EngineError> {
    let start = Instant::now();

    let mut scaled_observer = ScaledClimateObserver { inner: observer };
    let climate = simulate_climate(
        &snapshot.elevation,
        &snapshot.params,
        &snapshot.sim_config,
        &mut scaled_observer,
    )?;
    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    observer.on_progress(SimProgress {
        stage: SimStage::HydrologyAndBiomes,
        fraction: 0.78,
        message: "Downscaling monthly climate for biomes & runoff",
    });

    let effective_edit = snapshot
        .elevation
        .effective_grid(snapshot.params.sea_level_offset_m);
    // When the cache will hold all 12 months anyway, keep the ones this pass downscales instead
    // of recomputing them on first view (inside the session lock).
    let keep_months = caches_all_months(effective_edit.len());
    let stream = if keep_months {
        stream_edit_climate_keeping_months
    } else {
        stream_edit_climate
    };
    let mut edit_pass = stream(
        &climate,
        &effective_edit,
        &snapshot.params,
        &HydrologyConfig::default(),
    )?;
    let downscaled_months = edit_pass.take_downscaled_months();
    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    observer.on_progress(SimProgress {
        stage: SimStage::HydrologyAndBiomes,
        fraction: 0.90,
        message: "Routing lakes & rivers (Priority-Flood D8)",
    });

    let edit_products = edit_pass.route_hydrology(&effective_edit)?;
    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    // The annual mean is downscaled from the annual sea-level mean (not averaged from the kept
    // months, which would differ in the last bits); it costs about one temperature month.
    let annual_temp_edit_c = keep_months
        .then(|| climate.temperature.downscale_annual_mean_c(&effective_edit))
        .transpose()?;

    let summary = build_sim_summary(
        &climate,
        &edit_products,
        effective_edit.width(),
        effective_edit.height(),
        start.elapsed().as_secs_f64() * 1_000.0,
    );

    observer.on_progress(SimProgress {
        stage: SimStage::HydrologyAndBiomes,
        fraction: 1.0,
        message: "Simulation complete",
    });

    Ok(SimulationOutput {
        summary,
        params: snapshot.params,
        sim_config: snapshot.sim_config,
        terrain_revision: snapshot.terrain_revision,
        world_settings: snapshot.world_settings,
        cache: SimulationCache::new(
            climate,
            edit_products,
            effective_edit,
            downscaled_months,
            annual_temp_edit_c,
        ),
    })
}

/// Authoritative in-memory world session state owned by `src-tauri` or `aether-cli serve-dev`.
#[derive(Debug)]
pub struct WorldState {
    name: String,
    elevation: WorldElevation,
    params: PlanetParams,
    sim_config: SimConfig,
    terrain_revision: u64,
    simulation_stale: bool,
    cache: Option<SimulationCache>,
    history: TileUndoStack,
    bookmarks: Vec<ViewportBookmark>,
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
            simulation_stale: true,
            cache: None,
            history: TileUndoStack::default(),
            bookmarks: Vec::new(),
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

    /// Creates a default interactive startup world (`cordillera` at `1024×512`).
    pub fn new_default_demo() -> Result<Self, EngineError> {
        Self::new_synthetic(
            SyntheticWorldKind::Cordillera,
            DEFAULT_EDIT_WIDTH,
            DEFAULT_EDIT_HEIGHT,
            None,
        )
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
            self.simulation_stale = true;
        }
        Ok(self.meta())
    }

    /// Replaces the active world from a [`NewWorldSpec`], clearing simulation caches and undo history.
    pub fn create_world(&mut self, spec: &NewWorldSpec) -> Result<WorldMeta, EngineError> {
        let next_params = spec.params.unwrap_or_default();
        next_params.validate()?;
        let next_sim =
            SimConfig::from_optional(spec.sim_width, spec.sim_height)?.unwrap_or_default();

        let elevation = build_terrain_elevation(&spec.terrain, spec.width, spec.height)?;
        let name = match &spec.terrain {
            NewWorldTerrain::BlankOcean { name, .. } | NewWorldTerrain::Procedural { name, .. } => {
                name.clone()
            }
            NewWorldTerrain::Synthetic { preset, name, .. } => name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(|| preset.display_name().to_string(), str::to_string),
        };

        self.replace_elevation(name, elevation);
        self.params = next_params;
        self.sim_config = next_sim;
        Ok(self.meta())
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
        encode_project_archive(&self.project_manifest(), &self.elevation)
    }

    /// Saves the current world to a `.aether` file on disk, returning the archive size in bytes.
    pub fn save_project_path(&self, path: &Path) -> Result<usize, EngineError> {
        save_project_file(path, &self.project_manifest(), &self.elevation)
    }

    /// Loads a `.aether` archive from memory bytes, replacing the active world session.
    pub fn load_project_bytes(&mut self, bytes: &[u8]) -> Result<WorldMeta, EngineError> {
        let (manifest, elevation) = decode_project_archive(bytes)?;
        self.apply_loaded_project(manifest, elevation);
        Ok(self.meta())
    }

    /// Loads a `.aether` archive from disk, replacing the active world session.
    pub fn load_project_path(&mut self, path: &Path) -> Result<WorldMeta, EngineError> {
        let (manifest, elevation) = load_project_file(path)?;
        self.apply_loaded_project(manifest, elevation);
        Ok(self.meta())
    }

    fn apply_loaded_project(&mut self, manifest: ProjectManifest, elevation: WorldElevation) {
        self.name = manifest.name;
        self.elevation = elevation;
        self.params = manifest.params;
        self.sim_config = SimConfig::new(manifest.sim_width, manifest.sim_height);
        self.bookmarks = manifest.bookmarks;
        self.terrain_revision = self.terrain_revision.saturating_add(1);
        self.simulation_stale = true;
        self.cache = None;
        self.history.clear();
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
    }

    /// Snapshots immutable terrain and optional cached runoff so [`execute_global_erosion`] can run
    /// without holding any lock on `self`.
    pub fn prepare_global_erosion(
        &self,
        config: GlobalErosionConfig,
    ) -> Result<ErosionSnapshot, EngineError> {
        config.validate()?;
        let sculpted_m = self.elevation.sculpted_grid().clone();
        let rainfall_mm = if config.use_simulated_rain {
            self.cache.as_ref().and_then(|cache| {
                let runoff = &cache.edit_products.hydrology.annual_runoff_mm;
                (runoff.width() == sculpted_m.width() && runoff.height() == sculpted_m.height())
                    .then(|| runoff.clone())
            })
        } else {
            None
        };
        Ok(ErosionSnapshot {
            sculpted_m,
            sea_level_offset_m: self.params.sea_level_offset_m,
            config,
            rainfall_mm,
            terrain_revision: self.terrain_revision,
        })
    }

    /// Commits a completed [`ErosionOutput`] into `self`, recording a single tile-diff Undo step
    /// and marking any cached simulation as stale.
    pub fn commit_global_erosion(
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
            self.elevation = WorldElevation::new(output.eroded_sculpted_m)?;
            self.terrain_revision = self.terrain_revision.saturating_add(1);
            self.simulation_stale = true;
        }
        Ok(ErosionRunResult {
            meta: self.meta(),
            summary: output.summary,
        })
    }

    /// Runs a synchronous global hydraulic + thermal erosion pass on `self`.
    pub fn run_global_erosion(
        &mut self,
        config: GlobalErosionConfig,
        observer: &mut dyn ErosionObserver,
    ) -> Result<ErosionRunResult, EngineError> {
        let snapshot = self.prepare_global_erosion(config)?;
        let output = execute_global_erosion(&snapshot, observer)?;
        self.commit_global_erosion(output)
    }

    /// Snapshots immutable terrain and configuration inputs so [`execute_simulation`] can run
    /// without holding any lock on `self`.
    pub fn prepare_simulation(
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
    pub fn commit_simulation(&mut self, output: SimulationOutput) -> SimSummary {
        if (self.params, self.sim_config) == output.world_settings {
            self.params = output.params;
            self.sim_config = output.sim_config;
        }
        self.simulation_stale = self.terrain_revision != output.terrain_revision
            || self.params != output.params
            || self.sim_config != output.sim_config;
        self.cache = Some(output.cache);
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

    /// Encodes a raster layer directly into the `[width:u32, height:u32, raster bytes...]` binary
    /// IPC frame in a single allocation (eliminating the second 33.5 MB copy at `4096×2048` that
    /// `layer_binary(...).to_wire_bytes()` performs).
    ///
    /// Output bytes are guaranteed to be bit-identical to `self.layer_binary(layer, month)?.to_wire_bytes()`.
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

        let cache = self.cache.as_mut().ok_or(EngineError::SimulationRequired)?;
        let bytes = match layer {
            LayerId::Elevation => unreachable!(),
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
                let m = month.unwrap_or(0);
                encode_f32_wire(&cache.climate.atmosphere.wind_u_monthly_mps[m])
            }
            LayerId::WindV => {
                let m = month.unwrap_or(0);
                encode_f32_wire(&cache.climate.atmosphere.wind_v_monthly_mps[m])
            }
            LayerId::Pressure => {
                let m = month.unwrap_or(0);
                encode_f32_wire(&cache.climate.atmosphere.pressure_monthly_pa[m])
            }
        };
        Ok(bytes)
    }

    /// Extracts a raster layer encoded as raw little-endian bytes (`f32` or `u8`) for binary IPC.
    ///
    /// Monthly edit-grid temperature/precipitation downscales come from the simulation's cache
    /// (pre-filled up to `1024×512`); larger grids compute and cache them on first access.
    pub fn layer_binary(
        &mut self,
        layer: LayerId,
        month: Option<usize>,
    ) -> Result<LayerBinary, EngineError> {
        if let Some(m) = month {
            check_month(m)?;
        }

        if layer == LayerId::Elevation {
            let sculpted = self.elevation.sculpted_grid();
            return Ok(LayerBinary {
                layer,
                width: sculpted.width(),
                height: sculpted.height(),
                dtype: LayerDtype::F32,
                grid: LayerGridKind::Edit,
                month: None,
                bytes: encode_effective_f32_grid(sculpted, self.params.sea_level_offset_m),
            });
        }

        let cache = self.cache.as_mut().ok_or(EngineError::SimulationRequired)?;
        let edit_w = cache.effective_edit.width();
        let edit_h = cache.effective_edit.height();
        let sim_w = cache.climate.sim_elevation_m.width();
        let sim_h = cache.climate.sim_elevation_m.height();

        let (width, height, resolved_month, bytes) = match layer {
            LayerId::Elevation => unreachable!(),
            LayerId::Biome => (
                edit_w,
                edit_h,
                None,
                cache.edit_products.classification.biome.as_slice().to_vec(),
            ),
            LayerId::Koppen => (
                edit_w,
                edit_h,
                None,
                cache
                    .edit_products
                    .classification
                    .koppen
                    .as_slice()
                    .to_vec(),
            ),
            LayerId::Zone => (
                edit_w,
                edit_h,
                None,
                cache.edit_products.classification.zone.as_slice().to_vec(),
            ),
            LayerId::LakeMask => (
                edit_w,
                edit_h,
                None,
                cache.edit_products.hydrology.lake_mask.as_slice().to_vec(),
            ),
            LayerId::Temperature => {
                let grid = match month {
                    Some(m) => cache.temp_month_c(m)?,
                    None => cache.annual_temp_c()?,
                };
                (edit_w, edit_h, month, encode_f32_grid(grid))
            }
            LayerId::Precipitation => {
                let grid = match month {
                    Some(m) => cache.precip_month_mm(m)?,
                    None => &cache.edit_products.hydrology.annual_precip_mm,
                };
                (edit_w, edit_h, month, encode_f32_grid(grid))
            }
            LayerId::SoilMoisture => (
                edit_w,
                edit_h,
                None,
                encode_f32_grid(&cache.edit_products.hydrology.mean_soil_moisture),
            ),
            LayerId::Runoff => (
                edit_w,
                edit_h,
                None,
                encode_f32_grid(&cache.edit_products.hydrology.annual_runoff_mm),
            ),
            LayerId::Discharge => (
                edit_w,
                edit_h,
                None,
                encode_f32_grid(&cache.edit_products.hydrology.discharge_m3ps),
            ),
            LayerId::Sst => {
                if let Some(m) = month {
                    (
                        sim_w,
                        sim_h,
                        Some(m),
                        encode_f32_grid(&cache.climate.ocean.sst_monthly_c[m]),
                    )
                } else {
                    let mean = cache.climate.ocean.annual_mean_sst_c();
                    (sim_w, sim_h, None, encode_f32_grid(&mean))
                }
            }
            LayerId::OceanCurrentU => (
                sim_w,
                sim_h,
                None,
                encode_f32_grid(&cache.climate.ocean.current_u_mps),
            ),
            LayerId::OceanCurrentV => (
                sim_w,
                sim_h,
                None,
                encode_f32_grid(&cache.climate.ocean.current_v_mps),
            ),
            LayerId::WindU => {
                let m = month.unwrap_or(0);
                (
                    sim_w,
                    sim_h,
                    Some(m),
                    encode_f32_grid(&cache.climate.atmosphere.wind_u_monthly_mps[m]),
                )
            }
            LayerId::WindV => {
                let m = month.unwrap_or(0);
                (
                    sim_w,
                    sim_h,
                    Some(m),
                    encode_f32_grid(&cache.climate.atmosphere.wind_v_monthly_mps[m]),
                )
            }
            LayerId::Pressure => {
                let m = month.unwrap_or(0);
                (
                    sim_w,
                    sim_h,
                    Some(m),
                    encode_f32_grid(&cache.climate.atmosphere.pressure_monthly_pa[m]),
                )
            }
        };

        Ok(LayerBinary {
            layer,
            width,
            height,
            dtype: layer.dtype(),
            grid: layer.grid_kind(),
            month: resolved_month,
            bytes,
        })
    }

    /// Extracts vector river polylines above `min_discharge_m3ps` (`m³/s`, default [`DEFAULT_RIVER_MIN_DISCHARGE_M3PS`]).
    pub fn river_network(
        &self,
        min_discharge_m3ps: Option<f32>,
    ) -> Result<RiverNetwork, EngineError> {
        let cache = self.cache.as_ref().ok_or(EngineError::SimulationRequired)?;
        let threshold = min_discharge_m3ps.unwrap_or(DEFAULT_RIVER_MIN_DISCHARGE_M3PS);
        if !threshold.is_finite() || threshold < 0.0 {
            return Err(EngineError::InvalidParameter {
                name: "min_discharge_m3ps",
                value: threshold,
                min: 0.0,
                max: f32::MAX,
            });
        }
        Ok(cache
            .edit_products
            .hydrology
            .extract_river_polylines(threshold))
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
        let lake_label = match lake {
            LakeKind::None => "none",
            LakeKind::Freshwater => "freshwater",
            LakeKind::Endorheic => "endorheic",
        };

        let discharge_m3ps = *cache.edit_products.hydrology.discharge_m3ps.get(ex, ey);
        let annual_precip_mm = *cache.edit_products.hydrology.annual_precip_mm.get(ex, ey);
        let annual_runoff_mm = *cache.edit_products.hydrology.annual_runoff_mm.get(ex, ey);
        let mean_soil_moisture = *cache.edit_products.hydrology.mean_soil_moisture.get(ex, ey);

        let mut monthly_temp_c = [0.0_f32; MONTHS_PER_YEAR];
        let mut monthly_precip_mm = [0.0_f32; MONTHS_PER_YEAR];
        let mut temp_sum = 0.0_f64;

        for m in 0..MONTHS_PER_YEAR {
            let t =
                cache
                    .climate
                    .temperature
                    .sample_point_c(m, clamped_lat, wrapped_lon, elevation_m);
            monthly_temp_c[m] = t;
            temp_sum += f64::from(t);

            monthly_precip_mm[m] =
                cache
                    .climate
                    .moisture
                    .sample_precip_point_mm(m, ex, ey, &cache.effective_edit)?;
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
            lake_kind: Some(lake_label.to_string()),
            discharge_m3ps: Some(discharge_m3ps),
            annual_precip_mm: Some(annual_precip_mm),
            annual_runoff_mm: Some(annual_runoff_mm),
            mean_soil_moisture: Some(mean_soil_moisture),
            mean_temp_c: Some(mean_temp_c),
            monthly_temp_c: Some(monthly_temp_c),
            monthly_precip_mm: Some(monthly_precip_mm),
        })
    }

    fn finish_terrain_patch(
        &mut self,
        (x, y, width, height): (usize, usize, usize, usize),
    ) -> DirtyPatch {
        self.terrain_revision = self.terrain_revision.saturating_add(1);
        self.simulation_stale = true;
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
        self.simulation_stale = true;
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
    /// in a single allocation (bit-identical to `apply_brush_patch(stroke)?.to_wire_bytes()`).
    pub fn apply_brush_wire_bytes(&mut self, stroke: BrushStroke) -> Result<Vec<u8>, EngineError> {
        let sea_offset = self.params.sea_level_offset_m;
        let bounds = apply_brush_to_grid(
            self.elevation.sculpted_grid_mut(),
            sea_offset,
            stroke,
            &mut self.history,
        )?;
        Ok(self.finish_terrain_wire(bounds))
    }

    /// Undoes the most recent terrain sculpting stroke, returning its encoded [`DirtyPatch`] wire
    /// frame in a single allocation if history was non-empty.
    pub fn undo_wire_bytes(&mut self) -> Option<Vec<u8>> {
        let bounds = self.history.undo(self.elevation.sculpted_grid_mut())?;
        Some(self.finish_terrain_wire(bounds))
    }

    /// Reapplies the most recently undone sculpting stroke, returning its encoded [`DirtyPatch`]
    /// wire frame in a single allocation if history was non-empty.
    pub fn redo_wire_bytes(&mut self) -> Option<Vec<u8>> {
        let bounds = self.history.redo(self.elevation.sculpted_grid_mut())?;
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
        Ok(self.finish_terrain_patch(bounds))
    }

    /// Undoes the most recent terrain sculpting stroke, returning its incremental [`DirtyPatch`]
    /// if history was non-empty.
    pub fn undo_patch(&mut self) -> Option<DirtyPatch> {
        let bounds = self.history.undo(self.elevation.sculpted_grid_mut())?;
        Some(self.finish_terrain_patch(bounds))
    }

    /// Reapplies the most recently undone sculpting stroke, returning its incremental [`DirtyPatch`].
    pub fn redo_patch(&mut self) -> Option<DirtyPatch> {
        let bounds = self.history.redo(self.elevation.sculpted_grid_mut())?;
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
        let src = ExportSource {
            name: &self.name,
            engine_id: CLIMATE_ENGINE_25D_ID,
            engine_version: CLIMATE_ENGINE_25D_VERSION,
            params: self.params,
            effective_edit,
            climate: self.cache.as_ref().map(|c| &c.climate),
            edit_products: self.cache.as_ref().map(|c| &c.edit_products),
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

/// Scales Stage 1–4 progress (`0.0..=1.0`) into `[0.0, 0.75]` so Stage 5 occupies `[0.75, 1.0]`.
struct ScaledClimateObserver<'a> {
    inner: &'a mut dyn SimObserver,
}

impl SimObserver for ScaledClimateObserver<'_> {
    fn on_progress(&mut self, progress: SimProgress) {
        self.inner.on_progress(SimProgress {
            stage: progress.stage,
            fraction: (progress.fraction.clamp(0.0, 1.0)) * 0.75,
            message: progress.message,
        });
    }

    fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }
}

fn build_sim_summary(
    climate: &SimClimate,
    edit_products: &EditProducts,
    edit_width: usize,
    edit_height: usize,
    elapsed_ms: f64,
) -> SimSummary {
    let temp_mean_c = climate
        .temperature
        .annual_mean_surface_temp_c()
        .area_weighted_mean();
    let global_mean_precip_mm_yr = climate
        .moisture
        .annual_precip_synoptic_mm()
        .area_weighted_mean();
    let stats = edit_products.hydrology.stats;

    SimSummary {
        sim_width: climate.sim_elevation_m.width(),
        sim_height: climate.sim_elevation_m.height(),
        edit_width,
        edit_height,
        elapsed_ms,
        temp_mean_c,
        global_mean_precip_mm_yr,
        freshwater_lake_count: stats.freshwater_lake_count,
        endorheic_lake_count: stats.endorheic_lake_count,
        max_discharge_m3ps: stats.max_discharge_m3ps,
        koppen_class_count: count_distinct_land_ids(&edit_products.classification.koppen),
        biome_class_count: count_distinct_land_ids(&edit_products.classification.biome),
    }
}

fn count_distinct_land_ids(grid: &Grid<u8>) -> usize {
    let mut seen = [false; 256];
    for &id in grid.as_slice() {
        if id != 0 {
            seen[usize::from(id)] = true;
        }
    }
    seen.into_iter().filter(|&v| v).count()
}

fn elevation_stats(sculpted: &Grid<f32>, sea_level_offset_m: f32) -> (f32, f32, f64) {
    let mut min_v = f32::INFINITY;
    let mut max_v = f32::NEG_INFINITY;
    let mut hit_area = 0.0_f64;
    let mut total_area = 0.0_f64;
    let width = sculpted.width() as f64;
    for (y, row) in sculpted.rows().enumerate() {
        let area = sculpted.cell_area_m2(y);
        let mut hits = 0_usize;
        for &raw in row {
            let eff = raw - sea_level_offset_m;
            if eff < min_v {
                min_v = eff;
            }
            if eff > max_v {
                max_v = eff;
            }
            if eff >= 0.0 {
                hits += 1;
            }
        }
        hit_area += (hits as f64) * area;
        total_area += width * area;
    }
    let land_fraction = if total_area > 0.0 {
        hit_area / total_area
    } else {
        0.0
    };
    (min_v, max_v, land_fraction)
}

fn push_layer_wire_header(out: &mut Vec<u8>, width: usize, height: usize) {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "grid dimensions fit comfortably in u32"
    )]
    {
        out.extend_from_slice(&(width as u32).to_le_bytes());
        out.extend_from_slice(&(height as u32).to_le_bytes());
    }
}

fn encode_u8_wire(grid: &Grid<u8>) -> Vec<u8> {
    let slice = grid.as_slice();
    let mut out = Vec::with_capacity(LayerBinary::WIRE_HEADER_BYTES + slice.len());
    push_layer_wire_header(&mut out, grid.width(), grid.height());
    out.extend_from_slice(slice);
    out
}

fn encode_f32_wire(grid: &Grid<f32>) -> Vec<u8> {
    let slice = grid.as_slice();
    let mut out = Vec::with_capacity(LayerBinary::WIRE_HEADER_BYTES + size_of_val(slice));
    push_layer_wire_header(&mut out, grid.width(), grid.height());
    extend_f32_slice_le_bytes(&mut out, slice);
    out
}

fn encode_effective_f32_wire(sculpted: &Grid<f32>, sea_level_offset_m: f32) -> Vec<u8> {
    let slice = sculpted.as_slice();
    let mut out = Vec::with_capacity(LayerBinary::WIRE_HEADER_BYTES + size_of_val(slice));
    push_layer_wire_header(&mut out, sculpted.width(), sculpted.height());
    if sea_level_offset_m == 0.0 {
        extend_f32_slice_le_bytes(&mut out, slice);
    } else {
        for &v in slice {
            out.extend_from_slice(&(v - sea_level_offset_m).to_le_bytes());
        }
    }
    out
}

fn encode_f32_grid(grid: &Grid<f32>) -> Vec<u8> {
    f32_slice_to_le_bytes(grid.as_slice())
}

fn encode_effective_f32_grid(sculpted: &Grid<f32>, sea_level_offset_m: f32) -> Vec<u8> {
    if sea_level_offset_m == 0.0 {
        f32_slice_to_le_bytes(sculpted.as_slice())
    } else {
        f32_to_le_bytes(sculpted.as_slice().iter().map(|&v| v - sea_level_offset_m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_wire_frame_reports_cached_grid_not_configured_sim_grid() {
        let mut state = WorldState::new_procedural("Wire", 32, 16, 3).expect("world");
        state
            .run_simulation(
                PlanetParams::default(),
                Some(SimConfig::new(36, 18)),
                &mut NoopObserver,
            )
            .expect("simulation");
        // Change the sim resolution setting without re-simulating.
        let meta = state
            .set_planet_params(PlanetParams::default(), Some(SimConfig::new(72, 36)))
            .expect("params");
        assert_eq!((meta.sim_width, meta.sim_height), (72, 36));

        let wire = state
            .layer_binary(LayerId::WindU, Some(0))
            .expect("wind layer")
            .to_wire_bytes();
        let dim =
            |at: usize| u32::from_le_bytes(wire[at..at + 4].try_into().expect("u32 header field"));
        assert_eq!(
            (dim(0), dim(4)),
            (36, 18),
            "dims must describe the cached raster"
        );
        assert_eq!(
            wire.len(),
            LayerBinary::WIRE_HEADER_BYTES + 36 * 18 * size_of::<f32>()
        );
        // Single-allocation `layer_wire_bytes` must match `layer_binary(...).to_wire_bytes()`
        // byte-for-byte across f32, u8, sim, and sea-level-shifted elevation layers.
        for (layer, month) in [
            (LayerId::Elevation, None),
            (LayerId::Biome, None),
            (LayerId::Temperature, Some(0)),
            (LayerId::WindU, Some(0)),
        ] {
            let via_binary = state
                .layer_binary(layer, month)
                .expect("layer_binary")
                .to_wire_bytes();
            let direct = state
                .layer_wire_bytes(layer, month)
                .expect("layer_wire_bytes");
            assert_eq!(direct, via_binary, "wire mismatch for {layer:?}");
        }
        state
            .set_planet_params(
                PlanetParams {
                    sea_level_offset_m: 75.0,
                    ..PlanetParams::default()
                },
                None,
            )
            .expect("sea level shift");
        assert_eq!(
            state
                .layer_wire_bytes(LayerId::Elevation, None)
                .expect("shifted wire"),
            state
                .layer_binary(LayerId::Elevation, None)
                .expect("shifted bin")
                .to_wire_bytes()
        );
    }

    fn bits(g: &Grid<f32>) -> Vec<u32> {
        g.as_slice().iter().map(|v| v.to_bits()).collect()
    }

    fn simulated_cordillera(seed: u64) -> WorldState {
        let mut state =
            WorldState::new_synthetic(SyntheticWorldKind::Cordillera, 64, 32, Some(seed))
                .expect("synthetic world");
        state
            .run_simulation(
                PlanetParams::default(),
                Some(SimConfig::new(36, 18)),
                &mut NoopObserver,
            )
            .expect("simulation");
        state
    }

    #[test]
    fn simulation_seeds_monthly_caches_with_exact_on_demand_downscales() {
        let state = simulated_cordillera(5);
        let cache = state.cache.as_ref().expect("cache");
        let edit = &cache.effective_edit;
        for m in 0..MONTHS_PER_YEAR {
            let t = cache
                .climate
                .temperature
                .downscale_month_c(m, edit)
                .unwrap();
            let p = cache
                .climate
                .moisture
                .downscale_precip_month_mm(m, edit)
                .unwrap();
            let seeded_t = cache
                .downscaled_temp_monthly_c
                .peek(m)
                .expect("temp seeded");
            let seeded_p = cache
                .downscaled_precip_monthly_mm
                .peek(m)
                .expect("precip seeded");
            assert_eq!(bits(seeded_t), bits(&t), "temperature month {m}");
            assert_eq!(bits(seeded_p), bits(&p), "precipitation month {m}");
        }
        let annual = cache
            .climate
            .temperature
            .downscale_annual_mean_c(edit)
            .unwrap();
        let seeded_annual = cache.annual_temp_edit_c.as_ref().expect("annual seeded");
        assert_eq!(bits(seeded_annual), bits(&annual));
    }

    #[test]
    fn exports_reusing_cached_downscales_match_fresh_downscales_bytewise() {
        let state = simulated_cordillera(21);
        let cache = state.cache.as_ref().expect("cache");
        let cached = cache.cached_edit_climate();
        assert!(cached.temp_monthly_c.iter().all(Option::is_some));
        assert!(cached.precip_monthly_mm.iter().all(Option::is_some));
        assert!(cached.annual_temp_c.is_some());

        let fresh_src = ExportSource {
            name: &state.name,
            engine_id: CLIMATE_ENGINE_25D_ID,
            engine_version: CLIMATE_ENGINE_25D_VERSION,
            params: state.params,
            effective_edit: &cache.effective_edit,
            climate: Some(&cache.climate),
            edit_products: Some(&cache.edit_products),
            cached: CachedEditClimate::default(),
        };
        let base = ExportRequest {
            format: crate::ExportFormat::GameDataBundle,
            destination_path: String::new(),
            layer: None,
            month: None,
            include_monthly_sequence: false,
            overlays: crate::ExportOverlayConfig::default(),
            crop: None,
            bundle_encoding: crate::BundleEncoding::RawBinary,
            bundle_resolution: crate::BundleResolution::EditGrid,
            as_zip: true,
            include_rivers_json: false,
            monthly_layers: vec![
                crate::ExportMonthlyLayer::Temperature,
                crate::ExportMonthlyLayer::Precipitation,
                crate::ExportMonthlyLayer::SoilMoisture,
                crate::ExportMonthlyLayer::Runoff,
            ],
        };
        let png = |layer: LayerId, month: Option<usize>, sequence: bool| ExportRequest {
            format: crate::ExportFormat::PngRender,
            layer: Some(layer),
            month,
            include_monthly_sequence: sequence,
            monthly_layers: Vec::new(),
            ..base.clone()
        };
        let requests = [
            base.clone(),
            ExportRequest {
                bundle_resolution: crate::BundleResolution::SimGrid,
                ..base.clone()
            },
            png(LayerId::Temperature, None, false),
            png(LayerId::Temperature, Some(3), false),
            png(LayerId::Precipitation, Some(7), false),
            png(LayerId::Precipitation, None, true),
        ];
        for req in &requests {
            let reused = state.export_to_bytes(req).expect("export with cache");
            let fresh = export_to_bytes(&fresh_src, req).expect("export without cache");
            assert_eq!(reused, fresh, "{:?} {:?}", req.format, req.layer);
        }
    }

    #[test]
    fn meta_elevation_stats_track_terrain_and_sea_level_changes() {
        let mut state = WorldState::new_synthetic(SyntheticWorldKind::Cordillera, 64, 32, Some(3))
            .expect("synthetic world");
        let fresh = |s: &WorldState| {
            elevation_stats(s.elevation.sculpted_grid(), s.params.sea_level_offset_m)
        };
        assert_eq!(state.elevation_stats(), fresh(&state));
        assert_eq!(state.elevation_stats(), fresh(&state));

        state
            .apply_brush_patch(BrushStroke {
                kind: crate::sculpt::BrushKind::Raise,
                lat_deg: 0.0,
                lon_deg: 0.0,
                radius_km: 2_000.0,
                strength: 1.0,
                falloff: crate::sculpt::BrushFalloff::Smooth,
                target_elevation_m: None,
                lock: crate::sculpt::BrushLock::None,
                stroke_id: Some(1),
                seed: None,
                erosion_mode: crate::erosion::ErosionBrushMode::Combined,
            })
            .expect("brush");
        let after_brush = state.meta();
        assert_eq!(
            (
                after_brush.min_elevation_m,
                after_brush.max_elevation_m,
                after_brush.land_fraction
            ),
            fresh(&state)
        );
        state.undo_patch().expect("undo");
        assert_eq!(state.elevation_stats(), fresh(&state));

        // Committing a run adopts its params (including sea level) without a terrain revision bump.
        let raised_sea = PlanetParams {
            sea_level_offset_m: 400.0,
            ..PlanetParams::default()
        };
        let revision = state.terrain_revision;
        state
            .run_simulation(raised_sea, Some(SimConfig::new(36, 18)), &mut NoopObserver)
            .expect("simulation");
        assert_eq!(state.terrain_revision, revision);
        assert_eq!(state.elevation_stats(), fresh(&state));
        assert!(state.meta().land_fraction < after_brush.land_fraction);
    }

    #[test]
    fn new_world_spec_wire_shape_is_flat_and_mode_tagged() {
        let spec: NewWorldSpec = serde_json::from_str(
            r#"{"mode":"synthetic","preset":"archipelago","width":64,"height":32,"sim_width":36,"sim_height":18}"#,
        )
        .expect("synthetic spec");
        assert_eq!(
            spec.terrain,
            NewWorldTerrain::Synthetic {
                preset: SyntheticWorldKind::Archipelago,
                name: None,
                seed: None,
            }
        );
        assert_eq!((spec.width, spec.sim_width), (64, Some(36)));

        let blank: NewWorldSpec =
            serde_json::from_str(r#"{"mode":"blank_ocean","name":"Sea","width":8,"height":4}"#)
                .expect("blank spec");
        assert!(matches!(
            blank.terrain,
            NewWorldTerrain::BlankOcean { depth_m: None, .. }
        ));
        assert!(
            serde_json::from_str::<NewWorldSpec>(
                r#"{"mode":"synthetic","preset":"atlantis","width":8,"height":4}"#
            )
            .is_err()
        );

        let custom: NewWorldSpec = serde_json::from_str(
            r#"{"mode":"procedural","name":"Custom","seed":123,"width":64,"height":32,"custom":{"ocean_fraction":0.82,"fragmentation":0.7}}"#,
        )
        .expect("custom procedural spec");
        assert!(matches!(
            custom.terrain,
            NewWorldTerrain::Procedural {
                custom: Some(p),
                ..
            } if (p.ocean_fraction - 0.82).abs() < 1e-6 && (p.fragmentation - 0.7).abs() < 1e-6
        ));

        let preview_req: TerrainPreviewRequest = serde_json::from_str(
            r#"{"mode":"procedural","name":"Prev","seed":42,"custom":{"ocean_fraction":0.6}}"#,
        )
        .expect("preview request");
        let wire = generate_terrain_preview_wire(&preview_req).expect("preview wire");
        assert_eq!(wire.len(), 8 + 256 * 128 * 4);
    }
    use crate::climate::NoopObserver;

    struct RecordingObserver {
        events: Vec<SimProgressEvent>,
    }

    impl SimObserver for RecordingObserver {
        fn on_progress(&mut self, progress: SimProgress) {
            self.events.push(SimProgressEvent::from(progress));
        }
    }

    #[test]
    fn world_state_elevation_binary_round_trips_and_requires_sim_for_climate() {
        let mut state = WorldState::new_synthetic(SyntheticWorldKind::Cordillera, 64, 32, Some(7))
            .expect("synthetic world should construct");

        let meta = state.meta();
        assert_eq!(meta.edit_width, 64);
        assert_eq!(meta.edit_height, 32);
        assert!(!meta.has_simulation);
        assert!(meta.simulation_stale);

        let elev_bin = state
            .layer_binary(LayerId::Elevation, None)
            .expect("elevation binary should be available before simulation");
        assert_eq!(elev_bin.width, 64);
        assert_eq!(elev_bin.height, 32);
        assert_eq!(elev_bin.dtype, LayerDtype::F32);
        assert_eq!(elev_bin.bytes.len(), 64 * 32 * 4);

        let first_val = f32::from_le_bytes(
            elev_bin.bytes[0..4]
                .try_into()
                .expect("4 bytes per f32 cell"),
        );
        assert!(first_val.is_finite());

        assert!(matches!(
            state.layer_binary(LayerId::Biome, None),
            Err(EngineError::SimulationRequired)
        ));

        let pre_inspect = state
            .inspect_point(0.0, 0.0)
            .expect("point inspection works before simulation");
        assert!(!pre_inspect.has_simulation);
        assert!(pre_inspect.koppen_code.is_none());
    }

    #[test]
    fn world_state_simulation_populates_binary_layers_and_point_inspection() {
        let mut state = WorldState::new_synthetic(SyntheticWorldKind::Cordillera, 64, 32, Some(99))
            .expect("synthetic world should construct");
        let mut observer = RecordingObserver { events: Vec::new() };

        let summary = state
            .run_simulation(
                PlanetParams::default(),
                Some(SimConfig::new(36, 18)),
                &mut observer,
            )
            .expect("simulation should succeed");

        assert_eq!(summary.sim_width, 36);
        assert_eq!(summary.sim_height, 18);
        assert_eq!(summary.edit_width, 64);
        assert_eq!(summary.edit_height, 32);
        assert!(observer.events.len() >= 2);
        assert!(
            observer
                .events
                .last()
                .is_some_and(|e| (e.fraction - 1.0).abs() < 1e-6)
        );

        let meta = state.meta();
        assert!(meta.has_simulation);
        assert!(!meta.simulation_stale);

        let biome = state
            .layer_binary(LayerId::Biome, None)
            .expect("biome layer should be available");
        assert_eq!(biome.dtype, LayerDtype::U8);
        assert_eq!(biome.bytes.len(), 64 * 32);

        let temp_jul = state
            .layer_binary(LayerId::Temperature, Some(6))
            .expect("monthly temperature should downscale cleanly");
        assert_eq!(temp_jul.dtype, LayerDtype::F32);
        assert_eq!(temp_jul.bytes.len(), 64 * 32 * 4);

        let sst = state
            .layer_binary(LayerId::Sst, Some(0))
            .expect("sim-grid SST should serialize cleanly");
        assert_eq!(sst.grid, LayerGridKind::Sim);
        assert_eq!(sst.width, 36);
        assert_eq!(sst.height, 18);
        assert_eq!(sst.bytes.len(), 36 * 18 * 4);

        let report = state
            .inspect_point(10.0, 0.0)
            .expect("point inspection should succeed after simulation");
        assert!(report.has_simulation);
        assert!(report.koppen_code.is_some());
        assert!(report.monthly_temp_c.is_some());
        assert!(report.monthly_precip_mm.is_some());

        assert!(matches!(
            state.layer_binary(LayerId::Temperature, Some(12)),
            Err(EngineError::InvalidParameter { name: "month", .. })
        ));
    }

    #[test]
    fn layer_id_parses_all_wire_names_and_rejects_unknown() {
        for layer in LayerId::ALL {
            let parsed = LayerId::from_str(layer.as_str()).expect("known layer must parse");
            assert_eq!(parsed, layer);
            assert_eq!(
                serde_json::to_value(layer).expect("serialize layer"),
                serde_json::Value::String(layer.as_str().to_string()),
                "as_str must match the serde wire name"
            );
        }

        assert!(matches!(
            LayerId::from_str("not_a_layer"),
            Err(EngineError::UnknownLayer { .. })
        ));
    }

    #[test]
    fn brush_undo_redo_and_new_world_work_end_to_end() {
        let mut state = WorldState::new_procedural("test", 64, 32, 1).expect("world builds");
        assert!(matches!(
            state.run_simulation(
                PlanetParams::default(),
                Some(SimConfig::new(2, 1)),
                &mut NoopObserver
            ),
            Err(EngineError::InvalidDimensions { .. })
        ));

        let before = state
            .layer_binary(LayerId::Elevation, None)
            .expect("elevation before");

        let patch = state
            .apply_brush_patch(BrushStroke {
                kind: crate::sculpt::BrushKind::Raise,
                lat_deg: 0.0,
                lon_deg: 0.0,
                radius_km: 600.0,
                strength: 0.8,
                falloff: crate::sculpt::BrushFalloff::Smooth,
                target_elevation_m: None,
                lock: crate::sculpt::BrushLock::None,
                stroke_id: Some(7),
                seed: None,
                erosion_mode: crate::erosion::ErosionBrushMode::Combined,
            })
            .expect("brush succeeds");
        assert!(patch.can_undo);
        assert!(!patch.can_redo);
        assert_eq!(
            patch.elevation_bytes.len(),
            patch.rect.width * patch.rect.height * 4
        );

        let undone = state.undo_patch().expect("undo returns dirty patch");
        assert!(!undone.can_undo);
        assert!(undone.can_redo);
        let after_undo = state
            .layer_binary(LayerId::Elevation, None)
            .expect("elevation after undo");
        assert_eq!(before.bytes, after_undo.bytes);

        let redone = state.redo_patch().expect("redo returns dirty patch");
        assert!(redone.can_undo);
        assert!(!redone.can_redo);

        let blank_meta = state
            .create_world(&NewWorldSpec {
                terrain: NewWorldTerrain::BlankOcean {
                    name: "Blank Sea".to_string(),
                    depth_m: Some(-3_000.0),
                },
                width: 32,
                height: 16,
                sim_width: None,
                sim_height: None,
                params: None,
            })
            .expect("blank ocean builds");
        assert_eq!(blank_meta.edit_width, 32);
        assert_eq!(blank_meta.undo_depth, 0);
        assert!(blank_meta.land_fraction < 1e-6);

        // Save/load .aether project archive round-trip
        let archive_bytes = state.save_project_bytes().expect("save .aether");
        let loaded_meta = state
            .load_project_bytes(&archive_bytes)
            .expect("load .aether");
        assert_eq!(loaded_meta.name, "Blank Sea");
        assert_eq!(loaded_meta.edit_width, 32);

        // Exporting Biome PNG before simulation requires running climate first.
        assert!(matches!(
            state.export_to_bytes(&ExportRequest {
                format: crate::export::ExportFormat::PngRender,
                destination_path: String::new(),
                layer: Some(LayerId::Biome),
                month: None,
                include_monthly_sequence: false,
                overlays: crate::export::ExportOverlayConfig::default(),
                crop: None,
                bundle_encoding: crate::export::BundleEncoding::RawBinary,
                bundle_resolution: crate::export::BundleResolution::EditGrid,
                as_zip: false,
                include_rivers_json: true,
                monthly_layers: Vec::new(),
            }),
            Err(EngineError::SimulationRequired)
        ));
    }

    #[test]
    fn set_planet_params_persists_without_sim_and_inspect_matches_full_downscale() {
        let mut state = WorldState::new_synthetic(SyntheticWorldKind::Cordillera, 64, 32, Some(11))
            .expect("synthetic world constructs");
        let updated_params = PlanetParams {
            axial_tilt_deg: 28.0,
            sea_level_offset_m: 120.0,
            ..PlanetParams::default()
        };
        let meta = state
            .set_planet_params(updated_params, Some(SimConfig::new(36, 18)))
            .expect("set_planet_params succeeds");
        assert!((meta.params.axial_tilt_deg - 28.0).abs() < 1e-6);
        assert!((meta.params.sea_level_offset_m - 120.0).abs() < 1e-6);
        assert_eq!(meta.sim_width, 36);
        assert_eq!(meta.sim_height, 18);
        assert!(meta.simulation_stale);

        // Saving before simulation preserves updated params & sim dimensions.
        let bytes = state.save_project_bytes().expect("save .aether");
        let mut reloaded =
            WorldState::new_procedural("empty", 32, 16, 1).expect("placeholder world");
        let loaded_meta = reloaded.load_project_bytes(&bytes).expect("load .aether");
        assert!((loaded_meta.params.axial_tilt_deg - 28.0).abs() < 1e-6);
        assert!((loaded_meta.params.sea_level_offset_m - 120.0).abs() < 1e-6);
        assert_eq!(loaded_meta.sim_width, 36);

        // Run simulation and verify O(1) inspect_point matches downscaled monthly precip exactly.
        state
            .run_simulation(
                updated_params,
                Some(SimConfig::new(36, 18)),
                &mut NoopObserver,
            )
            .expect("sim succeeds");
        let report = state.inspect_point(15.0, -20.0).expect("inspect succeeds");
        let monthly_p = report.monthly_precip_mm.expect("monthly precip present");
        let (ex, ey) = state
            .elevation
            .sculpted_grid()
            .nearest_cell(report.lat_deg, report.lon_deg);
        for (m, &sampled_p) in monthly_p.iter().enumerate() {
            let layer = state
                .layer_binary(LayerId::Precipitation, Some(m))
                .expect("monthly precip binary");
            let idx = (ey * 64 + ex) * 4;
            let full_p = f32::from_le_bytes(
                layer.bytes[idx..idx + 4]
                    .try_into()
                    .expect("4 bytes per f32"),
            );
            assert!(
                (sampled_p - full_p).abs() < 1e-4,
                "month {m}: sampled {sampled_p} != full {full_p}"
            );
        }
    }
}
