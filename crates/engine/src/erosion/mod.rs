//! Deterministic spherical hydraulic & thermal terrain erosion.
//!
//! Provides two complementary planetary-scale erosion workflows:
//! 1. **Global erosion ([`erode_global`]):** Hybrid implicit stream-power fluvial incision
//!    (Braun & Willett 2013 *Fastscape* `O(N)` solver over Barnes 2014 Priority-Flood spherical
//!    D8 drainage), alluvial sediment deposition, optional Airy-style isostatic relief
//!    preservation, and symmetric mass-conserving spherical thermal talus creep. Optionally
//!    weights drainage by cached annual runoff/precipitation from a completed climate simulation.
//! 2. **Interactive brush erosion ([`apply_erosion_brush`]):** Fast local spherical hydraulic
//!    droplet erosion and/or thermal talus creep operating on a `±180°`-wrapped local patch
//!    masked by brush falloff and land/ocean lock.
//!
//! All physics are parameterized in physical units (`m`, `km`, `deg`, `m/m`) using true spherical
//! cell areas and neighbor distances—never hardcoded grid dimensions.

mod brush;
mod config;
mod drainage;
mod flow_width;
mod global;
mod thermal;

#[cfg(test)]
mod tests;

pub(crate) use brush::apply_erosion_brush;
pub use config::{
    ErosionBrushMode, ErosionObserver, ErosionPreset, ErosionProgress, GlobalErosionConfig,
    GlobalErosionSummary, NoopErosionObserver,
};
pub(crate) use config::{ErosionBrushParams, NO_RECEIVER};
pub(crate) use drainage::{DrainageNetwork, SphericalD8Geometry};
pub(crate) use flow_width::FlowWindow;
pub use global::erode_global;
pub(crate) use thermal::thermal_talus_pass;
