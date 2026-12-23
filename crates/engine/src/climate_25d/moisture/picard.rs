//! Shared Picard fixed-point moisture solver loop and seasonal soil-moisture carryover spinup.

use crate::climate::MONTHS_PER_YEAR;
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::spherical_pde::{
    AdvectionForm, CellKind, PdeSolverConfig, SphericalGeometry, SphericalPdeSpec,
    solve_spherical_pde_sequential,
};
use crate::water_balance::{SoilBucketParams, step_soil_bucket};

use super::config::{
    Moisture25dConfig, PICARD_RELAXATION, SECONDS_PER_MONTH, SOIL_CARRYOVER_SPINUP_CYCLES,
    SOIL_CARRYOVER_WEIGHT,
};
use super::forcing::{
    MonthForcing, budyko_recycle_fraction, relative_humidity_condensation_factor,
    split_recycling_rates,
};

/// Mutable Picard iteration state carried across Pass 1 and Pass 2 solves for a single month.
pub(super) struct PicardState {
    pub(super) q_sol: Option<Grid<f32>>,
    pub(super) rh_factor: Vec<f64>,
    pub(super) recycle_frac: Vec<f64>,
    pub(super) gamma_net: Vec<f64>,
    pub(super) gamma_rec: Vec<f64>,
}

/// Controls iteration count, solver tolerances, and feedback updates for [`run_picard_loop`].
#[derive(Clone, Copy)]
pub(super) struct PicardRunConfig {
    pub(super) iterations: usize,
    pub(super) pass_solver_cfg: PdeSolverConfig,
    pub(super) final_solver_cfg: PdeSolverConfig,
    pub(super) update_after_final: bool,
    pub(super) label: &'static str,
}

/// Borrowed immutable fields for a single month's Picard fixed-point moisture solve.
pub(super) struct PicardSolveInputs<'a> {
    pub(super) geom: &'a SphericalGeometry,
    pub(super) all_active: &'a Grid<CellKind>,
    pub(super) land_frac_s: &'a [f32],
    pub(super) u_q: &'a Grid<f32>,
    pub(super) v_q: &'a Grid<f32>,
    pub(super) forcing: &'a MonthForcing,
    pub(super) total_src: &'a [f64],
    pub(super) src_grid: &'a Grid<f32>,
    pub(super) cfg: &'a Moisture25dConfig,
}

/// Executes `run_cfg.iterations` Picard fixed-point PDE solves for one month, updating
/// `state.gamma_net`, `state.gamma_rec`, `state.rh_factor`, `state.recycle_frac`, and
/// `state.q_sol` in place.
pub(super) fn run_picard_loop(
    inputs: &PicardSolveInputs<'_>,
    run_cfg: PicardRunConfig,
    state: &mut PicardState,
) -> Result<(), EngineError> {
    let w = inputs.geom.width();
    let h = inputs.geom.height();
    let n = w * h;
    let f = inputs.forcing;

    for pass in 0..run_cfg.iterations {
        let mut gamma_net_data = Vec::with_capacity(n);
        let needs_init_guess = state.q_sol.is_none();
        let mut q_guess_init = if needs_init_guess {
            Vec::with_capacity(n)
        } else {
            Vec::new()
        };

        for i in 0..n {
            let (g_net, g_rec) = split_recycling_rates(
                f.gamma_base[i],
                state.rh_factor[i],
                f.conv_smooth[i],
                f.conv_hard[i],
                state.recycle_frac[i],
                inputs.cfg.convergence_rainout_gain,
            );
            state.gamma_net[i] = g_net;
            state.gamma_rec[i] = g_rec;
            gamma_net_data.push(to_f32(g_net));
            if needs_init_guess {
                q_guess_init.push(to_f32((inputs.total_src[i] / g_net).min(80.0)));
            }
        }

        let gamma_net_grid = Grid::from_vec(w, h, gamma_net_data)?;
        let init_grid = if needs_init_guess {
            Some(Grid::from_vec(w, h, q_guess_init)?)
        } else {
            None
        };
        let guess_ref = state.q_sol.as_ref().or(init_grid.as_ref());
        let is_last = pass + 1 == run_cfg.iterations;
        let pass_cfg = if is_last {
            run_cfg.final_solver_cfg
        } else {
            run_cfg.pass_solver_cfg
        };

        let sol = solve_spherical_pde_sequential(
            inputs.geom,
            &SphericalPdeSpec {
                advection_form: AdvectionForm::Conservative,
                cells: inputs.all_active,
                u_mps: inputs.u_q,
                v_mps: inputs.v_q,
                diffusivity_m2ps: &f.k_grid,
                reaction_inv_s: &gamma_net_grid,
                source_per_s: inputs.src_grid,
                initial_guess: guess_ref,
            },
            pass_cfg,
        )?
        .into_converged_field(run_cfg.label)?;

        if !is_last || run_cfg.update_after_final {
            update_picard_feedback(
                sol.as_slice(),
                inputs.land_frac_s,
                f,
                inputs.cfg.max_evap_recycle_fraction,
                state,
            );
        }
        state.q_sol = Some(sol);
    }

    Ok(())
}

