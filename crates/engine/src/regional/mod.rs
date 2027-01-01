//! Regional maps: detailed local terrain and rivers that agree with the world.
//!
//! [`RegionSnapshot::take`] copies what a region needs from the world, and [`generate_region`] builds
//! the region from that copy alone. See `docs/ARCHITECTURE.md` (Regional Maps).

mod checks;
mod climate;
mod discharge;
mod frame;
mod lakes;
mod patch;
mod plains;
mod rivers;
mod riverside;
mod snapshot;
mod terrain;
#[cfg(test)]
mod tests;
mod trunks;
mod warp;
mod water;

pub use crate::hydrology::{
    FAINTEST_RIVER_M3PS, FAINTEST_RIVER_POWER, RIVER_WIDTH_COEF_M, faintest_river_m3ps,
    river_half_width_m, river_width_m,
};
pub use checks::{OverlapCheck, RegionChecks, RiverCheck};
pub use climate::WorldClimate;
#[cfg(test)]
pub(crate) use frame::with_test_working_cells;
pub use frame::{
    BORDER_WORLD_CELLS, DEFAULT_REGION_KM, MAX_REGION_CELLS, MAX_REGION_KM, MIN_REGION_CELL_M,
    MIN_REGION_KM, Projection, RegionDetail, RegionFrame, WIDEST_BORDER,
};
pub use rivers::RiverLine;
pub use snapshot::RegionSnapshot;
pub(crate) use snapshot::SnapshotHeader;
pub use terrain::RegionSettings;
pub use trunks::MAIN_RIVER_M3PS;
pub(crate) use trunks::MainRivers;
pub use water::Cover;

use rayon::prelude::*;

use crate::error::EngineError;
use crate::grid::{Grid, to_f32};

/// Terrain and rivers of a region. Rasters are flat maps: `x = 0` is west and `y = 0` is north at the
/// centre, cells are square, and the edges do not wrap.
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    /// Extent on the ground.
    pub frame: RegionFrame,
    /// Cell size (`m`).
    pub cell_m: f64,
    /// Height of the ground, or surface of lakes, relative to sea level (`m`).
    pub elevation_m: Grid<f32>,
    /// [`Cover`] of every cell.
    pub cover: Grid<u8>,
    /// River discharge (`m³/s`).
    pub discharge_m3ps: Grid<f32>,
    /// [`KoppenClass`](crate::KoppenClass) of every cell, `0` on the sea.
    pub koppen: Grid<u8>,
    /// [`Biome`](crate::Biome) of every cell, `0` on the sea. Lakes have that of their shores, and
    /// land beside rivers is greener than its rain allows.
    pub biome: Grid<u8>,
    /// Annual mean temperature (`°C`).
    pub annual_temp_c: Grid<f32>,
    /// Annual rain and snow (`mm`).
    pub annual_precip_mm: Grid<f32>,
    /// Rivers as lines. Land that stays frozen all year has none.
    pub rivers: Vec<RiverLine>,
    monthly: climate::MonthlyClimate,
}

/// Finished terrain and ground cover of a region on its working grid, with lakes and marshes
/// already placed. Rivers, climate, and biomes are recalculated from this and the
/// [`RegionSnapshot`] when the region is opened.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionTerrain {
    /// Height of the ground, or surface of lakes (`m`), on the working grid.
    pub elevation_m: Vec<f32>,
    /// [`Cover`] id of every cell on the working grid.
    pub cover: Vec<u8>,
}

impl RegionTerrain {
    fn from_surface(surface: &terrain::Surface) -> Self {
        Self {
            elevation_m: surface.height_m.par_iter().map(|&e| to_f32(e)).collect(),
            cover: surface.waters.cover.par_iter().map(|c| c.id()).collect(),
        }
    }

