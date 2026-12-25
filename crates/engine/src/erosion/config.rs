//! Configuration types, presets, observer traits, and physical constants for terrain erosion.

use serde::{Deserialize, Serialize};

use crate::climate::{AtmosphereClimate, MONTHS_PER_YEAR};
use crate::error::EngineError;
use crate::grid::Grid;
use crate::params::BoundedParam;
use crate::sculpt::{BrushFalloff, BrushLock};

/// Sentinel indicating no downstream D8 receiver (ocean cell or global sink).
pub(crate) const NO_RECEIVER: u32 = u32::MAX;
/// Width (`m`) over which the flow down a slope gathers into one valley. Narrower valleys would
/// line up with the cells of the grid.
pub(super) const VALLEY_WIDTH_M: f64 = 40_000.0;
/// Erodibility of the ground (`1/Myr`), halfway between shield rock and loose sediment. The tool
/// cannot know the rock under a painted or imported map.
pub(super) const GROUND_PER_MYR: f64 = 0.13;
/// Time that one iteration at full hydraulic strength stands for (`Myr`).
pub(super) const ITERATION_MYR: f64 = 0.35;
/// Deposition setting at which rivers drop their load as readily as real ones.
pub(super) const USUAL_DEPOSITION: f64 = 0.35;
/// Distance (`m`) over which the stiff outer crust spreads the rebound from erosion.
pub(crate) const FLEXURE_M: f64 = 90_000.0;
/// Talus-creep diffusivity (`m²` per iteration, per D8 neighbor pair, at `thermal_strength = 1`).
pub(super) const THERMAL_DIFFUSIVITY_M2: f64 = 8.0e7;
/// Maximum thermal creep transfer rate per pass (`<= 0.45` ensures unconditional stability).
pub(super) const MAX_THERMAL_RATE: f64 = 0.42;
/// Minimum rainfall erosion weight floor so arid mountain belts still form wadis/canyons.
pub(super) const RAIN_WEIGHT_FLOOR: f64 = 0.18;
/// Upper cap on relative rainfall weight so extreme monsoons do not obliterate landmasses.
pub(super) const RAIN_WEIGHT_CAP: f64 = 4.0;
/// Fallback reference annual runoff (`mm/yr`) if a rain grid has negligible wet land.
pub(super) const DEFAULT_RAIN_REF_MM: f64 = 350.0;
/// Lowest height (`m`) of land that waves did not reach. Rivers grade it towards the sea without
/// leaving flats at exactly sea level.
pub(super) const MIN_COAST_LAND_M: f32 = 2.5;
/// Coastal elevation band (`m`) over which brush hydraulic incision tapers smoothly to zero.
pub(super) const BRUSH_COAST_TAPER_M: f64 = 80.0;

/// Sub-mode for the interactive `Erode` sculpting brush.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErosionBrushMode {
    /// Hydraulic droplets followed by a light thermal smoothing finish (default).
    #[default]
    Combined,
    /// Hydraulic water droplets carving localized gullies and alluvial fans.
    Hydraulic,
    /// Thermal talus-angle weathering softening steep cliffs into scree aprons.
    Thermal,
}

/// Named presets for global planetary erosion passes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErosionPreset {
    /// Light weathering: crispens procedural or sculpted ridges without major reshaping.
    Subtle,
    /// Balanced planetary geomorphology: clear dendritic valleys, faceted divides, natural fans.
    #[default]
    Mature,
    /// High-relief alpine incision: deeper canyons, sharper mountain spines, steeper talus.
    Alpine,
    /// Long-timescale weathering: broad river basins and heavily softened ancient ranges.
    Ancient,
}

