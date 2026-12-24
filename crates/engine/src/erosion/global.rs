//! Global planetary hydraulic (Braun & Willett 2013 Fastscape) + thermal erosion solver.

use std::time::Instant;

use rayon::prelude::*;

use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::sculpt::{MAX_SCULPT_ELEVATION_M, MIN_SCULPT_ELEVATION_M};

use super::config::{
    BASE_ERODIBILITY_M, DEFAULT_RAIN_REF_MM, ErosionObserver, ErosionProgress, GlobalErosionConfig,
    GlobalErosionSummary, ISOSTATIC_COAST_TAPER_M, MAX_DEPOSIT_PER_STEP_M, MIN_COAST_LAND_M,
    NO_RECEIVER, RAIN_WEIGHT_CAP, RAIN_WEIGHT_FLOOR, STREAM_POWER_M, STREAM_POWER_REF_AREA_M2,
    THERMAL_DIFFUSIVITY_M2, VALLEY_WIDTH_M,
};
use super::drainage::{DrainageNetwork, SphericalD8Geometry};
use super::flow_width::FlowWindow;
use super::thermal::step_thermal_talus;

/// Computes normalized per-cell rainfall erosion weights (`[RAIN_WEIGHT_FLOOR, RAIN_WEIGHT_CAP]`).
fn build_rain_weights(
    eff_elev_m: &[f32],
    geom: &SphericalD8Geometry,
    rainfall_mm: Option<&Grid<f32>>,
) -> (Vec<f32>, bool) {
    let n = eff_elev_m.len();
    let Some(rain_grid) = rainfall_mm else {
        return (vec![1.0_f32; n], false);
    };
    if rain_grid.len() != n {
        return (vec![1.0_f32; n], false);
    }

    let rain_s = rain_grid.as_slice();
    let mut sum_weighted = 0.0_f64;
    let mut sum_area = 0.0_f64;
    for (idx, (&elev, &r)) in eff_elev_m.iter().zip(rain_s).enumerate() {
        if elev >= 0.0 && r.is_finite() && r > 0.0 {
            let area = geom.row_area_m2[idx / geom.w];
            sum_weighted += f64::from(r) * area;
            sum_area += area;
        }
    }
    let rain_ref = if sum_area > 0.0 && sum_weighted / sum_area > 10.0 {
        sum_weighted / sum_area
    } else {
        DEFAULT_RAIN_REF_MM
    };

    let inv_ref = 1.0 / rain_ref;
    let weights = rain_s
        .par_iter()
        .map(|&r| {
            let norm = if r.is_finite() && r > 0.0 {
                f64::from(r) * inv_ref
            } else {
                0.0
            };
            let w_val = (RAIN_WEIGHT_FLOOR + (1.0 - RAIN_WEIGHT_FLOOR) * norm)
                .clamp(RAIN_WEIGHT_FLOOR, RAIN_WEIGHT_CAP);
            to_f32(w_val)
        })
        .collect();
    (weights, true)
}

/// Reusable scratch buffers for [`erode_global`] so iterations allocate zero memory.
struct ErosionScratch {
    flow: DrainageNetwork,
    gathered_m2: Vec<f32>,
    incised_m: Vec<f32>,
    sediment_m3: Vec<f32>,
    thermal_buf: Vec<f32>,
}

impl ErosionScratch {
    fn new(n: usize) -> Self {
        Self {
            flow: DrainageNetwork::new(n),
            gathered_m2: vec![0.0; n],
            incised_m: vec![0.0; n],
            sediment_m3: vec![0.0; n],
            thermal_buf: vec![0.0; n],
        }
    }
}

