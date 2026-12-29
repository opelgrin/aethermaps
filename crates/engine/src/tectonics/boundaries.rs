//! Plate boundaries traced on the sphere, and the crust they build.
//!
//! Every boundary effect is a sum of smooth, compact bumps along the whole boundary network.
//! No point ever picks a single nearest boundary, so triple junctions leave no seams.

use rayon::prelude::*;

use crate::math::{smoothstep, softplus_pos};
use crate::noise::SphericalNoise;

use super::layout::{Hotspot, Plate, PlateLayout};
use super::plates::{PlateMap, trench_squeeze, velocity_cm_yr};
use super::random::{Fractal, NO_BAND_LIMIT_RAD, Rng, salts, streams};
use super::seafloor::Seafloor;
use super::sphere::{
    RADIUS_KM, Rotation, SphereMesh, Vec3, angle, cross, cube_cell, dot, km_to_rad, midpoint, norm,
    sub, unit, walk,
};

/// Quads per cube face for tracing boundaries (about 80 km).
const TRACE_MESH_N: usize = 128;
/// Most pieces of boundary in one triangle of that mesh.
const MAX_PIECES: u32 = 3;
/// Quads per cube face of the lookup index (about 3.7°).
const INDEX_MESH_N: usize = 24;
/// Convergence speed (`cm/yr`) at which a boundary builds its reference amount of crust.
const REFERENCE_RATE_CM_YR: f64 = 5.0;
/// Speed scale (`cm/yr`) over which weak convergence fades in smoothly.
const RATE_SOFTNESS_CM_YR: f64 = 0.6;

/// Speed (`cm/yr`) below which a boundary counts as neither opening nor closing.
const QUIET_CM_YR: f64 = 1.0;

/// How the plates on either side of a boundary move, for display only: the terrain follows the
/// speeds themselves, without a switch between kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BoundaryKind {
    /// Plates separate and new sea floor or a rift forms.
    Spreading = 1,
    /// Plates close in on each other.
    Closing = 2,
    /// Plates slide past each other or barely move.
    Sliding = 3,
}

impl BoundaryKind {
    /// All kinds in discriminant order.
    pub const ALL: [Self; 3] = [Self::Spreading, Self::Closing, Self::Sliding];

    /// Human-readable name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Spreading => "Spreading",
            Self::Closing => "Closing",
            Self::Sliding => "Sliding or slow",
        }
    }
}

/// What a boundary builds, for explaining it to the user. Like [`BoundaryKind`] this only labels
/// the outcome; the terrain follows the underlying amounts without switching between settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BoundarySetting {
    /// Sea floor spreads apart.
    MidOceanRidge = 0,
    /// Plates part where both carry continental crust.
    ContinentalRift = 1,
    /// Two continents press together.
    Collision = 2,
    /// Sea floor sinks below a continent that pushes against it.
    CoastalRange = 3,
    /// Sea floor sinks below a continent that draws back.
    StretchedCoast = 4,
    /// Sea floor sinks below other sea floor.
    IslandArc = 5,
    /// The lower plate carries a continent, which cannot sink.
    Blocked = 6,
    /// Plates slide past each other.
    SlidingFault = 7,
    /// Plates barely move against each other.
    Quiet = 8,
}

impl BoundarySetting {
    /// All settings in discriminant order.
    pub const ALL: [Self; 9] = [
        Self::MidOceanRidge,
        Self::ContinentalRift,
        Self::Collision,
        Self::CoastalRange,
        Self::StretchedCoast,
        Self::IslandArc,
        Self::Blocked,
        Self::SlidingFault,
        Self::Quiet,
    ];

    fn new(segment: &BoundarySegment, site: &Site<'_>) -> Self {
        /// Share of continental crust, or of full squeezing, that decides the label.
        const HALF: f64 = 0.5;
        let continental = [site.under, site.over].map(|share| share >= HALF);
        match (segment.kind(), continental) {
            (BoundaryKind::Spreading, [true, true]) => Self::ContinentalRift,
            (BoundaryKind::Spreading, _) => Self::MidOceanRidge,
            (BoundaryKind::Sliding, _) if segment.shear_cm_yr > QUIET_CM_YR => Self::SlidingFault,
            (BoundaryKind::Sliding, _) => Self::Quiet,
            (BoundaryKind::Closing, [true, true]) => Self::Collision,
            (BoundaryKind::Closing, [true, false]) => Self::Blocked,
            (BoundaryKind::Closing, [false, false]) => Self::IslandArc,
            (BoundaryKind::Closing, [false, true]) if site.trench.squeeze >= HALF => {
                Self::CoastalRange
            }
            (BoundaryKind::Closing, [false, true]) => Self::StretchedCoast,
        }
    }

