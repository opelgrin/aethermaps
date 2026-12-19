//! Solver-agnostic climate simulation contracts and progress reporting.
//!
//! Downstream stages (Stage 5 hydrology/classification), `aether-cli`, and the editor UI consume
//! these physical outputs rather than 2.5D solver internals so alternative physics backends can
//! plug in cleanly at the outer boundary in the future.

use serde::{Deserialize, Serialize};

use crate::error::EngineError;
use crate::grid::Grid;
use crate::params::PlanetParams;
use crate::{DEFAULT_SIM_HEIGHT, DEFAULT_SIM_WIDTH};

/// Number of calendar months simulated per annual cycle (`0 = Jan .. 11 = Dec`).
pub const MONTHS_PER_YEAR: usize = 12;

/// Identifier for the built-in 2.5D climate solver (recorded in `.aether` manifests and reports).
pub const CLIMATE_ENGINE_25D_ID: &str = "aether-2.5d";

/// Semantic version of the built-in 2.5D climate solver.
pub const CLIMATE_ENGINE_25D_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Minimum simulation grid width required for spherical wrap-around stencils.
pub const MIN_SIM_WIDTH: usize = 4;

/// Minimum simulation grid height required for north/south spherical faces.
pub const MIN_SIM_HEIGHT: usize = 2;

/// Solver-agnostic simulation configuration (grid dimensions only; solver-specific tuning lives
/// inside each backend's own config struct).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimConfig {
    /// Simulation grid width in longitude cells (default `180` = `2°` spacing).
    pub sim_width: usize,
    /// Simulation grid height in latitude cells (default `90` = `2°` spacing).
    pub sim_height: usize,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            sim_width: DEFAULT_SIM_WIDTH,
            sim_height: DEFAULT_SIM_HEIGHT,
        }
    }
}

impl SimConfig {
    /// Creates a new simulation config with explicit `(sim_width, sim_height)`.
    #[must_use]
    pub const fn new(sim_width: usize, sim_height: usize) -> Self {
        Self {
            sim_width,
            sim_height,
        }
    }

    /// Validates that simulation grid dimensions satisfy minimum spherical stencil bounds.
    pub const fn validate(&self) -> Result<(), EngineError> {
        if self.sim_width < MIN_SIM_WIDTH || self.sim_height < MIN_SIM_HEIGHT {
            return Err(EngineError::InvalidDimensions {
                width: self.sim_width,
                height: self.sim_height,
            });
        }
        Ok(())
    }
}

/// High-level physical stages reported during a simulation run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SimStage {
    /// Stage 1: wind-driven ocean gyres and monthly sea surface temperature.
    OceanGyresAndSst,
    /// Stage 2: seasonal surface pressure and geostrophic/Ekman winds.
    SurfacePressureAndWinds,
    /// Stage 3: seasonal surface temperature and maritime advection.
    SurfaceTemperature,
    /// Stage 4: synoptic moisture transport, storm tracks, and orographic precipitation.
    MoistureAndPrecipitation,
    /// Stage 5: hydrology, lakes, Köppen-Geiger, and ecological biomes.
    HydrologyAndBiomes,
}

impl SimStage {
    /// Short human-readable stage label for progress bars and logs.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::OceanGyresAndSst => "Ocean gyres & SST",
            Self::SurfacePressureAndWinds => "Seasonal pressure & winds",
            Self::SurfaceTemperature => "Seasonal surface temperature",
            Self::MoistureAndPrecipitation => "Moisture & precipitation",
            Self::HydrologyAndBiomes => "Hydrology, lakes & biomes",
        }
    }
}

/// Progress update emitted during a climate or hydrology run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimProgress {
    /// Currently executing stage.
    pub stage: SimStage,
    /// Normalized overall completion fraction in `[0.0, 1.0]`.
    pub fraction: f32,
    /// Concise status message describing current sub-step.
    pub message: &'static str,
}

