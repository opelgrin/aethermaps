//! Present-day plates: which plate each point belongs to, and how plates move.

use super::crust::{OutlineWarp, fragment_margin};
use super::drift::MovedFragment;
use super::layout::{Craton, Fragment, Plate, PlateLayout};
use super::params::TectonicParams;
use super::random::Rng;
use super::sphere::{
    RADIUS_KM, Rotation, Vec3, angle, cross, dot, km_to_rad, tangent_towards, unit,
};
use crate::math::smoothstep;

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

/// Fragment geometry with a bounding cap that lets far-away fragments be skipped exactly.
#[derive(Debug, Clone, Copy)]
struct PlacedFragment {
    rotation: Rotation,
    plate: Option<usize>,
    cap_center: Vec3,
    cap_radius_rad: f64,
    /// Rotation vector of its plate (`rad/Myr`).
    angular_velocity: Vec3,
}

/// Assigns every point on the sphere to a plate.
///
/// A continent's plate reaches halfway to the next continent, so new ridges follow the coasts they
/// opened between. Ocean plates fill wide basins and may press right up against a coast.
#[derive(Debug, Clone)]
pub(super) struct PlateMap {
    cratons: Vec<Craton>,
    rim: f64,
    warp: OutlineWarp,
    fragments: Vec<PlacedFragment>,
    /// `(plate, center, radius)` of every ocean plate.
    ocean: Vec<(usize, Vec3, f64)>,
}

impl PlateMap {
    pub(super) fn new(layout: &PlateLayout, warp: OutlineWarp) -> Self {
        let mut map = Self::with_fragments(
            &layout.cratons,
            layout.rim_offset_rad,
            warp,
            &layout.fragments,
        );
        for fragment in &mut map.fragments {
            if let Some(plate) = fragment.plate {
                fragment.angular_velocity = layout.plates[plate].angular_velocity;
            }
        }
        for (plate, p) in layout.plates.iter().enumerate() {
            if let Some((center, radius)) = p.ocean_cap {
                map.ocean.push((plate, center, radius));
            }
        }
        map
    }

    fn with_fragments(
        cratons: &[Craton],
        rim: f64,
        warp: OutlineWarp,
        fragments: &[Fragment],
    ) -> Self {
        let placed = fragments
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let own = || cratons.iter().filter(|c| c.fragment == i);
                let center = unit(own().fold([0.0; 3], |acc, c| {
                    super::sphere::add_scaled(acc, c.center(), c.radius_rad)
                }));
                let reach = own()
                    .flat_map(|c| c.spine.map(|end| angle(center, end) + c.radius_rad))
                    .fold(0.0, f64::max);
                PlacedFragment {
                    rotation: f.rotation,
                    plate: f.plate,
                    cap_center: f.rotation.apply(center),
                    cap_radius_rad: reach + rim + COARSE_WARP_BOUND_RAD,
                    angular_velocity: [0.0; 3],
                }
            })
            .collect();
        Self {
            cratons: cratons.to_vec(),
            rim,
            warp,
            fragments: placed,
            ocean: Vec::new(),
        }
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
            let q = self.warp.coarse(f.rotation.apply_inverse(p));
            let distance = -fragment_margin(&self.cratons, self.rim, i, q);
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
        let q = self.warp.coarse(p);
        let ocean = self
            .ocean
            .iter()
            .map(|&(plate, center, radius)| (angle(q, center) - radius, plate))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        match ocean {
            Some((d, plate)) if d.max(trench_offset_rad(continent, p)) < crust_distance => plate,
            _ => continent.plate.unwrap_or(0),
        }
    }
}

/// Distance (`rad`) from a continent's crust to a trench at `p`.
fn trench_offset_rad(continent: &PlacedFragment, p: Vec3) -> f64 {
    let outward = tangent_towards(p, continent.cap_center).map(|c| -c);
    let advance = dot(velocity_cm_yr(continent.angular_velocity, p), outward);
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
const fn cm_per_yr_to_rad_per_myr(speed: f64) -> f64 {
    speed * 10.0 / RADIUS_KM
}

/// Creates one plate per continent and fills the widest oceans with plates of their own.
pub(super) fn lay_out_plates(
    moved: &[MovedFragment],
    cratons: &[Craton],
    rim: f64,
    warp: &OutlineWarp,
    mesh: &[(Vec3, f64)],
    params: &TectonicParams,
) -> (Vec<Plate>, Vec<Fragment>) {
    let mut rng = Rng::new(params.layout_seed, 5);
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
    let mut plates: Vec<Plate> = moved[..continents]
        .iter()
        .map(|m| {
            let speed = rng.range(1.5, 3.5) * if m.colliding { 1.5 } else { 1.0 };
            let spin = cm_per_yr_to_rad_per_myr(rng.range(-1.0, 1.0));
            let rate = cm_per_yr_to_rad_per_myr(speed * vigour);
            Plate {
                angular_velocity: [0, 1, 2].map(|c| m.axis[c] * rate + m.center[c] * spin),
                ocean_cap: None,
            }
        })
        .collect();

    let mut map = PlateMap::with_fragments(cratons, rim, *warp, &fragments);
    let to_crust: Vec<f64> = mesh.iter().map(|&(p, _)| map.nearest_crust(p).0).collect();
    for _ in 0..params.ocean_plate_count {
        let Some((center, open_water)) = widest_ocean(mesh, &to_crust, &map.ocean, &mut rng) else {
            break;
        };
        let radius = open_water * rng.range(1.0, 1.4);
        // Old ocean floor sinks beneath a nearby continent and drags its plate that way.
        let pull = nearest_coast(mesh, &to_crust, center);
        let heading = Rotation::about(center, rng.range(-1.0, 1.0));
        let dir = heading.apply(tangent_towards(center, pull));
        let rate = cm_per_yr_to_rad_per_myr(rng.range(4.0, 8.0) * vigour);
        map.ocean.push((plates.len(), center, radius));
        plates.push(Plate {
            angular_velocity: cross(center, dir).map(|c| c * rate),
            ocean_cap: Some((center, radius)),
        });
    }
    (plates, fragments)
}

/// Finds the point farthest from continents and existing ocean plates.
fn widest_ocean(
    mesh: &[(Vec3, f64)],
    to_crust: &[f64],
    ocean: &[(usize, Vec3, f64)],
    rng: &mut Rng,
) -> Option<(Vec3, f64)> {
    let mut best = (0.0, None);
    for (&(p, _), &coast) in mesh.iter().zip(to_crust) {
        let clearance = ocean
            .iter()
            .map(|&(_, c, _)| 0.6 * angle(p, c))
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
