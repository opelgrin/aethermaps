//! Stage 1.1 — Wind-driven ocean gyres (barotropic Stommel vorticity) and monthly SST.
//!
//! Solves on the configurable simulation grid ocean mask (`effective_elevation_m < 0.0`):
//! 1. Idealized Earth-like zonal wind stress `τ_x(φ)` (tropical trades, mid-latitude westerlies,
//!    polar easterlies) and its spherical curl.
//! 2. 2nd-order Stommel barotropic vorticity PDE (`-β ∂ψ/∂x - r_drag ∇²ψ = -curl(τ)/(ρ₀ H)`)
//!    with Dirichlet `ψ = 0` on land, yielding western boundary intensification on arbitrary
//!    coastlines.
//! 3. Surface drift currents `(u_o, v_o)` derived from `ψ` in physical spherical coordinates.
//! 4. Monthly steady-state SST advection–diffusion–restoring (`12` months) with a `-1.8 °C`
//!    seawater freezing floor and physical eastern-boundary coastal upwelling cooling.

use std::f64::consts::PI;

use rayon::prelude::*;

use crate::climate::{
    MONTHS_PER_YEAR, OceanClimate, SimObserver, SimProgress, SimStage, into_monthly,
};
use crate::climate_25d::saturate_speed;
use crate::error::EngineError;
use crate::grid::{EARTH_OMEGA_RAD_PER_S, EARTH_RADIUS_M, Grid, to_f32};
use crate::math::smoothstep;
use crate::params::PlanetParams;
use crate::solar::solar_declination_rad;
use crate::spherical_pde::{
    AdvectionForm, CellKind, PdeSolverConfig, PreparedSphericalPde, SphericalGeometry,
    SphericalPdeSpec, solve_spherical_pde_multilevel,
};

/// Reference seawater density (`kg/m³`).
const SEAWATER_DENSITY_KG_M3: f64 = 1_025.0;

/// Seawater freezing temperature (`°C`), marking sea-ice cover.
pub const SEAWATER_FREEZING_C: f32 = -1.8;

/// SST margin (`°C`) above the freezing floor within which an ocean cell counts as sea ice.
const SEA_ICE_MARGIN_C: f32 = 0.05;

/// SST threshold (`°C`) at or below which an ocean cell counts as sea ice.
pub const SEA_ICE_THRESHOLD_C: f32 = SEAWATER_FREEZING_C + SEA_ICE_MARGIN_C;

/// Whether a (freezing-floor-clamped) Stage 1.1 SST indicates sea-ice cover.
#[inline]
#[must_use]
pub(crate) fn is_sea_ice(sst_c: f32) -> bool {
    sst_c <= SEA_ICE_THRESHOLD_C
}

/// Smooth sea-ice cover fraction (`[0, 1]`) from the unclamped Stage 1.1 SST solution.
///
/// How far the solution falls below freezing measures the heat deficit that grows ice, so cover
/// rises from `0` at the freezing point to `1` once the deficit reaches `full_cover_deficit_c`.
/// Unlike the categorical [`is_sea_ice`] mask, this has no jump at the ice edge and is what the
/// downstream temperature and moisture stages must use.
#[inline]
#[must_use]
fn sea_ice_fraction(unclamped_sst_c: f32, full_cover_deficit_c: f64) -> f64 {
    let deficit_c = f64::from(SEAWATER_FREEZING_C) - f64::from(unclamped_sst_c);
    ice_cover_fraction(deficit_c, full_cover_deficit_c)
}

/// Ice cover fraction (`[0, 1]`) of water whose unclamped temperature lies `deficit_c` below its
/// freezing point, reaching `1` at `full_cover_deficit_c`.
#[inline]
#[must_use]
pub(crate) fn ice_cover_fraction(deficit_c: f64, full_cover_deficit_c: f64) -> f64 {
    smoothstep(0.0, full_cover_deficit_c.max(1.0e-3), deficit_c)
}

