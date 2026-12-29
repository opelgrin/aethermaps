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

/// Unit vector at a latitude and longitude (`deg`).
pub(super) fn from_lat_lon_deg(lat_deg: f64, lon_deg: f64) -> Vec3 {
    let (sin_lat, cos_lat) = lat_deg.to_radians().sin_cos();
    let (sin_lon, cos_lon) = lon_deg.to_radians().sin_cos();
    [cos_lat * cos_lon, cos_lat * sin_lon, sin_lat]
}

/// Unit tangents at `p` pointing north and east. At a pole they follow the 0° meridian.
pub(super) fn north_east(p: Vec3) -> [Vec3; 2] {
    let lon = p[1].atan2(p[0]);
    let east = [-lon.sin(), lon.cos(), 0.0];
    [cross(p, east), east]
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

/// Point of the chord between `ends` nearest to `q`, on the sphere, and how far along it lies (`0..=1`).
#[inline]
pub(super) fn nearest_on_chord([a, b]: [Vec3; 2], q: Vec3) -> (Vec3, f64) {
    let along = sub(b, a);
    let t = (dot(sub(q, a), along) / dot(along, along).max(1.0e-12)).clamp(0.0, 1.0);
    (unit(add_scaled(a, along, t)), t)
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

    /// Shortest rotation that carries unit vector `from` onto `to`.
    pub(super) fn between(from: Vec3, to: Vec3) -> Self {
        // Every direction is equally short to the opposite point, so any tangent will do there.
        let dir = if norm(cross(from, to)) > 1.0e-9 {
            tangent_towards(from, to)
        } else {
            north_east(from)[0]
        };
        Self::about(cross(from, dir), angle(from, to))
    }

    /// Whether this is a proper rotation up to rounding.
    pub(super) fn is_valid(&self) -> bool {
        /// Rounding error allowed after thousands of compositions.
        const TOLERANCE: f64 = 1.0e-6;
        let [x, y, z] = self.0;
        let near = |a: f64, b: f64| (a - b).abs() < TOLERANCE;
        near(norm(x), 1.0)
            && near(norm(y), 1.0)
            && near(dot(x, y), 0.0)
            && norm(sub(cross(x, y), z)) < TOLERANCE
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

/// Equiangular cubed-sphere face index and normalized `(u, v)` coordinates in `[0, 1]`.
#[inline]
fn cube_face_uv(p: Vec3) -> (usize, f64, f64) {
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
    let to_unit =
        |t: f64| f64::midpoint(t.atan() / std::f64::consts::FRAC_PI_4, 1.0).clamp(0.0, 1.0);
    (face, to_unit(a), to_unit(b))
}

/// Quad index containing `p` in a [`SphereMesh`] with `n x n` quads per face (inverse of [`cube_point`]).
pub(super) fn cube_cell(n: usize, p: Vec3) -> usize {
    let (face, u, v) = cube_face_uv(p);
    let cell = |t: f64| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "t is clamped to 0..=1"
        )]
        let i = (t * n as f64) as usize;
        i.min(n - 1)
    };
    face * n * n + cell(v) * n + cell(u)
}

/// Bilinearly samples a scalar field stored at the vertices of `SphereMesh::new(n)` at unit vector `p`.
#[inline]
pub(super) fn sample_cube_bilinear(values: &[f32], n: usize, p: Vec3) -> f64 {
    let (face, u, v) = cube_face_uv(p);
    let (fx, fy) = (u * n as f64, v * n as f64);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "fx and fy are bounded by 0..=n"
    )]
    let (i, j) = ((fx as usize).min(n - 1), (fy as usize).min(n - 1));
    let (tx, ty) = (fx - i as f64, fy - j as f64);
    let stride = n + 1;
    let base = face * stride * stride + j * stride + i;
    let v00 = f64::from(values[base]);
    let v10 = f64::from(values[base + 1]);
    let v01 = f64::from(values[base + stride]);
    let v11 = f64::from(values[base + stride + 1]);
    let top = v00 + (v10 - v00) * tx;
    let bottom = v01 + (v11 - v01) * tx;
    top + (bottom - top) * ty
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

