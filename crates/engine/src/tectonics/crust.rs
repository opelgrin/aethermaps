//! Assembled crust before breakup: ancient blocks, the sutures between them, and the irregular
//! outlines of the fragments they later split into.
//!
//! All positions here are in the pre-drift frame, so a feature that spans a rift is described
//! once and stays matched on both coasts after the pieces have moved.

use crate::noise::SphericalNoise;

use super::layout::Craton;
use super::params::TectonicParams;
use super::random::{Fractal, NO_BAND_LIMIT_RAD, salts};
use super::sphere::{Vec3, add_scaled, angle, dot, km_to_rad, sub, unit};

/// Octaves below this index bend plate boundaries and coasts alike and belong to the layout;
/// the rest only roughen coastlines and belong to the detail seed.
pub(super) const MACRO_OCTAVES: u32 = 3;
/// Last octave index (exclusive); octaves finer than a grid cell are dropped anyway.
pub(super) const ALL_OCTAVES: u32 = 12;
/// Wavelength of the largest outline irregularity (`rad`, about 4000 km).
const OUTLINE_WAVELENGTH_RAD: f64 = 0.62;
/// Displacement scale of the largest outline irregularity (`rad`).
const OUTLINE_AMPLITUDE_RAD: f64 = 0.20;
/// Amplitude ratio between octaves of layout-scale irregularity.
const COARSE_GAIN: f64 = 0.58;
/// Displacement scale (`rad`) of the first coastline-detail octave (about 500 km across).
const DETAIL_AMPLITUDE_RAD: f64 = 0.025;
/// Lattice offsets that decorrelate the three displacement components.
const AXIS_OFFSETS: [Vec3; 3] = [[11.3, 4.1, -7.7], [-5.9, 13.7, 2.3], [3.1, -8.3, 17.9]];

/// Mean width (`rad`) over which crust thins towards a quiet coast.
pub(super) const fn quiet_margin_rad(shelf_width: f64) -> f64 {
    km_to_rad(220.0 + 620.0 * shelf_width)
}

/// Displaces points before distances are measured, turning ideal outlines into natural ones.
#[derive(Debug, Clone, Copy)]
pub(super) struct OutlineWarp {
    coarse: Fractal,
    fine: Fractal,
    /// Scales `fine` so its first octave has [`DETAIL_AMPLITUDE_RAD`] whatever its gain.
    fine_amplitude_rad: f64,
}

impl OutlineWarp {
    pub(super) fn new(layout_seed: u64, detail_seed: u64, coastline_detail: f64) -> Self {
        let fractal = |seed: u64, gain| Fractal {
            noise: SphericalNoise::new(seed),
            wavelength_rad: OUTLINE_WAVELENGTH_RAD,
            gain,
        };
        // A gain above one half makes coasts rougher at every finer scale, as real ones are; at
        // one half or below they turn smooth when magnified.
        let fine_gain = 0.54 + 0.16 * coastline_detail;
        Self {
            coarse: fractal(layout_seed.wrapping_add(salts::OUTLINE_COARSE), COARSE_GAIN),
            fine: fractal(detail_seed.wrapping_add(salts::OUTLINE_FINE), fine_gain),
            fine_amplitude_rad: DETAIL_AMPLITUDE_RAD / fine_gain.powi(MACRO_OCTAVES.cast_signed()),
        }
    }

    /// The irregularity of the world that `params` describe.
    pub(super) fn of(params: &TectonicParams) -> Self {
        Self::new(
            params.layout_seed,
            params.detail_seed,
            f64::from(params.coastline_detail),
        )
    }

    /// Displacement from layout-scale irregularity only.
    pub(super) fn coarse(&self, p: Vec3) -> Vec3 {
        displace(p, p, |q| {
            OUTLINE_AMPLITUDE_RAD * self.coarse.sample(q, 0, MACRO_OCTAVES, NO_BAND_LIMIT_RAD)
        })
    }

    /// Finds the point that [`Self::coarse`] moves onto `target`.
    pub(super) fn uncoarse(&self, target: Vec3) -> Vec3 {
        let mut p = target;
        for _ in 0..24 {
            let miss = sub(target, self.coarse(p));
            p = unit(add_scaled(p, miss, 0.5));
        }
        p
    }

