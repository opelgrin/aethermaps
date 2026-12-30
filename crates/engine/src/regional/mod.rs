//! Regional maps: detailed local terrain and rivers that agree with the world.
//!
//! [`RegionSnapshot::take`] copies what a region needs from the world, and [`generate_region`] builds
//! the region from that copy alone. The design is described in `docs/design/regional-maps.md`.

mod checks;
mod discharge;
mod frame;
mod lakes;
mod patch;
mod plains;
mod snapshot;
mod terrain;
#[cfg(test)]
mod tests;
mod trunks;
mod warp;
mod water;

pub use checks::{OverlapCheck, RegionChecks, RiverCheck};
pub use frame::{MAX_REGION_CELLS, MIN_REGION_KM, Projection, REGION_CELL_SIZES_M, RegionFrame};
pub use snapshot::RegionSnapshot;
pub use terrain::RegionSettings;
pub use trunks::MAIN_RIVER_M3PS;
pub use water::Cover;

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
}

/// Builds a region. `progress` receives the finished share of the work and may stop it.
pub fn generate_region(
    world: &RegionSnapshot,
    settings: RegionSettings,
    mut progress: impl FnMut(f64) -> Result<(), EngineError>,
) -> Result<Region, EngineError> {
    /// Share of the work before rivers are routed for the last time.
    const TERRAIN_SHARE: f64 = 0.95;
    let surface = terrain::build(world, settings, |share| progress(TERRAIN_SHARE * share))?;
    let discharge = discharge::route(world, &surface);
    progress(1.0)?;

    let (w, h) = world.frame.cells();
    let (west, north) = world.levels.border;
    let index = |x: usize, y: usize| (y + north) * surface.grid.w + x + west;
    Ok(Region {
        frame: world.frame,
        cell_m: surface.grid.cell_m,
        elevation_m: Grid::from_par_fn(w, h, |x, y| to_f32(surface.height_m[index(x, y)]))?,
        cover: Grid::from_par_fn(w, h, |x, y| surface.waters.cover[index(x, y)] as u8)?,
        discharge_m3ps: Grid::from_par_fn(w, h, |x, y| to_f32(discharge[index(x, y)].max(0.0)))?,
    })
}