impl ErosionPreset {
    /// Returns the canonical [`GlobalErosionConfig`] for this preset.
    #[must_use]
    pub const fn config(self) -> GlobalErosionConfig {
        match self {
            Self::Subtle => GlobalErosionConfig {
                iterations: 8,
                hydraulic_strength: 0.32,
                thermal_strength: 0.25,
                talus_angle_deg: 2.2,
                deposition_fraction: 0.30,
                uplift_preservation: 0.30,
                protect_ocean: true,
                wear_coasts: true,
                use_simulated_weather: true,
                seed: 42,
            },
            Self::Mature => GlobalErosionConfig {
                iterations: 16,
                hydraulic_strength: 0.55,
                thermal_strength: 0.42,
                talus_angle_deg: 1.6,
                deposition_fraction: 0.35,
                uplift_preservation: 0.28,
                protect_ocean: true,
                wear_coasts: true,
                use_simulated_weather: true,
                seed: 42,
            },
            Self::Alpine => GlobalErosionConfig {
                iterations: 22,
                hydraulic_strength: 0.78,
                thermal_strength: 0.26,
                talus_angle_deg: 2.8,
                deposition_fraction: 0.25,
                uplift_preservation: 0.45,
                protect_ocean: true,
                wear_coasts: true,
                use_simulated_weather: true,
                seed: 42,
            },
            Self::Ancient => GlobalErosionConfig {
                iterations: 32,
                hydraulic_strength: 0.65,
                thermal_strength: 0.78,
                talus_angle_deg: 0.9,
                deposition_fraction: 0.45,
                uplift_preservation: 0.10,
                protect_ocean: true,
                wear_coasts: true,
                use_simulated_weather: true,
                seed: 42,
            },
        }
    }
}

/// User-facing physical configuration for a global planetary erosion pass.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalErosionConfig {
    /// Number of coupled fluvial + thermal geomorphology steps (`1..=60`).
    pub iterations: u32,
    /// Fluvial stream-power incision strength (`0.0..=1.0`).
    pub hydraulic_strength: f32,
    /// Thermal talus-creep weathering strength (`0.0..=1.0`).
    pub thermal_strength: f32,
    /// Physical macro-scale talus repose angle (`deg`, `0.3..=15.0`).
    pub talus_angle_deg: f32,
    /// How readily rivers drop sediment on plains and in hollows (`0.0..=1.0`): `0.35` is usual, and
    /// at zero they carry all of it to the sea.
    pub deposition_fraction: f32,
    /// Share of the eroded thickness that rises back as the crust rebounds (`0.0..=1.0`).
    pub uplift_preservation: f32,
    /// When `true`, the sea floor (`effective_elevation_m < 0`) remains strictly untouched.
    pub protect_ocean: bool,
    /// Whether waves wear down shores. Otherwise the coastline stays exactly where it is.
    pub wear_coasts: bool,
    /// When `true` and a cached climate simulation exists, simulated runoff drives the rivers and
    /// simulated wind drives the waves.
    pub use_simulated_weather: bool,
    /// Explicit deterministic seed for tie-breaking.
    pub seed: u64,
}

impl Default for GlobalErosionConfig {
    fn default() -> Self {
        ErosionPreset::Mature.config()
    }
}

impl GlobalErosionConfig {
    /// Minimum allowed iteration count.
    pub const MIN_ITERATIONS: u32 = 1;
    /// Maximum allowed iteration count.
    pub const MAX_ITERATIONS: u32 = 60;
    /// Minimum allowed talus repose angle (`deg`).
    pub const MIN_TALUS_ANGLE_DEG: f32 = 0.3;
    /// Maximum allowed talus repose angle (`deg`).
    pub const MAX_TALUS_ANGLE_DEG: f32 = 15.0;

    /// Continuous bounded parameters with their valid ranges (single source of truth for TS codegen).
    #[must_use]
    pub fn bounded_fields(&self) -> [BoundedParam; 6] {
        let Self {
            iterations,
            hydraulic_strength,
            thermal_strength,
            talus_angle_deg,
            deposition_fraction,
            uplift_preservation,
            protect_ocean: _,
            wear_coasts: _,
            use_simulated_weather: _,
            seed: _,
        } = *self;
        let param = |name, value, min, max| BoundedParam {
            name,
            value,
            min,
            max,
        };
        [
            param(
                "iterations",
                iterations as f32,
                Self::MIN_ITERATIONS as f32,
                Self::MAX_ITERATIONS as f32,
            ),
            param("hydraulic_strength", hydraulic_strength, 0.0, 1.0),
            param("thermal_strength", thermal_strength, 0.0, 1.0),
            param(
                "talus_angle_deg",
                talus_angle_deg,
                Self::MIN_TALUS_ANGLE_DEG,
                Self::MAX_TALUS_ANGLE_DEG,
            ),
            param("deposition_fraction", deposition_fraction, 0.0, 1.0),
            param("uplift_preservation", uplift_preservation, 0.0, 1.0),
        ]
    }

