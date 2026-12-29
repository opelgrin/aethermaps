//! Generates the compact, serializable description of a world's plates and crust history.

use std::sync::Arc;

use rayon::prelude::*;
use serde::{Deserialize, Deserializer, Serialize};

use crate::error::EngineError;

use super::crust::{
    AssembledCrust, OutlineWarp, assembled_distance, quiet_margin_rad, rim_distance,
};
use super::drift::{self, FragmentShape};
use super::params::TectonicParams;
use super::plates;
use super::random::{Rng, streams};
use super::sphere::{
    Rotation, SphereMesh, Vec3, add_scaled, angle, cross, midpoint, tangent_towards, unit, walk,
    weighted_quantile,
};

/// Quads per cube face when integrating over the sphere during layout (about 2° cells).
pub(super) const LAYOUT_MESH_N: usize = 48;
/// Largest share of the sphere covered by continental crust.
const MAX_CRUST_FRACTION: f64 = 0.80;
/// Share of the crust budget covered by the blocks themselves before they are grown together.
const CRATON_COVER: f64 = 0.80;

/// Radius (`rad`) that the smallest blocks count with when blocks are weighed against each other.
const LEAST_WEIGHT_RAD: f64 = 1.0e-3;

/// Ancient, often elongated block of crust in the assembled, pre-drift frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Craton {
    /// End points of the block's long axis (unit vectors).
    pub spine: [[f64; 3]; 2],
    /// Distance from the long axis to the rim (`rad`). It is negative for painted blocks so small
    /// that crust is only left where they weld with others.
    pub radius_rad: f64,
    /// Fragment the block belongs to after breakup.
    pub fragment: usize,
    /// `0.0` = buried under flat sediments, `1.0` = bare ancient shield.
    pub shield: f64,
    /// Crystallization age (`Ma`).
    pub age_ma: f64,
    /// Set if the block belongs to a continent a user added, which never was part of the assembled
    /// crust: its rim lies where it says, and it neither trims other continents nor is trimmed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub standalone: bool,
}

impl Craton {
    pub(super) fn center(&self) -> Vec3 {
        midpoint(self.spine[0], self.spine[1])
    }

    /// Area relative to other blocks.
    pub(super) fn size(&self) -> f64 {
        let [a, b] = self.spine;
        let radius = self.radius_rad.max(LEAST_WEIGHT_RAD);
        std::f64::consts::PI * radius.powi(2) + 2.0 * radius * angle(a, b)
    }

    /// Closest approach (`rad`) of this block's rim to another's, negative where they overlap.
    fn gap_to(&self, other: &Self) -> f64 {
        [self.spine[0], self.center(), self.spine[1]]
            .into_iter()
            .map(|p| rim_distance(other, p))
            .fold(f64::INFINITY, f64::min)
            - self.radius_rad
    }
}

/// Block centered on `center` whose long axis points along unit tangent `dir`.
fn block(center: Vec3, dir: Vec3, half_length_rad: f64, radius_rad: f64) -> Craton {
    Craton {
        spine: [half_length_rad, -half_length_rad].map(|d| walk(center, dir, d)),
        radius_rad,
        fragment: 0,
        shield: 0.0,
        age_ma: 0.0,
        standalone: false,
    }
}

/// Piece of crust that moved as one since breakup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fragment {
    /// Rotation from the assembled frame to the present position.
    pub rotation: Rotation,
    /// Plate that carries the fragment. Slivers have none and ride whichever plate lies beneath.
    pub plate: Option<usize>,
    /// Set if the fragment is only a part of what broke off, because a user split it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<ContinentPart>,
    /// Set if a user removed the fragment. It carries no crust any more, but its blocks still
    /// explain the coasts of its former neighbours and of other parts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

impl Fragment {
    /// Fragment whose blocks, joins, and warpings describe this one, which has the given `index`.
    pub(super) fn whole(&self, index: usize) -> usize {
        self.part.as_ref().map_or(index, |part| part.whole)
    }
}

