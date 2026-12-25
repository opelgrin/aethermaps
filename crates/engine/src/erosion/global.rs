//! Global erosion pass: rivers, floodplains, landslides, waves, and rebound.

use std::time::Instant;

use rayon::prelude::*;

use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::sculpt::{MAX_SCULPT_ELEVATION_M, MIN_SCULPT_ELEVATION_M};

use super::config::{
    DEFAULT_RAIN_REF_MM, ErosionObserver, ErosionProgress, ErosionWeather, FLEXURE_M,
    GROUND_PER_MYR, GlobalErosionConfig, GlobalErosionSummary, ITERATION_MYR, RAIN_WEIGHT_CAP,
    RAIN_WEIGHT_FLOOR, THERMAL_DIFFUSIVITY_M2, USUAL_DEPOSITION, VALLEY_WIDTH_M,
};
use super::diffusion::Sphere;
use super::drainage::SphericalD8Geometry;
use super::rivers::{ErosionStep, Rivers, SETTLING};
use super::shores::wear_shores;
use super::thermal::step_thermal_talus;
use super::work_grid::{WorkGrid, keep_land};

/// Rain relative to the average over land (`RAIN_WEIGHT_FLOOR..=RAIN_WEIGHT_CAP`).
fn rain_weights(elevation_m: &Grid<f32>, runoff_mm: &Grid<f32>) -> Grid<f32> {
    let w = elevation_m.width();
    let (mut sum, mut area) = (0.0_f64, 0.0_f64);
    let cells = elevation_m.as_slice().iter().zip(runoff_mm.as_slice());
    for (i, (&e, &rain)) in cells.enumerate() {
        if e >= 0.0 && rain.is_finite() && rain > 0.0 {
            let cell_m2 = elevation_m.cell_area_m2(i / w);
            sum += f64::from(rain) * cell_m2;
            area += cell_m2;
        }
    }
    let usual_mm = if area > 0.0 && sum / area > 10.0 {
        sum / area
    } else {
        DEFAULT_RAIN_REF_MM
    };
    runoff_mm.map(|&rain| {
        let relative = if rain.is_finite() {
            f64::from(rain).max(0.0) / usual_mm
        } else {
            0.0
        };
        to_f32(
            (RAIN_WEIGHT_FLOOR + (1.0 - RAIN_WEIGHT_FLOOR) * relative)
                .clamp(RAIN_WEIGHT_FLOOR, RAIN_WEIGHT_CAP),
        )
    })
}

/// Terrain and rivers on river-sized cells while a pass runs.
struct Pass<'a> {
    config: &'a GlobalErosionConfig,
    /// Raster of river-sized cells.
    raster: &'a Grid<f32>,
    rivers: Rivers,
    crust: Sphere,
    /// Height of every merged cell (`m`).
    cells_m: Vec<f64>,
}

impl<'a> Pass<'a> {
    fn new(raster: &'a Grid<f32>, config: &'a GlobalErosionConfig) -> Self {
        let geom = SphericalD8Geometry::from_grid(raster);
        let cells_m = geom.merge(raster.as_slice());
        let ground = vec![GROUND_PER_MYR; geom.cell_count()];
        Self {
            config,
            raster,
            rivers: Rivers::new(geom, ground, VALLEY_WIDTH_M),
            crust: Sphere::new(raster),
            cells_m,
        }
    }

    fn set_rain(&mut self, rain: &Grid<f32>) {
        let rain = self.rivers.geom().merge(rain.as_slice());
        self.rivers.set_rain(rain.into_iter().map(to_f32).collect());
    }

    /// Rivers, landslides, and rebound of one iteration.
    fn step(&mut self) {
        let config = self.config;
        let step = ErosionStep {
            sea_level_m: 0.0,
            duration_myr: ITERATION_MYR * f64::from(config.hydraulic_strength),
            wave_cut_m: 0.0,
            settling: SETTLING * f64::from(config.deposition_fraction) / USUAL_DEPOSITION,
        };
        let lost_m = self.rivers.carve(&mut self.cells_m, &step);
        self.creep();
        self.rebound(&lost_m);
    }

