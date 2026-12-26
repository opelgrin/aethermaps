//! Shared spherical finite-volume advection–diffusion–reaction PDE solver.
//!
//! Solves steady-state 2D elliptic PDEs on the universal AetherMaps equirectangular grid:
//! - `y = 0` is North (`+90°`), `y = height - 1` is South (`-90°`)
//! - `x = 0` is West (`-180°`), `x = width - 1` is East (`+180°`), wrapping modulo `width`
//! - Velocity components follow standard geophysical sign conventions:
//!   `u_mps > 0` is Eastward (`+x`), and `v_mps > 0` is Northward (`-y`, toward `y - 1`).
//!
//! All four global PDEs in Phase 1 (Stommel ocean vorticity, monthly SST advection–diffusion,
//! monthly land temperature advection–diffusion, and synoptic moisture transport) reduce to this
//! single 5-point spherical operator with per-cell boundary kinds and a cyclic-tridiagonal
//! longitude-line preconditioned BiCGSTAB solver that eliminates polar aspect-ratio stiffness.
//! The Stommel solve, whose weak damping couples whole ocean basins, additionally coarsens latitude
//! (see `multilevel`) so its iteration count does not grow with resolution.

mod multilevel;

use std::f64::consts::PI;

use rayon::prelude::*;

use crate::climate::{MIN_SIM_HEIGHT, MIN_SIM_WIDTH};
use crate::error::EngineError;
use crate::grid::{EARTH_RADIUS_M, Grid, lat_deg_for_row};

use multilevel::MultilevelPreconditioner;

/// Discretization form of the advection operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdvectionForm {
    /// Non-conservative upwind form `u · ∇q`.
    ///
    /// Preserves constant fields and satisfies the discrete maximum principle even when
    /// `∇ · u != 0` (ideal for temperature advection and Stommel vorticity).
    Advective,
    /// Flux-conservative finite-volume upwind form `∇ · (u q)`.
    ///
    /// Conserves global area-weighted integrals identically across interior faces (ideal for
    /// mass/moisture transport where convergence acts as a local concentration term).
    Conservative,
}

/// Per-cell boundary condition kind for the spherical PDE solver.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CellKind {
    /// Active interior cell whose value is solved by the PDE.
    Active,
    /// Fixed-value boundary cell (`q = value`, e.g. `ψ = 0` on land or `T = SST` on ocean).
    Dirichlet(f64),
    /// Inactive wall cell with zero diffusive and advective flux across adjacent faces
    /// (e.g. land cells during the ocean SST solve).
    NeumannWall,
}

/// Precomputed spherical finite-volume metric tables for a `(width, height)` grid.
#[derive(Debug, Clone, PartialEq)]
pub struct SphericalGeometry {
    width: usize,
    height: usize,
    dlon_rad: f64,
    dlat_rad: f64,
    dy_m: f64,
    east_west_face_len_m: f64,
    lat_rad: Vec<f64>,
    cos_lat: Vec<f64>,
    dx_m: Vec<f64>,
    cell_area_m2: Vec<f64>,
    north_face_len_m: Vec<f64>,
    south_face_len_m: Vec<f64>,
}

impl SphericalGeometry {
    /// Precomputes exact spherical finite-volume areas and face lengths for `(width, height)`.
    pub fn new(width: usize, height: usize) -> Result<Self, EngineError> {
        if width < MIN_SIM_WIDTH || height < MIN_SIM_HEIGHT {
            return Err(EngineError::InvalidDimensions { width, height });
        }

        let dlon_rad = 2.0 * PI / width as f64;
        let dlat_rad = PI / height as f64;
        let dy_m = EARTH_RADIUS_M * dlat_rad;
        let east_west_face_len_m = dy_m;

        // Meridional face latitudes `k = 0..=height`, with exact zero length at both poles.
        let mut meridional_face_len_m = Vec::with_capacity(height + 1);
        let mut meridional_face_sin = Vec::with_capacity(height + 1);
        for k in 0..=height {
            if k == 0 {
                meridional_face_len_m.push(0.0);
                meridional_face_sin.push(1.0);
            } else if k == height {
                meridional_face_len_m.push(0.0);
                meridional_face_sin.push(-1.0);
            } else {
                let lat_face = 0.5 * PI - (k as f64) * dlat_rad;
                meridional_face_len_m.push(EARTH_RADIUS_M * lat_face.cos() * dlon_rad);
                meridional_face_sin.push(lat_face.sin());
            }
        }

        let mut lat_rad = Vec::with_capacity(height);
        let mut cos_lat = Vec::with_capacity(height);
        let mut dx_m = Vec::with_capacity(height);
        let mut cell_area_m2 = Vec::with_capacity(height);
        let mut north_face_len_m = Vec::with_capacity(height);
        let mut south_face_len_m = Vec::with_capacity(height);

        let r2_dlon = EARTH_RADIUS_M * EARTH_RADIUS_M * dlon_rad;
        for y in 0..height {
            let phi = lat_deg_for_row(y, height).to_radians();
            let c = phi.cos();
            lat_rad.push(phi);
            cos_lat.push(c);
            dx_m.push(EARTH_RADIUS_M * c * dlon_rad);
            cell_area_m2.push(r2_dlon * (meridional_face_sin[y] - meridional_face_sin[y + 1]));
            north_face_len_m.push(meridional_face_len_m[y]);
            south_face_len_m.push(meridional_face_len_m[y + 1]);
        }

        Ok(Self {
            width,
            height,
            dlon_rad,
            dlat_rad,
            dy_m,
            east_west_face_len_m,
            lat_rad,
            cos_lat,
            dx_m,
            cell_area_m2,
            north_face_len_m,
            south_face_len_m,
        })
    }

    /// Grid width (longitude columns).
    #[must_use]
    pub const fn width(&self) -> usize {
        self.width
    }

    /// Grid height (latitude rows).
    #[must_use]
    pub const fn height(&self) -> usize {
        self.height
    }

    /// Zonal angular spacing (`Δλ` in radians).
    #[must_use]
    pub const fn dlon_rad(&self) -> f64 {
        self.dlon_rad
    }

    /// Meridional angular spacing (`Δφ` in radians).
    #[must_use]
    pub const fn dlat_rad(&self) -> f64 {
        self.dlat_rad
    }

    /// Meridional center-to-center distance (`R Δφ` in meters).
    #[must_use]
    pub const fn dy_m(&self) -> f64 {
        self.dy_m
    }

    /// Cell-center latitude in radians for row `y`.
    #[inline]
    #[must_use]
    pub fn lat_rad(&self, y: usize) -> f64 {
        self.lat_rad[y]
    }

    /// Cosine of cell-center latitude for row `y`.
    #[inline]
    #[must_use]
    pub fn cos_lat(&self, y: usize) -> f64 {
        self.cos_lat[y]
    }

    /// Zonal center-to-center distance in meters for row `y`.
    #[inline]
    #[must_use]
    pub fn dx_m(&self, y: usize) -> f64 {
        self.dx_m[y]
    }

    /// Exact spherical surface area (`m²`) of each cell in row `y`.
    #[inline]
    #[must_use]
    pub fn cell_area_m2(&self, y: usize) -> f64 {
        self.cell_area_m2[y]
    }

    /// North face arc length (`m`) for row `y` (`0.0` at `y = 0`).
    #[inline]
    #[must_use]
    pub fn north_face_len_m(&self, y: usize) -> f64 {
        self.north_face_len_m[y]
    }

    /// South face arc length (`m`) for row `y` (`0.0` at `y = height - 1`).
    #[inline]
    #[must_use]
    pub fn south_face_len_m(&self, y: usize) -> f64 {
        self.south_face_len_m[y]
    }

    /// Centered zonal derivative `∂q/∂x` (`+` eastward, per meter) of row-major `field` at
    /// `(x, y)`, wrapping seamlessly across the date line.
    #[inline]
    #[must_use]
    pub fn d_dx_east(&self, field: &[f32], x: usize, y: usize) -> f64 {
        self.d_dx_east_with(x, y, |col, row| f64::from(field[row * self.width + col]))
    }

    /// Centered zonal derivative `∂q/∂x` (`+` eastward, per meter) of a row-major `f64` `field`
    /// at `(x, y)`, wrapping seamlessly across the date line.
    #[inline]
    #[must_use]
    pub(crate) fn d_dx_east_f64(&self, field: &[f64], x: usize, y: usize) -> f64 {
        self.d_dx_east_with(x, y, |col, row| field[row * self.width + col])
    }

    /// Centered meridional derivative `∂q/∂y` along increasing row index (`+` southward, per
    /// meter) of row-major `field` at `(x, y)`, stepping across the pole to the antipodal
    /// longitude on the pole rows (`y = 0` and `y = height - 1`).
    #[inline]
    #[must_use]
    pub fn d_dy_south(&self, field: &[f32], x: usize, y: usize) -> f64 {
        self.d_dy_south_with(x, y, |col, row| f64::from(field[row * self.width + col]))
    }

    /// Centered meridional derivative `∂q/∂y` along increasing row index (`+` southward, per
    /// meter) of a row-major `f64` `field` at `(x, y)`, stepping across the pole on the pole rows.
    #[inline]
    #[must_use]
    pub(crate) fn d_dy_south_f64(&self, field: &[f64], x: usize, y: usize) -> f64 {
        self.d_dy_south_with(x, y, |col, row| field[row * self.width + col])
    }

    #[inline]
    fn d_dx_east_with(&self, x: usize, y: usize, at: impl Fn(usize, usize) -> f64) -> f64 {
        let w = self.width;
        let x_e = if x + 1 == w { 0 } else { x + 1 };
        let x_w = if x == 0 { w - 1 } else { x - 1 };
        (at(x_e, y) - at(x_w, y)) / (2.0 * self.dx_m[y])
    }