/// Part of a fragment that was split.
///
/// All parts keep the history of the whole, so their coasts match once they have moved apart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContinentPart {
    /// Fragment that holds the blocks, joins, and warpings of all parts.
    pub whole: usize,
    /// Great circles that bound the part, as unit normals that point into it, in the assembled frame
    /// before outline irregularity. Whatever lies across a cut has the opposite normal.
    pub cuts: Vec<[f64; 3]>,
    /// Middle of the part (unit vector) in the assembled frame, on the finished outline.
    pub middle: [f64; 3],
    /// Share of the whole's area.
    pub share: f64,
}

/// Join between two blocks of the same fragment: an old mountain belt or a present-day rift.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Suture {
    /// The two joined blocks.
    pub cratons: [usize; 2],
    /// Age of the collision that joined them (`Ma`).
    pub age_ma: f64,
    /// Crustal root left under the belt (`km`).
    pub root_km: f64,
    /// Present-day extension (`0.0` = none, `1.0` = active rift).
    pub opening: f64,
}

/// Broad warping of a fragment's interior in the assembled frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Warping {
    /// Center (unit vector).
    pub center: [f64; 3],
    /// Fragment it belongs to.
    pub fragment: usize,
    /// Distance at which it vanishes (`rad`).
    pub reach_rad: f64,
    /// Peak crust change (`km`): positive for highlands, negative for sedimentary basins.
    pub thickness_km: f64,
}

/// Rigid plate and its present motion.
///
/// It carries any number of fragments (see [`Fragment::plate`]) and patches of ocean floor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plate {
    /// Identifier that stays the same when other plates are added or removed.
    pub id: u8,
    /// Rotation vector (`rad/Myr`).
    pub angular_velocity: [f64; 3],
    /// Ocean floor that belongs to the plate wherever its continents are. A plate without continents
    /// has at least one patch.
    #[serde(default, alias = "ocean_cap", deserialize_with = "one_or_many")]
    pub ocean_caps: Vec<OceanCap>,
}

/// Reads a list that used to be a single optional value.
fn one_or_many<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<OceanCap>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Caps {
        Many(Vec<OceanCap>),
        One(Option<OceanCap>),
    }
    Ok(match Caps::deserialize(deserializer)? {
        Caps::Many(caps) => caps,
        Caps::One(cap) => cap.into_iter().collect(),
    })
}

/// Patch of ocean floor; coasts and other plates cut it short.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OceanCap {
    /// Center (unit vector) before outline irregularity.
    pub center: [f64; 3],
    /// Reach from the center (`rad`).
    pub radius_rad: f64,
    /// Where the center lies on the finished outline (unit vector): the point the plate is held by
    /// when a user moves it. Several points can share one center, so it cannot be worked out again.
    pub handle: [f64; 3],
    /// Great circles that bound the patch, as unit normals that point into it, before outline
    /// irregularity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cuts: Vec<[f64; 3]>,
}

impl OceanCap {
    /// Uncut patch around the point it is held by.
    pub(super) fn around(warp: &OutlineWarp, handle: Vec3, radius_rad: f64) -> Self {
        Self {
            center: warp.coarse(handle),
            radius_rad,
            handle,
            cuts: Vec::new(),
        }
    }
}

/// Mantle hotspot, fixed while plates move over it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Hotspot {
    /// Position (unit vector).
    pub center: [f64; 3],
    /// Relative volcano size.
    pub vigour: f64,
}

/// Complete description of a world's plates and crust history.
///
/// Everything drawn on a map derives from this value alone, so storing it is enough to rebuild or
/// later edit the layout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlateLayout {
    /// Controls the layout was generated from.
    pub params: TectonicParams,
    /// Blocks of the assembled crust.
    pub cratons: Vec<Craton>,
    /// Growth of every block's rim that meets the crust budget (`rad`).
    pub rim_offset_rad: f64,
    /// Pieces the crust split into: continents first, then slivers, then what a user split
    /// off or added.
    pub fragments: Vec<Fragment>,
    /// Joins inside fragments.
    pub sutures: Vec<Suture>,
    /// Interior highlands and basins.
    pub warpings: Vec<Warping>,
    /// Plates; generated layouts have one per continent followed by ocean plates.
    pub plates: Vec<Plate>,
    /// Hotspots.
    pub hotspots: Vec<Hotspot>,
}

