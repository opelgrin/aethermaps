//! Public IPC/wire DTOs, layer metadata, and world-creation specifications for [`super::WorldState`].

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::climate::{MONTHS_PER_YEAR, SimProgress, SimStage};
use crate::elevation::WorldElevation;
use crate::error::EngineError;
use crate::grid::Grid;
use crate::params::PlanetParams;
use crate::project::ViewportBookmark;
use crate::tectonics::{PlateLayout, TectonicParams, TectonicWorld, generate_tectonic_world};
use crate::terrain::{
    CustomTerrainParams, SyntheticWorldKind, generate_procedural_world, generate_synthetic_world,
};

use crate::world_build::{
    NoopWorldBuildObserver, WorldBuildObserver, WorldBuildProgress, WorldBuildStage,
};

use super::realms::RealmsMeta;
use super::regions::RegionMeta;
use super::wire::encode_f32_wire;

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
    /// Eastward near-surface wind (`m/s`, sim grid, `f32`; monthly or annual mean).
    WindU,
    /// Northward near-surface wind (`m/s`, sim grid, `f32`; monthly or annual mean).
    WindV,
    /// Sea-level-equivalent surface pressure (`Pa`, sim grid, `f32`; monthly or annual mean).
    Pressure,
    /// Class in [`crate::palette::REALM_CLASS_COLORS`] of the realm that holds each place (up to
    /// twice the size of the edit grid, `u8`). Follows the saved borders, so it needs a political
    /// map but no simulation.
    Realms,
    /// People that the land feeds (`people/km²`, edit grid, `f32`), computed on every request.
    Population,
}