/// Internal physical tuning parameters for Stage 1.1 (kept separate from [`PlanetParams`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ocean25dConfig {
    /// Reference wind-stress amplitude (`Pa = N/m²`).
    pub wind_stress_pa: f64,
    /// Effective upper-ocean wind-driven layer depth (`m`) scaling surface gyre speeds.
    pub wind_layer_depth_m: f64,
    /// Stommel western-boundary layer width scale at the equator (`m`).
    pub stommel_boundary_width_m: f64,
    /// Maximum surface ocean drift speed (`m/s`) via smooth `tanh` saturation.
    pub max_current_speed_mps: f64,
    /// Horizontal eddy diffusivity for SST (`m²/s`).
    pub sst_diffusivity_m2ps: f64,
    /// Ocean mixed-layer thermal restoring timescale (`s`).
    pub sst_restoring_time_s: f64,
    /// Lag of peak ocean radiative heating behind solar solstice (`days`).
    pub sst_seasonal_lag_days: f64,
    /// Peak radiative-equilibrium SST at the thermal equator (`°C`).
    pub sst_equator_c: f64,
    /// Radiative-equilibrium SST floor at the winter pole before freezing clamp (`°C`).
    pub sst_pole_c: f64,
    /// Sine-latitude power controlling equator-to-pole SST gradient (`1 - |sin φ|^p`).
    pub sst_lat_power: f64,
    /// Fraction of axial-tilt declination migrated by the ocean thermal equator.
    pub sst_tilt_migration_factor: f64,
    /// Maximum eastern-boundary Ekman coastal upwelling cooling (`°C`).
    pub coastal_upwelling_max_c: f64,
    /// E-folding offshore reach of eastern-boundary coastal upwelling (`m`).
    pub coastal_upwelling_reach_m: f64,
    /// Unclamped SST deficit below freezing at which sea-ice cover becomes complete (`°C`).
    pub sea_ice_full_cover_deficit_c: f64,
}

impl Default for Ocean25dConfig {
    fn default() -> Self {
        Self {
            wind_stress_pa: 0.14,
            wind_layer_depth_m: 42.0,
            stommel_boundary_width_m: 360_000.0,
            max_current_speed_mps: 1.10,
            sst_diffusivity_m2ps: 2.0e4,
            sst_restoring_time_s: 220.0 * 86_400.0,
            sst_seasonal_lag_days: 45.0,
            sst_equator_c: 29.1,
            sst_pole_c: -11.4,
            sst_lat_power: 2.45,
            sst_tilt_migration_factor: 0.28,
            coastal_upwelling_max_c: 4.0,
            coastal_upwelling_reach_m: 700_000.0,
            sea_ice_full_cover_deficit_c: 2.0,
        }
    }
}

/// Evaluates idealized Earth-like zonal wind stress `τ_x(φ)` in Pascals (`+` Eastward).
///
/// Produces tropical trade easterlies (`|lat| < 29°`), strong mid-latitude westerlies
/// peaking around `±43°` (`29°–61°`), and polar easterlies (`> 61°`) vanishing smoothly at `±90°`.
#[must_use]
fn zonal_wind_stress_pa(lat_rad: f64, amp_pa: f64) -> f64 {
    let abs_lat_deg = lat_rad.to_degrees().abs();
    // Smooth sum of three physical wind belts (trades, westerlies, polar easterlies),
    // multiplied by a polar taper so stress vanishes cleanly at ±90°.
    let trades = -0.68 * (-((abs_lat_deg - 14.0) / 13.0).powi(2)).exp();
    let westerlies = 1.00 * (-((abs_lat_deg - 43.0) / 12.0).powi(2)).exp();
    let polar = -0.40 * (-((abs_lat_deg - 70.0) / 10.0).powi(2)).exp();
    let polar_t = ((90.0 - abs_lat_deg) / 8.0).clamp(0.0, 1.0);
    let polar_taper = polar_t * polar_t * (3.0 - 2.0 * polar_t);
    let smooth_taper = polar_taper * polar_taper * (3.0 - 2.0 * polar_taper);
    amp_pa * (trades + westerlies + polar) * smooth_taper
}

/// Evaluates the vertical curl `-(1 / (R cos φ)) d(τ_x cos φ)/dφ` (`N/m³`) analytically via
/// centered finite differences in latitude, preserving exact N/S antisymmetry.
fn wind_stress_curl_n_m3(lat_rad: f64, amp_pa: f64) -> f64 {
    let dphi = 1.0e-4_f64;
    let phi_n = (lat_rad + dphi).min(0.5 * PI - 1.0e-6);
    let phi_s = (lat_rad - dphi).max(-0.5 * PI + 1.0e-6);
    let span = phi_n - phi_s;
    let f_n = zonal_wind_stress_pa(phi_n, amp_pa) * phi_n.cos();
    let f_s = zonal_wind_stress_pa(phi_s, amp_pa) * phi_s.cos();
    let cos_phi = lat_rad.cos().max(1.0e-4);
    -(f_n - f_s) / (EARTH_RADIUS_M * cos_phi * span)
}

