//! Picard fixed-point moisture solver loop coupling relative-humidity condensation efficiency
//! and Budyko land evapotranspiration recycling.

use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::spherical_pde::{
    AdvectionForm, CellKind, PdeSolverConfig, SphericalGeometry, SphericalPdeSpec,
    solve_spherical_pde_sequential,
};

use super::config::{Moisture25dConfig, PICARD_ITERS, PICARD_RELAXATION, SECONDS_PER_MONTH};
use super::forcing::{
    MonthForcing, budyko_recycle_fraction, local_condensation_rate,
    relative_humidity_condensation_factor, split_recycling_rates,
};

/// Upper clamp (`mm`) on the initial local equilibrium guess `E_water / γ_net` for Picard pass 0.
const INIT_Q_GUESS_MAX_MM: f64 = 80.0;

/// Mutable Picard iteration state for a single month's moisture solve.
pub(super) struct PicardState {
    pub(super) q_sol: Option<Grid<f32>>,
    pub(super) rh_factor: Vec<f64>,
    pub(super) recycle_frac: Vec<f64>,
    pub(super) gamma_net: Vec<f64>,
    pub(super) gamma_rec: Vec<f64>,
}

/// Borrowed immutable fields for a single month's Picard fixed-point moisture solve.
pub(super) struct PicardSolveInputs<'a> {
    pub(super) geom: &'a SphericalGeometry,
    pub(super) all_active: &'a Grid<CellKind>,
    pub(super) soil_frac_s: &'a [f32],
    pub(super) u_q: &'a Grid<f32>,
    pub(super) v_q: &'a Grid<f32>,
    pub(super) forcing: &'a MonthForcing,
    pub(super) src_grid: &'a Grid<f32>,
    pub(super) cfg: &'a Moisture25dConfig,
}

/// Executes [`PICARD_ITERS`] fixed-point PDE solves for one month, using a looser tolerance on
/// intermediate passes and `final_solver_cfg` on the final converged pass.
pub(super) fn run_picard_loop(
    inputs: &PicardSolveInputs<'_>,
    pass_solver_cfg: PdeSolverConfig,
    final_solver_cfg: PdeSolverConfig,
    state: &mut PicardState,
) -> Result<(), EngineError> {
    let w = inputs.geom.width();
    let h = inputs.geom.height();
    let n = w * h;
    let f = inputs.forcing;

    for pass in 0..PICARD_ITERS {
        let mut gamma_net_data = Vec::with_capacity(n);
        let needs_init_guess = state.q_sol.is_none();
        let mut q_guess_init = if needs_init_guess {
            Vec::with_capacity(n)
        } else {
            Vec::new()
        };

        for i in 0..n {
            let (g_net, g_rec) = split_recycling_rates(
                local_condensation_rate(f.gamma_base[i], f.gamma_orog[i], state.rh_factor[i]),
                f.conv_smooth[i],
                f.conv_hard[i],
                state.recycle_frac[i],
                inputs.cfg.convergence_rainout_gain,
            );
            state.gamma_net[i] = g_net;
            state.gamma_rec[i] = g_rec;
            gamma_net_data.push(to_f32(g_net));
            if needs_init_guess {
                q_guess_init.push(to_f32((f.e_water[i] / g_net).min(INIT_Q_GUESS_MAX_MM)));
            }
        }

        let gamma_net_grid = Grid::from_vec(w, h, gamma_net_data)?;
        let init_grid = if needs_init_guess {
            Some(Grid::from_vec(w, h, q_guess_init)?)
        } else {
            None
        };
        let guess_ref = state.q_sol.as_ref().or(init_grid.as_ref());
        let is_last = pass + 1 == PICARD_ITERS;
        let pass_cfg = if is_last {
            final_solver_cfg
        } else {
            pass_solver_cfg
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
        .into_converged_field("moisture.transport")?;

        if !is_last {
            update_picard_feedback(
                sol.as_slice(),
                inputs.soil_frac_s,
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
/// after an intermediate Picard PDE solve.
fn update_picard_feedback(
    q_s: &[f32],
    soil_frac_s: &[f32],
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

        let f_soil = f64::from(soil_frac_s[i]).clamp(0.0, 1.0);
        if f_soil > 0.0 {
            let p_mm = q_mm * (state.gamma_net[i] + state.gamma_rec[i]) * SECONDS_PER_MONTH;
            let max_r = f_soil * max_evap_recycle_fraction;
            let target_r = budyko_recycle_fraction(p_mm, forcing.pet_land_mm[i], max_r);
            state.recycle_frac[i] += PICARD_RELAXATION * (target_r - state.recycle_frac[i]);
        }
    }
}
