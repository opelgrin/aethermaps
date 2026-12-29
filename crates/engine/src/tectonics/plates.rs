//! Present-day plates: which plate each point belongs to, and how plates move.

use rayon::prelude::*;

use crate::math::smoothstep;

use super::crust::AssembledCrust;
use super::drift::MovedFragment;
use super::layout::{Fragment, OceanCap, Plate, fragment_center};
use super::params::TectonicParams;
use super::random::{Rng, streams};
use super::sphere::{
    RADIUS_KM, Rotation, SphereMesh, Vec3, angle, cross, cube_cell, dot, km_to_rad, tangent_towards,
};

/// Closest an ocean plate comes to a continent: where the trench sits off a coast that is pushed
/// against it.
const TRENCH_OFFSET_RAD: f64 = km_to_rad(80.0);
/// Extra distance to the trench where the continent draws back. The heavy sinking plate then pulls
/// the trench out to sea, and a new basin opens behind an island arc (Japan, the Marianas).
const BACK_ARC_RAD: f64 = km_to_rad(750.0);
/// Ocean plates with less open water than this around their center are not created.
const MIN_OCEAN_PLATE_RAD: f64 = km_to_rad(700.0);
/// Upper bound on how far the layout-scale outline warp moves a point (`rad`).
const COARSE_WARP_BOUND_RAD: f64 = 0.65;
/// Quads per cube face for the conservative fragment-presence bitmask (~2.8° cells).
const FRAGMENT_INDEX_N: usize = 32;
/// Conservative margin (`rad`) below zero at which a fragment is included in a coarse bin.
/// Covers `FINE_WARP_BOUND_RAD` (0.10) plus worst-case coarse-warp variation across one quad (~0.036 rad).
const FRAGMENT_BIN_MARGIN_RAD: f64 = -0.40;

/// Fragment geometry with a bounding cap that lets far-away fragments be skipped exactly.
#[derive(Debug, Clone, Copy)]
struct PlacedFragment {
    rotation: Rotation,
    plate: Option<usize>,
    cap_center: Vec3,
    cap_radius_rad: f64,
}

/// Assigns every point on the sphere to a plate.
///
/// A continent's plate reaches halfway to the next continent, so new ridges follow the coasts they
/// opened between. Ocean plates fill wide basins and may press right up against a coast.
#[derive(Debug, Clone)]
pub(super) struct PlateMap {
    crust: AssembledCrust,
    fragments: Vec<PlacedFragment>,
    /// Bitmask of fragments that can reach each cubed-sphere bin (`FRAGMENT_INDEX_N`); empty when
    /// there are more than 64 fragments.
    fragment_bins: Vec<u64>,
    pub(super) plates: Vec<Plate>,
}

impl PlateMap {
    pub(super) fn new(crust: AssembledCrust, fragments: &[Fragment], plates: Vec<Plate>) -> Self {
        let placed: Vec<PlacedFragment> = fragments
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let own = || crust.cratons.iter().filter(|c| c.fragment == i);
                let center = fragment_center(&crust.cratons, i);
                let reach = own()
                    .flat_map(|c| c.spine.map(|end| angle(center, end) + c.radius_rad))
                    .fold(0.0, f64::max);
                PlacedFragment {
                    rotation: f.rotation,
                    plate: f.plate,
                    cap_center: f.rotation.apply(center),
                    cap_radius_rad: reach + crust.rim_offset_rad + COARSE_WARP_BOUND_RAD,
                }
            })
            .collect();
        let fragment_bins = build_fragment_bins(&crust, &placed);
        Self {
            crust,
            fragments: placed,
            fragment_bins,
            plates,
        }
    }

    /// Bitmask of fragments that might have continental crust near `p`, or `None` if unindexed.
    #[inline]
    pub(super) fn candidate_fragments(&self, p: Vec3) -> Option<u64> {
        (!self.fragment_bins.is_empty()).then(|| self.fragment_bins[cube_cell(FRAGMENT_INDEX_N, p)])
    }

    /// Crust the continents broke from.
    pub(super) const fn crust(&self) -> &AssembledCrust {
        &self.crust
    }

    /// Lower bound on the distance from `p` to a fragment's crust.
    pub(super) fn fragment_gap(&self, fragment: usize, p: Vec3) -> f64 {
        let f = &self.fragments[fragment];
        angle(p, f.cap_center) - f.cap_radius_rad
    }

    /// Nearest continent as `(signed distance in rad, fragment)`; negative distances are inside.
    fn nearest_crust(&self, p: Vec3) -> (f64, usize) {
        let mut best = (f64::INFINITY, 0);
        for (i, f) in self.fragments.iter().enumerate() {
            if f.plate.is_none() || self.fragment_gap(i, p) >= best.0 {
                continue;
            }
            let q = self.crust.warp.coarse(f.rotation.apply_inverse(p));
            let distance = -self.crust.margin(i, q);
            if distance < best.0 {
                best = (distance, i);
            }
        }
        best
    }

    /// Plate at `p`.
    pub(super) fn plate_at(&self, p: Vec3) -> usize {
        let (crust_distance, nearest) = self.nearest_crust(p);
        let continent = &self.fragments[nearest];
        let own_plate = continent.plate.unwrap_or(0);
        let q = self.crust.warp.coarse(p);
        let ocean = ocean_caps(&self.plates)
            .map(|(plate, center, radius)| (angle(q, center) - radius, plate))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let trench_rad = || {
            let velocity = velocity_cm_yr(self.plates[own_plate].angular_velocity, p);
            trench_offset_rad(continent.cap_center, velocity, p)
        };
        match ocean {
            Some((d, plate)) if d.max(trench_rad()) < crust_distance => plate,
            _ => own_plate,
        }
    }
}