    /// Kind of motion found at such a boundary.
    #[must_use]
    pub const fn kind(self) -> BoundaryKind {
        match self {
            Self::MidOceanRidge | Self::ContinentalRift => BoundaryKind::Spreading,
            Self::Collision
            | Self::CoastalRange
            | Self::StretchedCoast
            | Self::IslandArc
            | Self::Blocked => BoundaryKind::Closing,
            Self::SlidingFault | Self::Quiet => BoundaryKind::Sliding,
        }
    }

    /// Whether one plate sinks beneath the other.
    #[must_use]
    pub const fn sinks(self) -> bool {
        matches!(
            self,
            Self::CoastalRange | Self::StretchedCoast | Self::IslandArc
        )
    }

    /// Human-readable name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::MidOceanRidge => "Mid-ocean ridge",
            Self::ContinentalRift => "Continental rift",
            Self::Collision => "Continental collision",
            Self::CoastalRange => "Coastal range",
            Self::StretchedCoast => "Stretched coast",
            Self::IslandArc => "Island arc",
            Self::Blocked => "Blocked boundary",
            Self::SlidingFault => "Sliding fault",
            Self::Quiet => "Quiet boundary",
        }
    }

    /// One plain sentence on what the boundary does to the terrain.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::MidOceanRidge => {
                "New ocean floor forms here, leaving a broad ridge deep under water."
            }
            Self::ContinentalRift => {
                "The plates part inside a continent. The land stays as it is until you move the continents apart."
            }
            Self::Collision => {
                "Two continents press together, raising high mountains with a plateau behind them."
            }
            Self::CoastalRange => {
                "The ocean floor sinks beneath a continent that pushes against it, raising a high range along the coast."
            }
            Self::StretchedCoast => {
                "The ocean floor sinks here, but the continent above draws back, so its coast grows only low volcanic hills."
            }
            Self::IslandArc => {
                "Ocean floor sinks beneath other ocean floor, leaving a trench and a chain of volcanic islands."
            }
            Self::Blocked => {
                "The plate that should sink carries a continent, which is too light to go down, so little rises here."
            }
            Self::SlidingFault => {
                "The plates slide past each other, leaving faults and broken ridges but no large mountains."
            }
            Self::Quiet => "The plates barely move against each other, so little happens here.",
        }
    }
}

/// What one boundary segment builds and which of its plates lies on top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundaryRole {
    /// What the boundary builds.
    pub setting: BoundarySetting,
    /// Index of the plate that sinks where the plates close.
    pub lower: usize,
    /// Index of the plate that rides over it.
    pub upper: usize,
}

/// Short piece of plate boundary.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundarySegment {
    /// End points (unit vectors).
    pub ends: [[f64; 3]; 2],
    /// Plates on either side.
    pub plates: [usize; 2],
    /// Closing speed (`cm/yr`); negative where the plates separate.
    pub convergence_cm_yr: f64,
    /// Sliding speed along the boundary (`cm/yr`, unsigned).
    pub shear_cm_yr: f64,
    /// Unit normal pointing from the first plate into the second.
    pub(super) normal: [f64; 3],
    /// Number of the piece's place on the tracing mesh. Unlike its position in the list of segments,
    /// this stays the same when boundaries elsewhere change.
    pub(super) place: u32,
}

impl BoundarySegment {
    /// How the plates on either side move.
    #[must_use]
    pub fn kind(&self) -> BoundaryKind {
        if self.convergence_cm_yr > QUIET_CM_YR {
            BoundaryKind::Closing
        } else if self.convergence_cm_yr < -QUIET_CM_YR {
            BoundaryKind::Spreading
        } else {
            BoundaryKind::Sliding
        }
    }

    /// Unit vectors along the segment, at most `spacing_rad` apart and including both ends.
    pub(super) fn points(&self, spacing_rad: f64) -> impl Iterator<Item = Vec3> + '_ {
        let steps = (self.length_rad() / spacing_rad).ceil().max(1.0);
        let [a, b] = self.ends;
        std::iter::successors(Some(0.0), move |&i| (i < steps).then_some(i + 1.0)).map(move |i| {
            let t = i / steps;
            unit([0, 1, 2].map(|k| a[k] * (1.0 - t) + b[k] * t))
        })
    }

    fn middle(&self) -> Vec3 {
        midpoint(self.ends[0], self.ends[1])
    }

    fn length_rad(&self) -> f64 {
        angle(self.ends[0], self.ends[1])
    }
}