    /// Lets steep ground slide and creep downhill.
    fn creep(&mut self) {
        let strength = f64::from(self.config.thermal_strength);
        if strength <= 0.0 {
            return;
        }
        let mut cells_m: Vec<f32> = self.cells_m.iter().map(|&e| to_f32(e)).collect();
        let before = cells_m.clone();
        step_thermal_talus(
            &mut cells_m,
            self.rivers.geom(),
            f64::from(self.config.talus_angle_deg).to_radians().tan(),
            strength * THERMAL_DIFFUSIVITY_M2,
            self.config.protect_ocean,
            &mut vec![0.0; before.len()],
        );
        for ((e, after), before) in self.cells_m.iter_mut().zip(&cells_m).zip(&before) {
            *e += f64::from(after - before);
        }
    }

    /// Raises the surface where erosion unloaded the crust and lowers it under new sediment.
    fn rebound(&mut self, lost_m: &[f64]) {
        let share = f64::from(self.config.uplift_preservation);
        if share <= 0.0 {
            return;
        }
        let mut raised_m = self.to_raster(lost_m);
        self.crust
            .diffuse(&mut raised_m, &|_| FLEXURE_M * FLEXURE_M);
        for (e, raised) in self
            .cells_m
            .iter_mut()
            .zip(self.rivers.geom().merge(&raised_m))
        {
            *e += share * raised;
        }
    }

    fn to_raster(&self, cells: &[f64]) -> Vec<f64> {
        let geom = self.rivers.geom();
        (0..self.raster.len())
            .into_par_iter()
            .map(|i| geom.interpolate(cells, i))
            .collect()
    }

    /// Heights after the pass (`m`).
    fn finish(self) -> Result<Grid<f32>, EngineError> {
        let before_m = self.rivers.geom().merge(self.raster.as_slice());
        let changes = self.cells_m.iter().zip(before_m);
        let change_m: Vec<f64> = changes.map(|(after, before)| after - before).collect();
        let change_m = self.to_raster(&change_m);
        let raster = self.raster.as_slice().iter().zip(change_m);
        Grid::from_vec(
            self.raster.width(),
            self.raster.height(),
            raster
                .map(|(&before, change)| {
                    let after = to_f32(f64::from(before) + change);
                    if before < 0.0 {
                        after
                    } else {
                        keep_land(before, after)
                    }
                })
                .collect(),
        )
    }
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

/// Runs a deterministic pass of rivers, landslides, waves, and rebound on `sculpted_m` in place.
///
/// With [`GlobalErosionConfig::use_simulated_weather`], `weather` says where rivers and waves are
/// strong. Its runoff must have the size of `sculpted_m`.
pub fn erode_global(
    sculpted_m: &mut Grid<f32>,
    sea_level_offset_m: f32,
    config: &GlobalErosionConfig,
    weather: Option<&ErosionWeather>,
    observer: &mut dyn ErosionObserver,
) -> Result<GlobalErosionSummary, EngineError> {
    config.validate()?;
    if !sea_level_offset_m.is_finite() {
        return Err(EngineError::NonFiniteValue {
            context: "erode_global sea_level_offset_m",
        });
    }
    if let Some(runoff) = weather.map(|w| &w.runoff_mm)
        && (runoff.width(), runoff.height()) != (sculpted_m.width(), sculpted_m.height())
    {
        return Err(EngineError::InvalidDimensions {
            width: runoff.width(),
            height: runoff.height(),
        });
    }
    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    let started = Instant::now();
    let initial_m = sculpted_m.map(|&e| e - sea_level_offset_m);
    let work = WorkGrid::new(&initial_m)?;
    let mut pass = Pass::new(&work.before_m, config);
    let weather = weather.filter(|_| config.use_simulated_weather);
    if let Some(weather) = weather {
        pass.set_rain(&work.resample(&rain_weights(&initial_m, &weather.runoff_mm))?);
    }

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
        pass.step();
    }

    let mut carved_m = pass.finish()?;
    let mut wear = |terrain_m: &mut Grid<f32>| {
        let shores = config.wear_coasts && config.hydraulic_strength > 0.0;
        shores
            .then(|| wear_shores(terrain_m, config, weather, observer))
            .transpose()
    };
    let eroded_m = if work.edit_is_finer() {
        let mut eroded_m = work.finish(&carved_m, None, config.protect_ocean)?;
        wear(&mut eroded_m)?;
        eroded_m
    } else {
        let wave_cut_m = wear(&mut carved_m)?;
        work.finish(&carved_m, wave_cut_m.as_ref(), config.protect_ocean)?
    };

    let (mean_abs_delta_m, max_incision_m, max_deposition_m) = finalize_global_erosion(
        sculpted_m,
        eroded_m.as_slice(),
        initial_m.as_slice(),
        sea_level_offset_m,
    );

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
        used_simulated_weather: weather.is_some(),
    })
}