    #[inline]
    fn d_dy_south_with(&self, x: usize, y: usize, at: impl Fn(usize, usize) -> f64) -> f64 {
        let antipodal = |row: usize| {
            let w = self.width;
            let half = w / 2;
            let x0 = (x + half) % w;
            if w.is_multiple_of(2) {
                at(x0, row)
            } else {
                let x1 = if x0 + 1 == w { 0 } else { x0 + 1 };
                f64::midpoint(at(x0, row), at(x1, row))
            }
        };
        if y == 0 {
            (at(x, 1) - antipodal(0)) / (2.0 * self.dy_m)
        } else if y + 1 == self.height {
            (antipodal(y) - at(x, y - 1)) / (2.0 * self.dy_m)
        } else {
            (at(x, y + 1) - at(x, y - 1)) / (2.0 * self.dy_m)
        }
    }
}

/// Complete specification of a steady-state spherical advection–diffusion–reaction PDE:
///
/// `Advect(u, v, q) - ∇ · (K ∇q) + r q = s` on `CellKind::Active` cells.
#[derive(Debug, Clone, Copy)]
pub struct SphericalPdeSpec<'a> {
    /// Discretization form (`Advective` or `Conservative`).
    pub advection_form: AdvectionForm,
    /// Per-cell boundary kinds (`Active`, `Dirichlet(value)`, or `NeumannWall`).
    pub cells: &'a Grid<CellKind>,
    /// Eastward (`+x`) advecting velocity (`m/s`).
    pub u_mps: &'a Grid<f32>,
    /// Northward (`-y`) advecting velocity (`m/s`).
    pub v_mps: &'a Grid<f32>,
    /// Non-negative isotropic diffusivity (`m²/s`).
    pub diffusivity_m2ps: &'a Grid<f32>,
    /// Non-negative linear reaction/damping rate (`s⁻¹`).
    pub reaction_inv_s: &'a Grid<f32>,
    /// Right-hand-side source term (`[q] / s`).
    pub source_per_s: &'a Grid<f32>,
    /// Optional initial guess on active cells (e.g. previous month's solution).
    pub initial_guess: Option<&'a Grid<f32>>,
}

/// Convergence parameters for the iterative BiCGSTAB solver.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdeSolverConfig {
    /// Target relative L2 residual (`||b - A x||_2 / ||b||_2`).
    pub relative_tolerance: f64,
    /// Absolute L2 residual floor (handles zero or tiny right-hand sides).
    pub absolute_tolerance: f64,
    /// Maximum BiCGSTAB iterations before stopping.
    pub max_iterations: usize,
}

impl Default for PdeSolverConfig {
    fn default() -> Self {
        Self {
            relative_tolerance: 1.0e-6,
            absolute_tolerance: 1.0e-12,
            max_iterations: 500,
        }
    }
}

impl PdeSolverConfig {
    /// Scales `max_iterations` upward on fine simulation grids (e.g. `360×180`, `540×270`,
    /// `720×360`) where elliptic iteration counts grow roughly linearly with `height`.
    #[must_use]
    pub fn scaled_for_grid(self, height: usize) -> Self {
        Self {
            max_iterations: self.max_iterations.max(height.saturating_mul(4)),
            ..self
        }
    }
}

/// Convergence diagnostics returned alongside a solved PDE field.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdeSolveStats {
    /// Number of BiCGSTAB iterations executed.
    pub iterations: usize,
    /// Final relative L2 residual (`||b - A x||_2 / ||b||_2`, or the absolute residual
    /// `||b - A x||_2` when `||b||_2 == 0`).
    pub relative_residual: f64,
    /// `true` when the solver reached its target tolerance within `max_iterations`.
    pub converged: bool,
}

/// Result of solving a spherical PDE.
#[derive(Debug, Clone, PartialEq)]
pub struct PdeSolution {
    /// Solved scalar field (`f32`). `Dirichlet(v)` cells hold `v`; `NeumannWall` cells hold `0.0`.
    pub field: Grid<f32>,
    /// Solver convergence statistics.
    pub stats: PdeSolveStats,
}

impl PdeSolution {
    /// Returns the solved field, or [`EngineError::SolverNotConverged`] (tagged with `context`)
    /// if the solver stopped before reaching its residual tolerance.
    pub fn into_converged_field(self, context: &'static str) -> Result<Grid<f32>, EngineError> {
        if self.stats.converged {
            Ok(self.field)
        } else {
            Err(EngineError::SolverNotConverged {
                context,
                iterations: self.stats.iterations,
                relative_residual: self.stats.relative_residual,
            })
        }
    }
}

/// Internal 5-point spherical sparse operator stored as aligned row-major diagonals.
struct FivePointSystem {
    width: usize,
    height: usize,
    active: Vec<bool>,
    diag: Vec<f64>,
    east: Vec<f64>,
    west: Vec<f64>,
    north: Vec<f64>,
    south: Vec<f64>,
    rhs: Vec<f64>,
}

/// Minimum grid cell count (`width * height`) at which inner-loop `rayon` row parallelism beats
/// thread-dispatch overhead for a single PDE solve (`180×90` and `360×180` stay cache-hot
/// sequentially; `>= 540×270` / `720×360` benefit from inner row parallelism).
const INNER_PAR_MIN_CELLS: usize = 150_000;

/// Pre-assembled 5-point spherical PDE operator and pre-factored longitude-line preconditioner.
///
/// Reuse across multiple right-hand sides (e.g. all 12 months of Stage 1.1 SST or Stage 1.2
/// Helmholtz smoothing) to avoid re-assembling the matrix and re-factoring the cyclic-tridiagonal
/// preconditioner, and to solve all months in parallel with zero inner thread-pool contention.
pub(crate) struct PreparedSphericalPde {
    system: FivePointSystem,
    precond: LinePreconditioner,
    cells: Grid<CellKind>,
}

impl PreparedSphericalPde {
    /// Assembles the 5-point operator and pre-factors the cyclic-tridiagonal row preconditioner
    /// once for a fixed geometry, boundary mask, velocity field, diffusivity, and reaction rate.
    pub(crate) fn prepare(
        geom: &SphericalGeometry,
        advection_form: AdvectionForm,
        cells: &Grid<CellKind>,
        u_mps: &Grid<f32>,
        v_mps: &Grid<f32>,
        diffusivity_m2ps: &Grid<f32>,
        reaction_inv_s: &Grid<f32>,
    ) -> Result<Self, EngineError> {
        let zero_src = Grid::new(geom.width, geom.height, 0.0_f32)?;
        let spec = SphericalPdeSpec {
            advection_form,
            cells,
            u_mps,
            v_mps,
            diffusivity_m2ps,
            reaction_inv_s,
            source_per_s: &zero_src,
            initial_guess: None,
        };
        validate_spec(geom, &spec, PdeSolverConfig::default())?;
        let system = assemble_system(geom, &spec);
        let precond =
            LinePreconditioner::build(&system, geom.width * geom.height >= INNER_PAR_MIN_CELLS);
        Ok(Self {
            system,
            precond,
            cells: cells.clone(),
        })
    }

    /// Solves the pre-factored operator for `source_per_s` on the calling thread (no inner `rayon`
    /// barriers), designed to be called in parallel across months via `rayon::par_iter`.
    pub(crate) fn solve_rhs_sequential(
        &self,
        source_per_s: &Grid<f32>,
        initial_guess: Option<&Grid<f32>>,
        config: PdeSolverConfig,
    ) -> Result<PdeSolution, EngineError> {
        let (x, stats) = self.solve_rhs_sequential_f64(source_per_s, initial_guess, config)?;
        pack_solution(
            self.system.width,
            self.system.height,
            self.cells.as_slice(),
            &x,
            stats,
        )
    }

    /// Solves the pre-factored operator in full `f64` precision on the calling thread, returning
    /// the row-major solution buffer (with `Dirichlet` / `NeumannWall` cells populated and checked
    /// finite) alongside solver convergence statistics.
    pub(crate) fn solve_rhs_sequential_f64(
        &self,
        source_per_s: &Grid<f32>,
        initial_guess: Option<&Grid<f32>>,
        config: PdeSolverConfig,
    ) -> Result<(Vec<f64>, PdeSolveStats), EngineError> {
        let (w, h) = (self.system.width, self.system.height);
        if source_per_s.width() != w || source_per_s.height() != h {
            return Err(EngineError::GridDimensionMismatch {
                context: "pde.source_per_s",
                expected_width: w,
                expected_height: h,
                actual_width: source_per_s.width(),
                actual_height: source_per_s.height(),
            });
        }
        if !source_per_s.is_all_finite() {
            return Err(EngineError::NonFiniteValue {
                context: "pde.source_per_s",
            });
        }
        if let Some(guess) = initial_guess {
            if guess.width() != w || guess.height() != h {
                return Err(EngineError::GridDimensionMismatch {
                    context: "pde.initial_guess",
                    expected_width: w,
                    expected_height: h,
                    actual_width: guess.width(),
                    actual_height: guess.height(),
                });
            }
            if !guess.is_all_finite() {
                return Err(EngineError::NonFiniteValue {
                    context: "pde.initial_guess",
                });
            }
        }
        validate_solver_config(config)?;

        let n = w * h;
        let src_s = source_per_s.as_slice();
        let mut rhs = Vec::with_capacity(n);
        for i in 0..n {
            if self.system.active[i] {
                // `self.system.rhs[i]` holds any fixed Dirichlet boundary flux contributions.
                rhs.push(self.system.rhs[i] + f64::from(src_s[i]));
            } else {
                rhs.push(0.0);
            }
        }

        let mut x = vec![0.0_f64; n];
        if let Some(guess) = initial_guess {
            let g = guess.as_slice();
            for i in 0..n {
                if self.system.active[i] {
                    x[i] = f64::from(g[i]);
                }
            }
        }

        let eff_cfg = config.scaled_for_grid(h);
        let precond = |r: &[f64], out: &mut [f64]| self.precond.apply(r, out, false);
        let stats = solve_bicgstab(&self.system, precond, &rhs, &mut x, eff_cfg, false);
        for (xi, &cell) in x.iter_mut().zip(self.cells.as_slice()) {
            match cell {
                CellKind::Active => {}
                CellKind::Dirichlet(v) => *xi = v,
                CellKind::NeumannWall => *xi = 0.0,
            }
            if !xi.is_finite() {
                return Err(EngineError::NonFiniteValue {
                    context: "solve_spherical_pde output",
                });
            }
        }
        Ok((x, stats))
    }
}

