//! Self-contained, bit-for-bit deterministic 3D gradient noise evaluated on the unit sphere.
//!
//! Evaluating 3D noise on unit-sphere coordinates `(cos φ cos λ, cos φ sin λ, sin φ)` guarantees
//! zero seam at `±180°` longitude and zero polar pinching, with zero external dependencies.

/// 12 unit-cube edge midpoints (classic Perlin 3D gradient set, uniform isotropy).
const GRADIENTS_3D: [[f64; 3]; 12] = [
    [1.0, 1.0, 0.0],
    [-1.0, 1.0, 0.0],
    [1.0, -1.0, 0.0],
    [-1.0, -1.0, 0.0],
    [1.0, 0.0, 1.0],
    [-1.0, 0.0, 1.0],
    [1.0, 0.0, -1.0],
    [-1.0, 0.0, -1.0],
    [0.0, 1.0, 1.0],
    [0.0, -1.0, 1.0],
    [0.0, 1.0, -1.0],
    [0.0, -1.0, -1.0],
];

/// Deterministic 3D spherical noise generator driven by an explicit `u64` seed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SphericalNoise {
    seed: u64,
}

impl SphericalNoise {
    /// Creates a new noise generator from an explicit seed.
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self {
            seed: splitmix64(seed),
        }
    }

    /// Converts spherical `(lat_rad, lon_rad)` to unit Cartesian `[x, y, z]`.
    #[inline]
    #[must_use]
    pub fn unit_sphere(lat_rad: f64, lon_rad: f64) -> [f64; 3] {
        let cos_lat = lat_rad.cos();
        [
            cos_lat * lon_rad.cos(),
            cos_lat * lon_rad.sin(),
            lat_rad.sin(),
        ]
    }

    /// Evaluates smooth 3D gradient noise at `(x, y, z)`, returning values in roughly `[-1.0, 1.0]`.
    #[must_use]
    pub fn sample_3d(&self, x: f64, y: f64, z: f64) -> f64 {
        let [xf, yf, zf] = [x.floor(), y.floor(), z.floor()];
        #[expect(
            clippy::cast_possible_truncation,
            reason = "noise domain coordinates are well within i64 range"
        )]
        let [xi, yi, zi] = [xf, yf, zf].map(|v| v as i64);

        let dx = x - xf;
        let dy = y - yf;
        let dz = z - zf;

        let u = quintic_fade(dx);
        let v = quintic_fade(dy);
        let w = quintic_fade(dz);

        // The (x, y) half of each corner hash is shared by its two z corners.
        let h00 = hash_xy(self.seed, xi, yi);
        let h10 = hash_xy(self.seed, xi + 1, yi);
        let h01 = hash_xy(self.seed, xi, yi + 1);
        let h11 = hash_xy(self.seed, xi + 1, yi + 1);

        let c000 = grad_dot(hash_z(h00, zi), dx, dy, dz);
        let c100 = grad_dot(hash_z(h10, zi), dx - 1.0, dy, dz);
        let c010 = grad_dot(hash_z(h01, zi), dx, dy - 1.0, dz);
        let c110 = grad_dot(hash_z(h11, zi), dx - 1.0, dy - 1.0, dz);
        let c001 = grad_dot(hash_z(h00, zi + 1), dx, dy, dz - 1.0);
        let c101 = grad_dot(hash_z(h10, zi + 1), dx - 1.0, dy, dz - 1.0);
        let c011 = grad_dot(hash_z(h01, zi + 1), dx, dy - 1.0, dz - 1.0);
        let c111 = grad_dot(hash_z(h11, zi + 1), dx - 1.0, dy - 1.0, dz - 1.0);

        let x00 = lerp(c000, c100, u);
        let x10 = lerp(c010, c110, u);
        let x01 = lerp(c001, c101, u);
        let x11 = lerp(c011, c111, u);

        let y0 = lerp(x00, x10, v);
        let y1 = lerp(x01, x11, v);

        lerp(y0, y1, w)
    }

    /// Fractional Brownian Motion (`FBM`) evaluated on unit-sphere coordinates `[x, y, z]`.
    /// Normalized to approximately `[-1.0, 1.0]`.
    #[must_use]
    pub fn fbm_sphere(
        &self,
        xyz: [f64; 3],
        base_freq: f64,
        octaves: u32,
        lacunarity: f64,
        gain: f64,
    ) -> f64 {
        let mut freq = base_freq;
        let mut amp = 1.0;
        let mut sum = 0.0;
        let mut norm = 0.0;

        for oct in 0..octaves {
            let offset = f64::from(oct) * 19.37;
            let n = self.sample_3d(
                xyz[0] * freq + offset,
                xyz[1] * freq - offset * 0.73,
                xyz[2] * freq + offset * 0.41,
            );
            sum += n * amp;
            norm += amp;
            freq *= lacunarity;
            amp *= gain;
        }

        if norm > 0.0 { sum / norm } else { 0.0 }
    }

    /// Ridged multifractal noise evaluated on unit-sphere coordinates `[x, y, z]`.
    /// Returns values in `[0.0, 1.0]` with sharp tectonic mountain crests.
    #[must_use]
    pub fn ridged_sphere(
        &self,
        xyz: [f64; 3],
        base_freq: f64,
        octaves: u32,
        lacunarity: f64,
        gain: f64,
    ) -> f64 {
        let mut freq = base_freq;
        let mut amp = 1.0;
        let mut weight = 1.0;
        let mut sum = 0.0;
        let mut norm = 0.0;

        for oct in 0..octaves {
            let offset = f64::from(oct) * 31.17 + 7.13;
            let raw = self.sample_3d(
                xyz[0] * freq + offset,
                xyz[1] * freq + offset * 0.59,
                xyz[2] * freq - offset * 0.83,
            );
            let mut ridge = 1.0 - raw.abs().clamp(0.0, 1.0);
            ridge *= ridge;
            ridge *= weight;
            weight = (ridge * 1.8).clamp(0.0, 1.0);

            sum += ridge * amp;
            norm += amp;
            freq *= lacunarity;
            amp *= gain;
        }

        if norm > 0.0 {
            (sum / norm).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Applies 3D domain warping to unit-sphere coordinates before evaluating FBM,
    /// yielding organic coastlines and continental bays.
    #[must_use]
    pub fn warped_fbm_sphere(
        &self,
        xyz: [f64; 3],
        base_freq: f64,
        warp_strength: f64,
        octaves: u32,
    ) -> f64 {
        const WARP_OFFSETS: [[f64; 3]; 3] = [[5.2, 1.3, -2.7], [-3.8, 7.1, 4.4], [2.1, -6.4, 8.9]];
        let warp = WARP_OFFSETS.map(|[ox, oy, oz]| {
            self.fbm_sphere(
                [xyz[0] + ox, xyz[1] + oy, xyz[2] + oz],
                base_freq * 0.9,
                3,
                2.0,
                0.5,
            )
        });

        let warped = [0, 1, 2].map(|i| xyz[i] + warp_strength * warp[i]);
        self.fbm_sphere(warped, base_freq, octaves, 2.05, 0.5)
    }
}

/// Dot product of the hashed lattice gradient with the corner offset `(dx, dy, dz)`.
#[inline]
fn grad_dot(hash: u64, dx: f64, dy: f64, dz: f64) -> f64 {
    let g = GRADIENTS_3D[(hash % 12) as usize];
    g[0] * dx + g[1] * dy + g[2] * dz
}

/// Increment between successive `SplitMix64` states.
pub(crate) const SPLITMIX64_STEP: u64 = 0x9e37_79b9_7f4a_7c15;

/// Fast deterministic `SplitMix64` generator.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub(crate) const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    #[inline]
    pub(crate) const fn next_u64(&mut self) -> u64 {
        let draw = splitmix64(self.state);
        self.state = self.state.wrapping_add(SPLITMIX64_STEP);
        draw
    }

    /// Uniform `f64` in `[0.0, 1.0)`.
    #[inline]
    pub(crate) fn next_f64(&mut self) -> f64 {
        const INV: f64 = 1.0 / ((1_u64 << 53) as f64);
        ((self.next_u64() >> 11) as f64) * INV
    }
}

