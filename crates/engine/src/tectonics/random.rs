//! Deterministic random draws and band-limited fractal noise.

use crate::noise::{SPLITMIX64_STEP, SphericalNoise, SplitMix64, splitmix64};

use super::sphere::{Vec3, add_scaled, cross, unit};

/// Random draws; one stream per purpose keeps layouts stable when code changes.
#[derive(Debug, Clone)]
pub(super) struct Rng(SplitMix64);

/// Distinct RNG stream identifiers across the tectonic pipeline so stages never collide.
pub(super) mod streams {
    pub(crate) const PLACE_CRATONS: u64 = 1;
    pub(crate) const ASSIGN_CONTINENTS: u64 = 2;
    pub(crate) const ADD_SLIVERS: u64 = 3;
    pub(crate) const DRIFT_FRAGMENTS: u64 = 4;
    pub(crate) const LAY_OUT_PLATES: u64 = 5;
    pub(crate) const JOIN_BLOCKS: u64 = 6;
    pub(crate) const WARP_INTERIORS: u64 = 7;
    pub(crate) const PLACE_HOTSPOTS: u64 = 8;
    pub(crate) const ADD_CONTINENT: u64 = 9;
    /// Base stream for hotspot chains (offset by hotspot index).
    pub(crate) const HOTSPOT_BASE: u64 = 100;
    /// Base stream for per-plate-pair subduction polarity (offset by `lo * 64 + hi`).
    pub(crate) const SUBDUCTION_PAIR_BASE: u64 = 10_000;
    /// Base stream for arc volcanoes (offset by the place on the boundary tracing mesh).
    pub(crate) const ARC_VOLCANO_BASE: u64 = 1_000_000;
}

/// Distinct 3D-noise seed salts (ASCII mnemonics) across tectonic stages.
pub(super) mod salts {
    pub(crate) const OUTLINE_COARSE: u64 = 0x6f75_746c; // "outl"
    pub(crate) const OUTLINE_FINE: u64 = 0x636f_6173; // "coas"
    pub(crate) const ARC_MATURITY: u64 = 0x6172_6373; // "arcs"
    pub(crate) const CRUST_IRREGULARITY: u64 = 0x6372_7573; // "crus"
    pub(crate) const SHELF_VARIATION: u64 = 0x7368_656c; // "shel"
    pub(crate) const INHERITED_ROUGHNESS: u64 = 0x696e_6865; // "inhe"
    pub(crate) const COURSE_BEND_NORTH: u64 = 0x6265_6e64; // "bend"
    pub(crate) const COURSE_BEND_EAST: u64 = 0x7475_726e; // "turn"
    pub(crate) const VALLEY_ROUGHNESS: u64 = 0x726f_7567; // "roug"
    pub(crate) const ROCK_BODIES: u64 = 0x726f_636b; // "rock"
}

impl Rng {
    pub(super) const fn new(seed: u64, stream: u64) -> Self {
        let start = splitmix64(seed ^ splitmix64(stream));
        Self(SplitMix64::new(start.wrapping_add(SPLITMIX64_STEP)))
    }

    /// Uniform draw in `[lo, hi)`.
    pub(super) fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.0.next_f64()
    }

    /// Uniform index in `0..n` (`n > 0`).
    pub(super) const fn index(&mut self, n: usize) -> usize {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the remainder is smaller than a usize"
        )]
        let i = (self.0.next_u64() % n as u64) as usize;
        i
    }

    /// Uniformly distributed point on the sphere.
    pub(super) fn point(&mut self) -> Vec3 {
        let z = self.range(-1.0, 1.0);
        let lon = self.range(0.0, std::f64::consts::TAU);
        let r = (1.0 - z * z).sqrt();
        [r * lon.cos(), r * lon.sin(), z]
    }

    /// Uniformly distributed unit tangent at `p`.
    pub(super) fn tangent(&mut self, p: Vec3) -> Vec3 {
        let helper = if p[2].abs() < 0.9 {
            [0.0, 0.0, 1.0]
        } else {
            [1.0, 0.0, 0.0]
        };
        let east = unit(cross(helper, p));
        let north = cross(p, east);
        let az = self.range(0.0, std::f64::consts::TAU);
        add_scaled(east.map(|c| c * az.cos()), north, az.sin())
    }
}

/// Fractal gradient noise whose octaves fade out below a given wavelength.
///
/// Octaves are never renormalized, so a finer grid adds detail and keeps the coarse shape.
#[derive(Debug, Clone, Copy)]
pub(super) struct Fractal {
    pub(super) noise: SphericalNoise,
    /// Wavelength of the first octave (`rad`).
    pub(super) wavelength_rad: f64,
    /// Amplitude ratio between successive octaves (each has half the wavelength).
    pub(super) gain: f64,
}

/// Shortest wavelength (`rad`) for sampling every requested octave at full strength.
pub(super) const NO_BAND_LIMIT_RAD: f64 = 1.0e-9;

impl Fractal {
    /// Sums octaves `first..last` with wavelength above `min_wavelength_rad`.
    pub(super) fn sample(&self, p: Vec3, first: u32, last: u32, min_wavelength_rad: f64) -> f64 {
        let mut sum = 0.0;
        for octave in first..last {
            let scale = f64::from(1_u32 << octave);
            let wavelength = self.wavelength_rad / scale;
            let weight = (wavelength / min_wavelength_rad - 1.0).clamp(0.0, 1.0);
            if weight <= 0.0 {
                break;
            }
            let offset = f64::from(octave) * 17.31;
            let amplitude = self.gain.powi(octave.cast_signed()) * weight;
            let freq = 1.0 / wavelength;
            sum += amplitude
                * self.noise.sample_3d(
                    p[0] * freq + offset,
                    p[1] * freq - offset * 0.61,
                    p[2] * freq + offset * 0.37,
                );
        }
        sum
    }
}