/// Solves a steady-state spherical advection–diffusion–reaction PDE using a 5-point finite-volume
/// discretization and right-preconditioned BiCGSTAB with exact cyclic-tridiagonal longitude-line
/// preconditioning.
pub fn solve_spherical_pde(
    geom: &SphericalGeometry,
    spec: &SphericalPdeSpec<'_>,
    config: PdeSolverConfig,
) -> Result<PdeSolution, EngineError> {
    let use_inner_par = geom.width * geom.height >= INNER_PAR_MIN_CELLS;
    solve_spherical_pde_impl(geom, spec, config, use_inner_par)
}

/// Solves a spherical PDE entirely on the calling thread (no inner `rayon` barriers), designed
/// for coarse-grained multi-month `rayon::par_iter()` loops in Stages 1.3 and 1.4.
pub(crate) fn solve_spherical_pde_sequential(
    geom: &SphericalGeometry,
    spec: &SphericalPdeSpec<'_>,
    config: PdeSolverConfig,
) -> Result<PdeSolution, EngineError> {
    solve_spherical_pde_impl(geom, spec, config, false)
}

/// Solves a spherical PDE without meridional advection (`v_mps == 0`) using a latitude-coarsening
/// multilevel preconditioner, whose iteration count barely grows with resolution.
///
/// Meant for basin-scale elliptic problems with little damping (the Stommel streamfunction). The
/// other stages are damped or advection-dominated and converge faster on the cheaper line
/// preconditioner.
pub(crate) fn solve_spherical_pde_multilevel(
    geom: &SphericalGeometry,
    spec: &SphericalPdeSpec<'_>,
    config: PdeSolverConfig,
) -> Result<PdeSolution, EngineError> {
    validate_spec(geom, spec, config)?;
    debug_assert!(spec.v_mps.as_slice().iter().all(|&v| v == 0.0));

    let use_inner_par = geom.width * geom.height >= INNER_PAR_MIN_CELLS;
    let precond = MultilevelPreconditioner::build(assemble_system(geom, spec), geom);
    let mut scratch = precond.scratch();
    solve_assembled(
        geom,
        spec,
        precond.finest(),
        |r, out| precond.apply(r, out, &mut scratch),
        config,
        use_inner_par,
    )
}

fn solve_spherical_pde_impl(
    geom: &SphericalGeometry,
    spec: &SphericalPdeSpec<'_>,
    config: PdeSolverConfig,
    use_inner_par: bool,
) -> Result<PdeSolution, EngineError> {
    validate_spec(geom, spec, config)?;

    let system = assemble_system(geom, spec);
    let precond = LinePreconditioner::build(&system, use_inner_par);
    solve_assembled(
        geom,
        spec,
        &system,
        |r, out| precond.apply(r, out, use_inner_par),
        config,
        use_inner_par,
    )
}

/// Runs BiCGSTAB on the operator assembled from `spec`, starting from `spec.initial_guess`.
fn solve_assembled(
    geom: &SphericalGeometry,
    spec: &SphericalPdeSpec<'_>,
    system: &FivePointSystem,
    apply_precond: impl FnMut(&[f64], &mut [f64]),
    config: PdeSolverConfig,
    use_inner_par: bool,
) -> Result<PdeSolution, EngineError> {
    let mut x = vec![0.0_f64; geom.width * geom.height];
    if let Some(guess) = spec.initial_guess {
        for ((xi, &g), &active) in x.iter_mut().zip(guess.as_slice()).zip(&system.active) {
            if active {
                *xi = f64::from(g);
            }
        }
    }

    let eff_cfg = config.scaled_for_grid(geom.height);
    let stats = solve_bicgstab(
        system,
        apply_precond,
        &system.rhs,
        &mut x,
        eff_cfg,
        use_inner_par,
    );

    pack_solution(geom.width, geom.height, spec.cells.as_slice(), &x, stats)
}

fn pack_solution(
    width: usize,
    height: usize,
    cells: &[CellKind],
    x: &[f64],
    stats: PdeSolveStats,
) -> Result<PdeSolution, EngineError> {
    let mut out = Vec::with_capacity(width * height);
    for (i, &cell) in cells.iter().enumerate() {
        let val = match cell {
            CellKind::Active => x[i],
            CellKind::Dirichlet(v) => v,
            CellKind::NeumannWall => 0.0,
        };
        if !val.is_finite() {
            return Err(EngineError::NonFiniteValue {
                context: "solve_spherical_pde output",
            });
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "converged f64 PDE solution converts back to f32 grid precision"
        )]
        out.push(val as f32);
    }

    let field = Grid::from_vec(width, height, out)?;
    Ok(PdeSolution { field, stats })
}

fn validate_solver_config(config: PdeSolverConfig) -> Result<(), EngineError> {
    if !config.relative_tolerance.is_finite() || config.relative_tolerance <= 0.0 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "error reporting casts f64 tolerance to f32"
        )]
        return Err(EngineError::InvalidParameter {
            name: "relative_tolerance",
            value: config.relative_tolerance as f32,
            min: f32::MIN_POSITIVE,
            max: 1.0,
        });
    }
    if !config.absolute_tolerance.is_finite() || config.absolute_tolerance < 0.0 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "error reporting casts f64 tolerance to f32"
        )]
        return Err(EngineError::InvalidParameter {
            name: "absolute_tolerance",
            value: config.absolute_tolerance as f32,
            min: 0.0,
            max: 1.0,
        });
    }
    Ok(())
}

fn validate_spec(
    geom: &SphericalGeometry,
    spec: &SphericalPdeSpec<'_>,
    config: PdeSolverConfig,
) -> Result<(), EngineError> {
    let (w, h) = (geom.width, geom.height);
    let check_dims = |gw: usize, gh: usize, context: &'static str| -> Result<(), EngineError> {
        if gw != w || gh != h {
            return Err(EngineError::GridDimensionMismatch {
                context,
                expected_width: w,
                expected_height: h,
                actual_width: gw,
                actual_height: gh,
            });
        }
        Ok(())
    };

    check_dims(spec.cells.width(), spec.cells.height(), "pde.cells")?;
    check_dims(spec.u_mps.width(), spec.u_mps.height(), "pde.u_mps")?;
    check_dims(spec.v_mps.width(), spec.v_mps.height(), "pde.v_mps")?;
    check_dims(
        spec.diffusivity_m2ps.width(),
        spec.diffusivity_m2ps.height(),
        "pde.diffusivity_m2ps",
    )?;
    check_dims(
        spec.reaction_inv_s.width(),
        spec.reaction_inv_s.height(),
        "pde.reaction_inv_s",
    )?;
    check_dims(
        spec.source_per_s.width(),
        spec.source_per_s.height(),
        "pde.source_per_s",
    )?;
    if let Some(guess) = spec.initial_guess {
        check_dims(guess.width(), guess.height(), "pde.initial_guess")?;
        if !guess.is_all_finite() {
            return Err(EngineError::NonFiniteValue {
                context: "pde.initial_guess",
            });
        }
    }

    if !spec.u_mps.is_all_finite() {
        return Err(EngineError::NonFiniteValue {
            context: "pde.u_mps",
        });
    }
    if !spec.v_mps.is_all_finite() {
        return Err(EngineError::NonFiniteValue {
            context: "pde.v_mps",
        });
    }
    if !spec.diffusivity_m2ps.is_all_finite() {
        return Err(EngineError::NonFiniteValue {
            context: "pde.diffusivity_m2ps",
        });
    }
    if !spec.reaction_inv_s.is_all_finite() {
        return Err(EngineError::NonFiniteValue {
            context: "pde.reaction_inv_s",
        });
    }
    if !spec.source_per_s.is_all_finite() {
        return Err(EngineError::NonFiniteValue {
            context: "pde.source_per_s",
        });
    }

    validate_solver_config(config)?;

    let cells = spec.cells.as_slice();
    let k_slice = spec.diffusivity_m2ps.as_slice();
    let r_slice = spec.reaction_inv_s.as_slice();
    for (i, &cell) in cells.iter().enumerate() {
        match cell {
            CellKind::Active => {
                if k_slice[i] < 0.0 {
                    return Err(EngineError::InvalidParameter {
                        name: "diffusivity_m2ps",
                        value: k_slice[i],
                        min: 0.0,
                        max: f32::INFINITY,
                    });
                }
                if r_slice[i] < 0.0 {
                    return Err(EngineError::InvalidParameter {
                        name: "reaction_inv_s",
                        value: r_slice[i],
                        min: 0.0,
                        max: f32::INFINITY,
                    });
                }
            }
            CellKind::Dirichlet(v) => {
                if !v.is_finite() {
                    return Err(EngineError::NonFiniteValue {
                        context: "pde.cells(Dirichlet)",
                    });
                }
            }
            CellKind::NeumannWall => {}
        }
    }

    Ok(())
}