/// Plates of an open world: what its terrain was built from, or the single plate of a blank ocean.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldPlates {
    /// The plates and their history.
    pub layout: Arc<PlateLayout>,
    /// Whether the terrain was changed by other means since it was built from them.
    pub sculpted: bool,
}

impl WorldPlates {
    /// Plates of terrain that was just built from `layout`.
    pub(crate) fn fresh(layout: PlateLayout) -> Self {
        Self {
            layout: Arc::new(layout),
            sculpted: false,
        }
    }
}

/// Blocks of one fragment.
pub(super) fn blocks_of(
    cratons: &[Craton],
    fragment: usize,
) -> impl Iterator<Item = &Craton> + Clone {
    cratons.iter().filter(move |c| c.fragment == fragment)
}

/// Point in the crust of a fragment to hold it by, in the assembled frame and before outline
/// irregularity: its middle or, if a painted continent bends around open sea there, the nearest
/// block.
pub(super) fn fragment_hold(cratons: &[Craton], fragment: usize) -> Vec3 {
    let middle = fragment_center(cratons, fragment);
    let own = blocks_of(cratons, fragment);
    if own
        .clone()
        .any(|c| !c.standalone || rim_distance(c, middle) < -0.3 * c.radius_rad)
    {
        return middle;
    }
    own.map(Craton::center)
        .min_by(|&a, &b| angle(a, middle).total_cmp(&angle(b, middle)))
        .unwrap_or(middle)
}

/// Middle of a fragment's blocks in the assembled frame, before outline irregularity.
pub(super) fn fragment_center(cratons: &[Craton], fragment: usize) -> Vec3 {
    let own = blocks_of(cratons, fragment);
    unit(own.fold([0.0; 3], |acc, c| {
        add_scaled(acc, c.center(), c.radius_rad.max(LEAST_WEIGHT_RAD))
    }))
}

impl PlateLayout {
    /// Whether plate `index` carries a continent.
    pub(super) fn carries_continent(&self, index: usize) -> bool {
        self.fragments.iter().any(|f| f.plate == Some(index))
    }

    /// Whether any plate carries a continent.
    #[must_use]
    pub fn has_continents(&self) -> bool {
        self.fragments.iter().any(|f| f.plate.is_some())
    }

    /// Whether the ocean share tells where the sea stands. It takes land for that: otherwise, any
    /// level above the sea floor gives the same share.
    pub(super) fn ocean_share_sets_sea_level(&self) -> bool {
        self.has_continents() && self.params.ocean_fraction < 1.0
    }

    /// Generates the layout described by `params`.
    pub fn generate(params: &TectonicParams) -> Result<Self, EngineError> {
        params.validate()?;
        let seed = params.layout_seed;
        let mesh = SphereMesh::new(LAYOUT_MESH_N).cells();
        let warp = OutlineWarp::of(params);

        let crust_fraction = crust_fraction(params);
        let mut cratons = place_cratons(
            params,
            crust_fraction,
            &mut Rng::new(seed, streams::PLACE_CRATONS),
        );
        assign_continents(
            &mut cratons,
            params.continent_count as usize,
            &mut Rng::new(seed, streams::ASSIGN_CONTINENTS),
        );
        add_slivers(
            &mut cratons,
            params,
            &mut Rng::new(seed, streams::ADD_SLIVERS),
        );

        let warped: Vec<Vec3> = mesh.par_iter().map(|&(p, _)| warp.coarse(p)).collect();
        let rim_offset_rad = weighted_quantile(
            mesh.par_iter()
                .zip(&warped)
                .map(|(&(_, w), &q)| (assembled_distance(&cratons, q), w))
                .collect(),
            crust_fraction,
        );
        let crust = AssembledCrust::new(cratons, rim_offset_rad, warp);
        let shapes = fragment_shapes(&crust, &mesh, &warped, params);
        let moved = drift::drift_fragments(&shapes, &crust, params);
        let (plates, fragments) = plates::lay_out_plates(&moved, &crust, &mesh, params);
        let sutures = join_blocks(
            &crust.cratons,
            params,
            &mut Rng::new(seed, streams::JOIN_BLOCKS),
        );
        let warpings = warp_interiors(&shapes, &mut Rng::new(seed, streams::WARP_INTERIORS));
        let hotspots = place_hotspots(params, &mut Rng::new(seed, streams::PLACE_HOTSPOTS));

        Ok(Self {
            params: *params,
            cratons: crust.cratons,
            rim_offset_rad,
            fragments,
            sutures,
            warpings,
            plates,
            hotspots,
        })
    }
}

