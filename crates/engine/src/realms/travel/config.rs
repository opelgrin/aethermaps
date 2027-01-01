use crate::grid::to_f32;

use super::super::ground::relief_scale;

/// Smallest river that carries boats (`m³/s`). Borders follow these rivers too.
pub(in crate::realms) const NAVIGABLE_M3PS: f32 = 300.0;

/// Speeds, delays, and obstacles of pre-industrial travel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TravelConfig {
    /// Speed on foot on level land (`km/day`).
    pub land_km_per_day: f32,
    /// How many times slower the roughest mountains are.
    pub mountain_drag: f32,
    /// Relief (`m` over 40 km) at which land starts to slow travel, and at which it is roughest.
    pub relief_range_m: (f32, f32),
    /// How many times faster main roads are.
    pub road_gain: f32,
    /// How many times faster regional roads are.
    pub regional_road_gain: f32,
    /// Remaining share of river-crossing delay on the bridges of main and regional roads.
    /// Encourages new regional roads and village spurs to converge on established crossings
    /// instead of fording in parallel nearby, without erasing the river's barrier effect for
    /// market radii.
    pub bridge_crossing_scale: (f32, f32),
    /// Smallest river that carries boats (`m³/s`).
    pub navigable_m3ps: f32,
    /// Speed on a river with and against the current (`km/day`).
    pub river_km_per_day: (f32, f32),
    /// Fall of a river (`m/km`) at which rapids halve the speed.
    pub rapids_m_per_km: f32,
    /// River (`m³/s`) up to which there are fords, and from which a crossing takes longest.
    pub crossing_range_m3ps: (f32, f32),
    /// Longest crossing (`days`).
    pub crossing_days: f32,
    /// Speed on lakes and along coasts (`km/day`).
    pub coast_km_per_day: f32,
    /// How many times slower the open sea is, since few dare to sail it.
    pub open_sea_drag: f32,
    /// Distance from the shore (`km`) at which the open sea begins.
    pub coast_km: f32,
    /// Time to board or land (`days`) in the wild and in a sea/lake port.
    pub boarding_days: (f32, f32),
    /// Time to board or land (`days`) at a river wharf, where barges tie up directly.
    pub river_boarding_days: f32,
    /// Frozen share of the year from which the sea is closed.
    pub closed_ice_share: f32,
    /// Relative strength of small random differences, which hide the directions of the grid.
    pub unevenness: f32,
    /// Wavelength of these differences (`km`).
    pub uneven_km: f64,
    /// Dimensionless land step grade (`m/m`, e.g. `0.055`) at which local slope doubles travel
    /// time. Zero disables per-step grade drag on coarse world grids.
    pub grade_reference: f32,
    /// Extra land pace multiplier on unbuildable steep cliffs (`!ground.buildable[cell]`).
    pub cliff_drag: f32,
}

impl Default for TravelConfig {
    fn default() -> Self {
        Self {
            land_km_per_day: 30.0,
            mountain_drag: 6.0,
            relief_range_m: (80.0, 1_200.0),
            road_gain: 1.5,
            regional_road_gain: 1.3,
            bridge_crossing_scale: (0.2, 0.4),
            navigable_m3ps: NAVIGABLE_M3PS,
            river_km_per_day: (80.0, 30.0),
            rapids_m_per_km: 1.0,
            crossing_range_m3ps: (50.0, 5_000.0),
            crossing_days: 1.0,
            coast_km_per_day: 100.0,
            open_sea_drag: 4.0,
            coast_km: 100.0,
            boarding_days: (1.0, 0.55),
            river_boarding_days: 0.25,
            closed_ice_share: 0.9,
            unevenness: 0.25,
            uneven_km: 250.0,
            grade_reference: 0.0,
            cliff_drag: 1.0,
        }
    }
}

impl TravelConfig {
    /// Travel parameters calibrated for a regional planar grid whose local relief is sampled at
    /// `relief_reach_m` (typically `5 km`) instead of the world grid's `40 km` reach.
    #[must_use]
    pub fn regional(relief_reach_m: f64) -> Self {
        let base = Self::default();
        let scale = to_f32(relief_scale(relief_reach_m));
        Self {
            mountain_drag: 8.0,
            relief_range_m: (base.relief_range_m.0 * scale, base.relief_range_m.1 * scale),
            // Regional maps render much smaller streams (~1–6 m³/s) and show individual river
            // crossings clearly, so ford/ferry delays begin at smaller discharges than on the
            // coarse world grid.
            crossing_range_m3ps: (15.0, 2_500.0),
            crossing_days: 1.0,
            uneven_km: 24.0,
            grade_reference: 0.055,
            cliff_drag: 6.0,
            ..base
        }
    }
}