    /// Adds coastline detail down to `min_wavelength_rad` on top of an already coarse-warped point.
    pub(super) fn refine(&self, p: Vec3, coarse: Vec3, min_wavelength_rad: f64) -> Vec3 {
        displace(p, coarse, |q| {
            self.fine_amplitude_rad
                * self
                    .fine
                    .sample(q, MACRO_OCTAVES, ALL_OCTAVES, min_wavelength_rad)
        })
    }
}

/// Moves `base` by three decorrelated draws of `noise` taken at `at`.
fn displace(at: Vec3, base: Vec3, noise: impl Fn(Vec3) -> f64) -> Vec3 {
    let shift = AXIS_OFFSETS.map(|o| noise([at[0] + o[0], at[1] + o[1], at[2] + o[2]]));
    unit([base[0] + shift[0], base[1] + shift[1], base[2] + shift[2]])
}

/// Signed distance (`rad`) from a craton's rim, negative inside.
#[inline]
pub(super) fn rim_distance(craton: &Craton, q: Vec3) -> f64 {
    let [a, b] = craton.spine;
    let along = sub(b, a);
    let t = dot(sub(q, a), along) / dot(along, along).max(1.0e-12);
    angle(q, unit(add_scaled(a, along, t.clamp(0.0, 1.0)))) - craton.radius_rad
}

/// Distance beyond which `(-distance / Union::WELD_RAD).exp()` is below `1e-18` (negligible in `f64`).
const UNION_CUTOFF_RAD: f64 = 1.9;

/// Precomputed spine geometry for fast per-pixel craton distance queries.
#[derive(Debug, Clone, Copy)]
struct CratonGeom {
    start: Vec3,
    along: Vec3,
    inv_len2: f64,
    center: Vec3,
    /// Minimum `dot(q, center)` for a point to lie within `UNION_CUTOFF_RAD` of the rim.
    min_cos: f64,
    radius_rad: f64,
    /// Squared chord distance corresponding to `radius_rad + UNION_CUTOFF_RAD`.
    cutoff_chord2: f64,
    fragment: usize,
}

impl CratonGeom {
    fn from_craton(c: &Craton) -> Self {
        let [start, end] = c.spine;
        let along = sub(end, start);
        let inv_len2 = 1.0 / dot(along, along).max(1.0e-12);
        let center = unit(add_scaled(start, end, 1.0));
        let half_span = 0.5 * angle(start, end);
        let max_angle = (c.radius_rad + UNION_CUTOFF_RAD).min(std::f64::consts::PI);
        let half_chord = (0.5 * max_angle).sin();
        let cap_angle = (half_span + max_angle).min(std::f64::consts::PI);
        Self {
            start,
            along,
            inv_len2,
            center,
            min_cos: cap_angle.cos(),
            radius_rad: c.radius_rad,
            cutoff_chord2: 4.0 * half_chord * half_chord,
            fragment: c.fragment,
        }
    }

    /// Exact signed distance (`rad`) from the craton rim, negative inside.
    #[inline]
    fn rim_distance(&self, q: Vec3) -> f64 {
        let t = (dot(sub(q, self.start), self.along) * self.inv_len2).clamp(0.0, 1.0);
        let closest = unit(add_scaled(self.start, self.along, t));
        angle(q, closest) - self.radius_rad
    }

    /// Signed distance (`rad`), or `None` when farther than `UNION_CUTOFF_RAD` (skipping `asin` & `exp`).
    #[inline]
    fn rim_distance_within_cutoff(&self, q: Vec3) -> Option<f64> {
        if dot(q, self.center) < self.min_cos {
            return None;
        }
        let t = (dot(sub(q, self.start), self.along) * self.inv_len2).clamp(0.0, 1.0);
        let closest = unit(add_scaled(self.start, self.along, t));
        let diff = sub(q, closest);
        let chord2 = dot(diff, diff);
        if chord2 > self.cutoff_chord2 {
            return None;
        }
        Some(2.0 * (0.5 * chord2.sqrt()).min(1.0).asin() - self.radius_rad)
    }
}