/// Share of the sphere to cover with continental crust: the land plus its drowned margins.
///
/// `n` round continents sharing a land fraction `a` have a margin of width `w` covering
/// `sqrt(n a) w` of the sphere, so many small continents need more crust for the same land.
fn crust_fraction(params: &TectonicParams) -> f64 {
    let land = 1.0 - f64::from(params.ocean_fraction);
    let pieces = f64::from(params.continent_count) + 0.5 * f64::from(params.microcontinent_count);
    (land + (pieces * land).sqrt() * drowned_margin_rad(params)).min(MAX_CRUST_FRACTION)
}

/// Mean width (`rad`) of continental crust below the sea around a coast.
pub(super) fn drowned_margin_rad(params: &TectonicParams) -> f64 {
    /// Drowned part of the margin, times how much longer real coasts are than circles.
    const DROWNED_MARGIN: f64 = 0.9;
    DROWNED_MARGIN * quiet_margin_rad(f64::from(params.shelf_width))
}

/// Grows a loose cluster of touching blocks whose total area matches the crust budget.
fn place_cratons(params: &TectonicParams, crust_fraction: f64, rng: &mut Rng) -> Vec<Craton> {
    let count = params.craton_count.max(params.continent_count) as usize;
    // Relative radius and half-length of each block; few are large and most are elongated.
    let sizes: Vec<(f64, f64)> = (0..count)
        .map(|_| {
            let radius = rng.range(0.45, 1.5);
            (radius, radius * rng.range(0.0, 1.5))
        })
        .collect();
    // A small block covers `(π r² + 4 r h) / 4π` of the sphere.
    let cover: f64 = sizes
        .iter()
        .map(|&(r, h)| r * r / 4.0 + r * h / std::f64::consts::PI)
        .sum();
    let scale = (crust_fraction * CRATON_COVER / cover).sqrt();

    let mut cratons: Vec<Craton> = Vec::with_capacity(count);
    for (radius, half_length) in sizes {
        let mut craton = best_site(&cratons, scale * radius, scale * half_length, rng);
        craton.shield = rng.range(-0.9, 1.3).clamp(0.0, 1.0);
        craton.age_ma = rng.range(1_600.0, 3_400.0);
        cratons.push(craton);
    }
    cratons
}

/// Tries several sites touching an existing block and keeps the one that overlaps least while
/// staying loosely clustered, which leaves gulfs and interior seas open.
fn best_site(cratons: &[Craton], radius_rad: f64, half_length_rad: f64, rng: &mut Rng) -> Craton {
    const TRIES: usize = 64;
    /// Gap (`rad`) within which two blocks count as neighbours.
    const NEIGHBOUR_RAD: f64 = 0.06;
    let Some(first) = cratons.first() else {
        let center = rng.point();
        let dir = rng.tangent(center);
        return block(center, dir, half_length_rad, radius_rad);
    };
    let mut best = (f64::INFINITY, *first);
    for _ in 0..TRIES {
        let parent = cratons[rng.index(cratons.len())];
        let root = parent.spine[rng.index(2)];
        let away = rng.tangent(root);
        let reach = parent.radius_rad + radius_rad + half_length_rad * rng.range(0.0, 1.0);
        let center = walk(root, away, reach * rng.range(0.9, 1.05));
        let site = block(center, rng.tangent(center), half_length_rad, radius_rad);
        let mut cost = 0.9 * angle(center, first.center()) * rng.range(0.3, 1.7);
        let mut nearest = f64::INFINITY;
        for other in cratons {
            let gap = site.gap_to(other);
            nearest = nearest.min(gap);
            cost += 10.0 * (-gap - 0.15 * radius_rad).max(0.0);
            // Sites nestled between several blocks close holes in the assembled landmass.
            if gap < NEIGHBOUR_RAD {
                cost -= 0.22;
            }
        }
        cost += 6.0 * nearest.max(0.0);
        if cost < best.0 {
            best = (cost, site);
        }
    }
    best.1
}