    /// Validates all parameters against their physical bounds.
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.iterations < Self::MIN_ITERATIONS || self.iterations > Self::MAX_ITERATIONS {
            return Err(EngineError::InvalidParameter {
                name: "iterations",
                value: self.iterations as f32,
                min: Self::MIN_ITERATIONS as f32,
                max: Self::MAX_ITERATIONS as f32,
            });
        }
        self.bounded_fields()
            .into_iter()
            .try_for_each(BoundedParam::check)
    }
}

/// Weather of a finished climate simulation, as far as it shapes the ground.
#[derive(Debug, Clone, PartialEq)]
pub struct ErosionWeather {
    /// Annual runoff on the grid to erode (`mm/yr`).
    pub runoff_mm: Grid<f32>,
    /// Eastward wind of every month (`m/s`), on any grid.
    pub wind_u_monthly_mps: [Grid<f32>; MONTHS_PER_YEAR],
    /// Northward wind of every month (`m/s`), on the same grid.
    pub wind_v_monthly_mps: [Grid<f32>; MONTHS_PER_YEAR],
}

impl ErosionWeather {
    /// Copies what erosion needs: annual runoff on the grid to erode (`mm/yr`) and monthly winds.
    #[must_use]
    pub fn new(runoff_mm: &Grid<f32>, atmosphere: &AtmosphereClimate) -> Self {
        Self {
            runoff_mm: runoff_mm.clone(),
            wind_u_monthly_mps: atmosphere.wind_u_monthly_mps.clone(),
            wind_v_monthly_mps: atmosphere.wind_v_monthly_mps.clone(),
        }
    }
}

/// Progress update emitted during [`super::erode_global`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErosionProgress {
    /// Current completed or active iteration (`1..=total_iterations`).
    pub iteration: u32,
    /// Total iterations configured.
    pub total_iterations: u32,
    /// Normalized progress fraction (`0.0..=1.0`).
    pub fraction: f32,
    /// Human-readable status message.
    pub message: String,
}

/// Cooperative progress and cancellation callback for [`super::erode_global`].
pub trait ErosionObserver {
    /// Reports progress updates during global erosion.
    fn on_progress(&mut self, _progress: ErosionProgress) {}

    /// Returns `true` if the erosion pass was cancelled by a newer user action.
    fn is_cancelled(&self) -> bool {
        false
    }
}

/// No-op [`ErosionObserver`] for headless CLI and unit test calls.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopErosionObserver;

impl ErosionObserver for NoopErosionObserver {}

/// Summary diagnostics returned after a global erosion pass.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GlobalErosionSummary {
    /// Number of iterations executed.
    pub iterations: u32,
    /// Total wall-clock elapsed time (`ms`).
    pub elapsed_ms: f64,
    /// Mean absolute elevation change across land cells (`m`).
    pub mean_abs_delta_m: f64,
    /// Peak downward incision across the grid (`m`, `>= 0`).
    pub max_incision_m: f32,
    /// Peak upward alluvial/talus deposition across the grid (`m`, `>= 0`).
    pub max_deposition_m: f32,
    /// Whether simulated runoff and wind drove the pass.
    pub used_simulated_weather: bool,
}

/// Parameters for a single local erosion brush stamp.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ErosionBrushParams {
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub radius_km: f32,
    pub strength: f32,
    pub falloff: BrushFalloff,
    pub lock: BrushLock,
    pub mode: ErosionBrushMode,
    pub seed: u64,
}