/// Continental crust before breakup.
#[derive(Debug, Clone)]
pub(super) struct AssembledCrust {
    pub(super) cratons: Vec<Craton>,
    geoms: Vec<CratonGeom>,
    /// Whether each fragment stands alone (see [`Craton::standalone`]).
    standalone: Vec<bool>,
    /// Growth of every block's rim (`rad`).
    pub(super) rim_offset_rad: f64,
    pub(super) warp: OutlineWarp,
}

impl AssembledCrust {
    pub(super) fn new(cratons: Vec<Craton>, rim_offset_rad: f64, warp: OutlineWarp) -> Self {
        let geoms = cratons.iter().map(CratonGeom::from_craton).collect();
        let fragments = cratons.iter().map(|c| c.fragment + 1).max().unwrap_or(0);
        let mut standalone = vec![false; fragments];
        for craton in &cratons {
            standalone[craton.fragment] |= craton.standalone;
        }
        Self {
            cratons,
            geoms,
            standalone,
            rim_offset_rad,
            warp,
        }
    }

    /// Signed distance (`rad`, positive inside) from the edge of `fragment`'s crust to the warped
    /// point `q`.
    ///
    /// The edge is either the outer rim of the assembled crust or a rift halfway between this
    /// fragment's blocks and a neighbour's, whichever is closer. A continent that stands alone only
    /// has its own rim.
    pub(super) fn margin(&self, fragment: usize, q: Vec3) -> f64 {
        let (mut own, mut other) = (Union::default(), Union::default());
        for c in &self.geoms {
            if let Some(d) = c.rim_distance_within_cutoff(q) {
                if c.fragment == fragment {
                    own.add(d);
                } else if !self.standalone[c.fragment] {
                    other.add(d);
                }
            }
        }
        self.edge(fragment, own.distance(), other.distance())
    }

    /// Distance (`rad`, positive inside) to the edge, given the distances to the blocks of `fragment`
    /// and to those of all others.
    fn edge(&self, fragment: usize, own: f64, other: f64) -> f64 {
        if self.standalone.get(fragment).is_some_and(|&alone| alone) {
            -own
        } else {
            (self.rim_offset_rad - own).min(0.5 * (other - own))
        }
    }

    /// Same as [`Self::margin`], while also writing exact rim distances of `fragment`'s own blocks
    /// into `own_rims` (in `self.cratons` order) so callers avoid recomputing them.
    pub(super) fn margin_with_own_rims(
        &self,
        fragment: usize,
        q: Vec3,
        own_rims: &mut [f64],
    ) -> f64 {
        let (mut own, mut other) = (Union::default(), Union::default());
        let mut slot = 0;
        for c in &self.geoms {
            if c.fragment == fragment {
                let d = c.rim_distance(q);
                if let Some(dst) = own_rims.get_mut(slot) {
                    *dst = d;
                }
                slot += 1;
                if d <= UNION_CUTOFF_RAD {
                    own.add(d);
                }
            } else if !self.standalone[c.fragment]
                && let Some(d) = c.rim_distance_within_cutoff(q)
            {
                other.add(d);
            }
        }
        self.edge(fragment, own.distance(), other.distance())
    }
}

/// Distance (`rad`) to the outer rim of all blocks merged together.
pub(super) fn assembled_distance(cratons: &[Craton], q: Vec3) -> f64 {
    let mut all = Union::default();
    for craton in cratons {
        all.add(rim_distance(craton, q));
    }
    all.distance()
}

/// Smooth union of blocks: belts of younger crust weld neighbours together and fill the wedges
/// between them.
#[derive(Debug, Clone, Copy, Default)]
struct Union(f64);

impl Union {
    /// Width of the welds (`rad`, about 290 km).
    const WELD_RAD: f64 = 0.045;

    fn add(&mut self, distance: f64) {
        self.0 += (-distance / Self::WELD_RAD).exp();
    }

    fn distance(self) -> f64 {
        -Self::WELD_RAD * self.0.max(1.0e-300).ln()
    }
}