/// Traces every plate boundary at sub-cell accuracy.
pub(super) fn trace_boundaries(map: &PlateMap) -> Vec<BoundarySegment> {
    let mesh = SphereMesh::new(TRACE_MESH_N);
    let ids: Vec<usize> = mesh.vertices.par_iter().map(|&p| map.plate_at(p)).collect();
    let mixed: Vec<(u32, [usize; 3])> = (0_u32..)
        .zip(mesh.triangles())
        .filter(|&(_, [a, b, c])| ids[a] != ids[b] || ids[b] != ids[c])
        .collect();
    mixed
        .par_iter()
        .flat_map_iter(|&(triangle, corners)| {
            let pieces = trace_triangle(map, &mesh.vertices, &ids, corners);
            (MAX_PIECES * triangle..)
                .zip(pieces)
                .map(|(place, piece)| BoundarySegment { place, ..piece })
        })
        .collect()
}

fn trace_triangle(
    map: &PlateMap,
    vertices: &[Vec3],
    ids: &[usize],
    [a, b, c]: [usize; 3],
) -> Vec<BoundarySegment> {
    let crossings: Vec<(Vec3, usize, usize)> = [(a, b), (b, c), (c, a)]
        .into_iter()
        .filter(|&(i, j)| ids[i] != ids[j])
        .map(|(i, j)| {
            let (mut lo, mut hi) = (vertices[i], vertices[j]);
            for _ in 0..10 {
                let mid = midpoint(lo, hi);
                if map.plate_at(mid) == ids[i] {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            (hi, i, j)
        })
        .collect();
    let segment = |from: Vec3, to: Vec3, i: usize, j: usize| {
        measure(from, to, [ids[i], ids[j]], vertices[j], &map.plates)
    };
    match crossings[..] {
        [(p, i, j), (q, _, _)] => vec![segment(p, q, i, j)],
        // Three plates meet inside the triangle: join each crossing to the junction.
        [(p, ..), (q, ..), (r, ..)] => {
            let hub = unit([0, 1, 2].map(|k| p[k] + q[k] + r[k]));
            crossings
                .iter()
                .map(|&(x, i, j)| segment(x, hub, i, j))
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Resolves the plates' relative motion across and along one boundary piece.
fn measure(
    from: Vec3,
    to: Vec3,
    sides: [usize; 2],
    inside_second: Vec3,
    plates: &[Plate],
) -> BoundarySegment {
    let middle = midpoint(from, to);
    let mut normal = unit(cross(middle, sub(to, from)));
    if dot(normal, sub(inside_second, middle)) < 0.0 {
        normal = normal.map(|c| -c);
    }
    let [first, second] = sides.map(|p| plates[p].angular_velocity);
    let relative = velocity_cm_yr(sub(second, first), middle);
    let along = cross(middle, normal);
    BoundarySegment {
        ends: [from, to],
        plates: sides,
        convergence_cm_yr: -dot(relative, normal),
        shear_cm_yr: dot(relative, along).abs(),
        normal,
        place: 0,
    }
}

/// What boundaries and hotspots contribute at a point.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Influence {
    /// Magmatic arc above a sinking plate.
    pub(super) arc: f64,
    /// Belt where two continents press together.
    pub(super) collision: f64,
    /// Broad thickening behind a collision.
    pub(super) plateau: f64,
    /// Crust bent down in front of a young range.
    pub(super) foreland: f64,
    /// Nearness to a coast above a sinking plate.
    pub(super) active_margin: f64,
    /// Sea floor bent down where a plate sinks.
    pub(super) trench: f64,
    /// Crust sheared along a boundary whose plates slide past each other.
    pub(super) fault: f64,
    /// Individual arc and hotspot volcanoes.
    pub(super) volcano: f64,
    /// Broad swell under a hotspot.
    pub(super) swell: f64,
}

#[derive(Debug, Clone, Copy)]
enum Effect {
    Arc,
    Collision,
    Plateau,
    Foreland,
    ActiveMargin,
    Trench,
    Fault,
    Volcano,
    Swell,
}

/// Smooth bump that vanishes at `reach_rad`.
#[derive(Debug, Clone, Copy)]
struct Bump {
    center: Vec3,
    reach_rad: f64,
    inv_reach2: f64,
    weight: f64,
    effect: Effect,
}

impl Bump {
    fn new(center: Vec3, reach_rad: f64, weight: f64, effect: Effect) -> Self {
        Self {
            center,
            reach_rad,
            inv_reach2: 1.0 / (reach_rad * reach_rad),
            weight,
            effect,
        }
    }
}

/// All bumps, indexed by position.
#[derive(Debug, Clone)]
pub(super) struct InfluenceField {
    bumps: Vec<Bump>,
    bins: Vec<Vec<u32>>,
    /// Whether any bump can reach a point within `FINE_WARP_BOUND_RAD` of each lookup bin.
    has_near: Vec<bool>,
    /// What each boundary segment builds, in the order of the segments.
    pub(super) roles: Vec<BoundaryRole>,
}

/// Geometry of one boundary effect across strike.
struct Profile {
    /// Distance from the boundary towards the overriding side (`km`).
    offset_km: f64,
    /// Distance at which the effect vanishes (`km`).
    reach_km: f64,
    effect: Effect,
}

const fn profile(offset_km: f64, reach_km: f64, effect: Effect) -> Profile {
    Profile {
        offset_km,
        reach_km,
        effect,
    }
}

const ACTIVE_MARGIN: Profile = profile(100.0, 700.0, Effect::ActiveMargin);
const TRENCH: Profile = profile(-60.0, 130.0, Effect::Trench);
const FAULT: Profile = profile(0.0, 110.0, Effect::Fault);
const COLLISION_PLATEAU: Profile = profile(520.0, 750.0, Effect::Plateau);

/// Crust as boundaries find it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Ground {
    /// How continental the crust is (`0.0..=1.0`).
    pub(super) continental: f64,
    /// How easily a range slides forward over it (`0.0..=1.0`).
    pub(super) softness: f64,
}

/// Range where two continents press together, and the lowland in front of it, with their amounts.
///
/// Crust scraped off the lower plate piles up like snow before a plough. Over weak sediment the
/// pile slides far and stays low; rigid crust grips it and keeps it narrow and steep (critical
/// wedges, Davis et al. 1983). Its inner edge stays in place and the same amount of crust is
/// spread over the whole belt. `softness` describes the crust ahead, `closing` the closing rate.
fn collision_belt(pressing: f64, closing: f64, softness: f64) -> [(Profile, f64); 2] {
    const CENTER_KM: f64 = 40.0;
    const REACH_KM: f64 = 420.0;
    const LOWLAND_CENTER_KM: f64 = -480.0;
    const LOWLAND_REACH_KM: f64 = 380.0;
    /// Growth in half-width over crust that grips fully, and over the softest crust (`km`).
    const RIGID_GROWTH_KM: f64 = -90.0;
    const SOFT_GROWTH_KM: f64 = 210.0;
    /// Share of the growth that does not depend on how fast the plates close.
    const STEADY_SHARE: f64 = 0.6;
    let growth_km = (RIGID_GROWTH_KM + (SOFT_GROWTH_KM - RIGID_GROWTH_KM) * softness)
        * (STEADY_SHARE + (1.0 - STEADY_SHARE) * closing);
    let reach_km = REACH_KM + growth_km;
    [
        (
            profile(CENTER_KM - growth_km, reach_km, Effect::Collision),
            pressing * (REACH_KM / reach_km),
        ),
        (
            profile(
                LOWLAND_CENTER_KM - 2.0 * growth_km,
                LOWLAND_REACH_KM,
                Effect::Foreland,
            ),
            pressing,
        ),
    ]
}

/// Shape of the arc above a sinking plate.
///
/// Young floor is warm and light. It slides in at a shallow angle and drags on the plate above, so
/// melting starts farther inland and shortening reaches deep into the continent (western North
/// America). Old floor sinks steeply below a narrow arc.
struct Subduction {
    /// Plate that sinks and plate that rides over it.
    plates: [usize; 2],
    /// Unit normal pointing onto the overriding plate.
    normal: Vec3,
    /// Distance from the trench to the volcanoes (`km`).
    arc_km: f64,
    /// Half-width of the arc (`km`).
    reach_km: f64,
    /// Shortening of the overriding plate (`0.0..=1.0`).
    squeeze: f64,
}

impl Subduction {
    fn new(s: &BoundarySegment, movers: &Movers<'_>, seed: u64, seafloor: &Seafloor) -> Self {
        const STEEP_ARC_KM: f64 = 200.0;
        const STEEP_REACH_KM: f64 = 220.0;
        /// Extra distance and half-width above the youngest, flattest slabs.
        const FLAT_KM: f64 = 280.0;
        let middle = s.middle();
        let second = second_overrides(s.plates, movers, seed);
        let normal = if second {
            s.normal
        } else {
            s.normal.map(|c| -c)
        };
        let [lower, upper] = [!second, second].map(|side| s.plates[usize::from(side)]);
        let overriding = &movers.plates[upper];
        let advance = -dot(velocity_cm_yr(overriding.angular_velocity, middle), normal);
        let sinking_age = seafloor.age_myr(walk(middle, normal, km_to_rad(-100.0)));
        let flat = 1.0 - smoothstep(15.0, 90.0, sinking_age);
        Self {
            plates: [lower, upper],
            normal,
            arc_km: STEEP_ARC_KM + FLAT_KM * flat,
            reach_km: STEEP_REACH_KM + FLAT_KM * flat,
            squeeze: trench_squeeze(advance),
        }
    }

    /// Effects of this trench with their amounts. `over` tells how continental the overriding
    /// crust is.
    fn effects(&self, sinking: f64, maturity: f64, over: f64) -> [(Profile, f64); 4] {
        /// Share of a continental range that magma alone builds, without shortening.
        const MAGMATIC_SHARE: f64 = 0.3;
        let shortened = MAGMATIC_SHARE + (1.0 - MAGMATIC_SHARE) * self.squeeze;
        let growth = over * shortened + (1.0 - over);
        let inland =
            |km: f64, reach_km: f64, effect: Effect| profile(self.arc_km + km, reach_km, effect);
        [
            (
                inland(0.0, self.reach_km, Effect::Arc),
                sinking * maturity * growth,
            ),
            (
                inland(self.reach_km + 210.0, 380.0, Effect::Foreland),
                sinking * over * self.squeeze,
            ),
            (ACTIVE_MARGIN, sinking),
            (TRENCH, sinking),
        ]
    }
}

impl InfluenceField {
    /// Collects the bumps of every boundary and hotspot. `ground` describes the crust at
    /// a point before boundaries act on it.
    pub(super) fn new(
        segments: &[BoundarySegment],
        layout: &PlateLayout,
        map: &PlateMap,
        seafloor: &Seafloor,
        ground: impl Fn(Vec3) -> Ground + Sync,
    ) -> Self {
        let seed = layout.params.layout_seed;
        let maturity_noise = Fractal {
            noise: SphericalNoise::new(seed.wrapping_add(salts::ARC_MATURITY)),
            wavelength_rad: 0.40,
            gain: 0.5,
        };
        let movers = Movers {
            plates: &layout.plates,
            continental: (0..layout.plates.len())
                .map(|plate| layout.carries_continent(plate))
                .collect(),
        };
        let sites: Vec<Site<'_>> = segments
            .par_iter()
            .map(|s| {
                let trench = Subduction::new(s, &movers, seed, seafloor);
                Site::new(s, trench, &maturity_noise, &ground)
            })
            .collect();
        let mut bumps: Vec<Bump> = sites
            .par_iter()
            .flat_map_iter(|site| site.bumps(&ground))
            .collect();
        bumps.extend(arc_volcanoes(&sites, seed));
        for (i, hotspot) in layout.hotspots.iter().enumerate() {
            let mut rng = Rng::new(seed, streams::HOTSPOT_BASE + i as u64);
            bumps.extend(hotspot_chain(hotspot, map, &mut rng));
        }
        let (bins, has_near) = bin_bumps(&bumps);
        Self {
            bumps,
            bins,
            has_near,
            roles: sites.iter().map(Site::role).collect(),
        }
    }

    /// Whether any bump can reach `p` after up to `FINE_WARP_BOUND_RAD` of outline warp.
    #[inline]
    pub(super) fn has_near(&self, p: Vec3) -> bool {
        self.has_near[cube_cell(INDEX_MESH_N, p)]
    }

    /// Sums every bump reaching `p`.
    pub(super) fn at(&self, p: Vec3) -> Influence {
        let mut sum = Influence::default();
        for &i in &self.bins[cube_cell(INDEX_MESH_N, p)] {
            let bump = &self.bumps[i as usize];
            let offset = sub(p, bump.center);
            let s = 1.0 - dot(offset, offset) * bump.inv_reach2;
            if s <= 0.0 {
                continue;
            }
            let value = bump.weight * s * s * s;
            *match bump.effect {
                Effect::Arc => &mut sum.arc,
                Effect::Collision => &mut sum.collision,
                Effect::Plateau => &mut sum.plateau,
                Effect::Foreland => &mut sum.foreland,
                Effect::ActiveMargin => &mut sum.active_margin,
                Effect::Trench => &mut sum.trench,
                Effect::Fault => &mut sum.fault,
                Effect::Volcano => &mut sum.volcano,
                Effect::Swell => &mut sum.swell,
            } += value;
        }
        sum
    }
}

fn bin_bumps(bumps: &[Bump]) -> (Vec<Vec<u32>>, Vec<bool>) {
    /// Farthest any point of a lookup cell lies from its center (`rad`).
    const BIN_RADIUS_RAD: f64 = 1.2 / INDEX_MESH_N as f64;
    let chord2 = |rad: f64| (2.0 * (0.5 * rad.min(std::f64::consts::PI)).sin()).powi(2);
    // Squared chords compare like angles, without an arcsine for every pair.
    let reach2: Vec<f64> = bumps
        .iter()
        .map(|b| chord2(b.reach_rad + BIN_RADIUS_RAD))
        .collect();
    let near_reach2: Vec<f64> = bumps
        .iter()
        .map(|b| chord2(b.reach_rad + BIN_RADIUS_RAD + super::FINE_WARP_BOUND_RAD))
        .collect();
    let cells = SphereMesh::new(INDEX_MESH_N).cells();
    let bins: Vec<Vec<u32>> = cells
        .par_iter()
        .map(|&(center, _)| {
            (0_u32..)
                .zip(bumps)
                .zip(&reach2)
                .filter(|&((_, b), &reach2)| {
                    let offset = sub(center, b.center);
                    dot(offset, offset) < reach2
                })
                .map(|((i, _), _)| i)
                .collect()
        })
        .collect();
    let has_near: Vec<bool> = cells
        .par_iter()
        .enumerate()
        .map(|(idx, &(center, _))| {
            !bins[idx].is_empty()
                || bumps.iter().zip(&near_reach2).any(|(b, &near2)| {
                    let offset = sub(center, b.center);
                    dot(offset, offset) < near2
                })
        })
        .collect();
    (bins, has_near)
}

/// Smooth, dimensionless closing rate: near zero for spreading and sliding boundaries.
fn closing_strength(convergence_cm_yr: f64) -> f64 {
    let rate = softplus_pos(convergence_cm_yr, RATE_SOFTNESS_CM_YR);
    let x = rate / REFERENCE_RATE_CM_YR;
    1.6 * x / (0.6 + x)
}

/// Dimensionless sliding rate, fading where the plates also close or part.
fn sliding_strength(s: &BoundarySegment) -> f64 {
    let shear = s.shear_cm_yr;
    let across = s.convergence_cm_yr / RATE_SOFTNESS_CM_YR;
    shear / (shear + REFERENCE_RATE_CM_YR) / (1.0 + 0.1 * across * across)
}

/// How far an arc has grown (`0.0` = submerged seamounts, above `1.0` = large islands).
///
/// Real arcs swell and thin along strike with the age and sediment supply of the sinking plate.
fn arc_maturity(p: Vec3, variation: &Fractal) -> f64 {
    (0.65 + 2.6 * variation.sample(p, 0, 2, NO_BAND_LIMIT_RAD)).clamp(0.05, 1.8)
}

/// Plates, and whether each carries a continent.
struct Movers<'a> {
    plates: &'a [Plate],
    continental: Vec<bool>,
}

/// Whether the second plate rides over the first; fixed per plate pair so polarity never flips
/// along strike. Continents always override open-ocean plates.
fn second_overrides(sides: [usize; 2], movers: &Movers<'_>, seed: u64) -> bool {
    match sides.map(|p| movers.continental[p]) {
        [false, true] => true,
        [true, false] => false,
        _ => {
            let [first, second] = sides.map(|p| u64::from(movers.plates[p].id));
            let (lo, hi) = (first.min(second), first.max(second));
            let high_overrides =
                Rng::new(seed, streams::SUBDUCTION_PAIR_BASE + lo * 64 + hi).range(0.0, 1.0) < 0.5;
            high_overrides == (second == hi)
        }
    }
}

/// One boundary piece with the ground around it.
struct Site<'a> {
    segment: &'a BoundarySegment,
    middle: Vec3,
    trench: Subduction,
    /// Dimensionless closing rate.
    strength: f64,
    /// How far an arc here has grown.
    maturity: f64,
    /// How continental the crust of the lower and of the overriding plate is (`0.0..=1.0`).
    under: f64,
    over: f64,
}

impl<'a> Site<'a> {
    fn new(
        segment: &'a BoundarySegment,
        trench: Subduction,
        maturity_noise: &Fractal,
        ground: &impl Fn(Vec3) -> Ground,
    ) -> Self {
        let middle = segment.middle();
        let [under, over] = [-200.0, 200.0]
            .map(|km| ground(walk(middle, trench.normal, km_to_rad(km))).continental);
        Self {
            segment,
            middle,
            trench,
            strength: closing_strength(segment.convergence_cm_yr),
            maturity: arc_maturity(middle, maturity_noise),
            under,
            over,
        }
    }

    fn role(&self) -> BoundaryRole {
        let [lower, upper] = self.trench.plates;
        BoundaryRole {
            setting: BoundarySetting::new(self.segment, self),
            lower,
            upper,
        }
    }

    /// Everything the boundary builds here except separate volcanoes.
    fn bumps(&self, ground: &impl Fn(Vec3) -> Ground) -> Vec<Bump> {
        let across = |km: f64| walk(self.middle, self.trench.normal, km_to_rad(km));
        let pressing = self.strength * self.under * self.over;
        // Crust that the front of the range is about to ride over.
        let [near, far] = [-250.0, -450.0].map(|km| ground(across(km)).softness);
        let softness = f64::midpoint(near, far);
        let sinking = self.strength * (1.0 - self.under);

        [
            (FAULT, sliding_strength(self.segment)),
            (COLLISION_PLATEAU, pressing),
        ]
        .into_iter()
        .chain(collision_belt(pressing, self.strength, softness))
        .chain(self.trench.effects(sinking, self.maturity, self.over))
        .filter(|&(_, amount)| amount > 1.0e-4)
        .map(|(p, amount)| {
            let reach_rad = km_to_rad(p.reach_km);
            // Integrating the bump along a straight boundary gives `reach * 32 / 35`.
            let weight = amount * self.segment.length_rad() / (reach_rad * 32.0 / 35.0);
            Bump::new(across(p.offset_km), reach_rad, weight, p.effect)
        })
        .collect()
    }
}

/// Scatters separate volcanoes along arcs, so island arcs are chains instead of walls.
///
/// Each place on the globe has its own random draws. Changing one boundary therefore leaves the
/// volcanoes of all others where they are.
fn arc_volcanoes(sites: &[Site<'_>], seed: u64) -> Vec<Bump> {
    /// Mean spacing of volcanic centers along strike (`rad`).
    const SPACING_RAD: f64 = km_to_rad(115.0);
    let mut volcanoes = Vec::new();
    for site in sites {
        let place = u64::from(site.segment.place);
        let mut rng = Rng::new(seed, streams::ARC_VOLCANO_BASE + place);
        let hit = rng.range(0.0, 1.0) < site.segment.length_rad() / SPACING_RAD;
        let size = rng.range(0.0, 1.0);
        let across_km = rng.range(-70.0, 70.0);
        let reach_km = rng.range(90.0, 200.0);
        let (trench, maturity) = (&site.trench, site.maturity);
        let weight = site.strength * (1.0 - site.under) * maturity * size * 1.8;
        if hit && weight > 0.05 {
            volcanoes.push(Bump::new(
                walk(
                    site.middle,
                    trench.normal,
                    km_to_rad(trench.arc_km + across_km),
                ),
                km_to_rad(reach_km * (0.7 + 0.5 * maturity)),
                weight,
                Effect::Volcano,
            ));
        }
    }
    volcanoes
}

/// Volcanoes carried away from a hotspot by the plate above it, shrinking as they age and sink.
fn hotspot_chain(hotspot: &Hotspot, map: &PlateMap, rng: &mut Rng) -> Vec<Bump> {
    /// Age at which an extinct volcano has sunk below the waves (`Myr`).
    const LIFETIME_MYR: f64 = 32.0;
    const SPACING_KM: f64 = 170.0;
    let plate = map.plate_at(hotspot.center);
    let omega = map.plates[plate].angular_velocity;
    let rate = norm(omega);
    let speed_km_myr = (norm(cross(omega, hotspot.center)) * RADIUS_KM).max(8.0);

    let mut chain = vec![Bump::new(
        hotspot.center,
        km_to_rad(700.0),
        hotspot.vigour,
        Effect::Swell,
    )];
    let mut age = 0.0;
    while age < LIFETIME_MYR {
        let carried = Rotation::about(unit(omega), rate * age).apply(hotspot.center);
        if map.plate_at(carried) != plate {
            break;
        }
        let dir = rng.tangent(carried);
        let fade = 1.0 - age / LIFETIME_MYR;
        chain.push(Bump::new(
            walk(carried, dir, km_to_rad(rng.range(0.0, 60.0))),
            km_to_rad(rng.range(90.0, 210.0) * (0.55 + 0.45 * fade)),
            hotspot.vigour * rng.range(0.7, 1.25) * fade.sqrt(),
            Effect::Volcano,
        ));
        age += SPACING_KM * rng.range(0.6, 1.4) / speed_km_myr;
    }
    chain
}

#[cfg(test)]
mod tests {
    use super::super::layout::OceanCap;
    use super::*;

    /// Amounts of `[arc, foreland]` crust and the arc's distance from a trench beside a continent
    /// that moves towards it at `advance_cm_yr`, while the plates close at 6 cm/yr.
    fn coast_beside_trench(advance_cm_yr: f64, seafloor: &Seafloor) -> ([f64; 2], f64) {
        let rate = |cm_yr: f64| [0.0, 0.0, cm_yr * 10.0 / RADIUS_KM];
        // The trench runs north-south at 0° E, with the continent to its east.
        let plates = [
            Plate {
                id: 0,
                angular_velocity: rate(-advance_cm_yr),
                ocean_caps: Vec::new(),
            },
            Plate {
                id: 1,
                angular_velocity: rate(6.0 - advance_cm_yr),
                ocean_caps: vec![OceanCap {
                    center: [1.0, 0.0, 0.0],
                    radius_rad: 0.5,
                    handle: [1.0, 0.0, 0.0],
                    cuts: Vec::new(),
                }],
            },
        ];
        let segment = BoundarySegment {
            ends: [unit([1.0, 0.0, -0.01]), unit([1.0, 0.0, 0.01])],
            plates: [0, 1],
            convergence_cm_yr: 6.0,
            shear_cm_yr: 0.0,
            normal: [0.0, -1.0, 0.0],
            place: 0,
        };
        let movers = Movers {
            plates: &plates,
            continental: vec![true, false],
        };
        let trench = Subduction::new(&segment, &movers, 1, seafloor);
        assert!(trench.normal[1] > 0.99, "the ocean plate must sink");
        let [arc, foreland, ..] = trench.effects(1.0, 1.0, 1.0);
        ([arc.1, foreland.1], trench.arc_km)
    }

    #[test]
    fn coasts_rise_only_where_the_continent_pushes_on_the_trench() {
        let old_floor = Seafloor::new(&[]);
        let ([pushed, pushed_foreland], _) = coast_beside_trench(3.0, &old_floor);
        let ([drawn_back, no_foreland], _) = coast_beside_trench(-2.0, &old_floor);
        assert!(pushed > 0.95 && pushed_foreland > 0.95);
        assert!(drawn_back < 0.35 * pushed, "still builds {drawn_back}");
        assert!(no_foreland < 1.0e-9);
    }

    #[test]
    fn young_floor_puts_the_range_farther_inland() {
        let ridge = Seafloor::new(&[BoundarySegment {
            ends: [unit([1.0, -0.05, -0.1]), unit([1.0, -0.05, 0.1])],
            plates: [1, 2],
            convergence_cm_yr: -8.0,
            shear_cm_yr: 0.0,
            normal: [0.0, 1.0, 0.0],
            place: 0,
        }]);
        let (_, young) = coast_beside_trench(3.0, &ridge);
        let (_, old) = coast_beside_trench(3.0, &Seafloor::new(&[]));
        assert!(young > old + 100.0, "{young} km against {old} km");
    }

    #[test]
    fn soft_crust_ahead_widens_a_collision_belt_without_adding_crust() {
        let belt = |softness: f64, closing: f64| {
            let [(range, amount), (lowland, _)] = collision_belt(1.0, closing, softness);
            let front_km = range.offset_km - range.reach_km;
            let inner_km = range.offset_km + range.reach_km;
            let crust = amount * range.reach_km;
            (front_km, inner_km, crust, lowland.offset_km - front_km)
        };
        let rigid = belt(0.0, 1.0);
        let soft = belt(1.0, 1.0);
        let fast = belt(1.0, 1.4);
        assert!(soft.0 < rigid.0 - 400.0, "{} against {}", soft.0, rigid.0);
        assert!(fast.0 < soft.0 - 40.0, "{} against {}", fast.0, soft.0);
        for other in [soft, fast] {
            assert!((other.1 - rigid.1).abs() < 1.0e-9, "the inner edge moved");
            assert!((other.2 - rigid.2).abs() < 1.0e-9, "crust was added");
            assert!(
                (other.3 - rigid.3).abs() < 1.0e-9,
                "the lowland fell behind"
            );
        }
    }

    #[test]
    fn closing_strength_is_smooth_and_only_responds_to_convergence() {
        assert!(closing_strength(-6.0) < 0.01);
        assert!(closing_strength(6.0) > 0.8);
        let mut previous = closing_strength(-8.0);
        for i in -799..=800 {
            let value = closing_strength(f64::from(i) * 0.01);
            assert!(value >= previous - 1e-9, "not monotone at {i}");
            assert!(value - previous < 0.01, "jump at {i}");
            previous = value;
        }
    }
}