    /// Checks terrain that may come from a file against the size of its working grid.
    pub(crate) fn validate(&self, expected: usize) -> Result<(), EngineError> {
        for actual in [self.elevation_m.len(), self.cover.len()] {
            if actual != expected {
                return Err(EngineError::BufferLengthMismatch { expected, actual });
            }
        }
        if self.elevation_m.iter().any(|e| !e.is_finite()) {
            return Err(EngineError::NonFiniteValue {
                context: "RegionTerrain::elevation_m",
            });
        }
        if let Some(id) = self.cover.iter().find(|&&id| Cover::from_id(id).is_none()) {
            return Err(EngineError::InvalidProject {
                detail: format!("unknown regional ground cover id {id}"),
            });
        }
        Ok(())
    }
}

/// Builds a region. `progress` receives the finished share of the work and may stop it.
pub fn generate_region(
    world: &RegionSnapshot,
    settings: RegionSettings,
    progress: impl FnMut(f64) -> Result<(), EngineError>,
) -> Result<Region, EngineError> {
    build_region(world, settings, progress).map(|(region, _)| region)
}

/// Builds a region and returns both its derived view and the finished working-grid terrain to save.
pub fn build_region(
    world: &RegionSnapshot,
    settings: RegionSettings,
    mut progress: impl FnMut(f64) -> Result<(), EngineError>,
) -> Result<(Region, RegionTerrain), EngineError> {
    /// Share of the work before rivers are routed for the last time.
    const TERRAIN_SHARE: f64 = 0.95;
    settings.validate()?;
    let mut surface = terrain::build(world, settings, |share| progress(TERRAIN_SHARE * share))?;
    let flow = discharge::route(world, &surface);
    let wetness = riverside::wetness(&surface, &flow);
    riverside::add_marshes(world, settings.variation, &mut surface, &wetness);
    let saved = RegionTerrain::from_surface(&surface);
    progress(1.0)?;
    let region = finish_region(world, &surface, &flow, &wetness)?;
    Ok((region, saved))
}

/// Recalculates rivers, climate, and biomes for saved terrain and its [`RegionSnapshot`].
pub fn reopen_region(world: &RegionSnapshot, saved: &RegionTerrain) -> Result<Region, EngineError> {
    let surface = terrain::surface_from_saved(world, saved)?;
    let flow = discharge::route(world, &surface);
    let wetness = riverside::wetness(&surface, &flow);
    finish_region(world, &surface, &flow, &wetness)
}

fn finish_region(
    world: &RegionSnapshot,
    surface: &terrain::Surface,
    flow: &discharge::Flow,
    wetness: &[f32],
) -> Result<Region, EngineError> {
    let (w, h) = world.levels.frame_cells;
    let (west, north) = world.levels.border;
    let index = |x: usize, y: usize| (y + north) * surface.grid.w + x + west;
    let climates: Vec<_> = (0..w * h)
        .into_par_iter()
        .map(|cell| {
            let i = index(cell % w, cell / w);
            world.climate_at(
                &surface.sites[i],
                to_f32(surface.height_m[i]),
                wetness[i] > 0.0,
            )
        })
        .collect();
    let rivers = rivers::RiverMap {
        world,
        surface,
        flow,
        border: (west, north),
        size: (w, h),
        climates: &climates,
    };
    let sites = (0..w * h)
        .into_par_iter()
        .map(|cell| &surface.sites[index(cell % w, cell / w)]);
    let at = |x: usize, y: usize| &climates[y * w + x];
    Ok(Region {
        frame: world.frame,
        cell_m: surface.grid.cell_m,
        elevation_m: Grid::from_par_fn(w, h, |x, y| to_f32(surface.height_m[index(x, y)]))?,
        cover: Grid::from_par_fn(w, h, |x, y| surface.waters.cover[index(x, y)].id())?,
        discharge_m3ps: Grid::from_par_fn(w, h, |x, y| {
            to_f32(flow.discharge_m3ps[index(x, y)].max(0.0))
        })?,
        koppen: Grid::from_par_fn(w, h, |x, y| at(x, y).koppen)?,
        biome: Grid::from_par_fn(w, h, |x, y| at(x, y).biome)?,
        annual_temp_c: Grid::from_par_fn(w, h, |x, y| at(x, y).temp_c)?,
        annual_precip_mm: Grid::from_par_fn(w, h, |x, y| at(x, y).precip_mm)?,
        rivers: rivers.lines(),
        monthly: climate::MonthlyClimate::new(world, sites),
    })
}
