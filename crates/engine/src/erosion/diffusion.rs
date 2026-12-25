//! Implicit, area-conserving diffusion on the sphere.

use rayon::prelude::*;

use crate::grid::Grid;

/// Row geometry of a latitude-longitude grid, with reusable transpose scratch space.
#[derive(Debug, Clone)]
pub(crate) struct Sphere {
    w: usize,
    h: usize,
    dy_m: f64,
    /// Zonal cell width at row centers (`m`).
    dx_m: Vec<f64>,
    /// Zonal cell width at the edge between row `y - 1` and row `y` (`m`); zero at the poles.
    edge_m: Vec<f64>,
    /// Flat column-major transpose scratch buffer (`w * h`), reused across calls.
    columns: Vec<f64>,
}

impl Sphere {
    pub(crate) fn new(grid: &Grid<f32>) -> Self {
        let (w, h) = (grid.width(), grid.height());
        let equator_m = 2.0 * h as f64 * grid.dy_m() / w as f64;
        let edge = |y: usize| {
            if y == 0 || y == h {
                0.0
            } else {
                equator_m * (std::f64::consts::PI * y as f64 / h as f64).sin()
            }
        };
        let edge_m: Vec<f64> = (0..=h).map(edge).collect();
        Self {
            w,
            h,
            dy_m: grid.dy_m(),
            dx_m: (0..h).map(|y| grid.dx_m(y)).collect(),
            edge_m,
            columns: vec![0.0; w * h],
        }
    }

    /// Spreads `field` for a time in which a point would diffuse with `spread_m2 = D × t` (`m²`).
    ///
    /// Solves along parallels, then along meridians. Both solves are implicit, so the narrow cells
    /// near the poles need no special treatment and any `spread_m2` is stable.
    pub(crate) fn diffuse(
        &mut self,
        field: &mut [f64],
        spread_m2: &(impl Fn(usize) -> f64 + Sync),
    ) {
        let (w, h) = (self.w, self.h);
        let dx_m = &self.dx_m;
        let edge_m = &self.edge_m;
        let dy_m = self.dy_m;
        field.par_chunks_exact_mut(w).enumerate().for_each_init(
            Solver::default,
            |solver, (y, row)| {
                let inv_dx2 = 1.0 / (dx_m[y] * dx_m[y]);
                solver.solve_ring(row, |x| {
                    let next = if x + 1 == w { 0 } else { x + 1 };
                    f64::midpoint(spread_m2(y * w + x), spread_m2(y * w + next)) * inv_dx2
                });
            },
        );

        let columns = &mut self.columns;
        columns.par_chunks_exact_mut(h).enumerate().for_each_init(
            Solver::default,
            |solver, (x, column)| {
                for (y, slot) in column.iter_mut().enumerate() {
                    *slot = field[y * w + x];
                }
                solver.solve_line(
                    column,
                    |y| dx_m[y] * dy_m,
                    |y| {
                        let (above, below) = (y * w + x, (y + 1) * w + x);
                        f64::midpoint(spread_m2(above), spread_m2(below)) * edge_m[y + 1] / dy_m
                    },
                );
            },
        );
        let columns: &[f64] = &self.columns;
        field
            .par_chunks_exact_mut(w)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, cell) in row.iter_mut().enumerate() {
                    *cell = columns[x * h + y];
                }
            });
    }
}

/// Scratch space for tridiagonal solves.
#[derive(Debug, Default)]
struct Solver {
    upper: Vec<f64>,
    correction: Vec<f64>,
}

impl Solver {
    /// Solves `area × u - div(link × grad u) = area × values` on an open line, where `link(i)`
    /// joins cells `i` and `i + 1`.
    fn solve_line(
        &mut self,
        values: &mut [f64],
        area: impl Fn(usize) -> f64,
        link: impl Fn(usize) -> f64,
    ) {
        let n = values.len();
        self.upper.clear();
        self.upper.resize(n, 0.0);
        let (mut below, mut previous) = (0.0, 0.0);
        for i in 0..n {
            let above = if i + 1 < n { link(i) } else { 0.0 };
            let a = area(i);
            let gain = if i > 0 { self.upper[i - 1] } else { 0.0 };
            let pivot = a + above + below * (1.0 - gain);
            values[i] = a.mul_add(values[i], below * previous) / pivot;
            self.upper[i] = above / pivot;
            previous = values[i];
            below = above;
        }
        for i in (0..n - 1).rev() {
            values[i] += self.upper[i] * values[i + 1];
        }
    }

    /// Solves `u - div(link × grad u) = values` on a closed ring, where `link(i)` joins cell `i`
    /// to the next one.
    fn solve_ring(&mut self, values: &mut [f64], link: impl Fn(usize) -> f64) {
        let n = values.len();
        // The link that closes the ring is a rank-one change to the open line (Sherman-Morrison).
        let wrap = link(n - 1);
        let mut correction = std::mem::take(&mut self.correction);
        correction.clear();
        correction.resize(n, 0.0);
        correction[0] = 1.0;
        correction[n - 1] = -1.0;
        self.solve_line(values, |_| 1.0, &link);
        self.solve_line(&mut correction, |_| 1.0, &link);
        let step = |v: &[f64]| v[0] - v[n - 1];
        let scale = wrap * step(values) / (1.0 + wrap * step(&correction));
        for (value, c) in values.iter_mut().zip(&correction) {
            *value -= scale * c;
        }
        self.correction = correction;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(grid: &Grid<f32>, field: &[f64]) -> f64 {
        field
            .iter()
            .enumerate()
            .map(|(i, v)| v * grid.cell_area_m2(i / grid.width()))
            .sum()
    }

    #[test]
    fn spreading_conserves_volume_and_wraps() {
        let grid = Grid::new(64, 32, 0.0_f32).expect("valid dimensions");
        let mut sphere = Sphere::new(&grid);
        let mut field = vec![0.0; 64 * 32];
        field[10 * 64] = 1_000.0;
        field[64 + 40] = 500.0;
        let before = volume(&grid, &field);
        // Uneven diffusivity, as in crustal flow.
        sphere.diffuse(&mut field, &|i| if i % 3 == 0 { 4.0e11 } else { 1.0e11 });
        let after = volume(&grid, &field);
        assert!(
            (after / before - 1.0).abs() < 2.0e-3,
            "{before} became {after}"
        );
        assert!(field.iter().all(|&v| (0.0..1_000.0).contains(&v)));
        assert!(field[10 * 64 + 63] > 1.0, "nothing crossed the date line");
    }

    #[test]
    fn a_level_field_stays_level() {
        let grid = Grid::new(64, 32, 0.0_f32).expect("valid dimensions");
        let mut field = vec![7.0; 64 * 32];
        Sphere::new(&grid).diffuse(&mut field, &|i| 1.0e10 * (1 + i % 5) as f64);
        assert!(field.iter().all(|v| (v - 7.0).abs() < 1.0e-9));
    }
}
