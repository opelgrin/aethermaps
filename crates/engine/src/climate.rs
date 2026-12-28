//! Solver-agnostic climate simulation contracts and progress reporting.
//!
//! Downstream stages (Stage 5 hydrology/classification), `aether-cli`, and the editor UI consume
//! these physical outputs rather than 2.5D solver internals so alternative physics backends can
//! plug in cleanly at the outer boundary in the future.

use serde::{Deserialize, Serialize};

use rayon::prelude::*;

use crate::climate_25d::moisture::{
    OrographicBudget, OrographicFields, downscale_orographic_precip_month_mm,
    sample_orographic_precip_cell_mm,
};
use crate::error::EngineError;
use crate::grid::{BilinearStencil, Grid, to_f32};
use crate::params::PlanetParams;
use crate::{DEFAULT_SIM_HEIGHT, DEFAULT_SIM_WIDTH};

/// Number of calendar months simulated per annual cycle (`0 = Jan .. 11 = Dec`).
pub const MONTHS_PER_YEAR: usize = 12;

/// Days per (non-leap) calendar year.
pub(crate) const DAYS_PER_YEAR: f64 = 365.0;
/// Average days per calendar month (`365 / 12`).
pub(crate) const DAYS_PER_MONTH: f64 = DAYS_PER_YEAR / MONTHS_PER_YEAR as f64;
/// Seconds per day.
pub(crate) const SECONDS_PER_DAY: f64 = 86_400.0;

/// Converts a per-month `Vec` (e.g. collected from a parallel month loop) into a fixed
/// `[T; MONTHS_PER_YEAR]` array.
pub(crate) fn into_monthly<T>(months: Vec<T>) -> Result<[T; MONTHS_PER_YEAR], EngineError> {
    let actual = months.len();
    months
        .try_into()
        .map_err(|_| EngineError::BufferLengthMismatch {
            expected: MONTHS_PER_YEAR,
            actual,
        })
}

/// Validates a calendar month index (`0..12`).
pub(crate) const fn check_month(month: usize) -> Result<(), EngineError> {
    if month < MONTHS_PER_YEAR {
        Ok(())
    } else {
        Err(EngineError::InvalidParameter {
            name: "month",
            value: month as f32,
            min: 0.0,
            max: (MONTHS_PER_YEAR - 1) as f32,
        })
    }
}

