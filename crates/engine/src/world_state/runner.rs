//! Lock-free background worker snapshots and execution entry points for simulation and erosion.

use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::climate::{SimClimate, SimConfig, SimObserver, SimProgress, SimStage};
use crate::coupled::{WorldSimOptions, WorldSimulation, simulate_world};
use crate::edit_products::EditProducts;
use crate::elevation::WorldElevation;
use crate::erosion::{
    ErosionObserver, ErosionWeather, GlobalErosionConfig, GlobalErosionSummary, erode_global,
};
use crate::error::EngineError;
use crate::grid::Grid;
use crate::params::PlanetParams;
use crate::tectonics::WorldPlates;
use crate::world_build::WorldBuildObserver;

use super::cache::{SimulationCache, caches_all_months};
use super::types::{NewWorldSpec, SimSummary, WorldMeta, build_terrain};

/// Immutable inputs snapshotted from [`WorldState`] so a climate + hydrology simulation can run
/// on a worker thread without holding the session lock.
#[derive(Debug, Clone)]
pub(crate) struct SimulationSnapshot {
    pub(super) elevation: WorldElevation,
    pub(super) params: PlanetParams,
    pub(super) sim_config: SimConfig,
    pub(super) terrain_revision: u64,
    /// The world's own params/config when the snapshot was taken, to detect edits made mid-run.
    pub(super) world_settings: (PlanetParams, SimConfig),
}

/// Completed climate + hydrology outputs produced by [`execute_simulation`] ready to commit back
/// into [`WorldState::commit_simulation`].
#[derive(Debug)]
pub(crate) struct SimulationOutput {
    pub(super) summary: SimSummary,
    pub(super) params: PlanetParams,
    pub(super) sim_config: SimConfig,
    pub(super) terrain_revision: u64,
    pub(super) world_settings: (PlanetParams, SimConfig),
    pub(super) cache: SimulationCache,
}

/// Generated world ready to replace the active one through [`WorldState::commit_world`].
#[derive(Debug)]
pub(crate) struct BuiltWorld {
    pub(super) name: String,
    pub(super) elevation: WorldElevation,
    pub(super) plates: Option<WorldPlates>,
    pub(super) params: PlanetParams,
    pub(super) sim_config: SimConfig,
}

/// Generates the world described by `spec` without touching any session.
pub(crate) fn build_world(
    spec: &NewWorldSpec,
    observer: &mut dyn WorldBuildObserver,
) -> Result<BuiltWorld, EngineError> {
    let params = spec.params.unwrap_or_default();
    params.validate()?;
    let sim_config = SimConfig::from_optional(spec.sim_width, spec.sim_height)?.unwrap_or_default();
    let (elevation, layout) = build_terrain(&spec.terrain, spec.width, spec.height, observer)?;
    Ok(BuiltWorld {
        name: spec.terrain.world_name(),
        elevation,
        plates: layout.map(WorldPlates::fresh),
        params,
        sim_config,
    })
}

/// Immutable inputs snapshotted from [`WorldState`] so [`execute_global_erosion`] runs lock-free.
#[derive(Debug, Clone)]
pub(crate) struct ErosionSnapshot {
    pub(super) sculpted_m: Grid<f32>,
    pub(super) sea_level_offset_m: f32,
    pub(super) config: GlobalErosionConfig,
    pub(super) weather: Option<ErosionWeather>,
    pub(super) terrain_revision: u64,
}

/// Completed lock-free global erosion outputs ready to commit into [`WorldState`].
#[derive(Debug)]
pub(crate) struct ErosionOutput {
    pub(super) eroded_sculpted_m: Grid<f32>,
    pub(super) summary: GlobalErosionSummary,
    pub(super) terrain_revision: u64,
}

/// Combined result returned to the editor after a global erosion pass commits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErosionRunResult {
    /// Updated world metadata (bumped `terrain_revision`, `can_undo = true`, `simulation_stale = true`).
    pub meta: WorldMeta,
    /// Diagnostic erosion summary (incision/deposition/timing/weather).
    pub summary: GlobalErosionSummary,
}

/// Executes [`erode_global`] on an immutable [`ErosionSnapshot`] without holding any session lock.
pub(crate) fn execute_global_erosion(
    mut snapshot: ErosionSnapshot,
    observer: &mut dyn ErosionObserver,
) -> Result<ErosionOutput, EngineError> {
    let summary = erode_global(
        &mut snapshot.sculpted_m,
        snapshot.sea_level_offset_m,
        &snapshot.config,
        snapshot.weather.as_ref(),
        observer,
    )?;
    Ok(ErosionOutput {
        eroded_sculpted_m: snapshot.sculpted_m,
        summary,
        terrain_revision: snapshot.terrain_revision,
    })
}

/// Executes the full 5-stage climate, classification, and hydrology simulation on an immutable
/// [`SimulationSnapshot`] without holding any shared state lock.
pub(crate) fn execute_simulation(
    snapshot: &SimulationSnapshot,
    observer: &mut dyn SimObserver,
) -> Result<SimulationOutput, EngineError> {
    let start = Instant::now();

    let effective_edit = snapshot
        .elevation
        .effective_grid(snapshot.params.sea_level_offset_m);
    // When the cache will hold all 12 months anyway, keep the ones the final pass downscales
    // instead of recomputing them on first view (inside the session lock).
    let keep_months = caches_all_months(effective_edit.len());
    let WorldSimulation {
        climate,
        edit_products,
        lake_filled_elev_m,
        downscaled_months,
        timings: _,
    } = simulate_world(
        &snapshot.elevation,
        &effective_edit,
        &snapshot.params,
        &WorldSimOptions {
            keep_months,
            ..WorldSimOptions::new(snapshot.sim_config)
        },
        observer,
    )?;

    // The annual mean is downscaled from the annual sea-level mean (not averaged from the kept
    // months, which would differ in the last bits); it costs about one temperature month.
    let climate_elev_m = lake_filled_elev_m.as_ref().unwrap_or(&effective_edit);
    let annual_temp_edit_c = keep_months
        .then(|| climate.temperature.downscale_annual_mean_c(climate_elev_m))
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
            lake_filled_elev_m,
            downscaled_months,
            annual_temp_edit_c,
        ),
    })
}

pub(super) fn build_sim_summary(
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