#[inline]
fn face_diffusivity(k_i: f64, k_j: f64, neighbor: CellKind) -> f64 {
    match neighbor {
        CellKind::Active => {
            if k_i > 0.0 && k_j > 0.0 {
                2.0 * k_i * k_j / (k_i + k_j)
            } else {
                0.0
            }
        }
        CellKind::Dirichlet(_) => k_i,
        CellKind::NeumannWall => 0.0,
    }
}

#[inline]
fn advection_weights(form: AdvectionForm, u_out: f64, alpha: f64) -> (f64, f64) {
    let inflow = (-u_out).max(0.0);
    match form {
        AdvectionForm::Advective => {
            let w = alpha * inflow;
            (w, w)
        }
        AdvectionForm::Conservative => {
            let outflow = u_out.max(0.0);
            (alpha * outflow, alpha * inflow)
        }
    }
}

#[derive(Clone, Copy)]
struct FaceFlux {
    form: AdvectionForm,
    nb_kind: CellKind,
    k_i: f64,
    k_nb: f64,
    geom_diff: f64,
    outward_vel: f64,
    alpha: f64,
}

#[inline]
fn accumulate_face(flux: FaceFlux, a_c: &mut f64, b: &mut f64, off_diag: &mut f64) {
    if flux.nb_kind == CellKind::NeumannWall {
        return;
    }
    let d_f = face_diffusivity(flux.k_i, flux.k_nb, flux.nb_kind) * flux.geom_diff;
    let (adv_c, adv_nb) = advection_weights(flux.form, flux.outward_vel, flux.alpha);
    *a_c += d_f + adv_c;
    let coeff = d_f + adv_nb;
    match flux.nb_kind {
        CellKind::Active => *off_diag = -coeff,
        CellKind::Dirichlet(val) => *b += coeff * val,
        CellKind::NeumannWall => {}
    }
}

struct RowMetrics {
    ew_geom_diff: f64,
    ew_alpha: f64,
    n_geom_diff: f64,
    s_geom_diff: f64,
    n_alpha: f64,
    s_alpha: f64,
}

impl RowMetrics {
    fn for_row(geom: &SphericalGeometry, y: usize, form: AdvectionForm) -> Self {
        let inv_dx = 1.0 / geom.dx_m[y];
        let inv_dy = 1.0 / geom.dy_m;
        let inv_area = 1.0 / geom.cell_area_m2[y];
        let ew_len = geom.east_west_face_len_m;
        let (n_len, s_len) = (geom.north_face_len_m[y], geom.south_face_len_m[y]);
        let (ew_alpha, n_alpha, s_alpha) = match form {
            AdvectionForm::Advective => (inv_dx, inv_dy, inv_dy),
            AdvectionForm::Conservative => (ew_len * inv_area, n_len * inv_area, s_len * inv_area),
        };
        Self {
            ew_geom_diff: ew_len * inv_area * inv_dx,
            ew_alpha,
            n_geom_diff: n_len * inv_area * inv_dy,
            s_geom_diff: s_len * inv_area * inv_dy,
            n_alpha,
            s_alpha,
        }
    }
}

fn assemble_system(geom: &SphericalGeometry, spec: &SphericalPdeSpec<'_>) -> FivePointSystem {
    let (w, h) = (geom.width, geom.height);
    let n = w * h;
    let (cells, u_s, v_s) = (
        spec.cells.as_slice(),
        spec.u_mps.as_slice(),
        spec.v_mps.as_slice(),
    );
    let (k_s, r_s, src_s) = (
        spec.diffusivity_m2ps.as_slice(),
        spec.reaction_inv_s.as_slice(),
        spec.source_per_s.as_slice(),
    );
    let form = spec.advection_form;

    let mut sys = FivePointSystem {
        width: w,
        height: h,
        active: vec![false; n],
        diag: vec![1.0_f64; n],
        east: vec![0.0_f64; n],
        west: vec![0.0_f64; n],
        north: vec![0.0_f64; n],
        south: vec![0.0_f64; n],
        rhs: vec![0.0_f64; n],
    };

    for y in 0..h {
        let row_off = y * w;
        let rm = RowMetrics::for_row(geom, y, form);

        for x in 0..w {
            let i = row_off + x;
            if cells[i] != CellKind::Active {
                continue;
            }
            sys.active[i] = true;
            let (u_i, v_i, k_i) = (f64::from(u_s[i]), f64::from(v_s[i]), f64::from(k_s[i]));
            let (mut a_c, mut b) = (f64::from(r_s[i]), f64::from(src_s[i]));

            let mut add = |nb: usize, gd: f64, vel: f64, alpha: f64, off: &mut f64| {
                let f = FaceFlux {
                    form,
                    nb_kind: cells[nb],
                    k_i,
                    k_nb: f64::from(k_s[nb]),
                    geom_diff: gd,
                    outward_vel: vel,
                    alpha,
                };
                accumulate_face(f, &mut a_c, &mut b, off);
            };

            let ie = row_off + if x + 1 == w { 0 } else { x + 1 };
            add(
                ie,
                rm.ew_geom_diff,
                f64::midpoint(u_i, f64::from(u_s[ie])),
                rm.ew_alpha,
                &mut sys.east[i],
            );

            let iw = row_off + if x == 0 { w - 1 } else { x - 1 };
            add(
                iw,
                rm.ew_geom_diff,
                -f64::midpoint(u_i, f64::from(u_s[iw])),
                rm.ew_alpha,
                &mut sys.west[i],
            );

            if y > 0 {
                let inorth = (y - 1) * w + x;
                add(
                    inorth,
                    rm.n_geom_diff,
                    f64::midpoint(v_i, f64::from(v_s[inorth])),
                    rm.n_alpha,
                    &mut sys.north[i],
                );
            }
            if y + 1 < h {
                let isouth = (y + 1) * w + x;
                add(
                    isouth,
                    rm.s_geom_diff,
                    -f64::midpoint(v_i, f64::from(v_s[isouth])),
                    rm.s_alpha,
                    &mut sys.south[i],
                );
            }

            if a_c.abs() < 1.0e-30 {
                (
                    sys.diag[i],
                    sys.east[i],
                    sys.west[i],
                    sys.north[i],
                    sys.south[i],
                    sys.rhs[i],
                ) = (1.0, 0.0, 0.0, 0.0, 0.0, 0.0);
            } else {
                (sys.diag[i], sys.rhs[i]) = (a_c, b);
            }
        }
    }

    sys
}

/// Pre-factored longitude-line preconditioner for one latitude row.
enum RowLineFactor {
    /// Standard or cyclic tridiagonal factorized row (exact longitudinal inverse).
    Tridiagonal {
        inv_pivot: Vec<f64>,
        mult: Vec<f64>,
        upper: Vec<f64>,
        /// For cyclic rows: Sherman–Morrison rank-1 correction `(q, alpha_w, inv_denom)`.
        cyclic: Option<(Vec<f64>, f64, f64)>,
    },
    /// Fallback diagonal Jacobi scaling if a row has a near-singular tridiagonal pivot.
    Jacobi { inv_diag: Vec<f64> },
}

struct LinePreconditioner {
    width: usize,
    rows: Vec<RowLineFactor>,
}

impl FivePointSystem {
    /// Computes one row of `out = A * x`.
    #[inline]
    fn matvec_row(&self, y: usize, x: &[f64], out_row: &mut [f64]) {
        let w = self.width;
        let h = self.height;
        let row_off = y * w;
        let x_row = &x[row_off..row_off + w];
        let x_north = if y > 0 {
            Some(&x[(y - 1) * w..y * w])
        } else {
            None
        };
        let x_south = if y + 1 < h {
            Some(&x[(y + 1) * w..(y + 2) * w])
        } else {
            None
        };

        for col in 0..w {
            let i = row_off + col;
            if !self.active[i] {
                out_row[col] = 0.0;
                continue;
            }
            let col_e = if col + 1 == w { 0 } else { col + 1 };
            let col_w = if col == 0 { w - 1 } else { col - 1 };

            let mut acc = self.diag[i] * x_row[col]
                + self.east[i] * x_row[col_e]
                + self.west[i] * x_row[col_w];
            if let Some(xn) = x_north {
                acc += self.north[i] * xn[col];
            }
            if let Some(xs) = x_south {
                acc += self.south[i] * xs[col];
            }
            out_row[col] = acc;
        }
    }

    /// Computes `out = A * x` deterministically across latitude rows.
    fn matvec(&self, x: &[f64], out: &mut [f64], use_inner_par: bool) {
        let w = self.width;
        if use_inner_par {
            out.par_chunks_exact_mut(w)
                .enumerate()
                .for_each(|(y, out_row)| self.matvec_row(y, x, out_row));
        } else {
            for (y, out_row) in out.chunks_exact_mut(w).enumerate() {
                self.matvec_row(y, x, out_row);
            }
        }
    }
}

impl LinePreconditioner {
    /// Pre-factors the longitudinal (cyclic-)tridiagonal system for every latitude row.
    fn build(sys: &FivePointSystem, use_inner_par: bool) -> Self {
        let w = sys.width;
        let h = sys.height;
        let factor_row = |y: usize| {
            let off = y * w;
            factor_longitude_row(
                &sys.west[off..off + w],
                &sys.diag[off..off + w],
                &sys.east[off..off + w],
            )
        };
        let rows = if use_inner_par {
            (0..h).into_par_iter().map(factor_row).collect()
        } else {
            (0..h).map(factor_row).collect()
        };
        Self { width: w, rows }
    }

    /// Applies `out = M^{-1} * r` independently per latitude row (100% deterministic).
    fn apply(&self, r: &[f64], out: &mut [f64], use_inner_par: bool) {
        let w = self.width;
        if use_inner_par {
            out.par_chunks_exact_mut(w)
                .enumerate()
                .for_each(|(y, out_row)| {
                    let r_row = &r[y * w..(y + 1) * w];
                    self.rows[y].solve_row(r_row, out_row);
                });
        } else {
            for (y, out_row) in out.chunks_exact_mut(w).enumerate() {
                let r_row = &r[y * w..(y + 1) * w];
                self.rows[y].solve_row(r_row, out_row);
            }
        }
    }
}