/// Cells of about `cell_rad` with their share of the sphere's area, wherever `is_near` says so. It is
/// asked about points with the size (`rad`) of the ground they stand for.
pub(super) fn cells_near(
    cell_rad: f64,
    is_near: impl Fn(Vec3, f64) -> bool + Sync,
) -> Vec<(Vec3, f64)> {
    /// Quads per cube face that are looked at first.
    const COARSE_N: usize = 24;
    /// Width of such a quad, and a bound on the distance from its center to its corners (`rad`).
    const COARSE_RAD: f64 = std::f64::consts::FRAC_PI_2 / COARSE_N as f64;
    let coarse = 2.0 / COARSE_N as f64;
    let parts = (COARSE_RAD / cell_rad).ceil().max(1.0);
    let fine = coarse / parts;
    let steps = || std::iter::successors(Some(0.0), |i| Some(i + 1.0)).take_while(|&i| i < parts);
    (0..6 * COARSE_N * COARSE_N)
        .into_par_iter()
        .flat_map_iter(|quad| {
            let (face, cell) = (quad / (COARSE_N * COARSE_N), quad % (COARSE_N * COARSE_N));
            let corner = [cell % COARSE_N, cell / COARSE_N].map(|i| i as f64 * coarse - 1.0);
            let [u, v] = corner.map(|c| c + 0.5 * coarse);
            let near = is_near(cube_point(face, u, v), COARSE_RAD);
            let rows = near.then(|| steps().flat_map(move |j| steps().map(move |i| [i, j])));
            rows.into_iter().flatten().map(move |at| {
                let [u, v] = [0, 1].map(|k| corner[k] + at[k] * fine);
                let [a, b, c, d] = [(u, v), (u + fine, v + fine), (u + fine, v), (u, v + fine)]
                    .map(|(u, v)| cube_point(face, u, v));
                // Half the product of the diagonals, over the area of the sphere.
                let area = norm(cross(sub(b, a), sub(d, c))) / (8.0 * std::f64::consts::PI);
                (cube_point(face, u + 0.5 * fine, v + 0.5 * fine), area)
            })
        })
        .filter(|&(p, _)| is_near(p, 0.0))
        .collect()
}

/// Value below which `quantile` of the total weight lies (expected `O(N)` 3-way weighted quickselect).
pub(super) fn weighted_quantile(mut samples: Vec<(f64, f64)>, quantile: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let total: f64 = samples.iter().map(|&(_, w)| w).sum();
    let target = quantile.clamp(0.0, 1.0) * total;
    weighted_select(&mut samples, target)
}

/// Exact weighted quantile over a `w x h` grid whose cells in row `y` all share `row_weights[y]`.
///
/// Uses a single parallel 1024-bucket histogram to bracket the winning bucket without allocating a
/// full `(value, weight)` vector, then runs exact [`weighted_select`] on that tiny bucket alone.
pub(super) fn weighted_quantile_by_row<T: Copy + Sync + Into<f64>>(
    values: &[T],
    w: usize,
    row_weights: &[f64],
    quantile: f64,
) -> f64 {
    const BINS: usize = 1024;
    if values.is_empty() {
        return 0.0;
    }
    let (min_v, max_v) = values
        .par_iter()
        .fold(
            || (f64::INFINITY, f64::NEG_INFINITY),
            |(lo, hi), &v| {
                let v = v.into();
                (lo.min(v), hi.max(v))
            },
        )
        .reduce(
            || (f64::INFINITY, f64::NEG_INFINITY),
            |(lo_a, hi_a), (lo_b, hi_b)| (lo_a.min(lo_b), hi_a.max(hi_b)),
        );
    let span = max_v - min_v;
    if !span.is_finite() || span <= 0.0 {
        return min_v;
    }
    let inv_span = BINS as f64 / span;
    let bin_of = |v: f64| -> usize {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 0..BINS"
        )]
        let b = ((v - min_v) * inv_span).clamp(0.0, (BINS - 1) as f64) as usize;
        b
    };

    let hist = values
        .par_chunks_exact(w)
        .enumerate()
        .fold(
            || vec![0.0_f64; BINS],
            |mut bins, (y, row)| {
                let area = row_weights[y];
                for &v in row {
                    bins[bin_of(v.into())] += area;
                }
                bins
            },
        )
        .reduce(
            || vec![0.0_f64; BINS],
            |mut a, b| {
                for (x, y) in a.iter_mut().zip(b) {
                    *x += y;
                }
                a
            },
        );

    let total: f64 = hist.iter().sum();
    let target = quantile.clamp(0.0, 1.0) * total;
    let mut before = 0.0;
    let mut target_bin = BINS - 1;
    for (b, &w_bin) in hist.iter().enumerate() {
        if before + w_bin >= target {
            target_bin = b;
            break;
        }
        before += w_bin;
    }

    let mut bucket: Vec<(f64, f64)> = values
        .par_chunks_exact(w)
        .enumerate()
        .fold(Vec::new, |mut acc, (y, row)| {
            let area = row_weights[y];
            for &v in row {
                let vf = v.into();
                if bin_of(vf) == target_bin {
                    acc.push((vf, area));
                }
            }
            acc
        })
        .reduce(Vec::new, |mut a, b| {
            a.extend(b);
            a
        });
    if bucket.is_empty() {
        return max_v;
    }
    let bucket_total: f64 = bucket.iter().map(|&(_, area)| area).sum();
    let remaining = (target - before).clamp(0.0, bucket_total);
    weighted_select(&mut bucket, remaining)
}