/// Applies the environmental lapse rate to a sea-level-equivalent temperature over land
/// (`elev_m > 0`); ocean and sea-level cells are returned unchanged.
#[inline]
#[must_use]
pub(crate) fn apply_lapse_rate_c(t_sealevel_c: f32, elev_m: f32, lapse_rate_c_per_m: f32) -> f32 {
    if elev_m > 0.0 {
        t_sealevel_c - lapse_rate_c_per_m * elev_m
    } else {
        t_sealevel_c
    }
}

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

    /// Builds an optional, validated config from wire/CLI `(sim_width, sim_height)` pairs that
    /// must be supplied together: both → `Some`, neither → `None` (keep the current config).
    pub fn from_optional(
        sim_width: Option<usize>,
        sim_height: Option<usize>,
    ) -> Result<Option<Self>, EngineError> {
        match (sim_width, sim_height) {
            (Some(w), Some(h)) => {
                let cfg = Self::new(w, h);
                cfg.validate()?;
                Ok(Some(cfg))
            }
            (None, None) => Ok(None),
            (w, h) => Err(EngineError::InvalidDimensions {
                width: w.unwrap_or(0),
                height: h.unwrap_or(0),
            }),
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

/// Maps a nested solver's `0.0..=1.0` progress into `[start, end]`, optionally relabelled.
pub(crate) struct ProgressRange<'a> {
    inner: &'a mut dyn SimObserver,
    start: f32,
    end: f32,
    label: Option<(SimStage, &'static str)>,
}

impl<'a> ProgressRange<'a> {
    pub(crate) fn new(
        inner: &'a mut dyn SimObserver,
        start: f32,
        end: f32,
        label: Option<(SimStage, &'static str)>,
    ) -> Self {
        Self {
            inner,
            start,
            end,
            label,
        }
    }
}

impl SimObserver for ProgressRange<'_> {
    fn on_progress(&mut self, progress: SimProgress) {
        let (stage, message) = self.label.unwrap_or((progress.stage, progress.message));
        self.inner.on_progress(SimProgress {
            stage,
            fraction: self.start + progress.fraction.clamp(0.0, 1.0) * (self.end - self.start),
            message,
        });
    }

    fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }
}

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
    /// Monthly sea-ice cover fraction (`[0, 1]`, `0` on land) for months `0..12` (`Jan..Dec`).
    pub sea_ice_fraction_monthly: [Grid<f32>; MONTHS_PER_YEAR],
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
            && self.sea_ice_fraction_monthly.iter().all(shape_ok)
    }

    /// Computes the annual mean SST (`°C`) across all 12 months on the simulation grid.
    #[must_use]
    pub fn annual_mean_sst_c(&self) -> Grid<f32> {
        mean_monthly_grid(&self.sst_monthly_c)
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
    /// Monthly surface pressure anomaly relative to standard sea-level pressure (`Pa`, `f64`)
    /// retained internally so polar pressure gradients and Stage 4 transport-wind divergences
    /// avoid `f32` quantization noise around `101,325 Pa` on fine simulation grids.
    pub(crate) pressure_anom_monthly_pa: [Grid<f64>; MONTHS_PER_YEAR],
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
        let anom_ok = |g: &Grid<f64>| {
            g.width() == width && g.height() == height && g.as_slice().iter().all(|v| v.is_finite())
        };
        self.pressure_monthly_pa.iter().all(shape_ok)
            && self.pressure_anom_monthly_pa.iter().all(anom_ok)
            && self.wind_u_monthly_mps.iter().all(shape_ok)
            && self.wind_v_monthly_mps.iter().all(shape_ok)
    }

    /// Computes the annual mean eastward wind (`m/s`) on the simulation grid.
    ///
    /// Together with [`Self::annual_mean_wind_v_mps`] this is the mean wind vector, so winds that
    /// reverse with the seasons partly cancel and its speed is at most the mean wind speed.
    #[must_use]
    pub fn annual_mean_wind_u_mps(&self) -> Grid<f32> {
        mean_monthly_grid(&self.wind_u_monthly_mps)
    }

    /// Computes the annual mean northward wind (`m/s`) on the simulation grid.
    #[must_use]
    pub fn annual_mean_wind_v_mps(&self) -> Grid<f32> {
        mean_monthly_grid(&self.wind_v_monthly_mps)
    }

    /// Computes the annual mean sea-level-equivalent pressure (`Pa`) on the simulation grid.
    #[must_use]
    pub fn annual_mean_pressure_pa(&self) -> Grid<f32> {
        mean_monthly_grid(&self.pressure_monthly_pa)
    }
}

/// Standard tropospheric environmental lapse rate (`6.5 °C / km = 0.0065 °C / m`).
pub const STANDARD_LAPSE_RATE_C_PER_M: f32 = 0.0065;

/// Solver-agnostic seasonal surface air temperature fields on the simulation grid, plus on-demand
/// high-resolution elevation lapse-rate downscaling onto the edit grid.
#[derive(Debug, Clone, PartialEq)]
pub struct TemperatureClimate {
    /// Monthly sea-level-equivalent 2m air temperature (`°C`) for months `0..12` (`Jan..Dec`).
    ///
    /// Used as the smooth base field for high-resolution edit-grid downscaling (subtracting
    /// `lapse_rate_c_per_m * max(effective_elevation_m, 0.0)`).
    pub sealevel_temp_monthly_c: [Grid<f32>; MONTHS_PER_YEAR],
    /// Monthly surface 2m air temperature (`°C`) on the sim grid (with sim-grid elevation lapse
    /// rate applied over land).
    pub surface_temp_monthly_c: [Grid<f32>; MONTHS_PER_YEAR],
    /// Environmental lapse rate (`°C / m`, positive means cooler with altitude) used for
    /// elevation downscaling.
    pub lapse_rate_c_per_m: f32,
    /// Monthly land evaporative cooling `ΔT_evap = LE / λ_sfc` (`°C >= 0`) solved on the
    /// lake-free climate pass, reused by lake feedback so adding a lake does not perturb
    /// evaporative cooling on distant land.
    pub(crate) evap_cooling_monthly_c: Option<[Grid<f32>; MONTHS_PER_YEAR]>,
}

impl TemperatureClimate {
    /// Returns `true` if every temperature raster is finite, matches `(width, height)`, and the
    /// lapse rate is finite and non-negative.
    #[must_use]
    pub fn is_valid_for(&self, width: usize, height: usize) -> bool {
        let shape_ok =
            |g: &Grid<f32>| g.width() == width && g.height() == height && g.is_all_finite();
        let evap_ok = self
            .evap_cooling_monthly_c
            .as_ref()
            .is_none_or(|months| months.iter().all(shape_ok));
        self.lapse_rate_c_per_m.is_finite()
            && self.lapse_rate_c_per_m >= 0.0
            && self.sealevel_temp_monthly_c.iter().all(shape_ok)
            && self.surface_temp_monthly_c.iter().all(shape_ok)
            && evap_ok
    }

