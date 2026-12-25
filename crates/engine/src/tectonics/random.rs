//! Deterministic random draws and band-limited fractal noise.

use crate::noise::{SPLITMIX64_STEP, SphericalNoise, SplitMix64, splitmix64};

use super::sphere::{Vec3, add_scaled, cross, unit};

/// Random draws; one stream per purpose keeps layouts stable when code changes.
#[derive(Debug, Clone)]
pub(super) struct Rng(SplitMix64);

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