#[inline]
pub(crate) const fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(SPLITMIX64_STEP);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// First stage of the lattice hash: mixes the seed with the `(x, y)` lattice coordinates.
#[inline]
const fn hash_xy(seed: u64, x: i64, y: i64) -> u64 {
    let h = seed ^ x.cast_unsigned().wrapping_mul(0x9e37_79b1_85eb_ca87);
    splitmix64(h ^ y.cast_unsigned().wrapping_mul(0xc2b2_ae3d_27d4_eb4f))
}

/// Second stage of the lattice hash: finishes an `(x, y)` hash with the `z` coordinate.
#[inline]
const fn hash_z(hash_xy: u64, z: i64) -> u64 {
    splitmix64(hash_xy ^ z.cast_unsigned().wrapping_mul(0x1656_67b1_9e37_79f9))
}

#[inline]
fn quintic_fade(t: f64) -> f64 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spherical_noise_is_deterministic_and_seam_free() {
        let n1 = SphericalNoise::new(42);
        let n2 = SphericalNoise::new(42);
        let n3 = SphericalNoise::new(43);

        for lat_deg in [-85.0_f64, -30.0, 0.0, 45.0, 85.0] {
            let lat = lat_deg.to_radians();
            let west = SphericalNoise::unit_sphere(lat, (-180.0_f64).to_radians());
            let east = SphericalNoise::unit_sphere(lat, 180.0_f64.to_radians());

            let v_west = n1.fbm_sphere(west, 2.5, 5, 2.0, 0.5);
            let v_east = n2.fbm_sphere(east, 2.5, 5, 2.0, 0.5);
            assert!(v_west.is_finite());
            assert!((v_west - v_east).abs() < 1e-12, "seam at lat={lat_deg}");

            let r_west = n1.ridged_sphere(west, 3.5, 5, 2.0, 0.5);
            let r_east = n2.ridged_sphere(east, 3.5, 5, 2.0, 0.5);
            assert!((0.0..=1.0).contains(&r_west));
            assert!((r_west - r_east).abs() < 1e-12);

            // Different seed produces different output
            let v_diff = n3.fbm_sphere(west, 2.5, 5, 2.0, 0.5);
            assert!((v_west - v_diff).abs() > 1e-6);
        }
    }
}
