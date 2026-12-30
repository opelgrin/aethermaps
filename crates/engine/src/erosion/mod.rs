//! Deterministic spherical hydraulic & thermal terrain erosion.
//!
//! Provides two complementary planetary-scale erosion workflows:
//! 1. **Global erosion ([`erode_global`]):** Rivers cut their beds (implicit stream power, Braun &
//!    Willett 2013, over Barnes 2014 Priority-Flood D8 drainage), widen valleys, and build
//!    floodplains; steep ground creeps downhill; the crust rebounds; and waves wear down shores.
//!    Rivers run on cells of about 20 km whatever the size of the map. Runoff and wind of a completed
//!    climate simulation can drive rivers and waves. The plate generator uses the same rivers and
//!    waves.
//! 2. **Interactive brush erosion ([`apply_erosion_brush`]):** Fast local spherical hydraulic
//!    droplet erosion and/or thermal talus creep operating on a `±180°`-wrapped local patch
//!    masked by brush falloff and land/ocean lock.
//!
//! All physics are parameterized in physical units (`m`, `km`, `deg`, `m/m`) using true spherical
//! cell areas and neighbor distances—never hardcoded grid dimensions.

mod brush;
mod config;
mod diffusion;
mod drainage;
mod flow_width;
mod global;
mod rivers;
mod shores;
mod thermal;
mod work_grid;

#[cfg(test)]
mod tests;

pub(crate) use brush::apply_erosion_brush;
pub use config::{
    ErosionBrushMode, ErosionObserver, ErosionPreset, ErosionProgress, ErosionWeather,
    GlobalErosionConfig, GlobalErosionSummary, NoopErosionObserver,
};
pub(crate) use config::{ErosionBrushParams, FLEXURE_M, GROUND_PER_MYR, NO_RECEIVER};
pub(crate) use diffusion::Sphere;
pub(crate) use drainage::{D8Geometry, DrainageNetwork};
pub use global::erode_global;
pub(crate) use rivers::{
    Coasts, ErosionStep, HARD_ROCK_PER_MYR, Rivers, SETTLING, SOFT_ROCK_PER_MYR, WAVE_CUT_M,
};
pub(crate) use work_grid::{RIVER_GRID_HEIGHT, local_relief, standing_relief};