/// Builds a conservative per-quad bitmask of fragments whose coarse-warped crust can approach
/// each quad of `SphereMesh::new(FRAGMENT_INDEX_N)`.
fn build_fragment_bins(crust: &AssembledCrust, placed: &[PlacedFragment]) -> Vec<u64> {
    if placed.len() > u64::BITS as usize {
        return Vec::new();
    }
    let mesh = SphereMesh::new(FRAGMENT_INDEX_N);
    let vertex_masks: Vec<u64> = mesh
        .vertices
        .par_iter()
        .map(|&v| {
            let mut mask = 0_u64;
            for (i, f) in placed.iter().enumerate() {
                if angle(v, f.cap_center) - f.cap_radius_rad > -FRAGMENT_BIN_MARGIN_RAD {
                    continue;
                }
                let q = crust.warp.coarse(f.rotation.apply_inverse(v));
                if crust.margin(i, q) >= FRAGMENT_BIN_MARGIN_RAD {
                    mask |= 1_u64 << i;
                }
            }
            mask
        })
        .collect();
    let (n, row) = (FRAGMENT_INDEX_N, FRAGMENT_INDEX_N + 1);
    (0..6 * n * n)
        .map(|quad| {
            let (face, cell) = (quad / (n * n), quad % (n * n));
            let a = face * row * row + (cell / n) * row + cell % n;
            vertex_masks[a]
                | vertex_masks[a + 1]
                | vertex_masks[a + row]
                | vertex_masks[a + row + 1]
        })
        .collect()
}

/// `(plate, center, radius in rad)` of every plate that carries no continent.
fn ocean_caps(plates: &[Plate]) -> impl Iterator<Item = (usize, Vec3, f64)> + '_ {
    plates.iter().enumerate().filter_map(|(i, plate)| {
        let cap = plate.ocean_cap?;
        Some((i, cap.center, cap.radius_rad))
    })
}

/// Distance (`rad`) from the crust of a continent, which moves with `velocity_cm_yr`, to a trench
/// at `p`.
fn trench_offset_rad(continent_center: Vec3, velocity_cm_yr: Vec3, p: Vec3) -> f64 {
    let outward = tangent_towards(p, continent_center).map(|c| -c);
    let advance = dot(velocity_cm_yr, outward);
    TRENCH_OFFSET_RAD + BACK_ARC_RAD * (1.0 - trench_squeeze(advance))
}

/// Velocity (`cm/yr`) over the mantle of a plate at `p`.
pub(super) fn velocity_cm_yr(angular_velocity: Vec3, p: Vec3) -> Vec3 {
    cross(angular_velocity, p).map(|c| c * RADIUS_KM / 10.0)
}

/// How strongly a plate is squeezed at a trench it approaches at `advance_cm_yr` (`0.0..=1.0`).
///
/// Trenches move little over the mantle, so the overriding plate's own motion decides whether its
/// edge is shortened into mountains or stretched (Heuret & Lallemand 2005). The closing speed only
/// tells how fast the other plate sinks.
pub(super) fn trench_squeeze(advance_cm_yr: f64) -> f64 {
    smoothstep(-0.5, 2.5, advance_cm_yr)
}

