#![warn(clippy::print_stdout, clippy::print_stderr)]

//! Pure, deterministic terrain, climate, and hydrology engine for AetherMaps.

pub mod classification;
pub mod climate;
pub mod climate_25d;
pub mod coupled;
mod d8;
pub mod edit_products;
pub mod elevation;
pub mod erosion;
pub mod error;
pub mod export;
pub mod grid;
pub mod hydrology;
pub mod import;
pub mod lakes;
mod math;
pub mod noise;
pub mod palette;
pub mod params;
pub mod project;
#[expect(
    dead_code,
    reason = "world_state/realms (PR 4) and realms/regional (PR 7a) callers land higher in the stack"
)]
pub mod realms;
pub mod regional;
pub mod sculpt;
pub mod session;
mod solar;
pub mod spherical_pde;
pub mod tectonics;
pub mod terrain;
mod water_balance;
pub mod world_build;
pub mod world_state;

pub use classification::{
    Biome, ClassificationMaps, ClimateZone, KoppenAgreement, KoppenClass, classify_biome,
    classify_koppen, classify_sim_grid, koppen_agreement,
};
pub use climate::{
    AtmosphereClimate, CLIMATE_ENGINE_25D_ID, CLIMATE_ENGINE_25D_VERSION, MONTHS_PER_YEAR,
    MoistureClimate, NoopObserver, OceanClimate, OrographicDownscaleParams,
    STANDARD_LAPSE_RATE_C_PER_M, SimClimate, SimConfig, SimMetadata, SimObserver, SimProgress,
    SimStage, TemperatureClimate,
};
pub use climate_25d::{
    Atmosphere25dConfig, Climate25dConfig, Lake25dConfig, Moisture25dConfig, Ocean25dConfig,
    OrographicBudget, SEA_ICE_THRESHOLD_C, SEAWATER_FREEZING_C, Temperature25dConfig,
    resolve_climate_with_lakes, simulate_climate, simulate_climate_with_config,
};
pub use coupled::{WorldSimOptions, WorldSimTimings, WorldSimulation, simulate_world};
pub use d8::D8_OFFSETS;
pub use edit_products::{
    DownscaledMonths, EditClimatePass, EditProducts, compute_edit_products,
    compute_edit_products_with_config, stream_edit_climate, stream_edit_climate_keeping_months,
};
pub use elevation::WorldElevation;
pub use erosion::{
    ErosionBrushMode, ErosionObserver, ErosionPreset, ErosionProgress, ErosionWeather,
    GlobalErosionConfig, GlobalErosionSummary, NoopErosionObserver, erode_global,
};
pub use error::{CODE_BAD_REQUEST, CODE_INTERNAL, CODE_NOT_FOUND, EngineError, ErrorPayload};
pub use export::{
    BundleEncoding, BundleResolution, CachedEditClimate, ExportBytesResult, ExportFormat,
    ExportMonthlyLayer, ExportOverlayConfig, ExportReport, ExportRequest, ExportSource,
    export_download_to_file, export_to_bytes, export_to_path, has_extension, sanitize_filename,
};
pub use grid::{
    EARTH_RADIUS_M, Grid, f32_to_le_bytes, lat_deg_for_row, lon_deg_for_col, wrap_lon_deg,
};
pub use hydrology::{
    FAINTEST_RIVER_M3PS, FAINTEST_RIVER_POWER, FLOW_DIR_SINK, HydrologyConfig, HydrologyMaps,
    HydrologyStats, LakeKind, RIVER_WIDTH_COEF_M, RiverNetwork, RiverPolyline, equatorial_cell_m,
    faintest_river_m3ps, river_half_width_m, river_width_m, world_river_min_discharge_m3ps,
};
pub use import::{HeightmapImportConfig, import_heightmap_png};
pub use lakes::SimLakes;
pub use noise::SphericalNoise;
pub use params::{BoundedParam, PlanetParams};
pub use project::{
    AETHER_PROJECT_SCHEMA_VERSION, CropPixels, GeoCropBounds, ProjectArchive, ProjectManifest,
    ViewportBookmark, decode_project_archive, encode_project_archive, load_project_file,
    save_project_file,
};
pub use sculpt::{
    BrushFalloff, BrushKind, BrushLock, BrushStroke, DirtyPatch, DirtyRect, MAX_UNDO_STEPS,
    TileUndoStack, apply_brush_to_grid, encode_effective_rect_f32,
};
pub use session::WorldSession;
pub use spherical_pde::{
    AdvectionForm, CellKind, PdeSolution, PdeSolveStats, PdeSolverConfig, SphericalGeometry,
    SphericalPdeSpec, solve_spherical_pde,
};
pub use terrain::{
    CustomTerrainParams, SyntheticWorldKind, generate_procedural_world, generate_synthetic_world,
};
pub use world_build::{
    NoopWorldBuildObserver, WorldBuildObserver, WorldBuildProgress, WorldBuildStage,
};
pub use world_state::{
    CellClimateReport, ErosionRunResult, LAYER_WIRE_HEADER_BYTES, LayerId, LayoutPreviewRequest,
    NewWorldSpec, NewWorldTerrain, PlateEditRequest, PlatePreviewRequest, RegionMap, RegionMeta,
    RegionProgress, RegionSpec, SavedRegion, SimProgressEvent, SimSummary, TerrainPreviewRequest,
    WorldMeta, WorldState, generate_layout_preview_wire, generate_terrain_preview_wire,
};

/// Default simulation grid width (`2 deg` longitude spacing).
pub const DEFAULT_SIM_WIDTH: usize = 180;
/// Default simulation grid height (`2 deg` latitude spacing).
pub const DEFAULT_SIM_HEIGHT: usize = 90;
/// Default interactive edit grid width.
pub const DEFAULT_EDIT_WIDTH: usize = 1024;
/// Default interactive edit grid height.
pub const DEFAULT_EDIT_HEIGHT: usize = 512;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_grid_dimensions_are_2_to_1() {
        assert_eq!(DEFAULT_SIM_WIDTH, DEFAULT_SIM_HEIGHT * 2);
        assert_eq!(DEFAULT_EDIT_WIDTH, DEFAULT_EDIT_HEIGHT * 2);
    }
}
