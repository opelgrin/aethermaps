//! Stage 1.4 — Synoptic moisture transport, storm tracks, and Smith–Barstad (2004) orography.
//!
//! 1. On the simulation grid (`180×90` default), solves the steady-state flux-conservative
//!    moisture balance per month `m in 0..12`:
//!    `∇ · (u q) - ∇ · (K_eddy(φ, h) ∇q) + γ_net q = E_ocean + E_soil`
//!    - Clausius–Clapeyron ocean evaporation with radiative-energy cap, cold-current stability,
//!      continuous sea-ice suppression, and fractional coastal land/ocean blending `f_land ∈ [0, 1]`.
//!    - Mid-latitude baroclinic storm-track eddy diffusivity `K_eddy(φ)` carrying rain deep into
//!      continental interiors, exponentially attenuated over high mountain barriers (`H_q ≈ 1.5 km`)
//!      so plateaus block moisture realistically.
//!    - Smooth ITCZ & monsoon convergence uplift, subtropical anticyclone subsidence suppression,
//!      coarse orographic windward rainout, mass-conserving Budyko land evapotranspiration recycling,
//!      and spun-up seasonal soil-moisture carryover.
//! 2. On the edit grid, applies Smith & Barstad (2004) linear orographic precipitation downscaling
//!    (`u · ∇h` with advective cloud conversion/fallout smoothing, alias-free distance-tapered
//!    upwind barrier shadows, and smooth weak-wind attenuation across calm ITCZ troughs).

mod config;
mod forcing;
mod orography;
mod picard;
mod transport;

#[cfg(test)]
mod tests;

use rayon::prelude::*;

use crate::climate::{
    AtmosphereClimate, MONTHS_PER_YEAR, MoistureClimate, OceanClimate, SimObserver, SimProgress,
    SimStage, TemperatureClimate, into_monthly,
};
use crate::climate_25d::atmosphere::Atmosphere25dConfig;
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::params::PlanetParams;
use crate::solar::solar_declination_rad;
use crate::spherical_pde::{CellKind, PdeSolverConfig, SphericalGeometry};

pub use config::Moisture25dConfig;
pub(crate) use orography::{
    OrographicCellGeo, OrographicContext, OrographicFields, downscale_orographic_precip_month_mm,
    sample_orographic_precip_cell_mm, sample_orographic_precip_stencil_mm,
};

use config::{PASS1_PICARD_ITERS, PASS2_PICARD_ITERS, SECONDS_PER_MONTH};
use forcing::{
    MonthForcing, MonthForcingInputs, SimTerrainForcing, build_month_forcing,
    build_sim_terrain_forcing, init_recycle_fraction,
};
use picard::{
    PicardRunConfig, PicardSolveInputs, PicardState, compute_soil_carryover_source, run_picard_loop,
};
use transport::{
    TransportWindInputs, ZonalRegimeWeights, build_free_trop_drag, compute_transport_winds,
};

/// Borrowed upstream fields and solver configs for running Stage 1.4.
pub(crate) struct MoistureStageInputs<'a> {
    pub(crate) geom: &'a SphericalGeometry,
    pub(crate) sim_elevation_m: &'a Grid<f32>,
    pub(crate) ocean_mask: &'a Grid<u8>,
    pub(crate) sim_land_fraction: &'a Grid<f32>,
    pub(crate) ocean: &'a OceanClimate,
    pub(crate) atmosphere: &'a AtmosphereClimate,
    pub(crate) temperature: &'a TemperatureClimate,
    pub(crate) params: &'a PlanetParams,
    pub(crate) atm_cfg: &'a Atmosphere25dConfig,
    pub(crate) cfg: &'a Moisture25dConfig,
}

struct MonthPass1 {
    u_q: Grid<f32>,
    v_q: Grid<f32>,
    forcing: MonthForcing,
    picard: PicardState,
    precip_mm: Vec<f64>,
}

struct MoistureMonthOutput {
    q: Grid<f32>,
    evap: Grid<f32>,
    precip: Grid<f32>,
    u_q: Grid<f32>,
    v_q: Grid<f32>,
}

