//! Latitude-coarsening multilevel preconditioner for diffusion-dominated global solves.
//!
//! [`LinePreconditioner`] inverts each latitude row exactly but passes no information between
//! rows, so basin-scale errors cross the grid one row per Krylov iteration and iteration counts
//! grow with `height`. This V-cycle removes them on successively halved row counts instead.
//! Longitude is never coarsened: the row solves already handle it exactly, including zonal
//! advection and the polar aspect ratio.

use super::{FivePointSystem, INNER_PAR_MIN_CELLS, LinePreconditioner, SphericalGeometry};

/// Under-relaxation of the row-solve smoother (dimensionless). `2/3` is the standard damped-Jacobi
/// value: it damps every error mode that the next coarser level cannot represent by at least 3x.
const SMOOTHER_DAMPING: f64 = 2.0 / 3.0;

/// Rescaling of the aggregated north/south coupling (dimensionless). Merging row pairs doubles the
/// center-to-center distance, but summing the fine coefficients keeps the fine-grid distance and
/// so overestimates the meridional diffusive flux by exactly this factor's inverse.
const MERIDIONAL_COUPLING_SCALE: f64 = 0.5;

/// One grid level: its operator, row factorization, and restriction weights.
struct Level {
    system: FivePointSystem,
    smoother: LinePreconditioner,
    /// Weight of each row when its equations are summed into the next coarser level.
    row_weight: Vec<f64>,
    use_inner_par: bool,
}

impl Level {
    fn new(system: FivePointSystem, row_weight: Vec<f64>) -> Self {
        let use_inner_par = system.width * system.height >= INNER_PAR_MIN_CELLS;
        Self {
            smoother: LinePreconditioner::build(&system, use_inner_par),
            system,
            row_weight,
            use_inner_par,
        }
    }
}

/// Reusable V-cycle buffers for one [`Level`].
struct LevelScratch {
    residual: Vec<f64>,
    correction: Vec<f64>,
    /// Restricted right-hand side of the next coarser level, and its solution.
    coarse_rhs: Vec<f64>,
    coarse_x: Vec<f64>,
}

/// Reusable V-cycle buffers for every level of a [`MultilevelPreconditioner`].
pub(super) struct MultilevelScratch(Vec<LevelScratch>);

/// V-cycle over a hierarchy of row-aggregated operators, from the full grid down to one row.
pub(super) struct MultilevelPreconditioner {
    levels: Vec<Level>,
}

impl MultilevelPreconditioner {
    /// Builds the hierarchy for `finest`, an operator assembled on `geom` without meridional
    /// advection (see [`MERIDIONAL_COUPLING_SCALE`]).
    pub(super) fn build(finest: FivePointSystem, geom: &SphericalGeometry) -> Self {
        // Assembled equations are per unit area; area weights turn their sums into flux balances.
        let equator_area_m2 = geom.cell_area_m2(finest.height / 2);
        let area_weight = (0..finest.height)
            .map(|y| geom.cell_area_m2(y) / equator_area_m2)
            .collect();
        let mut level = Level::new(finest, area_weight);
        let mut levels = Vec::new();
        while level.system.height > 1 {
            let coarse = aggregate_row_pairs(&level.system, &level.row_weight);
            let unit_weight = vec![1.0; coarse.height];
            levels.push(level);
            level = Level::new(coarse, unit_weight);
        }
        levels.push(level);
        Self { levels }
    }

    /// The full-resolution operator.
    pub(super) fn finest(&self) -> &FivePointSystem {
        &self.levels[0].system
    }

    pub(super) fn scratch(&self) -> MultilevelScratch {
        let buffers = self.levels.iter().map(|level| {
            let n = level.system.width * level.system.height;
            let n_coarse = level.system.width * level.system.height.div_ceil(2);
            LevelScratch {
                residual: vec![0.0; n],
                correction: vec![0.0; n],
                coarse_rhs: vec![0.0; n_coarse],
                coarse_x: vec![0.0; n_coarse],
            }
        });
        MultilevelScratch(buffers.collect())
    }

    /// Applies one V-cycle, `out ≈ A^{-1} r` (deterministic: every row is computed independently).
    pub(super) fn apply(&self, r: &[f64], out: &mut [f64], scratch: &mut MultilevelScratch) {
        v_cycle(&self.levels, &mut scratch.0, r, out);
    }
}

