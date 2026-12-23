//! Full world simulation: Stages 1–4 climate, Stage 5 edit-grid products, and the lake–climate
//! feedback between them.
//!
//! Lakes emerge from a lake-free climate and are then fed back once: Stages 3 and 4 are re-solved
//! with them, and Stage 5 is rerun on the result. A single pass cannot oscillate, and it captures
//! most of the response: rain falling back into a lake's own catchment is a small fraction of what
//! the lake evaporates, so each further pass changes lakes about ten times less than the previous
//! one (about four times less for a continent-sized closed basin).

use std::mem;
use std::time::Instant;

use crate::climate::{SimClimate, SimConfig, SimObserver, SimProgress, SimStage};
use crate::climate_25d::{Climate25dConfig, resolve_climate_with_lakes, simulate_climate};
use crate::edit_products::{
    DownscaledMonths, EditProducts, stream_edit_climate, stream_edit_climate_keeping_months,
};
use crate::elevation::WorldElevation;
use crate::error::EngineError;
use crate::grid::Grid;
use crate::hydrology::{HydrologyConfig, OutletCut};
use crate::params::PlanetParams;

/// Options for [`simulate_world`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldSimOptions {
    /// Climate simulation grid.
    pub sim_config: SimConfig,
    /// Lake and river settings.
    pub hydrology: HydrologyConfig,
    /// Feeds emergent lakes back into temperature and precipitation.
    pub lake_feedback: bool,
    /// Returns the 12 downscaled month pairs (`24 × 4 B` per edit cell) instead of dropping them.
    pub keep_months: bool,
}

impl WorldSimOptions {
    /// Default options (lake feedback on, months dropped) at `sim_config`.
    #[must_use]
    pub fn new(sim_config: SimConfig) -> Self {
        Self {
            sim_config,
            hydrology: HydrologyConfig::default(),
            lake_feedback: true,
            keep_months: false,
        }
    }
}

/// Wall time (`ms`) of the parts of [`simulate_world`] beyond the base climate.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WorldSimTimings {
    /// Edit-grid downscaling, classification, and soil water balance (all passes).
    pub edit_pass_ms: f64,
    /// Lake equilibrium and river routing (all passes).
    pub routing_ms: f64,
    /// Stage 3 and 4 re-solve with lakes (`0.0` when no lakes fed back).
    pub lake_resolve_ms: f64,
}

/// Climate and edit-grid products of one simulated world.
#[derive(Debug)]
pub struct WorldSimulation {
    /// Sim-grid climate, including the lakes' effect on it.
    pub climate: SimClimate,
    /// Classification, lakes, and rivers derived from `climate`.
    pub edit_products: EditProducts,
    /// Elevation `climate` was downscaled over (`m`): the terrain with the lakes that fed back
    /// filled to their water surface. `None` means the bare effective terrain.
    pub lake_filled_elev_m: Option<Grid<f32>>,
    /// Downscaled months, when requested via [`WorldSimOptions::keep_months`].
    pub downscaled_months: Option<DownscaledMonths>,
    /// Timing breakdown.
    pub timings: WorldSimTimings,
}