/// Updates relaxed relative-humidity condensation efficiency and Budyko land recycling fraction
/// after a Picard PDE solve.
fn update_picard_feedback(
    q_s: &[f32],
    land_frac_s: &[f32],
    forcing: &MonthForcing,
    max_evap_recycle_fraction: f64,
    state: &mut PicardState,
) {
    for i in 0..q_s.len() {
        let q_mm = f64::from(q_s[i]).max(0.0);
        let raw_rh = relative_humidity_condensation_factor(q_mm, forcing.q_sat_air[i]);
        let target_rh = if raw_rh < 1.0 {
            1.0 - forcing.rh_suppress_weight[i] * (1.0 - raw_rh)
        } else {
            raw_rh
        };
        state.rh_factor[i] += PICARD_RELAXATION * (target_rh - state.rh_factor[i]);

        let f_land = f64::from(land_frac_s[i]).clamp(0.0, 1.0);
        if f_land > 0.0 {
            let p_mm = q_mm * (state.gamma_net[i] + state.gamma_rec[i]) * SECONDS_PER_MONTH;
            let max_r = f_land * max_evap_recycle_fraction;
            let target_r = budyko_recycle_fraction(p_mm, forcing.pet_land_mm[i], max_r);
            state.recycle_frac[i] += PICARD_RELAXATION * (target_r - state.recycle_frac[i]);
        }
    }
}

/// Spins up the sim-grid root-zone soil bucket from `0.0 mm` across multiple annual cycles so only
/// genuine wet-season precipitation surplus evaporates back during dry/summer drawdown (`mm/s`).
pub(super) fn compute_soil_carryover_source(
    pass1_precip_mm: &[&[f64]],
    pass1_pet_land_mm: &[&[f64]],
    land_frac_s: &[f32],
) -> Vec<Vec<f64>> {
    let n = land_frac_s.len();
    let bucket_params = SoilBucketParams::default();
    let mut e_soil_carryover = vec![vec![0.0_f64; n]; MONTHS_PER_YEAR];

    for (i, &f_land_f32) in land_frac_s.iter().enumerate() {
        let f_land = f64::from(f_land_f32).clamp(0.0, 1.0);
        if f_land <= 0.0 {
            continue;
        }
        let mut storage_mm = 0.0_f64;
        for cycle in 0..SOIL_CARRYOVER_SPINUP_CYCLES {
            for m in 0..MONTHS_PER_YEAR {
                let p_mm = pass1_precip_mm[m][i];
                let pet_mm = pass1_pet_land_mm[m][i];
                let w_before = storage_mm;
                let _runoff = step_soil_bucket(&mut storage_mm, p_mm, pet_mm, bucket_params);
                if cycle + 1 == SOIL_CARRYOVER_SPINUP_CYCLES {
                    let drawdown_mm = (w_before - storage_mm).max(0.0);
                    e_soil_carryover[m][i] =
                        (f_land * SOIL_CARRYOVER_WEIGHT * drawdown_mm) / SECONDS_PER_MONTH;
                }
            }
        }
    }
    e_soil_carryover
}