/// Progress and cancellation hook passed into long-running engine operations.
pub trait SimObserver {
    /// Receives a progress update.
    fn on_progress(&mut self, _progress: SimProgress) {}

    /// Returns `true` if the caller requested cancellation (e.g. user edited terrain mid-run).
    fn is_cancelled(&self) -> bool {
        false
    }
}

/// Zero-overhead observer for headless CLI runs and tests.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopObserver;

impl SimObserver for NoopObserver {}

/// Provenance metadata describing how a [`SimClimate`] output was produced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SimMetadata {
    /// Identifier of the climate physics backend (e.g. `"aether-2.5d"`).
    pub engine_id: String,
    /// Version of the climate physics backend.
    pub engine_version: String,
    /// Simulation grid width.
    pub sim_width: usize,
    /// Simulation grid height.
    pub sim_height: usize,
    /// Planetary parameters used for the run.
    pub params: PlanetParams,
}

/// Solver-agnostic ocean circulation and monthly SST fields on the simulation grid.
///
/// Every grid obeys the universal zero-`NaN` invariant: ocean cells (`ocean_mask == 1`) carry
/// physical values, while land cells (`ocean_mask == 0`) hold finite masked fill values (`0.0`).
#[derive(Debug, Clone, PartialEq)]
pub struct OceanClimate {
    /// Optional barotropic transport streamfunction (`m²/s`) for diagnostic/gyre visualization.
    pub streamfunction_m2ps: Option<Grid<f32>>,
    /// Eastward (`+x`) surface ocean current speed (`m/s`).
    pub current_u_mps: Grid<f32>,
    /// Northward (`-y`) surface ocean current speed (`m/s`).
    pub current_v_mps: Grid<f32>,
    /// Monthly sea surface temperature (`°C`) for months `0..12` (`Jan..Dec`).
    pub sst_monthly_c: [Grid<f32>; MONTHS_PER_YEAR],
}

impl OceanClimate {
    /// Returns `true` if every ocean raster is finite and matches `(width, height)`.
    #[must_use]
    pub fn is_valid_for(&self, width: usize, height: usize) -> bool {
        let shape_ok =
            |g: &Grid<f32>| g.width() == width && g.height() == height && g.is_all_finite();
        let psi_ok = self.streamfunction_m2ps.as_ref().is_none_or(shape_ok);
        psi_ok
            && shape_ok(&self.current_u_mps)
            && shape_ok(&self.current_v_mps)
            && self.sst_monthly_c.iter().all(shape_ok)
    }

    /// Computes the annual mean SST (`°C`) across all 12 months on the simulation grid.
    #[must_use]
    pub fn annual_mean_sst_c(&self) -> Grid<f32> {
        let width = self.current_u_mps.width();
        let height = self.current_u_mps.height();
        let len = width * height;
        let mut mean = vec![0.0_f32; len];
        let inv_months = 1.0_f64 / MONTHS_PER_YEAR as f64;
        for (i, slot) in mean.iter_mut().enumerate() {
            let mut sum = 0.0_f64;
            for month in &self.sst_monthly_c {
                sum += f64::from(month.as_slice()[i]);
            }
            #[expect(
                clippy::cast_possible_truncation,
                reason = "annual mean SST converts back to f32 grid precision"
            )]
            {
                *slot = (sum * inv_months) as f32;
            }
        }
        Grid::from_vec(width, height, mean).unwrap_or_else(|_| self.sst_monthly_c[0].clone())
    }
}