impl LayerId {
    /// Every layer, in declaration order.
    pub const ALL: [Self; 18] = [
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
        Self::Realms,
        Self::Population,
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
            Self::Realms => "realms",
            Self::Population => "population",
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
    /// Whether the world has plates to edit: it was built from them, or began as a blank ocean.
    pub has_plates: bool,
    /// The regional map that is currently open, if any.
    pub region: Option<RegionMeta>,
    /// All regional maps saved with this world, in creation order.
    #[serde(default)]
    pub regions: Vec<RegionMeta>,
    /// Summary of the political map saved with this world, if any.
    #[serde(default)]
    pub realms: Option<RealmsMeta>,
    /// Steps back in the history of the political map, which is apart from that of the terrain.
    #[serde(default)]
    pub realms_undo_depth: usize,
    /// Undone steps of the political map.
    #[serde(default)]
    pub realms_redo_depth: usize,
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
    /// Uniform ocean basin on a single plate, ready to sculpt or to build plates on from scratch.
    BlankOcean {
        /// Human-readable world name.
        name: String,
        /// Initial seabed depth (`m`, defaults to `-2500.0`).
        #[serde(default)]
        depth_m: Option<f32>,
        /// Seed for the irregular outlines of plates and continents added later (defaults to `0`).
        #[serde(default)]
        seed: u64,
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
    /// Planet built from moving plates.
    Tectonic {
        /// Human-readable world name.
        name: String,
        /// Plate layout controls and seeds; missing ones take the Earth-like defaults.
        #[serde(default)]
        tectonics: TectonicParams,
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

impl NewWorldTerrain {
    /// Name of the world, falling back to the preset's own.
    pub(super) fn world_name(&self) -> String {
        match self {
            Self::BlankOcean { name, .. }
            | Self::Procedural { name, .. }
            | Self::Tectonic { name, .. } => name.clone(),
            Self::Synthetic { preset, name, .. } => name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(|| preset.display_name().to_string(), str::to_string),
        }
    }
}

/// Request specification for a fast, non-mutating low-resolution terrain preview.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerrainPreviewRequest {
    /// Terrain source to preview. `BlankOcean` returns flat seabed and `Tectonic` the plate layout
    /// before mountains and rivers; [`LayoutPreviewRequest`] also shows its provinces and plates.
    #[serde(flatten)]
    pub terrain: NewWorldTerrain,
    /// Preview grid width (default `256`, bounded to `16..=512`).
    #[serde(default = "default_preview_width")]
    pub width: usize,
    /// Preview grid height (default `128`, bounded to `8..=256`).
    #[serde(default = "default_preview_height")]
    pub height: usize,
}

pub(super) const fn default_preview_width() -> usize {
    256
}

pub(super) const fn default_preview_height() -> usize {
    128
}

/// Generates a low-resolution terrain preview encoded in the standard `[width:u32, height:u32,
/// f32 LE...]` binary wire frame without mutating any active [`WorldState`].
pub fn generate_terrain_preview_wire(req: &TerrainPreviewRequest) -> Result<Vec<u8>, EngineError> {
    check_preview_size(req.width, req.height)?;
    if let NewWorldTerrain::Tectonic { tectonics, .. } = &req.terrain {
        let maps = TectonicWorld::generate(tectonics)?.rasterize(req.width, req.height)?;
        return Ok(encode_f32_wire(&maps.base_elevation_m));
    }
    let (elev, _) = build_terrain(
        &req.terrain,
        req.width,
        req.height,
        &mut NoopWorldBuildObserver,
    )?;
    Ok(encode_f32_wire(elev.sculpted_grid()))
}

pub(super) fn check_preview_size(width: usize, height: usize) -> Result<(), EngineError> {
    if !(16..=512).contains(&width) {
        return Err(EngineError::InvalidParameter {
            name: "preview_width",
            value: width as f32,
            min: 16.0,
            max: 512.0,
        });
    }
    if !(8..=256).contains(&height) {
        return Err(EngineError::InvalidParameter {
            name: "preview_height",
            value: height as f32,
            min: 8.0,
            max: 256.0,
        });
    }
    Ok(())
}

/// Request for a quick look at the plate layout a tectonic world will be built from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutPreviewRequest {
    /// Plate layout controls and seeds.
    #[serde(default)]
    pub tectonics: TectonicParams,
    /// Preview grid width (bounded to `16..=512`).
    #[serde(default = "default_preview_width")]
    pub width: usize,
    /// Preview grid height (bounded to `8..=256`).
    #[serde(default = "default_preview_height")]
    pub height: usize,
}

/// Rasterizes a plate layout into one binary frame, without touching any [`WorldState`].
///
/// The frame is `[width:u32, height:u32]`, then the crust's height (`f32` LE, `m`), then one `u8`
/// raster each for provinces, plates, and boundary kinds, as in [`crate::tectonics::LayoutMaps`].
pub fn generate_layout_preview_wire(req: &LayoutPreviewRequest) -> Result<Vec<u8>, EngineError> {
    check_preview_size(req.width, req.height)?;
    let maps = TectonicWorld::generate(&req.tectonics)?.rasterize(req.width, req.height)?;
    let mut frame = encode_f32_wire(&maps.base_elevation_m);
    for raster in [&maps.province, &maps.plate, &maps.boundary] {
        frame.extend_from_slice(raster.as_slice());
    }
    Ok(frame)
}

/// Builds the terrain, along with its plates if it has any.
pub(super) fn build_terrain(
    terrain: &NewWorldTerrain,
    width: usize,
    height: usize,
    observer: &mut dyn WorldBuildObserver,
) -> Result<(WorldElevation, Option<PlateLayout>), EngineError> {
    if !matches!(terrain, NewWorldTerrain::Tectonic { .. }) {
        observer.on_progress(WorldBuildProgress::new(WorldBuildStage::Terrain, 0.0, ""));
    }
    let elevation = match terrain {
        NewWorldTerrain::BlankOcean { depth_m, seed, .. } => {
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
            let plates = PlateLayout::blank_ocean(*seed);
            return Ok((WorldElevation::new(grid)?, Some(plates)));
        }
        NewWorldTerrain::Procedural { seed, custom, .. } => {
            generate_procedural_world(width, height, *seed, &custom.unwrap_or_default())
        }
        NewWorldTerrain::Synthetic { preset, seed, .. } => {
            let actual_seed = seed.unwrap_or_else(|| preset.default_seed());
            generate_synthetic_world(*preset, width, height, actual_seed)
        }
        NewWorldTerrain::Tectonic { tectonics, .. } => {
            let (elevation, layout) = generate_tectonic_world(tectonics, width, height, observer)?;
            return Ok((elevation, Some(layout)));
        }
    }?;
    Ok((elevation, None))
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
    /// Special ground that only regional maps show (`"marsh"`, `"dry_pan"`).
    pub ground_kind: Option<String>,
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
