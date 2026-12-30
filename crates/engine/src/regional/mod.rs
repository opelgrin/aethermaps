//! Regional maps: detailed local terrain and rivers that agree with the world.
//!
//! [`RegionSnapshot::take`] copies what a region needs from the world, and [`generate_region`] builds
//! the region from that copy alone. The design is described in `docs/design/regional-maps.md`.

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

pub use checks::{OverlapCheck, RegionChecks, RiverCheck};
pub use climate::WorldClimate;
pub use frame::{
    BORDER_WORLD_CELLS, DEFAULT_REGION_KM, MAX_REGION_CELLS, MAX_REGION_KM, MIN_REGION_CELL_M,
    MIN_REGION_KM, Projection, RegionDetail, RegionFrame, WIDEST_BORDER,
};
pub use rivers::{FAINTEST_RIVER_M3PS, FAINTEST_RIVER_POWER, RiverLine, faintest_river_m3ps};
pub use snapshot::RegionSnapshot;
pub use terrain::RegionSettings;
pub use trunks::MAIN_RIVER_M3PS;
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

/// Builds a region. `progress` receives the finished share of the work and may stop it.
pub fn generate_region(
    world: &RegionSnapshot,
    settings: RegionSettings,
    mut progress: impl FnMut(f64) -> Result<(), EngineError>,
) -> Result<Region, EngineError> {
    /// Share of the work before rivers are routed for the last time.
    const TERRAIN_SHARE: f64 = 0.95;
    settings.validate()?;
    let mut surface = terrain::build(world, settings, |share| progress(TERRAIN_SHARE * share))?;
    let flow = discharge::route(world, &surface);
    let wetness = riverside::wetness(&surface, &flow);
    riverside::add_marshes(world, settings.variation, &mut surface, &wetness);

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
        surface: &surface,
        flow: &flow,
        border: (west, north),
        size: (w, h),
    };
    let sites = (0..w * h)
        .into_par_iter()
        .map(|cell| &surface.sites[index(cell % w, cell / w)]);
    progress(1.0)?;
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