    /// Computes the annual mean surface air temperature (`°C`) on the simulation grid.
    #[must_use]
    pub fn annual_mean_surface_temp_c(&self) -> Grid<f32> {
        mean_monthly_grid(&self.surface_temp_monthly_c)
    }

    /// Computes the annual mean sea-level-equivalent air temperature (`°C`) on the simulation grid.
    #[must_use]
    pub fn annual_mean_sealevel_temp_c(&self) -> Grid<f32> {
        mean_monthly_grid(&self.sealevel_temp_monthly_c)
    }

    /// Downscales the annual mean surface temperature (`°C`) onto `edit_effective_elev_m` in one
    /// parallel pass (exact linear average of the 12 monthly bilinear samples minus lapse rate,
    /// without allocating or caching 12 full-resolution monthly grids).
    pub fn downscale_annual_mean_c(
        &self,
        edit_effective_elev_m: &Grid<f32>,
    ) -> Result<Grid<f32>, EngineError> {
        let sl_mean = self.annual_mean_sealevel_temp_c();
        let lapse = self.lapse_rate_c_per_m;
        let w = edit_effective_elev_m.width();
        let h = edit_effective_elev_m.height();
        let elev_s = edit_effective_elev_m.as_slice();
        Grid::from_par_rows(w, h, 0.0_f32, |y, row| {
            let lat = edit_effective_elev_m.lat_deg(y);
            let sim_y = sl_mean.bilinear_y(lat);
            let elev_row = &elev_s[y * w..(y + 1) * w];
            for (x, (dst, &elev_m)) in row.iter_mut().zip(elev_row).enumerate() {
                let lon = edit_effective_elev_m.lon_deg(x);
                let t_sl = sl_mean.sample_stencil(BilinearStencil {
                    x: sl_mean.bilinear_x(lon),
                    y: sim_y,
                });
                *dst = apply_lapse_rate_c(t_sl, elev_m, lapse);
            }
        })
    }

    /// Downscales month `month` (`0..12`) on demand onto `edit_effective_elev_m` using bilinear
    /// interpolation of sea-level-equivalent temperature minus elevation lapse rate over land.
    pub fn downscale_month_c(
        &self,
        month: usize,
        edit_effective_elev_m: &Grid<f32>,
    ) -> Result<Grid<f32>, EngineError> {
        check_month(month)?;
        let w = edit_effective_elev_m.width();
        let h = edit_effective_elev_m.height();
        let elev_s = edit_effective_elev_m.as_slice();
        let sl_grid = &self.sealevel_temp_monthly_c[month];
        let lapse = self.lapse_rate_c_per_m;

        Grid::from_par_rows(w, h, 0.0_f32, |y, row| {
            let lat = edit_effective_elev_m.lat_deg(y);
            let sim_y = sl_grid.bilinear_y(lat);
            let elev_row = &elev_s[y * w..(y + 1) * w];
            for (x, (dst, &elev_m)) in row.iter_mut().zip(elev_row).enumerate() {
                let lon = edit_effective_elev_m.lon_deg(x);
                let t_sl = sl_grid.sample_stencil(BilinearStencil {
                    x: sl_grid.bilinear_x(lon),
                    y: sim_y,
                });
                *dst = apply_lapse_rate_c(t_sl, elev_m, lapse);
            }
        })
    }

    /// Samples downscaled surface temperature (`°C`) for `month` using a precomputed sim-grid
    /// [`BilinearStencil`].
    #[inline]
    #[must_use]
    pub(crate) fn sample_point_stencil_c(
        &self,
        month: usize,
        sim_stencil: BilinearStencil,
        elev_m: f32,
    ) -> f32 {
        let t_sl = self.sealevel_temp_monthly_c[month].sample_stencil(sim_stencil);
        apply_lapse_rate_c(t_sl, elev_m, self.lapse_rate_c_per_m)
    }

    /// Samples downscaled surface temperature (`°C`) for `month` at a single `(lat_deg, lon_deg)`
    /// point with explicit effective elevation `elev_m`.
    #[must_use]
    pub fn sample_point_c(&self, month: usize, lat_deg: f64, lon_deg: f64, elev_m: f32) -> f32 {
        let t_sl = self.sealevel_temp_monthly_c[month].sample_bilinear(lat_deg, lon_deg);
        apply_lapse_rate_c(t_sl, elev_m, self.lapse_rate_c_per_m)
    }
}

