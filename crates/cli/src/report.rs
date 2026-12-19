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
    pub earth_landmarks: Vec<LandmarkElevationReport>,
}

/// Per-world timing, elevation statistics, and invariant results.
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
    pub min_elevation_m: f32,
    pub max_elevation_m: f32,
    pub mean_elevation_m: f64,
    pub sim_mean_elevation_m: f64,
    pub land_fraction: f64,
    pub sim_land_fraction: f64,
    pub all_finite: bool,
    pub invariants_passed: bool,
    pub atlas_file: String,
}

/// Sampled Earth landmark elevation readout for Phase 0 verification.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct LandmarkElevationReport {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub edit_elevation_m: f32,
    pub sim_elevation_m: f32,
    pub sim_is_land: bool,
    pub ref_is_land_180x90: bool,
    pub koppen_ref: String,
    pub zone_ref: String,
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
    pub land_fraction_delta: f64,
    pub mean_elevation_delta_m: f64,
    pub max_elevation_delta_m: f32,
    pub min_elevation_delta_m: f32,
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
