//! Present-day plates: which plate each point belongs to, and how plates move.

use rayon::prelude::*;

use crate::math::smoothstep;

use super::crust::{AssembledCrust, OutlineWarp};
use super::drift::MovedFragment;
use super::layout::{Fragment, OceanCap, Plate, PlateLayout, fragment_center};
use super::params::TectonicParams;
use super::random::{Rng, streams};
use super::sphere::{
    RADIUS_KM, Rotation, SphereMesh, Vec3, add_scaled, angle, cross, cube_cell, dot, km_to_rad,
    norm, tangent_towards,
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

/// How much the crust beside a cut retreats per distance the parts have moved from each other. Rifts
/// stretch and thin the land between them before a sea opens (the Red Sea, the Basin and Range).
const CUT_RETREAT: f64 = 2.0;

/// Fragment geometry with a bounding cap that lets far-away fragments be skipped exactly.
#[derive(Debug, Clone)]
struct PlacedFragment {
    rotation: Rotation,
    plate: Option<usize>,
    /// Fragment that holds its blocks.
    whole: usize,
    cuts: Vec<Cut>,
    middle: Vec3,
    cap_center: Vec3,
    cap_radius_rad: f64,
}

/// Edge along which a continent was split.
#[derive(Debug, Clone)]
struct Cut {
    /// Unit normal pointing into the fragment.
    normal: Vec3,
    /// Parts on the other side.
    across: Vec<PartAcross>,
}

#[derive(Debug, Clone)]
struct PartAcross {
    rotation: Rotation,
    /// Normals of its other cuts.
    other_cuts: Vec<Vec3>,
}

/// The continent closest to a point.
#[derive(Debug, Clone, Copy)]
struct NearestCrust {
    /// Distance to its outline (`rad`), negative inside.
    distance_rad: f64,
    plate: usize,
    middle: Vec3,
}

/// Signed distance (`rad`) of `q` from a cut, positive on the side its `normal` points to.
fn room_to_cut(normal: Vec3, q: Vec3) -> f64 {
    dot(normal, q).clamp(-1.0, 1.0).asin()
}

/// Distance (`rad`, negative inside) from `q` to a shape that `cuts` trim, given its distance to the
/// untrimmed shape. Outside, this is the distance to the nearest corner or edge, so the boundary
/// between two parts carries on along the cut where it leaves them.
fn trimmed_distance(distance: f64, cuts: impl Iterator<Item = Vec3>, q: Vec3) -> f64 {
    let mut trimmed = false;
    let mut nearest_edge = distance;
    let mut outside_sq = distance.max(0.0).powi(2);
    for normal in cuts {
        let beyond = -room_to_cut(normal, q);
        trimmed = true;
        nearest_edge = nearest_edge.max(beyond);
        outside_sq += beyond.max(0.0).powi(2);
    }
    if trimmed && outside_sq > 0.0 {
        outside_sq.sqrt()
    } else {
        nearest_edge
    }
}

fn cuts_of(fragments: &[Fragment], index: usize) -> Vec<Cut> {
    let whole = fragments[index].whole(index);
    let parts = fragments
        .iter()
        .filter(|f| !f.removed)
        .filter_map(|f| Some((f.rotation, f.part.as_ref()?)))
        .filter(|(_, part)| part.whole == whole);
    let own = fragments[index].part.iter().flat_map(|part| &part.cuts);
    own.map(|&normal| {
        // Both sides of a cut store the same normal, but for its sign.
        let is_same_cut = |other: &Vec3| norm(add_scaled(*other, normal, 1.0)) < 1.0e-9;
        let across = parts
            .clone()
            .filter(|(_, part)| part.cuts.iter().any(is_same_cut))
            .map(|(rotation, part)| PartAcross {
                rotation,
                other_cuts: part
                    .cuts
                    .iter()
                    .copied()
                    .filter(|n| !is_same_cut(n))
                    .collect(),
            })
            .collect();
        Cut { normal, across }
    })
    .collect()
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
    /// Plates of a finished layout.
    pub(super) fn of(layout: &PlateLayout) -> Self {
        let warp = OutlineWarp::of(&layout.params);
        let crust = AssembledCrust::new(layout.cratons.clone(), layout.rim_offset_rad, warp);
        Self::new(crust, &layout.fragments, layout.plates.clone())
    }

    fn new(crust: AssembledCrust, fragments: &[Fragment], plates: Vec<Plate>) -> Self {
        let placed: Vec<PlacedFragment> = fragments
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let whole = f.whole(i);
                let own = || crust.cratons.iter().filter(|c| c.fragment == whole);
                let center = fragment_center(&crust.cratons, whole);
                let reach = own()
                    .flat_map(|c| c.spine.map(|end| angle(center, end) + c.radius_rad))
                    .fold(0.0, f64::max);
                PlacedFragment {
                    rotation: f.rotation,
                    plate: f.plate,
                    whole,
                    cuts: cuts_of(fragments, i),
                    middle: f
                        .rotation
                        .apply(f.part.as_ref().map_or(center, |part| part.middle)),
                    cap_center: f.rotation.apply(center),
                    cap_radius_rad: if f.removed {
                        // Nothing lies within reach of a removed continent.
                        f64::NEG_INFINITY
                    } else {
                        reach + crust.rim_offset_rad.max(0.0) + COARSE_WARP_BOUND_RAD
                    },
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

    /// Distance (`rad`, negative inside) from the layout-scale outline of `fragment` to `q`, a warped
    /// point in the assembled frame.
    pub(super) fn fragment_distance(&self, fragment: usize, q: Vec3) -> f64 {
        let f = &self.fragments[fragment];
        let distance = -self.crust.margin(f.whole, q);
        trimmed_distance(distance, f.cuts.iter().map(|cut| cut.normal), q)
    }

    /// Distance (`rad`) that crust at `refined` keeps from the cuts of `fragment`; infinite without
    /// cuts. `q` is the same point before warping and `p` where it lies today.
    ///
    /// Right after a split the edge has its full thickness, as if it lay `reach_rad` inland, so the
    /// land stays whole. As the parts move away from each other, crust stretches across the opening
    /// and thins until a sea takes its place.
    pub(super) fn room_to_cuts(
        &self,
        fragment: usize,
        [p, q, refined]: [Vec3; 3],
        reach_rad: f64,
    ) -> f64 {
        let cuts = self.fragments[fragment].cuts.iter();
        cuts.map(|cut| {
            let opening = cut.across.iter().map(|part| {
                let others = part.other_cuts.iter().copied();
                let beyond = trimmed_distance(f64::NEG_INFINITY, others, refined);
                angle(part.rotation.apply(q), p) + beyond.max(0.0)
            });
            let opening = opening.fold(f64::INFINITY, f64::min);
            let room = room_to_cut(cut.normal, refined);
            if opening.is_infinite() {
                // The other side is gone, and open sea lies there.
                return room;
            }
            let retreating = room + (reach_rad - CUT_RETREAT * opening).max(0.0);
            // Crust past the cut only bridges the opening; it must not cover the land across it.
            let opening = opening.max(1.0e-9);
            retreating.min((room + 2.0 * opening) * reach_rad / opening)
        })
        .fold(f64::INFINITY, f64::min)
    }

    /// Nearest continent; `None` in a world without any.
    fn nearest_crust(&self, p: Vec3) -> Option<NearestCrust> {
        let mut best = None;
        let mut nearest_rad = f64::INFINITY;
        for (i, f) in self.fragments.iter().enumerate() {
            let Some(plate) = f.plate else { continue };
            if self.fragment_gap(i, p) >= nearest_rad {
                continue;
            }
            let q = self.crust.warp.coarse(f.rotation.apply_inverse(p));
            let distance = self.fragment_distance(i, q);
            if distance < nearest_rad {
                nearest_rad = distance;
                best = Some(NearestCrust {
                    distance_rad: distance,
                    plate,
                    middle: f.middle,
                });
            }
        }
        best
    }

    /// Plate at `p`.
    pub(super) fn plate_at(&self, p: Vec3) -> usize {
        let q = self.crust.warp.coarse(p);
        let ocean = ocean_caps(&self.plates)
            .map(|(plate, cap)| (cap.distance(q), plate))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some(continent) = self.nearest_crust(p) else {
            return ocean.map_or(0, |(_, plate)| plate);
        };
        let trench_rad = || {
            let velocity = velocity_cm_yr(self.plates[continent.plate].angular_velocity, p);
            trench_offset_rad(continent.middle, velocity, p)
        };
        match ocean {
            Some((d, plate)) if d.max(trench_rad()) < continent.distance_rad => plate,
            _ => continent.plate,
        }
    }

    /// Distance (`rad`) from `p` to whatever limits the ocean floor there: coasts, and the edges of
    /// patches that do not reach around the globe.
    pub(super) fn open_water_rad(&self, p: Vec3) -> f64 {
        let q = self.crust.warp.coarse(p);
        let coast_rad = self
            .nearest_crust(p)
            .map_or(f64::INFINITY, |crust| crust.distance_rad);
        ocean_caps(&self.plates)
            .map(|(_, cap)| {
                if cap.reaches_around_globe() {
                    let cuts = cap.cuts.iter().map(|&normal| room_to_cut(normal, q).abs());
                    cuts.fold(f64::INFINITY, f64::min)
                } else {
                    cap.distance(q)
                }
            })
            .fold(coast_rad, f64::min)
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
                // Crust may reach past a cut, so cuts do not narrow the search.
                if crust.margin(f.whole, q) >= FRAGMENT_BIN_MARGIN_RAD {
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

impl OceanCap {
    /// Reach of a patch that has no edge of its own but for its cuts (`rad`).
    pub(super) const AROUND_GLOBE_RAD: f64 = std::f64::consts::PI;

    /// Whether the patch covers the globe but for its cuts. Such a patch lies beneath all others and
    /// fills what they leave.
    pub(super) fn reaches_around_globe(&self) -> bool {
        self.radius_rad >= Self::AROUND_GLOBE_RAD
    }

    /// Distance (`rad`, negative inside) from the edge of the patch to the warped point `q`.
    pub(super) fn distance(&self, q: Vec3) -> f64 {
        let distance = if self.reaches_around_globe() {
            // Inside everywhere, but less so than any other patch.
            -f64::MIN_POSITIVE
        } else {
            angle(q, self.center) - self.radius_rad
        };
        trimmed_distance(distance, self.cuts.iter().copied(), q)
    }
}

/// Every patch of ocean floor with the plate it belongs to.
fn ocean_caps(plates: &[Plate]) -> impl Iterator<Item = (usize, &OceanCap)> {
    let numbered = plates.iter().enumerate();
    numbered.flat_map(|(i, plate)| plate.ocean_caps.iter().map(move |cap| (i, cap)))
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
            part: None,
            removed: false,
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
                ocean_caps: Vec::new(),
            }
        })
        .collect();

    let mut map = PlateMap::new(crust.clone(), &fragments, plates);
    let to_crust: Vec<f64> = mesh
        .par_iter()
        .map(|&(p, _)| {
            let nearest = map.nearest_crust(p);
            nearest.map_or(f64::INFINITY, |crust| crust.distance_rad)
        })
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
            ocean_caps: vec![OceanCap {
                center,
                radius_rad: radius,
                handle: crust.warp.uncoarse(center),
                cuts: Vec::new(),
            }],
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
            .map(|(_, cap)| 0.6 * angle(p, cap.center))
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
