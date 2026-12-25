//! Unit-sphere vectors, rotations, and an equiangular cubed-sphere sampler.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Cartesian vector; positions are unit vectors.
pub(super) type Vec3 = [f64; 3];

/// Mean Earth radius (`km`), used to convert between arc length and angle.
pub(super) use crate::grid::EARTH_RADIUS_KM as RADIUS_KM;

/// Converts a surface distance (`km`) into an arc angle (`rad`).
pub(super) const fn km_to_rad(km: f64) -> f64 {
    km / RADIUS_KM
}

#[inline]
pub(super) fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
pub(super) fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
pub(super) fn add_scaled(a: Vec3, b: Vec3, s: f64) -> Vec3 {
    [a[0] + b[0] * s, a[1] + b[1] * s, a[2] + b[2] * s]
}

#[inline]
pub(super) fn sub(a: Vec3, b: Vec3) -> Vec3 {
    add_scaled(a, b, -1.0)
}

#[inline]
pub(super) fn norm(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

/// Normalizes `a`, falling back to the north pole for a zero vector.
#[inline]
pub(super) fn unit(a: Vec3) -> Vec3 {
    let len = norm(a);
    if len > 1.0e-12 {
        a.map(|c| c / len)
    } else {
        [0.0, 0.0, 1.0]
    }
}

/// Unit vector halfway between two others.
#[inline]
pub(super) fn midpoint(a: Vec3, b: Vec3) -> Vec3 {
    unit(add_scaled(a, b, 1.0))
}

/// Latitude and longitude (`deg`) of the direction `p`, which may have any length.
#[must_use]
pub fn lat_lon_deg([x, y, z]: [f64; 3]) -> (f64, f64) {
    (z.atan2(x.hypot(y)).to_degrees(), y.atan2(x).to_degrees())
}

/// Great-circle angle (`rad`) between two unit vectors, accurate at every separation.
#[inline]
pub(super) fn angle(a: Vec3, b: Vec3) -> f64 {
    2.0 * (0.5 * norm(sub(a, b))).min(1.0).asin()
}

/// Unit tangent at `from` pointing along the great circle towards `to`.
pub(super) fn tangent_towards(from: Vec3, to: Vec3) -> Vec3 {
    unit(add_scaled(to, from, -dot(from, to)))
}

/// Moves `p` along unit tangent `dir` by `angle_rad`.
pub(super) fn walk(p: Vec3, dir: Vec3, angle_rad: f64) -> Vec3 {
    let (s, c) = angle_rad.sin_cos();
    unit(add_scaled(p.map(|v| v * c), dir, s))
}

/// Proper rotation stored as a row-major orthonormal matrix.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rotation([[f64; 3]; 3]);

impl Rotation {
    /// The rotation that leaves every point in place.
    pub const IDENTITY: Self = Self([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);

    /// Right-handed rotation by `angle_rad` about unit `axis` (Rodrigues' formula).
    #[must_use]
    pub fn about(axis: [f64; 3], angle_rad: f64) -> Self {
        let [x, y, z] = axis;
        let (s, c) = angle_rad.sin_cos();
        let t = 1.0 - c;
        Self([
            [t * x * x + c, t * x * y - s * z, t * x * z + s * y],
            [t * x * y + s * z, t * y * y + c, t * y * z - s * x],
            [t * x * z - s * y, t * y * z + s * x, t * z * z + c],
        ])
    }

    /// Rotates `v` forwards.
    #[inline]
    #[must_use]
    pub fn apply(&self, v: [f64; 3]) -> [f64; 3] {
        self.0.map(|row| dot(row, v))
    }

    /// Rotates `v` backwards (by the inverse rotation).
    #[inline]
    #[must_use]
    pub fn apply_inverse(&self, v: [f64; 3]) -> [f64; 3] {
        let m = &self.0;
        [0, 1, 2].map(|c| m[0][c] * v[0] + m[1][c] * v[1] + m[2][c] * v[2])
    }

    /// Composition that applies `self` first and `next` second.
    #[must_use]
    pub fn then(&self, next: &Self) -> Self {
        let cols = [0, 1, 2].map(|c| next.apply([self.0[0][c], self.0[1][c], self.0[2][c]]));
        Self([0, 1, 2].map(|r| [cols[0][r], cols[1][r], cols[2][r]]))
    }
}

/// Point of an equiangular cubed sphere at face coordinates `(u, v)` in `[-1, 1]`.
fn cube_point(face: usize, u: f64, v: f64) -> Vec3 {
    let (a, b) = (
        (u * std::f64::consts::FRAC_PI_4).tan(),
        (v * std::f64::consts::FRAC_PI_4).tan(),
    );
    unit(match face {
        0 => [1.0, a, b],
        1 => [-a, 1.0, b],
        2 => [-1.0, -a, b],
        3 => [a, -1.0, b],
        4 => [-b, a, 1.0],
        _ => [b, a, -1.0],
    })
}

/// Quad index containing `p` in a [`SphereMesh`] with `n x n` quads per face (inverse of [`cube_point`]).
pub(super) fn cube_cell(n: usize, p: Vec3) -> usize {
    let [x, y, z] = p;
    let (ax, ay, az) = (x.abs(), y.abs(), z.abs());
    let (face, a, b) = if ax >= ay && ax >= az {
        if x > 0.0 {
            (0, y / x, z / x)
        } else {
            (2, y / x, -z / x)
        }
    } else if ay >= az {
        if y > 0.0 {
            (1, -x / y, z / y)
        } else {
            (3, -x / y, -z / y)
        }
    } else if z > 0.0 {
        (4, y / z, -x / z)
    } else {
        (5, -y / z, -x / z)
    };
    let cell = |t: f64| {
        let u = f64::midpoint(t.atan() / std::f64::consts::FRAC_PI_4, 1.0);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "u is clamped to 0..=1"
        )]
        let i = (u.clamp(0.0, 1.0) * n as f64) as usize;
        i.min(n - 1)
    };
    face * n * n + cell(b) * n + cell(a)
}