/// Applies Braun & Willett (2013) implicit stream-power incision (downstream → upstream),
/// returning `(sum_incised_volume_m3, sum_land_area_m2)` for optional isostatic rebound.
fn apply_stream_power_incision(
    eff_m: &mut [f32],
    geom: &SphericalD8Geometry,
    config: &GlobalErosionConfig,
    scratch: &mut ErosionScratch,
) -> (f64, f64) {
    scratch.incised_m.fill(0.0);
    let k_step_m = BASE_ERODIBILITY_M * f64::from(config.hydraulic_strength);
    let inv_ref_area = 1.0 / STREAM_POWER_REF_AREA_M2;
    let mut sum_incised_area_m3 = 0.0_f64;
    let mut sum_land_area_m2 = 0.0_f64;

    for &u_u32 in scratch.flow.order.iter().rev() {
        let u = u_u32 as usize;
        let rec = scratch.flow.receiver[u];
        if rec == NO_RECEIVER {
            continue;
        }
        let r = rec as usize;
        let h_u = eff_m[u];
        let h_r = if config.protect_ocean && eff_m[r] < 0.0 {
            MIN_COAST_LAND_M.min(h_u)
        } else {
            eff_m[r]
        };

        let area_u = geom.cell_area_m2(u);
        sum_land_area_m2 += area_u;

        if h_u > h_r {
            let q_norm =
                (f64::from(scratch.gathered_m2[u]).max(0.0) * inv_ref_area).powf(STREAM_POWER_M);
            let dist_m = f64::from(scratch.flow.receiver_dist_m[u]).max(1.0);
            let factor = (k_step_m * q_norm) / dist_m;
            let h_new = to_f32((f64::from(h_u) + factor * f64::from(h_r)) / (1.0 + factor));
            let dh = (h_u - h_new).max(0.0);
            eff_m[u] = h_new;
            scratch.incised_m[u] = dh;
            sum_incised_area_m3 += f64::from(dh) * area_u;
        }
    }

    (sum_incised_area_m3, sum_land_area_m2)
}

/// Deposits a fraction of incised fluvial sediment along low-slope plains, piedmonts, and pits.
fn apply_alluvial_deposition(
    eff_m: &mut [f32],
    geom: &SphericalD8Geometry,
    config: &GlobalErosionConfig,
    scratch: &mut ErosionScratch,
) {
    if config.deposition_fraction <= 1.0e-4 {
        return;
    }
    scratch.sediment_m3.fill(0.0);
    let dep_frac = f64::from(config.deposition_fraction);
    let alluvial_slope_ref = 0.008_f64;

    for &u_u32 in &scratch.flow.order {
        let u = u_u32 as usize;
        let area_u = geom.cell_area_m2(u);
        let incoming =
            f64::from(scratch.sediment_m3[u]) + f64::from(scratch.incised_m[u]) * area_u * dep_frac;

        let rec = scratch.flow.receiver[u];
        if rec == NO_RECEIVER {
            continue;
        }
        let r = rec as usize;
        let h_u = eff_m[u];
        let h_r = if config.protect_ocean && eff_m[r] < 0.0 {
            0.0_f32
        } else {
            eff_m[r]
        };
        let dist_m = f64::from(scratch.flow.receiver_dist_m[u]).max(1.0);
        let slope = f64::from(h_u - h_r) / dist_m;

        let mut remaining = incoming;
        if incoming > 0.0 && (!config.protect_ocean || h_u >= 0.0) {
            if slope <= 0.0 {
                let headroom_m = f64::from((h_r - h_u).min(MAX_DEPOSIT_PER_STEP_M)).max(0.0);
                let avail_m = (incoming / area_u).min(headroom_m * 0.5);
                if avail_m > 0.0 {
                    eff_m[u] = h_u + to_f32(avail_m);
                    remaining = (incoming - avail_m * area_u).max(0.0);
                }
            } else if slope < alluvial_slope_ref {
                let flat_factor = 1.0 - (slope / alluvial_slope_ref);
                let deposit_ratio = (0.35 * flat_factor * flat_factor).clamp(0.0, 0.35);
                let dep_m = ((incoming * deposit_ratio) / area_u)
                    .min(f64::from(MAX_DEPOSIT_PER_STEP_M))
                    .min(f64::from(h_u - h_r).max(0.0) * 0.25 + 15.0);
                if dep_m > 0.0 {
                    eff_m[u] = h_u + to_f32(dep_m);
                    remaining = (incoming - dep_m * area_u).max(0.0);
                }
            }
        }

        if scratch.flow.receiver[r] != NO_RECEIVER {
            scratch.sediment_m3[r] += to_f32(remaining);
        }
    }
}