fn factor_longitude_row(west: &[f64], diag: &[f64], east: &[f64]) -> RowLineFactor {
    let w = diag.len();
    let is_cyclic = w >= 3 && west[0] != 0.0 && east[w - 1] != 0.0;

    let mut d = diag.to_vec();
    let mut upper = east.to_vec();
    upper[w - 1] = 0.0;

    let gamma = if is_cyclic {
        let g = -d[0];
        if g.abs() < 1.0e-30 {
            return jacobi_fallback(diag);
        }
        d[0] -= g;
        d[w - 1] -= (west[0] * east[w - 1]) / g;
        g
    } else {
        0.0
    };

    let mut inv_pivot = vec![0.0_f64; w];
    let mut mult = vec![0.0_f64; w];
    let mut pivot = d[0];
    if pivot.abs() < 1.0e-30 {
        return jacobi_fallback(diag);
    }
    inv_pivot[0] = 1.0 / pivot;

    for col in 1..w {
        let m = west[col] * inv_pivot[col - 1];
        mult[col] = m;
        pivot = d[col] - m * upper[col - 1];
        if pivot.abs() < 1.0e-30 {
            return jacobi_fallback(diag);
        }
        inv_pivot[col] = 1.0 / pivot;
    }

    let cyclic = if is_cyclic {
        let mut v_sm = vec![0.0_f64; w];
        v_sm[0] = gamma;
        v_sm[w - 1] = east[w - 1];
        let mut q = vec![0.0_f64; w];
        solve_tridiagonal_factored(&inv_pivot, &mult, &upper, &v_sm, &mut q);

        let alpha_w = west[0] / gamma;
        let denom = 1.0 + q[0] + alpha_w * q[w - 1];
        if !denom.is_finite() || denom.abs() < 1.0e-30 {
            return jacobi_fallback(diag);
        }
        Some((q, alpha_w, 1.0 / denom))
    } else {
        None
    };

    RowLineFactor::Tridiagonal {
        inv_pivot,
        mult,
        upper,
        cyclic,
    }
}

fn jacobi_fallback(diag: &[f64]) -> RowLineFactor {
    let inv_diag = diag
        .iter()
        .map(|&d| if d.abs() > 1.0e-30 { 1.0 / d } else { 1.0 })
        .collect();
    RowLineFactor::Jacobi { inv_diag }
}

#[inline]
fn solve_tridiagonal_factored(
    inv_pivot: &[f64],
    mult: &[f64],
    upper: &[f64],
    rhs: &[f64],
    out: &mut [f64],
) {
    let w = rhs.len();
    out[0] = rhs[0];
    for col in 1..w {
        out[col] = rhs[col] - mult[col] * out[col - 1];
    }
    out[w - 1] *= inv_pivot[w - 1];
    for col in (0..w - 1).rev() {
        out[col] = (out[col] - upper[col] * out[col + 1]) * inv_pivot[col];
    }
}

impl RowLineFactor {
    fn solve_row(&self, rhs: &[f64], out: &mut [f64]) {
        match self {
            Self::Tridiagonal {
                inv_pivot,
                mult,
                upper,
                cyclic,
            } => {
                solve_tridiagonal_factored(inv_pivot, mult, upper, rhs, out);
                if let Some((q, alpha_w, inv_denom)) = cyclic {
                    let last = out.len() - 1;
                    let factor = (out[0] + alpha_w * out[last]) * inv_denom;
                    for (dst, &q_val) in out.iter_mut().zip(q.iter()) {
                        *dst -= factor * q_val;
                    }
                }
            }
            Self::Jacobi { inv_diag } => {
                for ((dst, &r_val), &inv_d) in out.iter_mut().zip(rhs.iter()).zip(inv_diag.iter()) {
                    *dst = r_val * inv_d;
                }
            }
        }
    }
}

/// Deterministic row-ordered dot product (zero heap allocation in both sequential and parallel
/// modes; produces bit-identical floating-point summation regardless of `use_inner_par`).
fn deterministic_dot(
    a: &[f64],
    b: &[f64],
    width: usize,
    row_sums: &mut [f64],
    use_inner_par: bool,
) -> f64 {
    if use_inner_par {
        row_sums
            .par_iter_mut()
            .zip(a.par_chunks_exact(width))
            .zip(b.par_chunks_exact(width))
            .for_each(|((dst, ar), br)| {
                *dst = ar.iter().zip(br.iter()).map(|(&x, &y)| x * y).sum::<f64>();
            });
        row_sums.iter().copied().sum()
    } else {
        let mut total = 0.0_f64;
        for (ar, br) in a.chunks_exact(width).zip(b.chunks_exact(width)) {
            let row_sum: f64 = ar.iter().zip(br.iter()).map(|(&x, &y)| x * y).sum();
            total += row_sum;
        }
        total
    }
}

fn deterministic_norm2(a: &[f64], width: usize, row_sums: &mut [f64], use_inner_par: bool) -> f64 {
    deterministic_dot(a, a, width, row_sums, use_inner_par).sqrt()
}

struct BicgstabWork {
    r: Vec<f64>,
    r_hat: Vec<f64>,
    p: Vec<f64>,
    v: Vec<f64>,
    y: Vec<f64>,
    s: Vec<f64>,
    z: Vec<f64>,
    t: Vec<f64>,
}

impl BicgstabWork {
    fn from_initial_residual(r: Vec<f64>) -> Self {
        let n = r.len();
        let r_hat = r.clone();
        Self {
            r,
            r_hat,
            p: vec![0.0_f64; n],
            v: vec![0.0_f64; n],
            y: vec![0.0_f64; n],
            s: vec![0.0_f64; n],
            z: vec![0.0_f64; n],
            t: vec![0.0_f64; n],
        }
    }
}