/// Converts a plate speed (`cm/yr`) to an angular rate (`rad/Myr`).
pub(super) const fn cm_per_yr_to_rad_per_myr(speed: f64) -> f64 {
    speed * 10.0 / RADIUS_KM
}

/// Smallest identifier that no plate uses.
pub(super) fn free_plate_id(plates: &[Plate]) -> u8 {
    (0..u8::MAX)
        .find(|&id| plates.iter().all(|p| p.id != id))
        .unwrap_or(u8::MAX)
}

/// Creates one plate per continent and fills the widest oceans with plates of their own.
pub(super) fn lay_out_plates(
    moved: &[MovedFragment],
    crust: &AssembledCrust,
    mesh: &[(Vec3, f64)],
    params: &TectonicParams,
) -> (Vec<Plate>, Vec<Fragment>) {
    let mut rng = Rng::new(params.layout_seed, streams::LAY_OUT_PLATES);
    let continents = params.continent_count as usize;
    let vigour = 0.4 + 1.2 * f64::from(params.tectonic_activity);

    let fragments: Vec<Fragment> = moved
        .iter()
        .enumerate()
        .map(|(i, m)| Fragment {
            rotation: m.rotation,
            plate: (i < continents).then_some(i),
        })
        .collect();
    let plates: Vec<Plate> = (0_u8..)
        .zip(&moved[..continents])
        .map(|(id, m)| {
            let speed = rng.range(1.5, 3.5) * if m.colliding { 1.5 } else { 1.0 };
            let spin = cm_per_yr_to_rad_per_myr(rng.range(-1.0, 1.0));
            let rate = cm_per_yr_to_rad_per_myr(speed * vigour);
            Plate {
                id,
                angular_velocity: [0, 1, 2].map(|c| m.axis[c] * rate + m.center[c] * spin),
                ocean_cap: None,
            }
        })
        .collect();

    let mut map = PlateMap::new(crust.clone(), &fragments, plates);
    let to_crust: Vec<f64> = mesh
        .par_iter()
        .map(|&(p, _)| map.nearest_crust(p).0)
        .collect();
    for _ in 0..params.ocean_plate_count {
        let Some((center, open_water)) = widest_ocean(mesh, &to_crust, &map.plates, &mut rng)
        else {
            break;
        };
        let radius = open_water * rng.range(1.0, 1.4);
        // Old ocean floor sinks beneath a nearby continent and drags its plate that way.
        let pull = nearest_coast(mesh, &to_crust, center);
        let heading = Rotation::about(center, rng.range(-1.0, 1.0));
        let dir = heading.apply(tangent_towards(center, pull));
        let rate = cm_per_yr_to_rad_per_myr(rng.range(4.0, 8.0) * vigour);
        let id = free_plate_id(&map.plates);
        map.plates.push(Plate {
            id,
            angular_velocity: cross(center, dir).map(|c| c * rate),
            ocean_cap: Some(OceanCap {
                center,
                radius_rad: radius,
                handle: crust.warp.uncoarse(center),
            }),
        });
    }
    (map.plates, fragments)
}

/// Finds the point farthest from continents and existing ocean plates.
fn widest_ocean(
    mesh: &[(Vec3, f64)],
    to_crust: &[f64],
    plates: &[Plate],
    rng: &mut Rng,
) -> Option<(Vec3, f64)> {
    let mut best = (0.0, None);
    for (&(p, _), &coast) in mesh.iter().zip(to_crust) {
        let clearance = ocean_caps(plates)
            .map(|(_, c, _)| 0.6 * angle(p, c))
            .fold(coast, f64::min);
        let score = clearance * rng.range(0.8, 1.0);
        if coast > MIN_OCEAN_PLATE_RAD && score > best.0 {
            best = (score, Some((p, clearance)));
        }
    }
    best.1
}

fn nearest_coast(mesh: &[(Vec3, f64)], to_crust: &[f64], from: Vec3) -> Vec3 {
    mesh.iter()
        .zip(to_crust)
        .filter(|&(_, &d)| d < 0.0)
        .map(|(&(p, _), _)| p)
        .min_by(|&a, &b| angle(from, a).total_cmp(&angle(from, b)))
        .unwrap_or([0.0, 0.0, 1.0])
}
