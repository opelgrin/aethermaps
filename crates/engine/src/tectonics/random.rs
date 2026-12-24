//! Deterministic random draws and band-limited fractal noise.

use crate::noise::{SphericalNoise, splitmix64};

use super::sphere::{Vec3, add_scaled, cross, unit};

/// Small counter-based generator; one stream per purpose keeps layouts stable when code changes.
#[derive(Debug, Clone)]
pub(super) struct Rng {
    state: u64,
}

impl Rng {
    pub(super) const fn new(seed: u64, stream: u64) -> Self {
        Self {
            state: splitmix64(seed ^ splitmix64(stream)),
        }
    }

    const fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        splitmix64(self.state)
    }

    /// Uniform draw in `[lo, hi)`.
    pub(super) fn range(&mut self, lo: f64, hi: f64) -> f64 {
        let unit_draw = (self.next_u64() >> 11) as f64 / (1_u64 << 53) as f64;
        lo + (hi - lo) * unit_draw
    }

    /// Uniform index in `0..n` (`n > 0`).
    pub(super) const fn index(&mut self, n: usize) -> usize {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the remainder is smaller than a usize"
        )]
        let i = (self.next_u64() % n as u64) as usize;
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

/// Octaves cover the first wavelength down to well below a `4096`-column cell.
const MAX_OCTAVES: u32 = 12;

impl Fractal {
    /// Sums octaves `first..` with wavelength above `min_wavelength_rad`.
    pub(super) fn sample(&self, p: Vec3, first: u32, last: u32, min_wavelength_rad: f64) -> f64 {
        let mut sum = 0.0;
        for octave in first..last.min(MAX_OCTAVES) {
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