/// Runs Stage 1.1: solves barotropic Stommel gyres, surface currents, and 12-month SST on `geom`.
pub(crate) fn solve_ocean_stage(
    geom: &SphericalGeometry,
    ocean_mask: &Grid<u8>,
    params: &PlanetParams,
    cfg: &Ocean25dConfig,
    observer: &mut dyn SimObserver,
) -> Result<OceanClimate, EngineError> {
    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    let w = geom.width();
    let h = geom.height();

    observer.on_progress(SimProgress {
        stage: SimStage::OceanGyresAndSst,
        fraction: 0.02,
        message: "Solving ocean gyre streamfunction",
    });

    // 1. Solve Stommel barotropic vorticity PDE on the ocean mask.
    let psi = solve_stommel_streamfunction(geom, ocean_mask, cfg)?;

    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    // 2. Derive surface ocean drift currents `(u_o, v_o)` from `ψ`.
    let (current_u_mps, current_v_mps) = derive_surface_currents(geom, ocean_mask, &psi, cfg)?;

    // 3. Compute eastern-boundary coastal upwelling cooling mask (coastline-derived, general).
    let upwelling_cooling_c =
        compute_eastern_boundary_upwelling(geom, ocean_mask, &current_v_mps, cfg);

    // 4. Solve 12 monthly steady-state SST advection–diffusion–restoring PDEs.
    let sst_cells = Grid::from_vec(
        w,
        h,
        ocean_mask
            .as_slice()
            .iter()
            .map(|&is_ocean| {
                if is_ocean != 0 {
                    CellKind::Active
                } else {
                    CellKind::NeumannWall
                }
            })
            .collect(),
    )?;

    let k_sst = Grid::new(w, h, to_f32(cfg.sst_diffusivity_m2ps))?;
    let inv_tau = 1.0 / cfg.sst_restoring_time_s;
    let r_sst = Grid::new(w, h, to_f32(inv_tau))?;
    let solver_cfg = PdeSolverConfig {
        relative_tolerance: 1.0e-5,
        absolute_tolerance: 1.0e-10,
        max_iterations: 400,
    };

    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }
    observer.on_progress(SimProgress {
        stage: SimStage::OceanGyresAndSst,
        fraction: 0.08,
        message: "Solving monthly sea surface temperature",
    });

    // All 12 monthly SST PDEs share the exact same ocean currents, diffusivity, restoring rate,
    // and ocean mask, so assemble and factor the 5-point operator + preconditioner ONCE and
    // solve all 12 months concurrently across CPU cores.
    let prepared_sst = PreparedSphericalPde::prepare(
        geom,
        AdvectionForm::Advective,
        &sst_cells,
        &current_u_mps,
        &current_v_mps,
        &k_sst,
        &r_sst,
    )?;

    let ctx = SstMonthCtx {
        geom,
        mask_s: ocean_mask.as_slice(),
        upwelling_cooling_c: &upwelling_cooling_c,
        prepared_sst: &prepared_sst,
        params,
        cfg,
        solver_cfg,
    };
    let monthly_results: Vec<(Grid<f32>, Grid<f32>)> = (0..MONTHS_PER_YEAR)
        .into_par_iter()
        .map(|month| solve_sst_month(month, &ctx))
        .collect::<Result<Vec<_>, _>>()?;
    let (sst_months, ice_months): (Vec<_>, Vec<_>) = monthly_results.into_iter().unzip();

    Ok(OceanClimate {
        streamfunction_m2ps: Some(psi),
        current_u_mps,
        current_v_mps,
        sst_monthly_c: into_monthly(sst_months)?,
        sea_ice_fraction_monthly: into_monthly(ice_months)?,
    })
}

struct SstMonthCtx<'a> {
    geom: &'a SphericalGeometry,
    mask_s: &'a [u8],
    upwelling_cooling_c: &'a [f64],
    prepared_sst: &'a PreparedSphericalPde,
    params: &'a PlanetParams,
    cfg: &'a Ocean25dConfig,
    solver_cfg: PdeSolverConfig,
}