/// Splits the blocks into contiguous groups grown from well-separated starting blocks.
fn assign_continents(cratons: &mut [Craton], continents: usize, rng: &mut Rng) {
    const UNASSIGNED: usize = usize::MAX;
    for craton in cratons.iter_mut() {
        craton.fragment = UNASSIGNED;
    }
    let mut starts = vec![rng.index(cratons.len())];
    while starts.len() < continents {
        let spread = |i: usize| {
            starts
                .iter()
                .map(|&s| angle(cratons[s].center(), cratons[i].center()))
                .fold(f64::INFINITY, f64::min)
        };
        let next = (0..cratons.len()).max_by(|&a, &b| spread(a).total_cmp(&spread(b)));
        starts.extend(next);
    }
    // Uneven appetites give a mix of large and small continents.
    let appetite: Vec<f64> = starts.iter().map(|_| rng.range(0.4, 1.6)).collect();
    let total: f64 = cratons.iter().map(Craton::size).sum();
    let mut share = vec![0.0; starts.len()];
    for (fragment, &start) in starts.iter().enumerate() {
        cratons[start].fragment = fragment;
        share[fragment] = cratons[start].size() / total;
    }
    for _ in starts.len()..cratons.len() {
        let mut best = (f64::INFINITY, 0, 0);
        for (i, free) in cratons.iter().enumerate() {
            if free.fragment != UNASSIGNED {
                continue;
            }
            for owner in cratons.iter().filter(|c| c.fragment != UNASSIGNED) {
                // The hungriest continent grows next, but only into blocks it touches.
                let gap = free.gap_to(owner).min(owner.gap_to(free)).max(0.0);
                let cost = 6.0 * gap + share[owner.fragment] / appetite[owner.fragment];
                if cost < best.0 {
                    best = (cost, i, owner.fragment);
                }
            }
        }
        let (_, block, fragment) = best;
        cratons[block].fragment = fragment;
        share[fragment] += cratons[block].size() / total;
    }
}

/// Adds small blocks at the rims of large ones; each becomes a fragment of its own.
fn add_slivers(cratons: &mut Vec<Craton>, params: &TectonicParams, rng: &mut Rng) {
    let parents = cratons.len();
    for sliver in 0..params.microcontinent_count as usize {
        let parent = cratons[rng.index(parents)];
        let root = parent.spine[rng.index(2)];
        let away = rng.tangent(root);
        let center = walk(root, away, parent.radius_rad * rng.range(0.95, 1.1));
        // Slivers peel off lengthwise, along the rim they came from.
        let along = cross(center, tangent_towards(center, root));
        let mut craton = block(center, along, rng.range(0.03, 0.12), rng.range(0.02, 0.05));
        craton.fragment = params.continent_count as usize + sliver;
        craton.age_ma = rng.range(600.0, 1_800.0);
        cratons.push(craton);
    }
}

/// Samples each fragment's pre-drift area. `warped` holds the points of `mesh` after the
/// layout-scale outline warp.
fn fragment_shapes(
    crust: &AssembledCrust,
    mesh: &[(Vec3, f64)],
    warped: &[Vec3],
    params: &TectonicParams,
) -> Vec<FragmentShape> {
    let count = (params.continent_count + params.microcontinent_count) as usize;
    (0..count)
        .into_par_iter()
        .map(|fragment| {
            let samples: Vec<(Vec3, f64)> = mesh
                .par_iter()
                .zip(warped)
                .filter(|&(_, &q)| crust.margin(fragment, q) > 0.0)
                .map(|(&cell, _)| cell)
                .collect();
            let fallback = crust.cratons.iter().find(|c| c.fragment == fragment);
            FragmentShape::new(
                samples,
                fallback.map_or([0.0, 0.0, 1.0], |c| {
                    // Too small for the sampling mesh: locate it through the outline irregularity.
                    crust.warp.uncoarse(c.center())
                }),
            )
        })
        .collect()
}