/// Orographic downscaling parameters for Smith & Barstad (2004) edit-grid precipitation modulation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrographicDownscaleParams {
    /// Combined cloud conversion + fallout timescale `τ_c + τ_f` (`s`).
    pub fallout_time_s: f64,
    /// Characteristic upslope vertical velocity (`m/s`) scaling windward enhancement.
    pub upslope_scale_mps: f64,
    /// Maximum fractional windward precipitation boost (e.g. `1.6` -> up to `2.6×` synoptic).
    pub windward_boost_gain: f64,
    /// Leeward downslope suppression strength.
    pub leeward_suppress_gain: f64,
    /// Upwind ridge height scale (`m`) for rain-shadow moisture stripping.
    pub shadow_height_scale_m: f64,
    /// Upwind rain-shadow suppression strength.
    pub shadow_suppress_gain: f64,
    /// Lower clamp on multiplicative orographic factor (strictly positive).
    pub min_factor: f64,
    /// Upper clamp on multiplicative orographic factor.
    pub max_factor: f64,
}

impl Default for OrographicDownscaleParams {
    fn default() -> Self {
        Self {
            fallout_time_s: 2_600.0,
            upslope_scale_mps: 0.055,
            windward_boost_gain: 1.35,
            leeward_suppress_gain: 0.95,
            shadow_height_scale_m: 1_400.0,
            shadow_suppress_gain: 0.75,
            min_factor: 0.20,
            max_factor: 2.35,
        }
    }
}

/// Solver-agnostic monthly synoptic moisture and precipitation fields on the simulation grid,
/// plus on-demand high-resolution Smith & Barstad (2004) orographic precipitation downscaling.
#[derive(Debug, Clone, PartialEq)]
pub struct MoistureClimate {
    /// Monthly column-integrated precipitable water (`mm = kg/m²`) on the sim grid (`0..12`).
    pub precipitable_water_monthly_mm: [Grid<f32>; MONTHS_PER_YEAR],
    /// Monthly evaporation + evapotranspiration source (`mm/month`) on the sim grid (`0..12`).
    pub evaporation_monthly_mm: [Grid<f32>; MONTHS_PER_YEAR],
    /// Monthly synoptic precipitation (`mm/month`, strictly `>= 0.0`) on the sim grid (`0..12`).
    pub precip_synoptic_monthly_mm: [Grid<f32>; MONTHS_PER_YEAR],
    /// Monthly lower-tropospheric (~850 hPa) moisture-transport zonal wind `u_q` (`m/s`, `> 0` East).
    pub transport_wind_u_monthly_mps: [Grid<f32>; MONTHS_PER_YEAR],
    /// Monthly lower-tropospheric (~850 hPa) moisture-transport meridional wind `v_q` (`m/s`, `> 0` North).
    pub transport_wind_v_monthly_mps: [Grid<f32>; MONTHS_PER_YEAR],
    /// Parameters controlling high-resolution edit-grid orographic modulation.
    pub orographic_params: OrographicDownscaleParams,
}

impl MoistureClimate {
    /// Returns `true` if every moisture/precipitation grid is finite, non-negative (for scalars),
    /// and matches `(width, height)`.
    #[must_use]
    pub fn is_valid_for(&self, width: usize, height: usize) -> bool {
        let nonneg_ok = |g: &Grid<f32>| {
            g.width() == width
                && g.height() == height
                && g.as_slice().iter().all(|&v| v.is_finite() && v >= 0.0)
        };
        let finite_ok = |g: &Grid<f32>| {
            g.width() == width && g.height() == height && g.as_slice().iter().all(|v| v.is_finite())
        };
        self.precipitable_water_monthly_mm.iter().all(nonneg_ok)
            && self.evaporation_monthly_mm.iter().all(nonneg_ok)
            && self.precip_synoptic_monthly_mm.iter().all(nonneg_ok)
            && self.transport_wind_u_monthly_mps.iter().all(finite_ok)
            && self.transport_wind_v_monthly_mps.iter().all(finite_ok)
    }

    /// Computes total annual synoptic precipitation (`mm/yr`) on the simulation grid.
    #[must_use]
    pub fn annual_precip_synoptic_mm(&self) -> Grid<f32> {
        sum_monthly_grid(&self.precip_synoptic_monthly_mm)
    }

    /// Downscales monthly precipitation (`mm/month`) onto `edit_effective_elev_m` using
    /// Smith & Barstad (2004) linear orographic uplift (`u_q · ∇h`) with advective cloud
    /// conversion/fallout smoothing and leeward rain-shadow stripping.
    pub fn downscale_precip_month_mm(
        &self,
        month: usize,
        edit_effective_elev_m: &Grid<f32>,
    ) -> Result<Grid<f32>, EngineError> {
        check_month(month)?;
        downscale_orographic_precip_month_mm(
            &self.orographic_fields(month, edit_effective_elev_m),
            &self.orographic_params,
        )
    }