/// Applies optional Airy-style isostatic uplift tapered cleanly to zero at coasts.
fn apply_isostatic_rebound(
    eff_m: &mut [f32],
    uplift_preservation: f32,
    sum_incised_area_m3: f64,
    sum_land_area_m2: f64,
) {
    if uplift_preservation <= 1.0e-4 || sum_land_area_m2 <= 0.0 || sum_incised_area_m3 <= 0.0 {
        return;
    }
    let mean_incised_m = sum_incised_area_m3 / sum_land_area_m2;
    let rebound_m = to_f32(mean_incised_m * f64::from(uplift_preservation));
    if rebound_m > 1.0e-4 {
        eff_m.par_iter_mut().for_each(|elev| {
            if *elev > 0.0 {
                let taper = (*elev / ISOSTATIC_COAST_TAPER_M).clamp(0.0, 1.0);
                *elev += rebound_m * taper;
            }
        });
    }
}

/// Runs one coupled Fastscape fluvial incision + alluvial deposition + isostatic rebound step.
fn step_fluvial_fastscape(
    eff_m: &mut [f32],
    geom: &SphericalD8Geometry,
    rain_weights: &[f32],
    config: &GlobalErosionConfig,
    window: &mut FlowWindow,
    scratch: &mut ErosionScratch,
) {
    scratch
        .flow
        .route(eff_m, geom, rain_weights, config.protect_ocean);
    window.gather(
        geom,
        &scratch.flow.drainage_m2,
        &scratch.flow.receiver,
        &scratch.flow.receiver_dist_m,
        &mut scratch.gathered_m2,
    );
    let (sum_incised_m3, sum_land_m2) = apply_stream_power_incision(eff_m, geom, config, scratch);
    apply_alluvial_deposition(eff_m, geom, config, scratch);
    apply_isostatic_rebound(
        eff_m,
        config.uplift_preservation,
        sum_incised_m3,
        sum_land_m2,
    );
}

/// Writes clamped sculpted elevation back into `sculpted_m` and aggregates summary diagnostics.
fn finalize_global_erosion(
    sculpted_m: &mut Grid<f32>,
    eff_m: &[f32],
    initial_eff_m: &[f32],
    sea_level_offset_m: f32,
) -> (f64, f32, f32) {
    let mut sum_abs_delta_m = 0.0_f64;
    let mut land_count = 0_usize;
    let mut max_incision_m = 0.0_f32;
    let mut max_deposition_m = 0.0_f32;

    let dst = sculpted_m.as_mut_slice();
    for idx in 0..eff_m.len() {
        let clamped_sculpted =
            (eff_m[idx] + sea_level_offset_m).clamp(MIN_SCULPT_ELEVATION_M, MAX_SCULPT_ELEVATION_M);
        let final_eff = clamped_sculpted - sea_level_offset_m;
        dst[idx] = clamped_sculpted;

        let delta = final_eff - initial_eff_m[idx];
        if initial_eff_m[idx] >= 0.0 || final_eff >= 0.0 {
            sum_abs_delta_m += f64::from(delta.abs());
            land_count += 1;
        }
        if delta < 0.0 {
            max_incision_m = max_incision_m.max(-delta);
        } else if delta > 0.0 {
            max_deposition_m = max_deposition_m.max(delta);
        }
    }

    let mean_abs_delta_m = if land_count > 0 {
        sum_abs_delta_m / land_count as f64
    } else {
        0.0
    };
    (mean_abs_delta_m, max_incision_m, max_deposition_m)
}

/// Carries the change of every merged cell over to the raster.
fn apply_cell_changes(
    eff_m: &mut [f32],
    before_m: &[f32],
    after_m: &[f32],
    geom: &SphericalD8Geometry,
    config: &GlobalErosionConfig,
) {
    let change_m: Vec<f64> = after_m
        .iter()
        .zip(before_m)
        .map(|(&after, &before)| f64::from(after) - f64::from(before))
        .collect();
    eff_m.par_iter_mut().enumerate().for_each(|(idx, e)| {
        let (cell, merged) = geom.cell_at(idx);
        if merged == 1 {
            *e = after_m[cell];
        } else if !config.protect_ocean {
            *e += to_f32(geom.interpolate(&change_m, idx));
        } else if *e >= 0.0 {
            // Land stays land where a merged cell straddles a shore.
            *e = (*e + to_f32(geom.interpolate(&change_m, idx))).max(MIN_COAST_LAND_M.min(*e));
        }
    });
}