/// One V-cycle with a damped row-solve sweep before and after the coarse-level correction.
fn v_cycle(levels: &[Level], scratch: &mut [LevelScratch], rhs: &[f64], x: &mut [f64]) {
    let (Some((level, coarser)), Some((buf, coarser_buf))) =
        (levels.split_first(), scratch.split_first_mut())
    else {
        return;
    };
    let (sys, par) = (&level.system, level.use_inner_par);

    level.smoother.apply(rhs, x, par);
    if coarser.is_empty() {
        return; // A single row is solved exactly.
    }
    for xi in x.iter_mut() {
        *xi *= SMOOTHER_DAMPING;
    }

    update_residual(level, rhs, x, &mut buf.residual);
    restrict_row_pairs(level, &buf.residual, &mut buf.coarse_rhs);
    v_cycle(coarser, coarser_buf, &buf.coarse_rhs, &mut buf.coarse_x);
    let w = sys.width;
    for (i, (xi, &active)) in x.iter_mut().zip(&sys.active).enumerate() {
        if active {
            *xi += buf.coarse_x[(i / w / 2) * w + i % w];
        }
    }

    update_residual(level, rhs, x, &mut buf.residual);
    level
        .smoother
        .apply(&buf.residual, &mut buf.correction, par);
    for (xi, &c) in x.iter_mut().zip(&buf.correction) {
        *xi += SMOOTHER_DAMPING * c;
    }
}

/// Computes `residual = rhs - A x`.
fn update_residual(level: &Level, rhs: &[f64], x: &[f64], residual: &mut [f64]) {
    level.system.matvec(x, residual, level.use_inner_par);
    for (res, &b) in residual.iter_mut().zip(rhs) {
        *res = b - *res;
    }
}

/// Sums weighted row pairs of `fine` into `coarse` (an odd last row is carried over alone).
fn restrict_row_pairs(level: &Level, fine: &[f64], coarse: &mut [f64]) {
    let w = level.system.width;
    coarse.fill(0.0);
    for (y, fine_row) in fine.chunks_exact(w).enumerate() {
        let weight = level.row_weight[y];
        let start = (y / 2) * w;
        for (dst, &val) in coarse[start..start + w].iter_mut().zip(fine_row) {
            *dst += weight * val;
        }
    }
}

/// Galerkin operator for corrections that are constant over each pair of rows, with the
/// meridional coupling rescaled to the coarse row spacing.
///
/// A coarse cell is active if either fine cell is. Couplings to Dirichlet cells stay on the
/// diagonal, so coastlines keep pinning the coarse correction to zero.
fn aggregate_row_pairs(fine: &FivePointSystem, row_weight: &[f64]) -> FivePointSystem {
    let (w, h) = (fine.width, fine.height.div_ceil(2));
    let n = w * h;
    let mut coarse = FivePointSystem {
        width: w,
        height: h,
        active: vec![false; n],
        diag: vec![0.0; n],
        east: vec![0.0; n],
        west: vec![0.0; n],
        north: vec![0.0; n],
        south: vec![0.0; n],
        rhs: Vec::new(),
    };
    for (y, &weight) in row_weight.iter().enumerate() {
        for x in 0..w {
            let i = y * w + x;
            if !fine.active[i] {
                continue;
            }
            let c = (y / 2) * w + x;
            // The face shared by the pair is interior to the coarse cell and cancels out.
            let (inner, outer, outer_dst) = if y % 2 == 0 {
                (fine.south[i], fine.north[i], &mut coarse.north[c])
            } else {
                (fine.north[i], fine.south[i], &mut coarse.south[c])
            };
            let outer_coarse = MERIDIONAL_COUPLING_SCALE * outer;
            *outer_dst += weight * outer_coarse;
            // Moving `outer - outer_coarse` onto the diagonal preserves the row sum.
            coarse.diag[c] += weight * (fine.diag[i] + inner + outer - outer_coarse);
            coarse.east[c] += weight * fine.east[i];
            coarse.west[c] += weight * fine.west[i];
            coarse.active[c] = true;
        }
    }
    for (diag, &active) in coarse.diag.iter_mut().zip(&coarse.active) {
        if !active {
            *diag = 1.0;
        }
    }
    coarse
}
