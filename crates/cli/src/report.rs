//! JSON report schemas for `aether-cli validate` and `aether-cli diff`.

use serde::{Deserialize, Serialize};

/// Top-level JSON output written to `<out>/report.json` by `aether-cli validate`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ValidationReport {
    pub schema_version: u32,
    pub phase: String,
    pub sim_width: usize,
    pub sim_height: usize,
    pub synthetic_edit_width: usize,
    pub synthetic_edit_height: usize,
    pub total_elapsed_ms: f64,
    pub all_invariants_passed: bool,
    pub worlds: Vec<WorldReport>,
    pub earth_landmarks: Vec<LandmarkClimateReport>,
    #[serde(default)]
    pub earth_ocean_sst_contrasts: Vec<OceanSstContrastReport>,
    #[serde(default)]
    pub earth_monsoon_checks: Vec<MonsoonCheckReport>,
    #[serde(default)]
    pub earth_koppen_score: Option<KoppenAgreementReport>,
}

/// Quantitative Earth Köppen-Geiger & climate-zone agreement against `fixtures/earth_koppen_180x90.png`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct KoppenAgreementReport {
    pub compared_land_cells: usize,
    pub exact_koppen_area_pct: f64,
    pub exact_zone_area_pct: f64,
    pub tolerant_koppen_area_pct: f64,
    pub exact_koppen_cell_pct: f64,
    pub tolerant_koppen_cell_pct: f64,
    pub passes_freeze_gate: bool,
}

/// Per-world timing, elevation/ocean/atmosphere/temperature statistics, and invariant results.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct WorldReport {
    pub name: String,
    pub kind: String,
    pub seed: Option<u64>,
    pub edit_width: usize,
    pub edit_height: usize,
    pub sim_width: usize,
    pub sim_height: usize,
    pub elapsed_ms: f64,
    #[serde(default)]
    pub ocean_elapsed_ms: f64,
    #[serde(default)]
    pub atmosphere_elapsed_ms: f64,
    #[serde(default)]
    pub temperature_elapsed_ms: f64,
    #[serde(default)]
    pub moisture_elapsed_ms: f64,
    #[serde(default)]
    pub classification_elapsed_ms: f64,
    #[serde(default)]
    pub hydrology_elapsed_ms: f64,
    /// Stage 3–4 re-solve with lakes (`0` without lake feedback and in older reports).
    #[serde(default)]
    pub lake_resolve_elapsed_ms: f64,
    pub min_elevation_m: f32,
    pub max_elevation_m: f32,
    pub mean_elevation_m: f64,
    pub sim_mean_elevation_m: f64,
    pub land_fraction: f64,
    pub sim_land_fraction: f64,
    #[serde(default)]
    pub sst_min_c: f32,
    #[serde(default)]
    pub sst_max_c: f32,
    #[serde(default)]
    pub sst_mean_c: f64,
    #[serde(default)]
    pub max_ocean_speed_mps: f32,
    #[serde(default)]
    pub pressure_min_hpa: f32,
    #[serde(default)]
    pub pressure_max_hpa: f32,
    #[serde(default)]
    pub max_wind_speed_mps: f32,
    /// Jan/Jul mean near-surface wind speed over equatorial land (`|lat| <= 5°`, `m/s`).
    #[serde(default)]
    pub eq_land_wind_mps: f64,
    /// Jan/Jul mean Stage 4 transport wind speed over equatorial land (`|lat| <= 5°`, `m/s`).
    #[serde(default)]
    pub eq_land_transport_wind_mps: f64,
    /// Jan/Jul mean near-surface wind speed over equatorial ocean (`|lat| <= 5°`, `m/s`).
    #[serde(default)]
    pub eq_ocean_wind_mps: f64,
    /// Jan/Jul mean near-surface wind speed over mid-latitude land (`35° <= |lat| <= 55°`, `m/s`).
    #[serde(default)]
    pub midlat_land_wind_mps: f64,
    /// Jan/Jul mean near-surface wind speed over mid-latitude ocean (`35° <= |lat| <= 55°`, `m/s`).
    #[serde(default)]
    pub midlat_ocean_wind_mps: f64,
    #[serde(default)]
    pub temp_min_c: f32,
    #[serde(default)]
    pub temp_max_c: f32,
    #[serde(default)]
    pub temp_mean_c: f64,
    /// Area-weighted mean annual sea-level temperature swing (`max_m - min_m`, `°C`) over
    /// equatorial land (`|lat| <= 4°`).
    #[serde(default)]
    pub eq_land_temp_swing_c: f64,
    #[serde(default)]
    pub global_mean_precip_mm_yr: f64,
    #[serde(default)]
    pub land_mean_precip_mm_yr: f64,
    #[serde(default)]
    pub ocean_mean_precip_mm_yr: f64,
    /// Largest synoptic rain on the sim grid, before edit-grid orographic downscaling.
    #[serde(default)]
    pub precip_max_mm_yr: f32,
    /// Largest downscaled rain on the edit grid: what the map shows.
    #[serde(default)]
    pub edit_precip_max_mm_yr: f32,
    /// Mean downscaled rain on edit-grid land.
    #[serde(default)]
    pub edit_land_mean_precip_mm_yr: f64,
    #[serde(default)]
    pub koppen_class_count: usize,
    #[serde(default)]
    pub biome_class_count: usize,
    #[serde(default)]
    pub freshwater_lake_count: usize,
    #[serde(default)]
    pub endorheic_lake_count: usize,
    #[serde(default)]
    pub max_discharge_m3ps: f32,
    #[serde(default)]
    pub total_runoff_m3ps: f64,
    #[serde(default)]
    pub ocean_outflow_m3ps: f64,
    #[serde(default)]
    pub lake_evap_m3ps: f64,
    pub all_finite: bool,
    pub invariants_passed: bool,
    pub atlas_file: String,
}