/// Near-uniform triangle mesh and equal-role sample points covering the sphere without poles.
///
/// Used for every global integral and boundary trace, so those never depend on the raster grid.
#[derive(Debug, Clone)]
pub(super) struct SphereMesh {
    n: usize,
    /// `(n + 1)²` vertices per face, faces in order.
    pub(super) vertices: Vec<Vec3>,
}

impl SphereMesh {
    /// Builds a mesh with `n x n` quads on each of the six cube faces.
    pub(super) fn new(n: usize) -> Self {
        let step = 2.0 / n as f64;
        let vertices = (0..6)
            .flat_map(|face| (0..=n).flat_map(move |j| (0..=n).map(move |i| (face, i, j))))
            .map(|(face, i, j)| cube_point(face, i as f64 * step - 1.0, j as f64 * step - 1.0))
            .collect();
        Self { n, vertices }
    }

    /// Triangles as vertex index triples (two per quad).
    pub(super) fn triangles(&self) -> impl Iterator<Item = [usize; 3]> + '_ {
        let (n, row) = (self.n, self.n + 1);
        (0..6 * n * n).flat_map(move |quad| {
            let (face, cell) = (quad / (n * n), quad % (n * n));
            let a = face * row * row + (cell / n) * row + cell % n;
            [[a, a + 1, a + row + 1], [a, a + row + 1, a + row]]
        })
    }

    /// Quad centers with their share of the sphere's area (weights sum to `1`).
    pub(super) fn cells(&self) -> Vec<(Vec3, f64)> {
        let mut cells: Vec<(Vec3, f64)> = Vec::with_capacity(6 * self.n * self.n);
        let mut half = None;
        for [a, b, c] in self.triangles() {
            let [a, b, c] = [a, b, c].map(|i| self.vertices[i]);
            let area = 0.5 * norm(cross(sub(b, a), sub(c, a)));
            let sum = [0, 1, 2].map(|i| a[i] + b[i] + c[i]);
            match half.take() {
                None => half = Some((sum, area)),
                Some((first, first_area)) => {
                    cells.push((unit(add_scaled(first, sum, 1.0)), first_area + area));
                }
            }
        }
        let total: f64 = cells.iter().map(|&(_, a)| a).sum();
        for cell in &mut cells {
            cell.1 /= total;
        }
        cells
    }
}

/// Value below which `quantile` of the total weight lies.
pub(super) fn weighted_quantile(mut samples: Vec<(f64, f64)>, quantile: f64) -> f64 {
    // Ties are ordered by weight as well, so threads cannot change the running sum.
    samples.par_sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let total: f64 = samples.iter().map(|&(_, w)| w).sum();
    let target = quantile.clamp(0.0, 1.0) * total;
    let mut cum = 0.0;
    for &(value, weight) in &samples {
        cum += weight;
        if cum >= target {
            return value;
        }
    }
    samples.last().map_or(0.0, |&(value, _)| value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotations_compose_and_invert() {
        let a = Rotation::about(unit([1.0, 2.0, -0.5]), 0.7);
        let b = Rotation::about(unit([-0.3, 0.1, 1.0]), -1.9);
        let p = unit([0.2, -0.9, 0.4]);
        assert!(angle(a.then(&b).apply(p), b.apply(a.apply(p))) < 1e-12);
        assert!(angle(a.apply_inverse(a.apply(p)), p) < 1e-12);
    }

    #[test]
    fn cube_cell_matches_mesh_centers() {
        for (i, (center, _)) in SphereMesh::new(24).cells().iter().enumerate() {
            assert_eq!(cube_cell(24, *center), i);
        }
    }

    #[test]
    fn mesh_covers_the_sphere_evenly() {
        let cells = SphereMesh::new(24).cells();
        assert_eq!(cells.len(), 6 * 24 * 24);
        let mean = 1.0 / cells.len() as f64;
        assert!(cells.iter().all(|&(_, w)| w > 0.6 * mean && w < 1.6 * mean));
        // A symmetric covering has its centre of mass at the origin and equal second moments.
        for axis in 0..3 {
            let first: f64 = cells.iter().map(|&(p, w)| p[axis] * w).sum();
            let second: f64 = cells.iter().map(|&(p, w)| p[axis] * p[axis] * w).sum();
            assert!(first.abs() < 1e-9);
            assert!((second - 1.0 / 3.0).abs() < 2e-3);
        }
    }
}