/// Solves one calendar month's steady-state SST advection–diffusion–restoring PDE and sea-ice cover.
fn solve_sst_month(
    month: usize,
    ctx: &SstMonthCtx<'_>,
) -> Result<(Grid<f32>, Grid<f32>), EngineError> {
    let (w, h) = (ctx.geom.width(), ctx.geom.height());
    let n = w * h;
    let inv_tau = 1.0 / ctx.cfg.sst_restoring_time_s;
    let temp_offset_c = f64::from(ctx.params.global_temp_offset_c);
    let dec_ocean_rad = solar_declination_rad(
        month,
        ctx.params.axial_tilt_deg,
        ctx.cfg.sst_seasonal_lag_days,
    );

    let mut source_data = Vec::with_capacity(n);
    let mut guess_data = Vec::with_capacity(n);
    for y in 0..h {
        let lat_rad = ctx.geom.lat_rad(y);
        let t_eq_base = radiative_equilibrium_sst_c(lat_rad, dec_ocean_rad, temp_offset_c, ctx.cfg);
        let row_off = y * w;
        for x in 0..w {
            let idx = row_off + x;
            if ctx.mask_s[idx] != 0 {
                let t_eq = t_eq_base - ctx.upwelling_cooling_c[idx];
                source_data.push(to_f32(t_eq * inv_tau));
                guess_data.push(to_f32(t_eq));
            } else {
                source_data.push(0.0);
                guess_data.push(0.0);
            }
        }
    }
    let source = Grid::from_vec(w, h, source_data)?;
    let guess = Grid::from_vec(w, h, guess_data)?;

    let sol = ctx
        .prepared_sst
        .solve_rhs_sequential(&source, Some(&guess), ctx.solver_cfg)?
        .into_converged_field("ocean.sst")?;

    let mut clamped = Vec::with_capacity(n);
    let mut ice_fraction = Vec::with_capacity(n);
    for (&raw, &is_ocean) in sol.as_slice().iter().zip(ctx.mask_s.iter()) {
        if is_ocean != 0 {
            clamped.push(raw.max(SEAWATER_FREEZING_C));
            ice_fraction.push(to_f32(sea_ice_fraction(
                raw,
                ctx.cfg.sea_ice_full_cover_deficit_c,
            )));
        } else {
            clamped.push(0.0);
            ice_fraction.push(0.0);
        }
    }
    Ok((
        Grid::from_vec(w, h, clamped)?,
        Grid::from_vec(w, h, ice_fraction)?,
    ))
}

/// Solves the 2nd-order Stommel barotropic vorticity equation on the ocean mask:
///
/// `-β ∂ψ/∂x - r_drag ∇²ψ = -curl(τ) / (ρ₀ H)`, with `ψ = 0` on land.
///
/// Scaled by `K_0 / r_drag` so the PDE inputs stay in well-conditioned `O(1)..O(1e5)` ranges.
fn solve_stommel_streamfunction(
    geom: &SphericalGeometry,
    ocean_mask: &Grid<u8>,
    cfg: &Ocean25dConfig,
) -> Result<Grid<f32>, EngineError> {
    let w = geom.width();
    let h = geom.height();
    let n = w * h;

    let has_land = ocean_mask.as_slice().contains(&0);
    let cells = Grid::from_vec(
        w,
        h,
        ocean_mask
            .as_slice()
            .iter()
            .map(|&is_ocean| {
                if is_ocean != 0 {
                    CellKind::Active
                } else {
                    CellKind::Dirichlet(0.0)
                }
            })
            .collect(),
    )?;

    let beta_eq = 2.0 * EARTH_OMEGA_RAD_PER_S / EARTH_RADIUS_M;
    let r_drag = beta_eq * cfg.stommel_boundary_width_m;
    let k_scale = 1.0e5_f64;
    let inv_delta_s = 1.0 / cfg.stommel_boundary_width_m;
    let rhs_factor = -k_scale / (r_drag * SEAWATER_DENSITY_KG_M3 * cfg.wind_layer_depth_m);

    // Tiny stabilization reaction guarantees nonsingularity even on a 100% Blank Ocean world.
    let stab_reaction = if has_land {
        k_scale / (20.0 * EARTH_RADIUS_M).powi(2)
    } else {
        k_scale / (2.0 * EARTH_RADIUS_M).powi(2)
    };

    let mut u_data = Vec::with_capacity(n);
    let mut source_data = Vec::with_capacity(n);
    for y in 0..h {
        let lat_rad = geom.lat_rad(y);
        let u_beta = -k_scale * inv_delta_s * geom.cos_lat(y);
        let curl_tau = wind_stress_curl_n_m3(lat_rad, cfg.wind_stress_pa);
        let s_val = rhs_factor * curl_tau;
        let u_f32 = to_f32(u_beta);
        let s_f32 = to_f32(s_val);
        for _ in 0..w {
            u_data.push(u_f32);
            source_data.push(s_f32);
        }
    }

    let u_pde = Grid::from_vec(w, h, u_data)?;
    let v_zero = Grid::new(w, h, 0.0_f32)?;
    let k_pde = Grid::new(w, h, to_f32(k_scale))?;
    let r_pde = Grid::new(w, h, to_f32(stab_reaction))?;
    let source = Grid::from_vec(w, h, source_data)?;

    let sol = solve_spherical_pde_multilevel(
        geom,
        &SphericalPdeSpec {
            advection_form: AdvectionForm::Advective,
            cells: &cells,
            u_mps: &u_pde,
            v_mps: &v_zero,
            diffusivity_m2ps: &k_pde,
            reaction_inv_s: &r_pde,
            source_per_s: &source,
            initial_guess: None,
        },
        PdeSolverConfig {
            relative_tolerance: 1.0e-6,
            absolute_tolerance: 1.0e-12,
            max_iterations: 600,
        },
    )?;

    sol.into_converged_field("ocean.stommel_streamfunction")
}