/// Runs Stage 1.4: solves 12 monthly synoptic moisture & precipitation fields on `inputs.geom`.
pub(crate) fn solve_moisture_stage(
    inputs: &MoistureStageInputs<'_>,
    observer: &mut dyn SimObserver,
) -> Result<MoistureClimate, EngineError> {
    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    let w = inputs.geom.width();
    let h = inputs.geom.height();
    let all_active = Grid::new(w, h, CellKind::Active)?;
    let terrain = build_sim_terrain_forcing(inputs.geom, inputs.sim_elevation_m, inputs.cfg);
    let free_trop_kappa = build_free_trop_drag(inputs.geom);
    let solver_cfg = PdeSolverConfig {
        relative_tolerance: 1.0e-5,
        absolute_tolerance: 1.0e-11,
        max_iterations: 400,
    };

    observer.on_progress(SimProgress {
        stage: SimStage::MoistureAndPrecipitation,
        fraction: 0.60,
        message: "Solving synoptic moisture transport & precipitation",
    });

    // Pass 1: solve initial 12-month moisture equilibrium concurrently across CPU cores.
    let pass1_months: Vec<MonthPass1> = (0..MONTHS_PER_YEAR)
        .into_par_iter()
        .map(|month| {
            solve_pass1_month(
                month,
                inputs,
                &all_active,
                &terrain,
                &free_trop_kappa,
                solver_cfg,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;

    // Spin up root-zone soil-moisture carryover across the annual cycle on the sim grid.
    let pass1_precip_refs: Vec<&[f64]> = pass1_months
        .iter()
        .map(|m| m.precip_mm.as_slice())
        .collect();
    let pass1_pet_refs: Vec<&[f64]> = pass1_months
        .iter()
        .map(|m| m.forcing.pet_land_mm.as_slice())
        .collect();
    let e_soil_carryover = compute_soil_carryover_source(
        &pass1_precip_refs,
        &pass1_pet_refs,
        inputs.sim_land_fraction.as_slice(),
    );

    // Pass 2: warm-started 12-month coupled solve including seasonal soil-moisture carryover.
    let monthly_results: Vec<MoistureMonthOutput> = pass1_months
        .into_par_iter()
        .zip(e_soil_carryover.par_iter())
        .map(|(m1, soil_src)| solve_pass2_month(m1, soil_src, inputs, &all_active, solver_cfg))
        .collect::<Result<Vec<_>, _>>()?;

    assemble_moisture_climate(monthly_results, inputs.cfg)
}

/// Builds transport winds and forcing for one month and runs Pass 1 Picard iterations.
fn solve_pass1_month(
    month: usize,
    inputs: &MoistureStageInputs<'_>,
    all_active: &Grid<CellKind>,
    terrain: &SimTerrainForcing,
    free_trop_kappa: &[f64],
    solver_cfg: PdeSolverConfig,
) -> Result<MonthPass1, EngineError> {
    let w = inputs.geom.width();
    let h = inputs.geom.height();
    let n = w * h;
    let dec_rad = solar_declination_rad(
        month,
        inputs.params.axial_tilt_deg,
        inputs.atm_cfg.seasonal_lag_days,
    );
    let dec_deg = dec_rad.to_degrees();
    let dec_insol_rad = solar_declination_rad(month, inputs.params.axial_tilt_deg, 0.0);

    let row_regimes: Vec<ZonalRegimeWeights> = (0..h)
        .map(|y| {
            ZonalRegimeWeights::compute(inputs.geom.lat_rad(y).to_degrees(), dec_deg, inputs.cfg)
        })
        .collect();

    let winds = compute_transport_winds(&TransportWindInputs {
        geom: inputs.geom,
        p_sfc_pa: inputs.atmosphere.pressure_monthly_pa[month].as_slice(),
        row_regimes: &row_regimes,
        free_trop_kappa,
        dec_rad,
        atm_cfg: inputs.atm_cfg,
        cfg: inputs.cfg,
    })?;

    let land_frac_s = inputs.sim_land_fraction.as_slice();
    let forcing = build_month_forcing(&MonthForcingInputs {
        geom: inputs.geom,
        mask_s: inputs.ocean_mask.as_slice(),
        land_frac_s,
        sst_s: inputs.ocean.sst_monthly_c[month].as_slice(),
        ice_s: inputs.ocean.sea_ice_fraction_monthly[month].as_slice(),
        p_s: inputs.atmosphere.pressure_monthly_pa[month].as_slice(),
        t_surf_s: inputs.temperature.surface_temp_monthly_c[month].as_slice(),
        t_sl_s: inputs.temperature.sealevel_temp_monthly_c[month].as_slice(),
        dec_insol_rad,
        moisture_factor: f64::from(inputs.params.moisture_factor),
        row_regimes: &row_regimes,
        terrain,
        winds: &winds,
        cfg: inputs.cfg,
    })?;

    let e_ocean_grid = Grid::from_vec(w, h, forcing.e_ocean.iter().map(|&v| to_f32(v)).collect())?;
    let mut picard = PicardState {
        q_sol: None,
        rh_factor: vec![1.0_f64; n],
        recycle_frac: init_recycle_fraction(
            land_frac_s,
            &forcing.pet_land_mm,
            inputs.cfg.max_evap_recycle_fraction,
        ),
        gamma_net: vec![0.0_f64; n],
        gamma_rec: vec![0.0_f64; n],
    };

    let pass1_cfg = PdeSolverConfig {
        relative_tolerance: 2.0e-4,
        ..solver_cfg
    };
    run_picard_loop(
        &PicardSolveInputs {
            geom: inputs.geom,
            all_active,
            land_frac_s,
            u_q: &winds.u_q,
            v_q: &winds.v_q,
            forcing: &forcing,
            total_src: &forcing.e_ocean,
            src_grid: &e_ocean_grid,
            cfg: inputs.cfg,
        },
        PicardRunConfig {
            iterations: PASS1_PICARD_ITERS,
            pass_solver_cfg: pass1_cfg,
            final_solver_cfg: pass1_cfg,
            update_after_final: true,
            label: "moisture.transport.pass1",
        },
        &mut picard,
    )?;

    let q_s = picard
        .q_sol
        .as_ref()
        .expect("PASS1_PICARD_ITERS >= 1")
        .as_slice();
    let precip_mm: Vec<f64> = (0..n)
        .map(|i| {
            f64::from(q_s[i]).max(0.0)
                * (picard.gamma_net[i] + picard.gamma_rec[i])
                * SECONDS_PER_MONTH
        })
        .collect();

    Ok(MonthPass1 {
        u_q: winds.u_q,
        v_q: winds.v_q,
        forcing,
        picard,
        precip_mm,
    })
}

/// Runs warm-started Pass 2 Picard iterations with seasonal soil-moisture carryover and packs
/// strictly non-negative monthly `q`, `E`, and `P` rasters.
fn solve_pass2_month(
    m1: MonthPass1,
    soil_src: &[f64],
    inputs: &MoistureStageInputs<'_>,
    all_active: &Grid<CellKind>,
    solver_cfg: PdeSolverConfig,
) -> Result<MoistureMonthOutput, EngineError> {
    let w = inputs.geom.width();
    let h = inputs.geom.height();
    let n = w * h;
    let MonthPass1 {
        u_q,
        v_q,
        forcing,
        mut picard,
        ..
    } = m1;

    let total_src: Vec<f64> = forcing
        .e_ocean
        .iter()
        .zip(soil_src)
        .map(|(&eo, &es)| eo + es)
        .collect();
    let src_grid = Grid::from_vec(w, h, total_src.iter().map(|&v| to_f32(v)).collect())?;

    run_picard_loop(
        &PicardSolveInputs {
            geom: inputs.geom,
            all_active,
            land_frac_s: inputs.sim_land_fraction.as_slice(),
            u_q: &u_q,
            v_q: &v_q,
            forcing: &forcing,
            total_src: &total_src,
            src_grid: &src_grid,
            cfg: inputs.cfg,
        },
        PicardRunConfig {
            iterations: PASS2_PICARD_ITERS,
            pass_solver_cfg: PdeSolverConfig {
                relative_tolerance: 2.0e-4,
                ..solver_cfg
            },
            final_solver_cfg: solver_cfg,
            update_after_final: false,
            label: "moisture.transport",
        },
        &mut picard,
    )?;

    let q_sol = picard.q_sol.expect("PASS2_PICARD_ITERS >= 1");
    let q_s = q_sol.as_slice();
    let mut q_out = Vec::with_capacity(n);
    let mut evap_out = Vec::with_capacity(n);
    let mut precip_out = Vec::with_capacity(n);
    for i in 0..n {
        let q_mm = f64::from(q_s[i]).max(0.0);
        let g_net = picard.gamma_net[i];
        let g_rec = picard.gamma_rec[i];
        let p_mm = q_mm * (g_net + g_rec) * SECONDS_PER_MONTH;
        let e_mm = (total_src[i] + q_mm * g_rec) * SECONDS_PER_MONTH;
        q_out.push(to_f32(q_mm));
        evap_out.push(to_f32(e_mm));
        precip_out.push(to_f32(p_mm));
    }

    Ok(MoistureMonthOutput {
        q: Grid::from_vec(w, h, q_out)?,
        evap: Grid::from_vec(w, h, evap_out)?,
        precip: Grid::from_vec(w, h, precip_out)?,
        u_q,
        v_q,
    })
}

/// Converts the 12 per-month output structs into [`MoistureClimate`].
fn assemble_moisture_climate(
    monthly_results: Vec<MoistureMonthOutput>,
    cfg: &Moisture25dConfig,
) -> Result<MoistureClimate, EngineError> {
    let mut q_months = Vec::with_capacity(MONTHS_PER_YEAR);
    let mut evap_months = Vec::with_capacity(MONTHS_PER_YEAR);
    let mut precip_months = Vec::with_capacity(MONTHS_PER_YEAR);
    let mut u_q_months = Vec::with_capacity(MONTHS_PER_YEAR);
    let mut v_q_months = Vec::with_capacity(MONTHS_PER_YEAR);
    for m in monthly_results {
        q_months.push(m.q);
        evap_months.push(m.evap);
        precip_months.push(m.precip);
        u_q_months.push(m.u_q);
        v_q_months.push(m.v_q);
    }

    Ok(MoistureClimate {
        precipitable_water_monthly_mm: into_monthly(q_months)?,
        evaporation_monthly_mm: into_monthly(evap_months)?,
        precip_synoptic_monthly_mm: into_monthly(precip_months)?,
        transport_wind_u_monthly_mps: into_monthly(u_q_months)?,
        transport_wind_v_monthly_mps: into_monthly(v_q_months)?,
        orographic_params: cfg.orographic,
    })
}
