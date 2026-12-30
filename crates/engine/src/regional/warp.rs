//! Bends the world's smooth shapes into natural outlines.
//!
//! World cells cannot hold bays, headlands, or river bends smaller than themselves. The bends come
//! from noise at positions on the globe, so every region of a world bends the same coast alike.

use crate::noise::SphericalNoise;

use super::frame::{Vec3, normalized};

/// Seed of the bends. It is the same for all regions, whatever their variation.
const BEND_SEED: u64 = 0x6265_6e64_7265_6769;
/// Wavelength of the largest bends, in world cells.
const LONGEST_CELLS: f64 = 4.0;
/// Size of the largest bends in world cells, before noise (which rarely passes `0.5`).
const LARGEST_SHIFT_CELLS: f64 = 0.85;
/// Size of each octave relative to the one with twice its wavelength.
const GAIN: f64 = 0.45;
/// Rounds of the search for the place that bends to a given point.
const UNBEND_ROUNDS: u32 = 24;
/// Fewest cells of a grid in one bend.
const MIN_CELLS_PER_BEND: f64 = 4.0;

/// First octave that also makes coasts and rivers ragged; its wavelength is half a world cell.
const FIRST_RAGGED_OCTAVE: u32 = 3;
/// Size of the largest ragged shifts in world cells, before noise.
const RAGGED_SHIFT_CELLS: f64 = 0.12;
/// Size of each ragged octave relative to the one with twice its wavelength.
const RAGGED_GAIN: f64 = 0.62;

/// Octaves of bends or bumps, by their wavelength on a ladder shared by all regions of a world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Octaves {
    pub(super) first: u32,
    pub(super) end: u32,
}

/// Smooth shift of every point of the globe.
#[derive(Debug, Clone, Copy)]
pub(super) struct Bends {
    noise: [SphericalNoise; 3],
    /// Wavelength of the first octave (`rad`).
    longest_rad: f64,
    /// Shift of the first octave (`rad`).
    shift_rad: f64,
    /// Shift of the first ragged octave (`rad`).
    ragged_rad: f64,
}

impl Bends {
    /// `world_cell_rad` is the height of a world cell.
    pub(super) fn new(world_cell_rad: f64) -> Self {
        Self {
            noise: [1, 2, 3].map(|k| SphericalNoise::new(BEND_SEED.wrapping_add(k))),
            longest_rad: LONGEST_CELLS * world_cell_rad,
            shift_rad: LARGEST_SHIFT_CELLS * world_cell_rad,
            ragged_rad: RAGGED_SHIFT_CELLS * world_cell_rad,
        }
    }

    /// Octaves that cells of `cell_rad` can show.
    pub(super) fn octaves(&self, cell_rad: f64) -> Octaves {
        let mut end = 0;
        while self.longest_rad / f64::from(1_u32 << end) >= MIN_CELLS_PER_BEND * cell_rad {
            end += 1;
        }
        Octaves { first: 0, end }
    }

    /// Sum of the noise of some octaves at `p`, where `size_rad` gives the shift of each octave.
    fn sum(&self, p: Vec3, octaves: Octaves, size_rad: impl Fn(u32) -> f64) -> Vec3 {
        let mut sum = [0.0; 3];
        for octave in octaves.first..octaves.end {
            let frequency = f64::from(1_u32 << octave) / self.longest_rad;
            let q = p.map(|c| c * frequency + 7.3 * f64::from(octave));
            for (slot, noise) in sum.iter_mut().zip(&self.noise) {
                *slot += size_rad(octave) * noise.sample_3d(q[0], q[1], q[2]);
            }
        }
        sum
    }

    fn shift(&self, p: Vec3, octaves: Octaves) -> Vec3 {
        self.sum(p, octaves, |octave| {
            self.shift_rad * GAIN.powi(octave.cast_signed())
        })
    }

    /// Shift of coasts and rivers on top of the bends. It may fold the map over itself, which makes
    /// islets, spits, and river loops, so it must not be applied to heights.
    fn ragged_shift(&self, p: Vec3, octaves: Octaves) -> Vec3 {
        let ragged = Octaves {
            first: octaves.first.max(FIRST_RAGGED_OCTAVE),
            end: octaves.end,
        };
        // Bends use the same noise at the same place; far away, it is independent of them.
        let elsewhere = [-p[1], p[2], -p[0]];
        self.sum(elsewhere, ragged, |octave| {
            self.ragged_rad * RAGGED_GAIN.powi((octave - FIRST_RAGGED_OCTAVE).cast_signed())
        })
    }

    /// [`Self::source`] of ragged outlines.
    pub(super) fn ragged_source(&self, p: Vec3, octaves: Octaves) -> Vec3 {
        let shift = self.ragged_shift(p, octaves);
        self.source(normalized([0, 1, 2].map(|k| p[k] - shift[k])), octaves)
    }

    /// [`Self::bent`] for ragged outlines.
    pub(super) fn ragged(&self, source: Vec3, octaves: Octaves) -> Vec3 {
        let p = self.bent(source, octaves);
        let shift = self.ragged_shift(p, octaves);
        normalized([0, 1, 2].map(|k| p[k] + shift[k]))
    }

    /// Place on the smooth world that is found at `p` once it is bent.
    pub(super) fn source(&self, p: Vec3, octaves: Octaves) -> Vec3 {
        let shift = self.shift(p, octaves);
        normalized([0, 1, 2].map(|k| p[k] - shift[k]))
    }

    /// Where a place on the smooth world ends up: the inverse of [`Self::source`].
    pub(super) fn bent(&self, source: Vec3, octaves: Octaves) -> Vec3 {
        let mut p = source;
        for _ in 0..UNBEND_ROUNDS {
            let shift = self.shift(p, octaves);
            p = normalized([0, 1, 2].map(|k| source[k] + shift[k]));
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regional::frame::distance_km;

    #[test]
    fn bending_is_undone_by_its_source() {
        let world_cell_rad = std::f64::consts::PI / 512.0;
        let bends = Bends::new(world_cell_rad);
        let octaves = bends.octaves(world_cell_rad / 64.0);
        for i in 0..200 {
            let (lat, lon) = (f64::from(i) * 0.4 - 40.0, f64::from(i) * 1.7 - 170.0);
            let p = SphericalNoise::unit_sphere(lat.to_radians(), lon.to_radians());
            let bent = bends.bent(p, octaves);
            assert!(
                distance_km(bent, p) < 39.0,
                "moved by more than a world cell"
            );
            let error_km = distance_km(bends.source(bent, octaves), p);
            assert!(error_km < 1.0, "{error_km} km off at {lat},{lon}");
        }
    }
}