/// Derives surface ocean velocities `(u_o, v_o)` (`m/s`) from streamfunction `ψ` (`m²/s`):
/// `u_o = -(1/R) ∂ψ/∂φ = (ψ[y+1] - ψ[y-1]) / (2 Δy)`,
/// `v_o = +(1/(R cos φ)) ∂ψ/∂λ = (ψ[x+1] - ψ[x-1]) / (2 Δx)`.
fn derive_surface_currents(
    geom: &SphericalGeometry,
    ocean_mask: &Grid<u8>,
    psi: &Grid<f32>,
    cfg: &Ocean25dConfig,
) -> Result<(Grid<f32>, Grid<f32>), EngineError> {
    let w = geom.width();
    let h = geom.height();
    let n = w * h;
    let psi_s = psi.as_slice();
    let mask_s = ocean_mask.as_slice();

    let mut u_out = vec![0.0_f32; n];
    let mut v_out = vec![0.0_f32; n];

    for y in 0..h {
        let row_off = y * w;
        // Smooth polar speed taper avoids extreme 1/cos(lat) gradients right at ±89°.
        let polar_taper = (geom.cos_lat(y) / 0.12).min(1.0);

        for x in 0..w {
            let idx = row_off + x;
            if mask_s[idx] == 0 {
                continue;
            }
            // `y` increases southward, so `u_o = -(1/R) ∂ψ/∂φ = +∂ψ/∂y_south`.
            let u_raw = geom.d_dy_south(psi_s, x, y);
            let v_raw = geom.d_dx_east(psi_s, x, y) * polar_taper;

            // Smoothly saturate extreme strait/grid-corner speeds while preserving direction.
            let (u_val, v_val) = saturate_speed(u_raw, v_raw, cfg.max_current_speed_mps);
            u_out[idx] = to_f32(u_val);
            v_out[idx] = to_f32(v_val);
        }
    }

    Ok((Grid::from_vec(w, h, u_out)?, Grid::from_vec(w, h, v_out)?))
}

/// Computes physical eastern-boundary coastal upwelling cooling (`°C >= 0`) for every sim cell.
///
/// In the subtropics (`10°–42°`), equatorward alongshore flow west of a continental coastline
/// drives offshore Ekman transport and deep cold-water upwelling (Humboldt, Benguela, California,
/// Canary, and analogous fantasy eastern ocean margins).
fn compute_eastern_boundary_upwelling(
    geom: &SphericalGeometry,
    ocean_mask: &Grid<u8>,
    current_v_mps: &Grid<f32>,
    cfg: &Ocean25dConfig,
) -> Vec<f64> {
    let w = geom.width();
    let h = geom.height();
    let n = w * h;
    let mut cooling = vec![0.0_f64; n];
    if cfg.coastal_upwelling_max_c <= 0.0 || cfg.coastal_upwelling_reach_m <= 0.0 {
        return cooling;
    }

    let mask_s = ocean_mask.as_slice();
    let v_s = current_v_mps.as_slice();

    for y in 0..h {
        let lat_deg = geom.lat_rad(y).to_degrees();
        let abs_lat = lat_deg.abs();
        // Subtropical trade/eastern-boundary upwelling envelope peaking near 20°–32°.
        let lat_env = (-((abs_lat - 26.0) / 13.0).powi(2)).exp();
        if lat_env < 1.0e-3 {
            continue;
        }

        let hemi_sign = if lat_deg >= 0.0 { 1.0 } else { -1.0 };
        let dx = geom.dx_m(y);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "reach_m and dx are strictly positive and clamped to w / 2 below"
        )]
        let max_steps = (((cfg.coastal_upwelling_reach_m * 3.5) / dx).ceil() as usize).min(w / 2);
        let row_off = y * w;

        for x in 0..w {
            let idx = row_off + x;
            if mask_s[idx] == 0 {
                continue;
            }

            // Equatorward current component: `v < 0` in NH, `v > 0` in SH.
            let equatorward_mps = (-f64::from(v_s[idx]) * hemi_sign).max(0.0);
            if equatorward_mps < 1.0e-4 {
                continue;
            }

            // Scan eastward to measure physical distance to the nearest continental coast.
            let mut dist_to_east_land = None;
            for step in 1..=max_steps {
                let xe = (x + step) % w;
                if mask_s[row_off + xe] == 0 {
                    dist_to_east_land = Some((step as f64 - 0.5) * dx);
                    break;
                }
            }

            if let Some(dist_m) = dist_to_east_land {
                let coast_decay = (-dist_m / cfg.coastal_upwelling_reach_m).exp();
                // Current strength factor saturates smoothly around ~0.08 m/s equatorward drift.
                let flow_factor = (equatorward_mps / 0.08).tanh();
                cooling[idx] = cfg.coastal_upwelling_max_c * lat_env * coast_decay * flow_factor;
            }
        }
    }

    cooling
}