/// Describes the worn belt at every join inside a fragment.
pub(super) fn join_neighbours(cratons: &[Craton], rng: &mut Rng) -> Vec<Suture> {
    let mut sutures = Vec::new();
    for (a, ca) in cratons.iter().enumerate() {
        for (b, cb) in cratons.iter().enumerate().skip(a + 1) {
            let touching = ca.gap_to(cb).min(cb.gap_to(ca)) < 0.15;
            if ca.fragment != cb.fragment || !touching {
                continue;
            }
            let age_ma = rng.range(250.0, 1_900.0);
            sutures.push(Suture {
                cratons: [a, b],
                age_ma,
                // Roots thin with age as erosion and rebound wear the belt down.
                root_km: rng.range(9.0, 14.0) * (-age_ma / 900.0).exp(),
                opening: 0.0,
            });
        }
    }
    sutures
}

/// Describes every join inside a fragment, picking the youngest-looking few as active rifts.
fn join_blocks(cratons: &[Craton], params: &TectonicParams, rng: &mut Rng) -> Vec<Suture> {
    let mut sutures = join_neighbours(cratons, rng);
    // Rifts tear through the longest joins, between the largest blocks.
    let mut ranked: Vec<(f64, usize)> = sutures
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let [a, b] = s.cratons.map(|c| cratons[c]);
            let contact = a.radius_rad.min(b.radius_rad) - a.gap_to(&b).min(b.gap_to(&a)).max(0.0);
            (contact * rng.range(0.6, 1.0), i)
        })
        .collect();
    ranked.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
    for &(_, i) in ranked.iter().take(params.interior_rift_count as usize) {
        sutures[i].opening = 1.0;
    }
    sutures
}

/// Scatters sedimentary basins and broad highlands over the continents.
fn warp_interiors(shapes: &[FragmentShape], rng: &mut Rng) -> Vec<Warping> {
    let mut warpings = Vec::new();
    for (fragment, shape) in shapes.iter().enumerate() {
        // A continent too small for the mesh has no samples and an area of zero.
        let site = |rng: &mut Rng| shape.samples[rng.index(shape.samples.len())].0;
        warpings.extend(scatter_warpings(fragment, shape.area, site, rng));
    }
    warpings
}

/// Basins and highlands for a fragment covering `area` of the sphere, each at a random `site`.
pub(super) fn scatter_warpings(
    fragment: usize,
    area: f64,
    site: impl Fn(&mut Rng) -> Vec3,
    rng: &mut Rng,
) -> Vec<Warping> {
    /// Crust area per basin or highland (`km²`).
    const AREA_PER_WARPING_KM2: f64 = 7.0e6;
    const EARTH_AREA_KM2: f64 = 5.1e8;
    let mut warpings = Vec::new();
    let expected = area * EARTH_AREA_KM2 / AREA_PER_WARPING_KM2;
    let mut remaining = expected + rng.range(-0.5, 0.5);
    while remaining > 0.5 {
        let is_basin = rng.range(0.0, 1.0) < 0.55;
        warpings.push(Warping {
            center: site(rng),
            fragment,
            reach_rad: rng.range(0.10, 0.22),
            thickness_km: if is_basin {
                rng.range(-4.5, -2.0)
            } else {
                rng.range(4.0, 9.0)
            },
        });
        remaining -= 1.0;
    }
    warpings
}

fn place_hotspots(params: &TectonicParams, rng: &mut Rng) -> Vec<Hotspot> {
    (0..params.hotspot_count)
        .map(|_| Hotspot {
            center: rng.point(),
            vigour: rng.range(0.9, 2.0),
        })
        .collect()
}