/// Modeled vs. reference cross-ocean SST contrast pair on Earth (Stage 1.1 check).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct OceanSstContrastReport {
    pub pair: String,
    pub point_a_name: String,
    pub point_b_name: String,
    pub point_a_sst_mean_c: f32,
    pub point_b_sst_mean_c: f32,
    pub modeled_delta_c: f32,
    pub ref_delta_c: f64,
    pub sign_matches: bool,
}

/// Seasonal wind & pressure reversal diagnostic for major Earth monsoon regions (Stage 1.2 check).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct MonsoonCheckReport {
    pub region: String,
    pub lat: f64,
    pub lon: f64,
    pub u_jan_mps: f32,
    pub v_jan_mps: f32,
    pub u_jul_mps: f32,
    pub v_jul_mps: f32,
    pub p_jan_hpa: f32,
    pub p_jul_hpa: f32,
    pub reversal_angle_deg: f32,
    pub reverses_seasonally: bool,
}

/// Sampled Earth landmark elevation and modeled vs. reference climate readout.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct LandmarkClimateReport {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub edit_elevation_m: f32,
    pub sim_elevation_m: f32,
    pub sim_is_land: bool,
    pub ref_is_land_180x90: bool,
    #[serde(default)]
    pub t_jan_c: f32,
    #[serde(default)]
    pub t_jul_c: f32,
    #[serde(default)]
    pub t_mean_c: f32,
    #[serde(default)]
    pub ref_t_jan_c: f64,
    #[serde(default)]
    pub ref_t_jul_c: f64,
    #[serde(default)]
    pub ref_t_mean_c: f64,
    #[serde(default)]
    pub t_mean_err_c: f64,
    #[serde(default)]
    pub p_annual_mm: f32,
    #[serde(default)]
    pub p_jan_mm: f32,
    #[serde(default)]
    pub p_jul_mm: f32,
    #[serde(default)]
    pub ref_p_annual_mm: f64,
    #[serde(default)]
    pub ref_p_jan_mm: f64,
    #[serde(default)]
    pub ref_p_jul_mm: f64,
    pub koppen_ref: String,
    pub zone_ref: String,
    #[serde(default)]
    pub koppen_modeled: String,
    #[serde(default)]
    pub zone_modeled: String,
    #[serde(default)]
    pub biome_modeled: String,
    #[serde(default)]
    pub koppen_tolerant_match: bool,
}

/// Top-level JSON output written by `aether-cli diff`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct DiffReport {
    pub dir_a: String,
    pub dir_b: String,
    pub total_elapsed_ms_a: f64,
    pub total_elapsed_ms_b: f64,
    pub total_elapsed_delta_ms: f64,
    pub total_elapsed_delta_pct: f64,
    pub all_invariants_passed_a: bool,
    pub all_invariants_passed_b: bool,
    pub worlds: Vec<WorldDiff>,
    pub images: Vec<ImageDiffReport>,
    /// World names present in run A but missing from run B.
    pub worlds_only_in_a: Vec<String>,
    /// World names present in run B but missing from run A.
    pub worlds_only_in_b: Vec<String>,
    /// Atlas paths listed in a report but absent on disk, so their image diff was skipped.
    pub missing_atlases: Vec<String>,
}

impl DiffReport {
    /// `true` when every world and atlas was present in both runs and compared.
    #[must_use]
    pub(crate) const fn is_complete(&self) -> bool {
        self.worlds_only_in_a.is_empty()
            && self.worlds_only_in_b.is_empty()
            && self.missing_atlases.is_empty()
    }
}

/// Per-world numeric delta between two validation runs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct WorldDiff {
    pub name: String,
    pub elapsed_ms_a: f64,
    pub elapsed_ms_b: f64,
    pub elapsed_delta_ms: f64,
    pub ocean_elapsed_delta_ms: f64,
    pub atmosphere_elapsed_delta_ms: f64,
    pub temperature_elapsed_delta_ms: f64,
    pub moisture_elapsed_delta_ms: f64,
    pub classification_elapsed_delta_ms: f64,
    pub hydrology_elapsed_delta_ms: f64,
    pub land_fraction_delta: f64,
    pub mean_elevation_delta_m: f64,
    pub max_elevation_delta_m: f32,
    pub min_elevation_delta_m: f32,
    pub sst_mean_delta_c: f64,
    pub max_wind_speed_delta_mps: f32,
    pub temp_mean_delta_c: f64,
    pub global_mean_precip_delta_mm_yr: f64,
    #[serde(default)]
    pub edit_precip_max_delta_mm_yr: f32,
    #[serde(default)]
    pub edit_land_mean_precip_delta_mm_yr: f64,
    pub max_discharge_delta_m3ps: f32,
    pub invariants_passed_a: bool,
    pub invariants_passed_b: bool,
}

/// Per-atlas pixel diff metrics and output PNG path.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ImageDiffReport {
    pub atlas_file: String,
    pub diff_png_file: String,
    pub mean_abs_rgb_diff: f64,
    pub max_abs_rgb_diff: u8,
    pub changed_pixel_fraction: f64,
}