/// Exact `O(N)` 3-way weighted quickselect on `(value, weight)` pairs.
fn weighted_select(mut slice: &mut [(f64, f64)], mut target: f64) -> f64 {
    loop {
        let len = slice.len();
        if len <= 64 {
            slice.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            let mut cum = 0.0;
            for &(value, weight) in slice.iter() {
                cum += weight;
                if cum >= target {
                    return value;
                }
            }
            return slice.last().map_or(0.0, |&(value, _)| value);
        }
        let pivot = median3(slice[0].0, slice[len / 2].0, slice[len - 1].0);
        let (mut lt, mut i, mut gt) = (0_usize, 0_usize, len);
        let (mut w_lt, mut w_eq) = (0.0_f64, 0.0_f64);
        while i < gt {
            let (v, w) = slice[i];
            match v.total_cmp(&pivot) {
                std::cmp::Ordering::Less => {
                    slice.swap(lt, i);
                    w_lt += w;
                    lt += 1;
                    i += 1;
                }
                std::cmp::Ordering::Equal => {
                    w_eq += w;
                    i += 1;
                }
                std::cmp::Ordering::Greater => {
                    gt -= 1;
                    slice.swap(i, gt);
                }
            }
        }
        if target <= w_lt && lt > 0 {
            slice = &mut slice[..lt];
        } else if target <= w_lt + w_eq || gt == len {
            return pivot;
        } else {
            target -= w_lt + w_eq;
            slice = &mut slice[gt..];
        }
    }
}

#[inline]
fn median3(a: f64, b: f64, c: f64) -> f64 {
    let cmp = |x: f64, y: f64| x.total_cmp(&y).is_le();
    if cmp(a, b) {
        if cmp(b, c) {
            b
        } else if cmp(a, c) {
            c
        } else {
            a
        }
    } else if cmp(a, c) {
        a
    } else if cmp(b, c) {
        c
    } else {
        b
    }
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

    #[test]
    fn weighted_quantiles_match_exact_sort() {
        let (w, h) = (64, 32);
        let row_weights: Vec<f64> = (0..h).map(|y| 1.0 + (y as f64 * 0.1).sin().abs()).collect();
        let values: Vec<f64> = (0..w * h)
            .map(|i| {
                // Mix continuous values with repeated plateaus to exercise 3-way tie handling.
                if i % 7 == 0 {
                    0.0
                } else {
                    ((i * 37 % 997) as f64 - 400.0) * 1.3
                }
            })
            .collect();
        let pairs: Vec<(f64, f64)> = values
            .iter()
            .enumerate()
            .map(|(i, &v)| (v, row_weights[i / w]))
            .collect();
        let mut sorted = pairs.clone();
        sorted.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let total: f64 = sorted.iter().map(|&(_, wt)| wt).sum();

        for q in [0.0, 0.1, 0.35, 0.5, 0.71, 0.99, 1.0] {
            let target = q * total;
            let mut cum = 0.0;
            let expected = sorted
                .iter()
                .find(|&&(_, wt)| {
                    cum += wt;
                    cum >= target
                })
                .map_or(sorted.last().unwrap().0, |&(v, _)| v);
            let got_select = weighted_quantile(pairs.clone(), q);
            let got_row = weighted_quantile_by_row(&values, w, &row_weights, q);
            assert!(
                (got_select - expected).abs() < 1e-12,
                "q={q}: select={got_select} vs expected={expected}"
            );
            assert!(
                (got_row - expected).abs() < 1e-12,
                "q={q}: row={got_row} vs expected={expected}"
            );
        }
    }
}