/// Solver-agnostic seasonal surface pressure and near-surface wind fields on the simulation grid.
///
/// Follows the universal coordinate & sign conventions:
/// - `wind_u_monthly_mps > 0` is Eastward (`+x`)
/// - `wind_v_monthly_mps > 0` is Northward (`-y`, toward the North Pole)
#[derive(Debug, Clone, PartialEq)]
pub struct AtmosphereClimate {
    /// Monthly sea-level-equivalent surface pressure (`Pa`) for months `0..12` (`Jan..Dec`).
    pub pressure_monthly_pa: [Grid<f32>; MONTHS_PER_YEAR],
    /// Monthly eastward (`+x`) near-surface wind velocity (`m/s`) for months `0..12`.
    pub wind_u_monthly_mps: [Grid<f32>; MONTHS_PER_YEAR],
    /// Monthly northward (`-y`) near-surface wind velocity (`m/s`) for months `0..12`.
    pub wind_v_monthly_mps: [Grid<f32>; MONTHS_PER_YEAR],
}

impl AtmosphereClimate {
    /// Returns `true` if every atmosphere raster is finite and matches `(width, height)`.
    #[must_use]
    pub fn is_valid_for(&self, width: usize, height: usize) -> bool {
        let shape_ok =
            |g: &Grid<f32>| g.width() == width && g.height() == height && g.is_all_finite();
        self.pressure_monthly_pa.iter().all(shape_ok)
            && self.wind_u_monthly_mps.iter().all(shape_ok)
            && self.wind_v_monthly_mps.iter().all(shape_ok)
    }
}

/// Solver-agnostic climate state on the simulation grid.
///
/// This struct is the stable outer boundary between climate physics backends and downstream
/// consumers (Stage 5 hydrology/classification, `aether-cli`, and editor UI). Additional stage
/// outputs (surface temperature, moisture/precipitation) attach here as Stages 1.3–1.4 land.
#[derive(Debug, Clone, PartialEq)]
pub struct SimClimate {
    /// Engine provenance, grid dimensions, and planetary parameters.
    pub meta: SimMetadata,
    /// Effective elevation (`sculpted_m - sea_level_offset_m`) downsampled onto the sim grid.
    pub sim_elevation_m: Grid<f32>,
    /// Binary ocean mask on the sim grid (`1 = ocean`, `0 = land`, consistent with `sim_elevation_m < 0.0`).
    pub ocean_mask: Grid<u8>,
    /// Stage 1.1 ocean currents and monthly sea surface temperature.
    pub ocean: OceanClimate,
    /// Stage 1.2 seasonal surface pressure and near-surface winds.
    pub atmosphere: AtmosphereClimate,
}

impl SimClimate {
    /// Checks structural shape consistency and finiteness across all climate grids.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let w = self.meta.sim_width;
        let h = self.meta.sim_height;
        self.sim_elevation_m.width() == w
            && self.sim_elevation_m.height() == h
            && self.sim_elevation_m.is_all_finite()
            && self.ocean_mask.width() == w
            && self.ocean_mask.height() == h
            && self.ocean.is_valid_for(w, h)
            && self.atmosphere.is_valid_for(w, h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sim_config_validates_minimum_spherical_dimensions() {
        assert!(SimConfig::default().validate().is_ok());
        assert!(SimConfig::new(4, 2).validate().is_ok());
        assert!(SimConfig::new(3, 2).validate().is_err());
        assert!(SimConfig::new(4, 1).validate().is_err());
        assert!(SimConfig::new(0, 90).validate().is_err());
    }

    #[test]
    fn ocean_climate_annual_mean_and_validity_work() {
        let u = Grid::new(8, 4, 0.25_f32).unwrap();
        let v = Grid::new(8, 4, -0.1_f32).unwrap();
        let sst_monthly_c = std::array::from_fn(|m| Grid::new(8, 4, (m + 1) as f32).unwrap());
        let ocean = OceanClimate {
            streamfunction_m2ps: None,
            current_u_mps: u,
            current_v_mps: v,
            sst_monthly_c,
        };

        assert!(ocean.is_valid_for(8, 4));
        assert!(!ocean.is_valid_for(16, 8));

        let mean = ocean.annual_mean_sst_c();
        // Mean of 1..=12 is 6.5.
        for &val in mean.as_slice() {
            assert!((val - 6.5).abs() < 1e-6);
        }
    }
}