/// Simulates climate, classification, and hydrology of `elevation`, coupling emergent lakes back
/// into the climate. `effective_edit` must be `elevation`'s effective grid for `params`.
pub fn simulate_world(
    elevation: &WorldElevation,
    effective_edit: &Grid<f32>,
    params: &PlanetParams,
    options: &WorldSimOptions,
    observer: &mut dyn SimObserver,
) -> Result<WorldSimulation, EngineError> {
    let mut run = WorldRunner {
        effective_edit,
        params,
        hydrology: &options.hydrology,
        outlet_cuts: Vec::new(),
        timings: WorldSimTimings::default(),
    };
    let base_share = if options.lake_feedback { 0.45 } else { 0.75 };
    let mut climate = simulate_climate(
        elevation,
        params,
        &options.sim_config,
        &mut ProgressRange::new(observer, 0.0, base_share, None),
    )?;

    let mut lake_filled_elev_m = None;
    if options.lake_feedback {
        check_cancelled(observer)?;
        report(observer, 0.47, "Finding lakes in the lake-free climate");
        let (mut products, months) =
            run.edit_products(&climate, effective_edit, options.keep_months)?;
        check_cancelled(observer)?;

        let sim_dims = (options.sim_config.sim_width, options.sim_config.sim_height);
        if let Some(lakes) = products.hydrology.sim_lakes(effective_edit, sim_dims)? {
            let start = Instant::now();
            drop(months);
            climate = resolve_climate_with_lakes(
                climate,
                &lakes,
                elevation,
                &Climate25dConfig::default(),
                // Reported as Stage 5 so progress does not appear to step back to Stage 3.
                &mut ProgressRange::new(
                    observer,
                    0.50,
                    0.75,
                    Some((
                        SimStage::HydrologyAndBiomes,
                        "Feeding lakes back into temperature & rainfall",
                    )),
                ),
            )?;
            run.timings.lake_resolve_ms = elapsed_ms(start);
            run.outlet_cuts = mem::take(&mut products.hydrology.outlet_cuts);
            lake_filled_elev_m = Some(products.hydrology.water_surface_elev_m(effective_edit));
        } else {
            return Ok(run.finish(climate, products, None, months));
        }
    }

    check_cancelled(observer)?;
    report(
        observer,
        0.78,
        "Downscaling monthly climate for biomes & lakes",
    );
    let surface = lake_filled_elev_m.as_ref().unwrap_or(effective_edit);
    let (products, months) = run.edit_products(&climate, surface, options.keep_months)?;
    check_cancelled(observer)?;
    Ok(run.finish(climate, products, lake_filled_elev_m, months))
}

/// Shared inputs and accumulated timings of the edit-grid passes.
struct WorldRunner<'a> {
    effective_edit: &'a Grid<f32>,
    params: &'a PlanetParams,
    hydrology: &'a HydrologyConfig,
    /// Lake outlets already cut by the lake-free routing.
    outlet_cuts: Vec<OutletCut>,
    timings: WorldSimTimings,
}

impl WorldRunner<'_> {
    /// Downscales `climate` over `surface_elev_m`, then routes water over the bare terrain.
    fn edit_products(
        &mut self,
        climate: &SimClimate,
        surface_elev_m: &Grid<f32>,
        keep_months: bool,
    ) -> Result<(EditProducts, Option<DownscaledMonths>), EngineError> {
        let start = Instant::now();
        let stream = if keep_months {
            stream_edit_climate_keeping_months
        } else {
            stream_edit_climate
        };
        let mut pass = stream(climate, surface_elev_m, self.params, self.hydrology)?;
        let months = pass.take_downscaled_months();
        self.timings.edit_pass_ms += elapsed_ms(start);

        pass.set_outlet_cuts(mem::take(&mut self.outlet_cuts));
        let start = Instant::now();
        let products = pass.route_hydrology(self.effective_edit)?;
        self.timings.routing_ms += elapsed_ms(start);
        Ok((products, months))
    }

    fn finish(
        self,
        climate: SimClimate,
        edit_products: EditProducts,
        lake_filled_elev_m: Option<Grid<f32>>,
        downscaled_months: Option<DownscaledMonths>,
    ) -> WorldSimulation {
        WorldSimulation {
            climate,
            edit_products,
            lake_filled_elev_m,
            downscaled_months,
            timings: self.timings,
        }
    }
}

fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1_000.0
}

fn check_cancelled(observer: &dyn SimObserver) -> Result<(), EngineError> {
    if observer.is_cancelled() {
        Err(EngineError::Cancelled)
    } else {
        Ok(())
    }
}

fn report(observer: &mut dyn SimObserver, fraction: f32, message: &'static str) {
    observer.on_progress(SimProgress {
        stage: SimStage::HydrologyAndBiomes,
        fraction,
        message,
    });
}

/// Maps a nested solver's `0.0..=1.0` progress into `[start, end]`, optionally relabelled.
struct ProgressRange<'a> {
    inner: &'a mut dyn SimObserver,
    start: f32,
    end: f32,
    label: Option<(SimStage, &'static str)>,
}

impl<'a> ProgressRange<'a> {
    fn new(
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