fn solve_bicgstab(
    sys: &FivePointSystem,
    mut apply_precond: impl FnMut(&[f64], &mut [f64]),
    rhs: &[f64],
    x: &mut [f64],
    config: PdeSolverConfig,
    use_inner_par: bool,
) -> PdeSolveStats {
    let (n, w) = (rhs.len(), sys.width);
    let mut row_sums = if use_inner_par {
        vec![0.0_f64; sys.height]
    } else {
        Vec::new()
    };

    let b_norm = deterministic_norm2(rhs, w, &mut row_sums, use_inner_par);
    let tol = (config.relative_tolerance * b_norm).max(config.absolute_tolerance);
    let reported_residual = |r_norm: f64| {
        if b_norm > 0.0 {
            r_norm / b_norm
        } else {
            r_norm
        }
    };

    let mut ax = vec![0.0_f64; n];
    sys.matvec(x, &mut ax, use_inner_par);
    let r: Vec<f64> = (0..n)
        .map(|i| if sys.active[i] { rhs[i] - ax[i] } else { 0.0 })
        .collect();

    let mut r_norm = deterministic_norm2(&r, w, &mut row_sums, use_inner_par);
    if r_norm <= tol {
        return PdeSolveStats {
            iterations: 0,
            relative_residual: reported_residual(r_norm),
            converged: true,
        };
    }

    let mut wk = BicgstabWork::from_initial_residual(r);
    let (mut rho_prev, mut alpha, mut omega, mut iterations) = (1.0_f64, 1.0_f64, 1.0_f64, 0);

    for iter in 1..=config.max_iterations {
        iterations = iter;
        let mut rho = deterministic_dot(&wk.r_hat, &wk.r, w, &mut row_sums, use_inner_par);
        if rho.abs() < 1.0e-300 || omega.abs() < 1.0e-300 {
            wk.r_hat.copy_from_slice(&wk.r);
            wk.p.copy_from_slice(&wk.r);
            rho = deterministic_dot(&wk.r_hat, &wk.r, w, &mut row_sums, use_inner_par);
            if rho.abs() < 1.0e-300 {
                break;
            }
        } else if iter == 1 {
            wk.p.copy_from_slice(&wk.r);
        } else {
            let beta = (rho / rho_prev) * (alpha / omega);
            for i in 0..n {
                wk.p[i] = wk.r[i] + beta * (wk.p[i] - omega * wk.v[i]);
            }
        }

        apply_precond(&wk.p, &mut wk.y);
        sys.matvec(&wk.y, &mut wk.v, use_inner_par);
        let r_hat_dot_v = deterministic_dot(&wk.r_hat, &wk.v, w, &mut row_sums, use_inner_par);
        if !r_hat_dot_v.is_finite() || r_hat_dot_v.abs() < 1.0e-300 {
            wk.r_hat.copy_from_slice(&wk.r);
            (rho_prev, alpha, omega) = (1.0, 1.0, 0.0);
            continue;
        }

        alpha = rho / r_hat_dot_v;
        for i in 0..n {
            wk.s[i] = wk.r[i] - alpha * wk.v[i];
        }
        let s_norm = deterministic_norm2(&wk.s, w, &mut row_sums, use_inner_par);
        if s_norm <= tol {
            for i in 0..n {
                x[i] += alpha * wk.y[i];
            }
            return PdeSolveStats {
                iterations,
                relative_residual: reported_residual(s_norm),
                converged: true,
            };
        }

        apply_precond(&wk.s, &mut wk.z);
        sys.matvec(&wk.z, &mut wk.t, use_inner_par);
        let t_dot_t = deterministic_dot(&wk.t, &wk.t, w, &mut row_sums, use_inner_par);
        omega = if t_dot_t > 1.0e-300 {
            deterministic_dot(&wk.t, &wk.s, w, &mut row_sums, use_inner_par) / t_dot_t
        } else {
            0.0
        };
        for i in 0..n {
            x[i] += alpha * wk.y[i] + omega * wk.z[i];
            wk.r[i] = wk.s[i] - omega * wk.t[i];
        }
        r_norm = deterministic_norm2(&wk.r, w, &mut row_sums, use_inner_par);
        if r_norm <= tol {
            return PdeSolveStats {
                iterations,
                relative_residual: reported_residual(r_norm),
                converged: true,
            };
        }
        rho_prev = rho;
    }

    PdeSolveStats {
        iterations,
        relative_residual: reported_residual(r_norm),
        converged: r_norm <= tol,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::to_f32;

    fn constant_f32(w: usize, h: usize, val: f32) -> Grid<f32> {
        Grid::new(w, h, val).unwrap()
    }

    #[test]
    fn spherical_geometry_areas_sum_to_earth_surface_area() {
        for (w, h) in [(36, 18), (180, 90), (360, 180)] {
            let geom = SphericalGeometry::new(w, h).unwrap();
            let total_area: f64 = (0..h).map(|y| geom.cell_area_m2(y) * w as f64).sum();
            let exact = 4.0 * PI * EARTH_RADIUS_M * EARTH_RADIUS_M;
            let rel_err = (total_area - exact).abs() / exact;
            assert!(rel_err < 1.0e-12, "area err {rel_err} for {w}x{h}");

            // Exact polar face zeros and north/south face reciprocity.
            assert_eq!(geom.north_face_len_m(0), 0.0);
            assert_eq!(geom.south_face_len_m(h - 1), 0.0);
            for y in 0..h - 1 {
                assert_eq!(geom.south_face_len_m(y), geom.north_face_len_m(y + 1));
            }
        }
    }

    #[test]
    fn advective_form_preserves_constant_field_under_divergent_wind() {
        let (w, h) = (72, 36);
        let geom = SphericalGeometry::new(w, h).unwrap();

        // Strongly divergent/convergent velocity field (e.g. ITCZ + subtropical highs).
        let u = Grid::from_fn(w, h, |x, y| {
            let lon = (x as f64 / w as f64) * 2.0 * PI;
            let lat = geom.lat_rad(y);
            to_f32(8.0 * lon.sin() * lat.cos())
        })
        .unwrap();
        let v = Grid::from_fn(w, h, |x, y| {
            let lon = (x as f64 / w as f64) * 2.0 * PI;
            let lat = geom.lat_rad(y);
            to_f32(-6.0 * (2.0 * lat).sin() * (0.5 + 0.5 * lon.cos()))
        })
        .unwrap();

        // Mix of Active, Dirichlet(20.0), and NeumannWall cells.
        let cells = Grid::from_fn(w, h, |x, y| {
            if (10..20).contains(&x) && (12..24).contains(&y) {
                CellKind::Dirichlet(20.0)
            } else if (40..48).contains(&x) && (8..18).contains(&y) {
                CellKind::NeumannWall
            } else {
                CellKind::Active
            }
        })
        .unwrap();

        let tau = 5.0 * 86_400.0_f32;
        let r = constant_f32(w, h, 1.0 / tau);
        let s = constant_f32(w, h, 20.0 / tau);
        let k = constant_f32(w, h, 2.0e5);

        let sol = solve_spherical_pde(
            &geom,
            &SphericalPdeSpec {
                advection_form: AdvectionForm::Advective,
                cells: &cells,
                u_mps: &u,
                v_mps: &v,
                diffusivity_m2ps: &k,
                reaction_inv_s: &r,
                source_per_s: &s,
                initial_guess: None,
            },
            PdeSolverConfig::default(),
        )
        .unwrap();

        assert!(sol.stats.converged);
        for y in 0..h {
            for x in 0..w {
                let got = *sol.field.get(x, y);
                match *cells.get(x, y) {
                    CellKind::Active | CellKind::Dirichlet(_) => {
                        assert!((got - 20.0).abs() < 1.0e-3, "at ({x},{y}) got {got}");
                    }
                    CellKind::NeumannWall => assert_eq!(got, 0.0),
                }
            }
        }
    }

    #[test]
    fn conservative_form_conserves_global_integral_to_solver_tolerance() {
        let (w, h) = (72, 36);
        let geom = SphericalGeometry::new(w, h).unwrap();

        let cells = Grid::new(w, h, CellKind::Active).unwrap();
        let u = Grid::from_fn(w, h, |x, y| {
            let lon = (x as f64 / w as f64) * 2.0 * PI;
            let lat = geom.lat_rad(y);
            to_f32(10.0 * lat.cos() * (1.0 + 0.4 * lon.sin()))
        })
        .unwrap();
        let v = Grid::from_fn(w, h, |_, y| to_f32(-4.0 * (2.0 * geom.lat_rad(y)).sin())).unwrap();
        let k = Grid::from_fn(w, h, |_, y| {
            let lat_deg = geom.lat_rad(y).to_degrees().abs();
            // Baroclinic storm-track diffusivity peaking at mid-latitudes
            to_f32(1.0e5 + 2.0e6 * (-((lat_deg - 45.0) / 15.0).powi(2)).exp())
        })
        .unwrap();

        let gamma = 1.0 / (4.0 * 86_400.0_f32);
        let r = constant_f32(w, h, gamma);
        let s = Grid::from_fn(w, h, |x, y| {
            let lon = (x as f64 / w as f64) * 2.0 * PI;
            let lat = geom.lat_rad(y);
            to_f32((1.5 + lon.cos()) * lat.cos().powi(2) * 1.0e-5)
        })
        .unwrap();

        let sol = solve_spherical_pde(
            &geom,
            &SphericalPdeSpec {
                advection_form: AdvectionForm::Conservative,
                cells: &cells,
                u_mps: &u,
                v_mps: &v,
                diffusivity_m2ps: &k,
                reaction_inv_s: &r,
                source_per_s: &s,
                initial_guess: None,
            },
            PdeSolverConfig {
                relative_tolerance: 1.0e-8,
                ..PdeSolverConfig::default()
            },
        )
        .unwrap();

        assert!(sol.stats.converged);
        // Global integral of `r * q` must equal global integral of `s` because both
        // `∇ · (u q)` and `-∇ · (K ∇q)` integrate identically to zero on the closed sphere.
        let mut lhs_int = 0.0_f64;
        let mut rhs_int = 0.0_f64;
        for y in 0..h {
            let area = geom.cell_area_m2(y);
            for x in 0..w {
                lhs_int += area * f64::from(*r.get(x, y)) * f64::from(*sol.field.get(x, y));
                rhs_int += area * f64::from(*s.get(x, y));
            }
        }
        let rel_err = (lhs_int - rhs_int).abs() / rhs_int.abs();
        assert!(
            rel_err < 1.0e-5,
            "mass conservation rel_err={rel_err} (lhs={lhs_int}, rhs={rhs_int})"
        );
    }

    #[test]
    fn spherical_harmonic_diffusion_matches_analytic_eigenfunction() {
        // On a unit-scale or Earth-radius sphere, Y_1^0(φ) = sin(φ) satisfies:
        //   -∇²(sin φ) = (2 / R²) sin φ
        // So (-K ∇² + r) q = (2K/R² + r) sin φ has exact solution q = sin φ.
        let (w, h) = (90, 45);
        let geom = SphericalGeometry::new(w, h).unwrap();

        let k_val = 1.0e6_f64;
        let r_val = 2.0 * k_val / (EARTH_RADIUS_M * EARTH_RADIUS_M);
        let lambda = 2.0 * k_val / (EARTH_RADIUS_M * EARTH_RADIUS_M) + r_val;

        let cells = Grid::new(w, h, CellKind::Active).unwrap();
        let zero = constant_f32(w, h, 0.0);
        let k = constant_f32(w, h, to_f32(k_val));
        let r = constant_f32(w, h, to_f32(r_val));
        let s = Grid::from_fn(w, h, |_, y| to_f32(lambda * geom.lat_rad(y).sin())).unwrap();

        let sol = solve_spherical_pde(
            &geom,
            &SphericalPdeSpec {
                advection_form: AdvectionForm::Advective,
                cells: &cells,
                u_mps: &zero,
                v_mps: &zero,
                diffusivity_m2ps: &k,
                reaction_inv_s: &r,
                source_per_s: &s,
                initial_guess: None,
            },
            PdeSolverConfig {
                relative_tolerance: 1.0e-9,
                ..PdeSolverConfig::default()
            },
        )
        .unwrap();

        assert!(sol.stats.converged);
        let mut max_err = 0.0_f64;
        for y in 0..h {
            let exact = geom.lat_rad(y).sin();
            for x in 0..w {
                let err = (f64::from(*sol.field.get(x, y)) - exact).abs();
                if err > max_err {
                    max_err = err;
                }
            }
        }
        assert!(
            max_err < 2.0e-3,
            "spherical harmonic Y_1^0 max_err={max_err}"
        );
    }

    #[test]
    fn advection_direction_shifts_plume_eastward_and_northward() {
        // Verify physical sign conventions: `+u` moves plume East (`+x`), `+v` moves plume North (`-y`).
        let (w, h) = (72, 36);
        let geom = SphericalGeometry::new(w, h).unwrap();
        let cells = Grid::new(w, h, CellKind::Active).unwrap();
        let k = constant_f32(w, h, 2.0e5);
        let r = constant_f32(w, h, 1.0 / (4.0 * 86_400.0));

        // Localized source at equator, lon = 0° (x = w/2, y = h/2).
        let cx = w / 2;
        let cy = h / 2;
        let s = Grid::from_fn(w, h, |x, y| if x == cx && y == cy { 1.0 } else { 0.0 }).unwrap();

        let u_east = constant_f32(w, h, 8.0);
        let v_north = constant_f32(w, h, 8.0);
        let sol = solve_spherical_pde(
            &geom,
            &SphericalPdeSpec {
                advection_form: AdvectionForm::Advective,
                cells: &cells,
                u_mps: &u_east,
                v_mps: &v_north,
                diffusivity_m2ps: &k,
                reaction_inv_s: &r,
                source_per_s: &s,
                initial_guess: None,
            },
            PdeSolverConfig::default(),
        )
        .unwrap();

        assert!(sol.stats.converged);
        let east_val = *sol.field.get(cx + 2, cy);
        let west_val = *sol.field.get(cx - 2, cy);
        let north_val = *sol.field.get(cx, cy - 2);
        let south_val = *sol.field.get(cx, cy + 2);

        assert!(
            east_val > west_val * 2.0,
            "expected eastward plume: east={east_val}, west={west_val}"
        );
        assert!(
            north_val > south_val * 2.0,
            "expected northward plume (-y): north={north_val}, south={south_val}"
        );
    }

    #[test]
    fn longitude_shift_invariance_and_hemisphere_symmetry_hold() {
        let (w, h) = (72, 36);
        let geom = SphericalGeometry::new(w, h).unwrap();
        let shift = 29;

        let build_and_solve = |lon_shift: usize| {
            let cells = Grid::from_fn(w, h, |x, y| {
                let xs = (x + lon_shift) % w;
                // Symmetric continents across equator and crossing ±180° when shifted.
                if (xs < 10 || xs >= w - 6) && (6..h - 6).contains(&y) {
                    CellKind::Dirichlet(0.0)
                } else {
                    CellKind::Active
                }
            })
            .unwrap();
            let u = constant_f32(w, h, -5.0);
            let v = constant_f32(w, h, 0.0);
            let k = constant_f32(w, h, 4.0e5);
            let r = constant_f32(w, h, 1.0 / (6.0 * 86_400.0));
            let s = Grid::from_fn(w, h, |_, y| to_f32(geom.lat_rad(y).cos() * 1.0e-5)).unwrap();

            solve_spherical_pde(
                &geom,
                &SphericalPdeSpec {
                    advection_form: AdvectionForm::Advective,
                    cells: &cells,
                    u_mps: &u,
                    v_mps: &v,
                    diffusivity_m2ps: &k,
                    reaction_inv_s: &r,
                    source_per_s: &s,
                    initial_guess: None,
                },
                PdeSolverConfig {
                    relative_tolerance: 1.0e-8,
                    ..PdeSolverConfig::default()
                },
            )
            .unwrap()
        };

        let sol_a = build_and_solve(0);
        let sol_b = build_and_solve(shift);
        assert!(sol_a.stats.converged && sol_b.stats.converged);

        for y in 0..h {
            for x in 0..w {
                let xs = (x + shift) % w;
                let a = *sol_a.field.get(xs, y);
                let b = *sol_b.field.get(x, y);
                assert!(
                    (a - b).abs() < 1.0e-5,
                    "seam mismatch at ({x},{y}): {a} vs {b}"
                );

                // Exact N/S hemisphere symmetry for symmetric forcing and coastlines.
                let north = *sol_a.field.get(x, y);
                let south = *sol_a.field.get(x, h - 1 - y);
                assert!(
                    (north - south).abs() < 1.0e-5,
                    "hemisphere asymmetry at ({x},{y}): {north} vs {south}"
                );
            }
        }
    }

    #[test]
    fn solver_is_bit_deterministic_and_converges_at_default_and_high_sim_res() {
        for (w, h) in [(180, 90), (360, 180)] {
            let geom = SphericalGeometry::new(w, h).unwrap();
            let cells = Grid::from_fn(w, h, |x, y| {
                // Simple Atlantic-like western/eastern ocean boundaries
                let lon_frac = x as f64 / w as f64;
                if (0.2..0.3).contains(&lon_frac) && (h / 6..5 * h / 6).contains(&y) {
                    CellKind::Dirichlet(0.0)
                } else {
                    CellKind::Active
                }
            })
            .unwrap();
            let u = Grid::from_fn(w, h, |_, y| to_f32(-6.0 * geom.cos_lat(y))).unwrap();
            let v = constant_f32(w, h, 0.0);
            let k = constant_f32(w, h, 5.0e5);
            let r = constant_f32(w, h, 1.0 / (10.0 * 86_400.0));
            let s =
                Grid::from_fn(w, h, |_, y| to_f32((geom.lat_rad(y) * 3.0).sin() * 1.0e-5)).unwrap();

            let spec = SphericalPdeSpec {
                advection_form: AdvectionForm::Advective,
                cells: &cells,
                u_mps: &u,
                v_mps: &v,
                diffusivity_m2ps: &k,
                reaction_inv_s: &r,
                source_per_s: &s,
                initial_guess: None,
            };

            let sol1 = solve_spherical_pde(&geom, &spec, PdeSolverConfig::default()).unwrap();
            assert!(
                sol1.stats.converged,
                "failed to converge at {w}x{h}: {:?}",
                sol1.stats
            );
            assert!(sol1.field.is_all_finite());

            if w == 180 {
                let sol2 = solve_spherical_pde(&geom, &spec, PdeSolverConfig::default()).unwrap();
                assert_eq!(sol1.field.as_slice(), sol2.field.as_slice());
                assert_eq!(sol1.stats.iterations, sol2.stats.iterations);
            }
        }
    }

    #[test]
    fn stommel_gyre_box_with_zero_reaction_exhibits_western_boundary_intensification() {
        // Stommel vorticity equation (multiplied by -1 for positive diffusion):
        //   -r_S ∇²ψ - β ∂ψ/∂x = -curl(τ) / (ρ₀ H),  ψ = 0 on land, reaction = 0.
        // In a northern-hemisphere rectangular ocean basin with clockwise wind-stress curl
        // (curl τ < 0 => RHS > 0), ψ > 0 and the streamfunction peak must shift strongly WEST.
        let (w, h) = (90, 45);
        let geom = SphericalGeometry::new(w, h).unwrap();

        let x_west = 15;
        let x_east = 55;
        let y_north = 6; // ~64°N
        let y_south = 20; // ~10°N
        let cells = Grid::from_fn(w, h, |x, y| {
            if (x_west..=x_east).contains(&x) && (y_north..=y_south).contains(&y) {
                CellKind::Active
            } else {
                CellKind::Dirichlet(0.0)
            }
        })
        .unwrap();

        // Physical Stommel parameters (Earth Ω = 7.292e-5 rad/s, r_S = 1e-6 s⁻¹, scaled by R):
        // Dividing by R makes β_eff ~ 2 Ω cos(φ) ~ 1e-4 m/s? Here we use directly:
        //   -K ∇²ψ + u ∂ψ/∂x = s, with K = 1.0e5 m²/s and u = -β / k_drag = -0.35 * cos(φ) m/s
        // giving Stommel western boundary width δ_S = K / |u| ≈ 300 km (well-resolved on a 4° grid).
        let u = Grid::from_fn(w, h, |_, y| to_f32(-0.35 * geom.cos_lat(y))).unwrap();
        let zero = constant_f32(w, h, 0.0);
        let k = constant_f32(w, h, 1.0e5);
        let s = Grid::from_fn(w, h, |x, y| {
            if (x_west..=x_east).contains(&x) && (y_north..=y_south).contains(&y) {
                let frac_y = (y - y_north) as f64 / (y_south - y_north) as f64;
                to_f32((PI * frac_y).sin() * 1.0e-6)
            } else {
                0.0
            }
        })
        .unwrap();

        let spec = SphericalPdeSpec {
            advection_form: AdvectionForm::Advective,
            cells: &cells,
            u_mps: &u,
            v_mps: &zero,
            diffusivity_m2ps: &k,
            reaction_inv_s: &zero,
            source_per_s: &s,
            initial_guess: None,
        };

        let sol = solve_spherical_pde(&geom, &spec, PdeSolverConfig::default()).unwrap();
        assert!(sol.stats.converged, "Stommel gyre failed: {:?}", sol.stats);

        let mid_y = usize::midpoint(y_north, y_south);
        let mid_x = usize::midpoint(x_west, x_east);
        let mut peak_x = x_west;
        let mut peak_val = f32::NEG_INFINITY;
        for x in x_west..=x_east {
            let v = *sol.field.get(x, mid_y);
            assert!(v >= -1.0e-6, "expected non-negative ψ in NH gyre, got {v}");
            if v > peak_val {
                peak_val = v;
                peak_x = x;
            }
        }
        assert!(
            peak_x < mid_x - 5,
            "expected western boundary intensification (peak_x={peak_x}, mid_x={mid_x}, range={x_west}..={x_east})"
        );

        // Warm-starting from the converged solution should converge in 0–1 iterations.
        let warm = solve_spherical_pde(
            &geom,
            &SphericalPdeSpec {
                initial_guess: Some(&sol.field),
                ..spec
            },
            PdeSolverConfig::default(),
        )
        .unwrap();
        assert!(warm.stats.converged);
        assert!(
            warm.stats.iterations <= 1,
            "expected warm start to converge immediately, got {} iters",
            warm.stats.iterations
        );
    }

    /// Weakly damped Stommel-type solve in an ocean around one mid-latitude continent.
    fn solve_single_continent_gyres(w: usize, h: usize, multilevel: bool) -> PdeSolution {
        let geom = SphericalGeometry::new(w, h).unwrap();
        let cells = Grid::from_fn(w, h, |x, y| {
            let lat_deg = geom.lat_rad(y).to_degrees();
            let lon_deg = crate::grid::lon_deg_for_col(x, w);
            if ((lat_deg - 38.0) / 24.0).powi(2) + (lon_deg / 50.0).powi(2) <= 1.0 {
                CellKind::Dirichlet(0.0)
            } else {
                CellKind::Active
            }
        })
        .unwrap();
        let spec = SphericalPdeSpec {
            advection_form: AdvectionForm::Advective,
            cells: &cells,
            u_mps: &Grid::from_fn(w, h, |_, y| to_f32(-0.28 * geom.cos_lat(y))).unwrap(),
            v_mps: &constant_f32(w, h, 0.0),
            diffusivity_m2ps: &constant_f32(w, h, 1.0e5),
            reaction_inv_s: &constant_f32(w, h, 6.0e-12),
            source_per_s: &Grid::from_fn(w, h, |_, y| {
                to_f32((3.0 * geom.lat_rad(y)).sin() * 1.0e-6)
            })
            .unwrap(),
            initial_guess: None,
        };
        let config = PdeSolverConfig {
            relative_tolerance: 1.0e-9,
            ..PdeSolverConfig::default()
        };
        if multilevel {
            solve_spherical_pde_multilevel(&geom, &spec, config).unwrap()
        } else {
            solve_spherical_pde(&geom, &spec, config).unwrap()
        }
    }

    #[test]
    fn multilevel_and_line_preconditioners_reach_the_same_solution() {
        // Odd row count at the first coarsening, so the unpaired-row path is covered too.
        let line = single_continent_field(90, 45, false);
        let multilevel = single_continent_field(90, 45, true);
        let max_abs = line.iter().fold(0.0_f32, |acc, &v| acc.max(v.abs()));
        for (&a, &b) in line.iter().zip(&multilevel) {
            assert!(
                (a - b).abs() <= 1.0e-5 * max_abs,
                "line {a} vs multilevel {b} (field max {max_abs})"
            );
        }
    }

    fn single_continent_field(w: usize, h: usize, multilevel: bool) -> Vec<f32> {
        let sol = solve_single_continent_gyres(w, h, multilevel);
        assert!(sol.stats.converged, "{:?}", sol.stats);
        sol.field.as_slice().to_vec()
    }

    #[test]
    fn multilevel_iteration_count_does_not_scale_with_resolution() {
        let coarse = solve_single_continent_gyres(90, 45, true).stats;
        let fine = solve_single_continent_gyres(360, 180, true).stats;
        assert!(coarse.converged && fine.converged);
        // The line preconditioner needs ~4x the iterations here (proportional to `height`).
        assert!(
            fine.iterations <= 2 * coarse.iterations,
            "coarse {coarse:?}, fine {fine:?}"
        );
    }

    #[test]
    fn validation_rejects_mismatched_dimensions_negative_diffusivity_and_nans() {
        let geom = SphericalGeometry::new(16, 8).unwrap();
        let cells = Grid::new(16, 8, CellKind::Active).unwrap();
        let zero = constant_f32(16, 8, 0.0);
        let pos = constant_f32(16, 8, 1.0);

        // Mismatched grid dimension
        let bad_u = constant_f32(8, 4, 0.0);
        let err = solve_spherical_pde(
            &geom,
            &SphericalPdeSpec {
                advection_form: AdvectionForm::Advective,
                cells: &cells,
                u_mps: &bad_u,
                v_mps: &zero,
                diffusivity_m2ps: &pos,
                reaction_inv_s: &pos,
                source_per_s: &zero,
                initial_guess: None,
            },
            PdeSolverConfig::default(),
        );
        assert!(matches!(
            err,
            Err(EngineError::GridDimensionMismatch { .. })
        ));

        // Negative diffusivity
        let neg_k = constant_f32(16, 8, -1.0);
        let err = solve_spherical_pde(
            &geom,
            &SphericalPdeSpec {
                advection_form: AdvectionForm::Advective,
                cells: &cells,
                u_mps: &zero,
                v_mps: &zero,
                diffusivity_m2ps: &neg_k,
                reaction_inv_s: &pos,
                source_per_s: &zero,
                initial_guess: None,
            },
            PdeSolverConfig::default(),
        );
        assert!(matches!(err, Err(EngineError::InvalidParameter { .. })));

        // Non-finite source
        let mut nan_s = zero.clone();
        *nan_s.get_mut(3, 2) = f32::NAN;
        let err = solve_spherical_pde(
            &geom,
            &SphericalPdeSpec {
                advection_form: AdvectionForm::Advective,
                cells: &cells,
                u_mps: &zero,
                v_mps: &zero,
                diffusivity_m2ps: &pos,
                reaction_inv_s: &pos,
                source_per_s: &nan_s,
                initial_guess: None,
            },
            PdeSolverConfig::default(),
        );
        assert!(matches!(err, Err(EngineError::NonFiniteValue { .. })));
    }

    #[test]
    fn zero_rhs_drives_nonzero_initial_guess_to_zero_solution() {
        let geom = SphericalGeometry::new(16, 8).unwrap();
        let cells = Grid::new(16, 8, CellKind::Active).unwrap();
        let zero = constant_f32(16, 8, 0.0);
        let k = constant_f32(16, 8, 1.0e5);
        let r = constant_f32(16, 8, 1.0e-6);
        let guess = Grid::from_fn(16, 8, |x, y| 5.0 + (x + 3 * y) as f32).unwrap();

        let sol = solve_spherical_pde(
            &geom,
            &SphericalPdeSpec {
                advection_form: AdvectionForm::Advective,
                cells: &cells,
                u_mps: &zero,
                v_mps: &zero,
                diffusivity_m2ps: &k,
                reaction_inv_s: &r,
                source_per_s: &zero,
                initial_guess: Some(&guess),
            },
            PdeSolverConfig::default(),
        )
        .unwrap();

        assert!(sol.stats.converged);
        assert!(
            sol.stats.iterations > 0,
            "initial guess must not be accepted as-is"
        );
        let max_abs = sol
            .field
            .as_slice()
            .iter()
            .fold(0.0_f32, |acc, &v| acc.max(v.abs()));
        assert!(
            max_abs < 1.0e-3,
            "expected zero solution, max |q| = {max_abs}"
        );
    }

    #[test]
    fn into_converged_field_reports_unconverged_solves() {
        let geom = SphericalGeometry::new(16, 8).unwrap();
        let cells = Grid::new(16, 8, CellKind::Active).unwrap();
        let u = constant_f32(16, 8, 8.0);
        let v = constant_f32(16, 8, -3.0);
        let k = constant_f32(16, 8, 1.0e5);
        let r = constant_f32(16, 8, 1.0e-6);
        let source = Grid::from_fn(16, 8, |x, y| 1.0e-6 * ((x * 7 + y * 3) % 5) as f32).unwrap();

        let sol = solve_spherical_pde(
            &geom,
            &SphericalPdeSpec {
                advection_form: AdvectionForm::Advective,
                cells: &cells,
                u_mps: &u,
                v_mps: &v,
                diffusivity_m2ps: &k,
                reaction_inv_s: &r,
                source_per_s: &source,
                initial_guess: None,
            },
            // Unreachable tolerance forces the iteration budget to run out.
            PdeSolverConfig {
                relative_tolerance: 1.0e-300,
                absolute_tolerance: 0.0,
                max_iterations: 1,
            },
        )
        .unwrap();

        assert!(!sol.stats.converged);
        assert!(matches!(
            sol.into_converged_field("test.unconverged"),
            Err(EngineError::SolverNotConverged {
                context: "test.unconverged",
                ..
            })
        ));
    }

    #[test]
    fn d_dy_south_is_centered_across_both_poles_for_even_and_odd_widths() {
        for (w, h) in [(36, 18), (37, 18)] {
            let geom = SphericalGeometry::new(w, h).unwrap();

            // 1. Axisymmetric `sin(lat)`: exact `∂/∂y_south = -cos(lat) / R`.
            let sin_lat: Vec<f64> = (0..h)
                .flat_map(|y| std::iter::repeat_n(geom.lat_rad(y).sin(), w))
                .collect();
            for y in [0, h - 1] {
                let expected = -geom.cos_lat(y) / EARTH_RADIUS_M;
                let got = geom.d_dy_south_f64(&sin_lat, 3, y);
                let rel_err = (got - expected).abs() / expected.abs();
                assert!(
                    rel_err < 2.0e-2,
                    "w={w} y={y}: expected {expected:.4e}, got {got:.4e} (rel_err={rel_err:.3})"
                );
            }

            // 2. Smooth cross-pole linear coordinate `cos(lat) * cos(lon)`:
            //    `∂/∂y_south = +sin(lat) * cos(lon) / R` (+cos(lon)/R at N pole, -cos(lon)/R at S pole).
            let cross_pole: Vec<f64> = (0..h)
                .flat_map(|y| {
                    let c = geom.cos_lat(y);
                    (0..w).map(move |x| {
                        let lon = crate::grid::lon_deg_for_col(x, w).to_radians();
                        c * lon.cos()
                    })
                })
                .collect();
            let cross_pole_f32: Vec<f32> = cross_pole.iter().map(|&v| to_f32(v)).collect();
            for y in [0, h - 1] {
                let s = geom.lat_rad(y).sin();
                for x in 0..w {
                    let lon = crate::grid::lon_deg_for_col(x, w).to_radians();
                    let expected = (s * lon.cos()) / EARTH_RADIUS_M;
                    let got_f64 = geom.d_dy_south_f64(&cross_pole, x, y);
                    let got_f32 = geom.d_dy_south(&cross_pole_f32, x, y);
                    let scale = 1.0 / EARTH_RADIUS_M;
                    assert!(
                        (got_f64 - expected).abs() < 2.0e-2 * scale,
                        "w={w} y={y} x={x}: f64 expected {expected:.4e}, got {got_f64:.4e}"
                    );
                    assert!(
                        (got_f32 - expected).abs() < 2.0e-2 * scale,
                        "w={w} y={y} x={x}: f32 expected {expected:.4e}, got {got_f32:.4e}"
                    );
                }
            }
        }
    }
}