/// Radiative-equilibrium ocean temperature `T_eq(φ, m)` (`°C`) before advection & freezing clamp.
///
/// Uses a smooth tropical-plateau profile `1 - |sin φ_eff|^p` (`p >= 2` is C² at the thermal
/// equator) so the tropical warm pool stays broad while mid-to-polar latitudes cool steeply enough
/// to sustain realistic seasonal sea ice in both hemispheres.
#[must_use]
fn radiative_equilibrium_sst_c(
    lat_rad: f64,
    dec_ocean_rad: f64,
    global_temp_offset_c: f64,
    cfg: &Ocean25dConfig,
) -> f64 {
    let eff_lat =
        (lat_rad - cfg.sst_tilt_migration_factor * dec_ocean_rad).clamp(-0.5 * PI, 0.5 * PI);
    let sin_eff = eff_lat.sin().abs().min(1.0);
    let warmth = 1.0 - sin_eff.powf(cfg.sst_lat_power);
    let span = cfg.sst_equator_c - cfg.sst_pole_c;
    cfg.sst_pole_c + span * warmth + global_temp_offset_c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::climate::{NoopObserver, SimConfig};
    use crate::climate_25d::{Climate25dConfig, simulate_climate, simulate_climate_with_config};
    use crate::elevation::WorldElevation;
    use crate::grid::{lat_deg_for_row, lon_deg_for_col};
    use crate::terrain::{SyntheticWorldKind, generate_synthetic_world};

    #[test]
    fn zonal_wind_stress_has_expected_belts_and_hemispheric_symmetry() {
        let amp = 0.14;
        // Tropical easterlies
        assert!(zonal_wind_stress_pa(14.0_f64.to_radians(), amp) < -0.05);
        // Mid-latitude westerlies
        assert!(zonal_wind_stress_pa(43.0_f64.to_radians(), amp) > 0.10);
        // Polar easterlies
        assert!(zonal_wind_stress_pa(70.0_f64.to_radians(), amp) < -0.02);
        // Vanishes at poles
        assert!(zonal_wind_stress_pa(89.99_f64.to_radians(), amp).abs() < 1.0e-6);

        // Exact N/S symmetry of wind stress and exact antisymmetry of curl
        for lat_deg in [10.0_f64, 25.0, 45.0, 65.0] {
            let n = zonal_wind_stress_pa(lat_deg.to_radians(), amp);
            let s = zonal_wind_stress_pa((-lat_deg).to_radians(), amp);
            assert!((n - s).abs() < 1.0e-12);

            let curl_n = wind_stress_curl_n_m3(lat_deg.to_radians(), amp);
            let curl_s = wind_stress_curl_n_m3((-lat_deg).to_radians(), amp);
            assert!((curl_n + curl_s).abs() < 1.0e-15);
        }

        // NH subtropical curl is negative (drives clockwise ψ > 0 gyre)
        assert!(wind_stress_curl_n_m3(30.0_f64.to_radians(), amp) < 0.0);
        // NH subpolar curl is positive (drives counterclockwise ψ < 0 gyre)
        assert!(wind_stress_curl_n_m3(60.0_f64.to_radians(), amp) > 0.0);
    }

    #[test]
    fn rectangular_ocean_basin_produces_clockwise_nh_and_counterclockwise_sh_gyres() {
        // Two meridian continents splitting the globe into clean ocean basins.
        let edit = Grid::from_fn(180, 90, |x, _| {
            if x < 10 || (85..95).contains(&x) {
                500.0_f32
            } else {
                -3_000.0_f32
            }
        })
        .unwrap();
        let elev = WorldElevation::new(edit).unwrap();
        let sim = simulate_climate(
            &elev,
            &PlanetParams::default(),
            &SimConfig::new(90, 45),
            &mut NoopObserver,
        )
        .unwrap();

        assert!(sim.is_valid());
        let psi = sim.ocean.streamfunction_m2ps.as_ref().unwrap();

        // Check subtropical gyre sign in NH (~30°N) vs SH (~30°S) inside the western basin.
        let (_, y_30n) = psi.nearest_cell(30.0, -90.0);
        let (_, y_30s) = psi.nearest_cell(-30.0, -90.0);
        let (x_west, _) = psi.nearest_cell(30.0, -145.0);
        let (x_east, _) = psi.nearest_cell(30.0, -25.0);

        let psi_nh = *psi.get(x_west, y_30n);
        let psi_sh = *psi.get(x_west, y_30s);
        assert!(
            psi_nh > 0.0,
            "expected clockwise NH gyre (ψ > 0), got {psi_nh}"
        );
        assert!(
            psi_sh < 0.0,
            "expected counterclockwise SH gyre (ψ < 0), got {psi_sh}"
        );

        // Western boundary warms NH subtropical west margin vs east margin!
        let mean_sst = sim.ocean.annual_mean_sst_c();
        let sst_w = *mean_sst.get(x_west, y_30n);
        let sst_e = *mean_sst.get(x_east, y_30n);
        assert!(
            sst_w > sst_e + 1.5,
            "expected warmer western boundary at 30°N: west={sst_w:.2}°C, east={sst_e:.2}°C"
        );
    }

    #[test]
    fn global_temp_offset_and_axial_tilt_shift_sst_monotonically() {
        let world = generate_synthetic_world(
            SyntheticWorldKind::Supercontinent,
            128,
            64,
            SyntheticWorldKind::Supercontinent.default_seed(),
        )
        .unwrap();
        let cfg = SimConfig::new(72, 36);

        let cold_params = PlanetParams {
            global_temp_offset_c: -6.0,
            ..PlanetParams::default()
        };
        let warm_params = PlanetParams {
            global_temp_offset_c: 6.0,
            ..PlanetParams::default()
        };

        let cold = simulate_climate(&world, &cold_params, &cfg, &mut NoopObserver).unwrap();
        let warm = simulate_climate(&world, &warm_params, &cfg, &mut NoopObserver).unwrap();

        let ocean_mean = |sim: &crate::climate::SimClimate| {
            let mean_grid = sim.ocean.annual_mean_sst_c();
            let mut sum = 0.0_f64;
            let mut wsum = 0.0_f64;
            for y in 0..mean_grid.height() {
                let area = mean_grid.cell_area_m2(y);
                for x in 0..mean_grid.width() {
                    if *sim.ocean_mask.get(x, y) != 0 {
                        let t = *mean_grid.get(x, y);
                        assert!(t >= SEAWATER_FREEZING_C - 1.0e-5);
                        sum += f64::from(t) * area;
                        wsum += area;
                    }
                }
            }
            sum / wsum
        };

        let t_cold = ocean_mean(&cold);
        let t_warm = ocean_mean(&warm);
        assert!(
            t_warm > t_cold + 8.0,
            "expected strong SST warming across [-6, +6]°C offset: cold={t_cold:.2}, warm={t_warm:.2}"
        );

        // Higher axial tilt must increase NH mid-latitude Jul-Jan seasonal swing.
        let low_tilt = simulate_climate(
            &world,
            &PlanetParams {
                axial_tilt_deg: 10.0,
                ..PlanetParams::default()
            },
            &cfg,
            &mut NoopObserver,
        )
        .unwrap();
        let high_tilt = simulate_climate(
            &world,
            &PlanetParams {
                axial_tilt_deg: 35.0,
                ..PlanetParams::default()
            },
            &cfg,
            &mut NoopObserver,
        )
        .unwrap();

        let midlat_swing = |sim: &crate::climate::SimClimate| {
            let mut sum = 0.0_f64;
            let mut count = 0_usize;
            for y in 0..sim.meta.sim_height {
                let lat = sim.sim_elevation_m.lat_deg(y);
                if (30.0..=50.0).contains(&lat) {
                    for x in 0..sim.meta.sim_width {
                        if *sim.ocean_mask.get(x, y) != 0 {
                            let jul = f64::from(*sim.ocean.sst_monthly_c[6].get(x, y));
                            let jan = f64::from(*sim.ocean.sst_monthly_c[0].get(x, y));
                            sum += jul - jan;
                            count += 1;
                        }
                    }
                }
            }
            sum / count as f64
        };

        assert!(midlat_swing(&high_tilt) > midlat_swing(&low_tilt) * 2.0);
    }

    #[test]
    fn blank_ocean_world_solves_cleanly_without_nans() {
        let edit = Grid::new(64, 32, -4_000.0_f32).unwrap();
        let world = WorldElevation::new(edit).unwrap();
        let sim = simulate_climate_with_config(
            &world,
            &PlanetParams::default(),
            &SimConfig::new(72, 36),
            &Climate25dConfig::default(),
            &mut NoopObserver,
        )
        .unwrap();
        assert!(sim.is_valid());
    }

    #[test]
    fn sea_ice_fraction_grows_smoothly_below_freezing_and_only_on_frozen_ocean() {
        let full_c = Ocean25dConfig::default().sea_ice_full_cover_deficit_c;
        let at_deficit =
            |d: f64| sea_ice_fraction(to_f32(f64::from(SEAWATER_FREEZING_C) - d), full_c);
        assert_eq!(at_deficit(-5.0), 0.0);
        assert_eq!(at_deficit(0.0), 0.0);
        assert!((at_deficit(full_c) - 1.0).abs() < 1.0e-6);
        assert_eq!(at_deficit(full_c + 5.0), 1.0);
        let samples: Vec<f64> = (0..=100)
            .map(|i| at_deficit(full_c * f64::from(i) / 100.0))
            .collect();
        assert!(
            samples
                .windows(2)
                .all(|p| p[1] >= p[0] && p[1] - p[0] < 0.02),
            "sea-ice fraction must rise monotonically without a jump"
        );

        let world = generate_synthetic_world(
            SyntheticWorldKind::Supercontinent,
            128,
            64,
            SyntheticWorldKind::Supercontinent.default_seed(),
        )
        .unwrap();
        let sim = simulate_climate(
            &world,
            &PlanetParams::default(),
            &SimConfig::new(72, 36),
            &mut NoopObserver,
        )
        .unwrap();
        let mut max_ice = 0.0_f32;
        for (ice, sst) in sim
            .ocean
            .sea_ice_fraction_monthly
            .iter()
            .zip(&sim.ocean.sst_monthly_c)
        {
            for ((&f, &t), &is_ocean) in ice
                .as_slice()
                .iter()
                .zip(sst.as_slice())
                .zip(sim.ocean_mask.as_slice())
            {
                assert!((0.0..=1.0).contains(&f));
                if f > 0.0 {
                    assert!(is_ocean != 0 && t <= SEAWATER_FREEZING_C);
                }
                max_ice = max_ice.max(f);
            }
        }
        assert!(max_ice > 0.5, "expected winter sea ice, max {max_ice}");
    }

    #[test]
    fn both_hemispheres_develop_winter_sea_ice_at_high_latitudes() {
        let edit = Grid::new(64, 32, -4_000.0_f32).unwrap();
        let world = WorldElevation::new(edit).unwrap();
        let sim = simulate_climate(
            &world,
            &PlanetParams::default(),
            &SimConfig::new(72, 36),
            &mut NoopObserver,
        )
        .unwrap();

        let hemi_ice_fraction = |month: usize, north: bool| -> f64 {
            let ice = &sim.ocean.sea_ice_fraction_monthly[month];
            let (mut ice_area, mut band_area) = (0.0_f64, 0.0_f64);
            for y in 0..ice.height() {
                let lat = ice.lat_deg(y);
                let in_band = if north { lat >= 60.0 } else { lat <= -60.0 };
                if !in_band {
                    continue;
                }
                let area = ice.cell_area_m2(y);
                for x in 0..ice.width() {
                    ice_area += f64::from(*ice.get(x, y)) * area;
                    band_area += area;
                }
            }
            ice_area / band_area
        };

        let nh_winter = hemi_ice_fraction(1, true);
        let sh_winter = hemi_ice_fraction(7, false);
        assert!(
            nh_winter > 0.35 && sh_winter > 0.35,
            "expected substantial winter sea ice in both hemispheres: NH={nh_winter:.2}, SH={sh_winter:.2}"
        );
        assert!(
            (nh_winter - sh_winter).abs() < 0.05,
            "aqua-planet winter sea ice must be symmetric between hemispheres: NH={nh_winter:.2}, SH={sh_winter:.2}"
        );
    }

    #[test]
    fn stommel_solve_converges_around_a_single_continent_on_fine_sim_grids() {
        // A lone continent leaves one ocean connected around the globe, the slowest shape for the
        // streamfunction solve: without coarse levels it runs out of iterations at 360x180.
        let (w, h) = (360, 180);
        let geom = SphericalGeometry::new(w, h).unwrap();
        let ocean_around = |is_land: &dyn Fn(f64, f64) -> bool| {
            Grid::from_fn(w, h, |x, y| {
                u8::from(!is_land(lat_deg_for_row(y, h), lon_deg_for_col(x, w)))
            })
            .unwrap()
        };
        let rectangle = ocean_around(&|lat, lon| (15.0..=60.0).contains(&lat) && lon.abs() <= 50.0);
        let ellipse =
            ocean_around(&|lat, lon| ((lat - 38.0) / 24.0).powi(2) + (lon / 50.0).powi(2) <= 1.0);

        for (name, mask) in [("rectangle", rectangle), ("ellipse", ellipse)] {
            let psi = solve_stommel_streamfunction(&geom, &mask, &Ocean25dConfig::default())
                .unwrap_or_else(|err| panic!("{name}: {err}"));
            // Subtropical gyres keep opposite signs off the continent's east coast (its ocean
            // basin's western boundary) and at the mirrored southern latitude.
            let (x, y_north) = psi.nearest_cell(28.0, 60.0);
            let (_, y_south) = psi.nearest_cell(-28.0, 60.0);
            assert!(
                *psi.get(x, y_north) > 0.0 && *psi.get(x, y_south) < 0.0,
                "{name}: expected clockwise NH and counterclockwise SH gyres"
            );
        }
    }
}