/// Runs a deterministic global hydraulic + thermal erosion pass on `sculpted_m` in place.
///
/// Operates on effective elevation (`sculpted_m - sea_level_offset_m`), optionally weighting
/// fluvial incision by `rainfall_mm` (e.g. cached annual runoff or precipitation in `mm/yr`),
/// and writes clamped sculpted elevation back into `sculpted_m`.
pub fn erode_global(
    sculpted_m: &mut Grid<f32>,
    sea_level_offset_m: f32,
    config: &GlobalErosionConfig,
    rainfall_mm: Option<&Grid<f32>>,
    observer: &mut dyn ErosionObserver,
) -> Result<GlobalErosionSummary, EngineError> {
    config.validate()?;
    if !sea_level_offset_m.is_finite() {
        return Err(EngineError::NonFiniteValue {
            context: "erode_global sea_level_offset_m",
        });
    }
    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    let started = Instant::now();
    let geom = SphericalD8Geometry::from_grid(sculpted_m);
    let mut eff_m: Vec<f32> = sculpted_m
        .as_slice()
        .par_iter()
        .map(|&s| s - sea_level_offset_m)
        .collect();
    let initial_eff_m = eff_m.clone();
    let merge = |raster: &[f32]| geom.merge(raster).into_iter().map(to_f32).collect();
    let mut cells_m: Vec<f32> = merge(&eff_m);
    let initial_cells_m = cells_m.clone();

    let effective_rain = config.use_simulated_rain.then_some(rainfall_mm).flatten();
    let (rain_weights, used_simulated_rain) = build_rain_weights(&eff_m, &geom, effective_rain);
    let rain_weights: Vec<f32> = merge(&rain_weights);

    let talus_tan = f64::from(config.talus_angle_deg).to_radians().tan();
    let creep_diffusivity_m2 = f64::from(config.thermal_strength) * THERMAL_DIFFUSIVITY_M2;
    let run_hydraulic = config.hydraulic_strength > 1.0e-4;
    let run_thermal = config.thermal_strength > 1.0e-4;
    let mut scratch = ErosionScratch::new(geom.cell_count());
    let mut window = FlowWindow::new(&geom, VALLEY_WIDTH_M, |idx| {
        !config.protect_ocean || initial_cells_m[idx] >= 0.0
    });

    for iter in 0..config.iterations {
        if observer.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        observer.on_progress(ErosionProgress {
            iteration: iter + 1,
            total_iterations: config.iterations,
            fraction: iter as f32 / config.iterations as f32,
            message: format!("Eroding terrain ({}/{})…", iter + 1, config.iterations),
        });

        if run_hydraulic {
            step_fluvial_fastscape(
                &mut cells_m,
                &geom,
                &rain_weights,
                config,
                &mut window,
                &mut scratch,
            );
        }
        if run_thermal {
            step_thermal_talus(
                &mut cells_m,
                &geom,
                talus_tan,
                creep_diffusivity_m2,
                config.protect_ocean,
                &mut scratch.thermal_buf,
            );
        }
    }

    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    apply_cell_changes(&mut eff_m, &initial_cells_m, &cells_m, &geom, config);

    let (mean_abs_delta_m, max_incision_m, max_deposition_m) =
        finalize_global_erosion(sculpted_m, &eff_m, &initial_eff_m, sea_level_offset_m);

    observer.on_progress(ErosionProgress {
        iteration: config.iterations,
        total_iterations: config.iterations,
        fraction: 1.0,
        message: "Erosion complete".to_string(),
    });

    Ok(GlobalErosionSummary {
        iterations: config.iterations,
        elapsed_ms: started.elapsed().as_secs_f64() * 1_000.0,
        mean_abs_delta_m,
        max_incision_m,
        max_deposition_m,
        used_simulated_rain,
    })
}
