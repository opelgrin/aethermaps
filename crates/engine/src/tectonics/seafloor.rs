//! Ocean depth from the age of the sea floor.
//!
//! New floor forms hot and shallow where plates separate, then cools and sinks as it moves away.

use rayon::prelude::*;

use crate::grid::to_f32;

use super::boundaries::BoundarySegment;
use super::sphere::{RADIUS_KM, SphereMesh, Vec3, add_scaled, dot, sample_cube_bilinear, sub};

/// Depth of a spreading ridge (`m`), GDH1 cooling model (Stein & Stein 1992).
const RIDGE_DEPTH_M: f64 = 2_600.0;
/// Depth that old sea floor approaches (`m`).
pub(super) const OLD_FLOOR_DEPTH_M: f64 = 5_651.0;
/// Oldest floor that survives before it sinks into the mantle (`Myr`).
const OLDEST_FLOOR_MYR: f64 = 180.0;
/// Age spread of the newest floor across a ridge axis (`Myr`), which rounds off its crest.
const AXIS_AGE_MYR: f64 = 0.4;
/// Opening speed (`cm/yr`) below which a boundary makes no new floor.
const SLOWEST_RIDGE_CM_YR: f64 = 0.1;
/// Quads per cube face for precomputing the smooth sea-floor lift field (~78 km vertex spacing).
const LIFT_TABLE_N: usize = 128;
/// Minimum ridge count before building the cubed-sphere lookup table pays off.
const TABLE_MIN_RIDGES: usize = 8;

/// Piece of spreading ridge.
#[derive(Debug, Clone, Copy)]
struct Ridge {
    start: Vec3,
    along: Vec3,
    inv_length2: f64,
    /// Squared age (`Myr²`) per squared distance (`rad²`).
    age2_per_rad2: f64,
}

/// Age and depth of the sea floor everywhere.
#[derive(Debug, Clone, Default)]
pub(super) struct Seafloor {
    ridges: Vec<Ridge>,
    /// Pre-sampled [`Self::lift_m`] (`m`) at the vertices of `SphereMesh::new(LIFT_TABLE_N)`.
    lift_table: Vec<f32>,
}

impl Seafloor {
    pub(super) fn new(segments: &[BoundarySegment]) -> Self {
        let ridges: Vec<Ridge> = segments
            .iter()
            .filter(|s| -s.convergence_cm_yr > SLOWEST_RIDGE_CM_YR)
            .map(|s| {
                let along = sub(s.ends[1], s.ends[0]);
                // Each flank moves away at half the opening speed; 1 cm/yr is 10 km/Myr.
                let half_speed_km_myr = -s.convergence_cm_yr * 0.5 * 10.0;
                Ridge {
                    start: s.ends[0],
                    along,
                    inv_length2: 1.0 / dot(along, along).max(1.0e-18),
                    age2_per_rad2: (RADIUS_KM / half_speed_km_myr).powi(2),
                }
            })
            .collect();
        let mut seafloor = Self {
            ridges,
            lift_table: Vec::new(),
        };
        if seafloor.ridges.len() > TABLE_MIN_RIDGES {
            let mesh = SphereMesh::new(LIFT_TABLE_N);
            seafloor.lift_table = mesh
                .vertices
                .par_iter()
                .map(|&p| to_f32(lift_for_age_m(seafloor.age_myr(p))))
                .collect();
        }
        seafloor
    }

    /// Age of the sea floor (`Myr`).
    ///
    /// A smooth minimum over every ridge, so no point switches from one ridge to another.
    pub(super) fn age_myr(&self, p: Vec3) -> f64 {
        if self.ridges.is_empty() {
            return OLDEST_FLOOR_MYR;
        }
        let mut sum = OLDEST_FLOOR_MYR.powi(-8);
        for ridge in &self.ridges {
            let from_start = sub(p, ridge.start);
            let t = (dot(from_start, ridge.along) * ridge.inv_length2).clamp(0.0, 1.0);
            let offset = add_scaled(from_start, ridge.along, -t);
            let age2 = dot(offset, offset) * ridge.age2_per_rad2 + AXIS_AGE_MYR * AXIS_AGE_MYR;
            let inverse = 1.0 / age2;
            let squared = inverse * inverse;
            sum += squared * squared;
        }
        sum.powf(-0.125)
    }

    /// Height of the floor above old, cold sea floor (`m`).
    #[inline]
    pub(super) fn lift_m(&self, p: Vec3) -> f64 {
        if !self.lift_table.is_empty() {
            return sample_cube_bilinear(&self.lift_table, LIFT_TABLE_N, p);
        }
        lift_for_age_m(self.age_myr(p))
    }
}

/// Height (`m`) of floor of a given age above old sea floor.
fn lift_for_age_m(age_myr: f64) -> f64 {
    /// Age at which the young-floor law hands over to the old-floor law (`Myr`).
    const HANDOVER_MYR: f64 = 20.0;
    let young = |age: f64| OLD_FLOOR_DEPTH_M - RIDGE_DEPTH_M - 365.0 * age.sqrt();
    if age_myr < HANDOVER_MYR {
        young(age_myr)
    } else {
        // The published amplitude (2473 m) is rounded and would leave a 0.4 m step here.
        young(HANDOVER_MYR) * (-0.0278 * (age_myr - HANDOVER_MYR)).exp()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floor_sinks_steadily_with_age() {
        let mut previous = f64::INFINITY;
        for step in 1..1_800 {
            let lift = lift_for_age_m(f64::from(step) * 0.1);
            assert!(lift < previous, "floor rises at step {step}");
            previous = lift;
        }
        assert!(lift_for_age_m(0.0) > 3_000.0);
        assert!(lift_for_age_m(OLDEST_FLOOR_MYR) < 50.0);
    }

    #[test]
    fn faster_ridges_leave_wider_swells() {
        let ridge = |opening: f64| {
            Seafloor::new(&[BoundarySegment {
                ends: [[1.0, 0.0, 0.0], [0.999_95, 0.01, 0.0]],
                plates: [0, 1],
                convergence_cm_yr: -opening,
                shear_cm_yr: 0.0,
                normal: [0.0, 0.0, 1.0],
                place: 0,
            }])
        };
        let p = [0.98_f64.sqrt(), 0.0, 0.02_f64.sqrt()];
        assert!(ridge(10.0).lift_m(p) > ridge(2.0).lift_m(p) + 200.0);
    }
}