    /// Balances the orographic modulation of all 12 months over `edit_effective_elev_m`, for
    /// repeated point samples over the same terrain.
    pub fn orographic_budget(
        &self,
        edit_effective_elev_m: &Grid<f32>,
    ) -> Result<OrographicBudget, EngineError> {
        OrographicBudget::new(
            |month| self.orographic_fields(month, edit_effective_elev_m),
            &self.orographic_params,
        )
    }

    /// Fields that downscaling `month` (`0..12`) over `edit_effective_elev_m` reads.
    pub(crate) const fn orographic_fields<'a>(
        &'a self,
        month: usize,
        edit_effective_elev_m: &'a Grid<f32>,
    ) -> OrographicFields<'a> {
        OrographicFields {
            precip_synoptic_mm: &self.precip_synoptic_monthly_mm[month],
            wind_u_mps: &self.transport_wind_u_monthly_mps[month],
            wind_v_mps: &self.transport_wind_v_monthly_mps[month],
            edit_effective_elev_m,
        }
    }

    /// Samples Smith–Barstad orographically downscaled monthly precipitation (`mm/month`) at a
    /// single edit-grid cell `(x, y)` in `O(1)` time with zero heap allocations. `budget` must come
    /// from [`Self::orographic_budget`] over the same `edit_effective_elev_m`.
    pub fn sample_precip_point_mm(
        &self,
        month: usize,
        (x, y): (usize, usize),
        edit_effective_elev_m: &Grid<f32>,
        budget: &OrographicBudget,
    ) -> Result<f32, EngineError> {
        check_month(month)?;
        Ok(sample_orographic_precip_cell_mm(
            &self.orographic_fields(month, edit_effective_elev_m),
            budget.month(month),
            (x, y),
            &self.orographic_params,
        ))
    }

    /// Computes total annual downscaled precipitation (`mm/yr`) on `edit_effective_elev_m` by
    /// streaming one month at a time (avoids holding all 12 full-res grids in RAM simultaneously).
    pub fn downscale_annual_precip_mm(
        &self,
        edit_effective_elev_m: &Grid<f32>,
    ) -> Result<Grid<f32>, EngineError> {
        let w = edit_effective_elev_m.width();
        let h = edit_effective_elev_m.height();
        let mut total = vec![0.0_f64; w * h];
        for month in 0..MONTHS_PER_YEAR {
            let monthly = self.downscale_precip_month_mm(month, edit_effective_elev_m)?;
            total
                .par_iter_mut()
                .zip(monthly.as_slice().par_iter())
                .for_each(|(acc, &p)| *acc += f64::from(p));
        }
        Grid::from_vec(w, h, total.into_par_iter().map(to_f32).collect())
    }
}

/// Solver-agnostic climate state on the simulation grid.
///
/// This struct is the stable outer boundary between climate physics backends and downstream
/// consumers (Stage 5 hydrology/classification, `aether-cli`, and editor UI).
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
    /// Stage 1.3 seasonal surface air temperature and lapse-rate downscaling.
    pub temperature: TemperatureClimate,
    /// Stage 1.4 synoptic moisture, precipitation, and edit-grid orographic downscaling.
    pub moisture: MoistureClimate,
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
            && self.temperature.is_valid_for(w, h)
            && self.moisture.is_valid_for(w, h)
    }
}

fn sum_monthly_grid(months: &[Grid<f32>; MONTHS_PER_YEAR]) -> Grid<f32> {
    fold_monthly_grid(months, 1.0)
}

fn mean_monthly_grid(months: &[Grid<f32>; MONTHS_PER_YEAR]) -> Grid<f32> {
    fold_monthly_grid(months, 1.0 / MONTHS_PER_YEAR as f64)
}

/// Sums the 12 monthly grids per cell in `f64`, then scales by `scale`.
fn fold_monthly_grid(months: &[Grid<f32>; MONTHS_PER_YEAR], scale: f64) -> Grid<f32> {
    let w = months[0].width();
    let h = months[0].height();
    Grid::from_par_fn(w, h, |x, y| {
        let i = y * w + x;
        let sum = months
            .iter()
            .fold(0.0_f64, |acc, m| acc + f64::from(m.as_slice()[i]));
        to_f32(sum * scale)
    })
    .expect("monthly grids share already-validated dimensions")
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
            sea_ice_fraction_monthly: std::array::from_fn(|_| Grid::new(8, 4, 0.0_f32).unwrap()),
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
