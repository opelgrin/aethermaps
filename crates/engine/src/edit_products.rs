//! Stage 1.5 — fused edit-grid products: Köppen/zone/biome classification and hydrology from a
//! single 12-month streaming downscale pass.
//!
//! Downscaling monthly temperature and Smith–Barstad precipitation onto the edit grid is the most
//! expensive edit-grid work in Stage 1.5. [`classify_edit_grid`](crate::classify_edit_grid) and
//! [`compute_hydrology`](crate::compute_hydrology) each need all 12 months, so running them
//! separately downscales every month twice. [`compute_edit_products`] downscales each month once
//! and feeds both the per-cell seasonal classification accumulators and the soil-bucket /
//! annual water-balance sums in one parallel row pass. By default only one month of downscaled
//! `T`/`P` is alive at a time (never 12 full-resolution monthly rasters);
//! [`stream_edit_climate_keeping_months`] instead hands the 12 owned month pairs back to callers
//! that would otherwise downscale them again (the editor's per-month layer caches and exports).
//!
//! [`stream_edit_climate`] evaluates all 12 months per cell in stack registers and writes directly
//! into the final classification and annual water-balance rasters (zero full-grid accumulator or
//! monthly raster allocations), keeping peak RAM bounded to the output rasters even at
//! `4096×2048`. [`stream_edit_climate_keeping_months`] retains the 12 owned month pairs for small
//! grids (`<= 1024×512`) whose callers cache all 12 months anyway.
//!
//! Outputs are bit-identical to calling the two standalone functions.

use rayon::prelude::*;

use crate::classification::{
    ClassificationMaps, EditSeasonalAccumulator, SeasonalStats, classify_biome_from_stats,
    classify_koppen_from_stats, is_summer_month,
};
use crate::climate::{MONTHS_PER_YEAR, SimClimate};
use crate::climate_25d::moisture::{
    OrographicCellGeo, OrographicContext, OrographicFields, sample_orographic_precip_stencil_mm,
};
use crate::error::EngineError;
use crate::grid::{BilinearStencil, EARTH_RADIUS_M, Grid, to_f32};
use crate::hydrology::{
    HydrologyConfig, HydrologyMaps, OpenWaterClimate, OutletCut, WaterBalanceAccumulator,
    WaterBalanceGrids, WaterBalanceSpinup, route_hydrology_from_water_balance,
};
use crate::params::PlanetParams;
use crate::water_balance::{
    extraterrestrial_radiation_mj_m2_day, oudin_pet_month_mm, step_soil_bucket,
};

/// Edit-grid classification and hydrology computed from one shared monthly downscale pass.
#[derive(Debug, Clone, PartialEq)]
pub struct EditProducts {
    /// Edit-grid Köppen-Geiger, simplified zone, and biome rasters.
    pub classification: ClassificationMaps,
    /// Edit-grid soil moisture, lakes, and river network.
    pub hydrology: HydrologyMaps,
}

/// Edit-grid products after the shared 12-month streaming pass but before hydrology routing.
///
/// Classification is final at this point; [`EditClimatePass::route_hydrology`] runs the
/// Priority-Flood lake equilibrium and D8 discharge routing to finish [`EditProducts`]. Splitting
/// the two lets callers show classification early or time the stages separately.
#[derive(Debug)]
pub struct EditClimatePass {
    classification: ClassificationMaps,
    water_balance: WaterBalanceGrids,
    cfg: HydrologyConfig,
    outlet_cuts: Vec<OutletCut>,
    downscaled_months: Option<DownscaledMonths>,
}

/// The 12 monthly edit-grid rasters downscaled by the streaming pass, kept when requested via
/// [`stream_edit_climate_keeping_months`].
///
/// Each grid is bit-identical to [`TemperatureClimate::downscale_month_c`] /
/// [`MoistureClimate::downscale_precip_month_mm`] over the grid the pass streamed over.
///
/// [`TemperatureClimate::downscale_month_c`]: crate::TemperatureClimate::downscale_month_c
/// [`MoistureClimate::downscale_precip_month_mm`]: crate::MoistureClimate::downscale_precip_month_mm
#[derive(Debug, Clone, PartialEq)]
pub struct DownscaledMonths {
    /// Downscaled surface temperature (`°C`), indexed by month `0..12` (`Jan..Dec`).
    pub temp_c: Vec<Grid<f32>>,
    /// Downscaled orographic precipitation (`mm/month`), indexed by month `0..12` (`Jan..Dec`).
    pub precip_mm: Vec<Grid<f32>>,
}

impl EditClimatePass {
    /// Edit-grid classification, final after the streaming pass.
    #[must_use]
    pub const fn classification(&self) -> &ClassificationMaps {
        &self.classification
    }

    /// Takes the monthly rasters retained by [`stream_edit_climate_keeping_months`] (`None` for
    /// [`stream_edit_climate`], or once taken).
    pub const fn take_downscaled_months(&mut self) -> Option<DownscaledMonths> {
        self.downscaled_months.take()
    }

    /// Starts routing from the outlet `cuts` of an earlier routing over the same terrain, which
    /// saves rediscovering them pass by pass.
    pub(crate) fn set_outlet_cuts(&mut self, cuts: Vec<OutletCut>) {
        self.outlet_cuts = cuts;
    }

    /// Routes the accumulated annual water balance over `edit_effective_elev_m` (which must be the
    /// grid the pass streamed over) to finish lakes and rivers.
    pub fn route_hydrology(
        self,
        edit_effective_elev_m: &Grid<f32>,
    ) -> Result<EditProducts, EngineError> {
        // The pass's classification rasters share the dimensions of the grid it streamed over.
        let (expected_width, expected_height) = (
            self.classification.koppen.width(),
            self.classification.koppen.height(),
        );
        if edit_effective_elev_m.width() != expected_width
            || edit_effective_elev_m.height() != expected_height
        {
            return Err(EngineError::GridDimensionMismatch {
                context: "EditClimatePass::route_hydrology",
                expected_width,
                expected_height,
                actual_width: edit_effective_elev_m.width(),
                actual_height: edit_effective_elev_m.height(),
            });
        }
        let hydrology = route_hydrology_from_water_balance(
            edit_effective_elev_m,
            self.water_balance,
            &self.cfg,
            self.outlet_cuts,
        )?;
        Ok(EditProducts {
            classification: self.classification,
            hydrology,
        })
    }
}

/// Computes edit-grid classification and hydrology (default [`HydrologyConfig`]) from one
/// shared 12-month downscale pass.
pub fn compute_edit_products(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
    params: &PlanetParams,
) -> Result<EditProducts, EngineError> {
    compute_edit_products_with_config(
        climate,
        edit_effective_elev_m,
        params,
        &HydrologyConfig::default(),
    )
}

/// Computes edit-grid classification and hydrology with explicit [`HydrologyConfig`] from one
/// shared 12-month downscale pass.
pub fn compute_edit_products_with_config(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
    params: &PlanetParams,
    cfg: &HydrologyConfig,
) -> Result<EditProducts, EngineError> {
    stream_edit_climate(climate, edit_effective_elev_m, params, cfg)?
        .route_hydrology(edit_effective_elev_m)
}

/// Runs the shared 12-month streaming pass: downscales each month once and feeds both the
/// classification and water-balance accumulators, then finalizes classification.
///
/// Evaluates all 12 months per cell in stack registers (zero full-grid accumulator or monthly
/// raster allocations), keeping peak RAM bounded to the final output rasters even at `4096×2048`.
pub fn stream_edit_climate(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
    params: &PlanetParams,
    cfg: &HydrologyConfig,
) -> Result<EditClimatePass, EngineError> {
    stream_edit_climate_fused(climate, edit_effective_elev_m, params, cfg)
}

/// Like [`stream_edit_climate`], but keeps the 12 downscaled month pairs instead of dropping each
/// after use; retrieve them with [`EditClimatePass::take_downscaled_months`].
///
/// Costs `24 × 4 B` per edit cell for as long as the caller keeps them (~48 MB at `1024×512`),
/// so only use it when those rasters would otherwise be downscaled again.
pub fn stream_edit_climate_keeping_months(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
    params: &PlanetParams,
    cfg: &HydrologyConfig,
) -> Result<EditClimatePass, EngineError> {
    stream_edit_climate_month_by_month(climate, edit_effective_elev_m, params, cfg, true)
}

/// Evaluates all 12 months for one land cell in registers, returning `(koppen, zone, biome,
/// annual_precip, annual_pet, annual_runoff, mean_soil_moisture)`.
#[inline]
fn eval_fused_land_cell(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
    spinup: &WaterBalanceSpinup,
    cell: OrographicCellGeo,
    re_by_month: &[f64; MONTHS_PER_YEAR],
    summer_by_month: &[bool; MONTHS_PER_YEAR],
    ctx: (&OrographicContext, &HydrologyConfig, f64),
) -> (u8, u8, u8, f32, f32, f32, f32) {
    let (orog_ctx, cfg, inv_soil_norm) = ctx;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "elev_m originates from f32 edit raster"
    )]
    let elev_m = cell.elev_m as f32;
    let mut stats = SeasonalStats::default();
    let mut storage_mm = spinup.seed_land_storage_stencil(cell.sim_stencil);
    let (mut sum_precip_mm, mut sum_pet_mm, mut sum_runoff_mm, mut sum_storage_mm) =
        (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);

    for m in 0..MONTHS_PER_YEAR {
        let t_c = climate
            .temperature
            .sample_point_stencil_c(m, cell.sim_stencil, elev_m);
        let p_f32 = sample_orographic_precip_stencil_mm(
            &OrographicFields {
                precip_synoptic_mm: &climate.moisture.precip_synoptic_monthly_mm[m],
                wind_u_mps: &climate.moisture.transport_wind_u_monthly_mps[m],
                wind_v_mps: &climate.moisture.transport_wind_v_monthly_mps[m],
                edit_effective_elev_m,
            },
            cell,
            orog_ctx,
        );
        stats.push_month(t_c, p_f32, summer_by_month[m]);

        let p_mm = f64::from(p_f32).max(0.0);
        sum_precip_mm += p_mm;
        let pet_mm = oudin_pet_month_mm(f64::from(t_c), re_by_month[m]);
        let ro_mm = step_soil_bucket(&mut storage_mm, p_mm, pet_mm, cfg.soil_bucket_params());
        sum_pet_mm += pet_mm;
        sum_runoff_mm += ro_mm;
        sum_storage_mm += storage_mm;
    }

    let k = classify_koppen_from_stats(&stats);
    let b = classify_biome_from_stats(k, &stats, elev_m);
    (
        k.id(),
        k.zone().id(),
        b.id(),
        to_f32(sum_precip_mm),
        to_f32(sum_pet_mm),
        to_f32(sum_runoff_mm),
        to_f32((sum_storage_mm * inv_soil_norm).clamp(0.0, 1.0)),
    )
}

#[inline]
fn ocean_annual_precip_mm(climate: &SimClimate, sim_stencil: BilinearStencil) -> f32 {
    let sum_p: f64 = climate
        .moisture
        .precip_synoptic_monthly_mm
        .iter()
        .map(|g| {
            let p_f32 = to_f32(f64::from(g.sample_stencil(sim_stencil)).max(0.0));
            f64::from(p_f32).max(0.0)
        })
        .sum();
    to_f32(sum_p)
}

/// Zero-accumulator cell-fused 12-month pass: keeps per-cell `SeasonalStats` and soil-bucket
/// state in CPU registers instead of allocating ~704 MiB of full-grid accumulators at `4096×2048`.
/// Outputs are bit-identical to [`stream_edit_climate_month_by_month`].
fn stream_edit_climate_fused(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
    params: &PlanetParams,
    cfg: &HydrologyConfig,
) -> Result<EditClimatePass, EngineError> {
    let (w, h) = (
        edit_effective_elev_m.width(),
        edit_effective_elev_m.height(),
    );
    let n = w * h;
    let elev_s = edit_effective_elev_m.as_slice();
    let spinup = WaterBalanceSpinup::new(climate, params, cfg)?;
    let grad_step_m = edit_effective_elev_m.dy_m().max(25_000.0);
    let inv_soil_norm = 1.0 / (MONTHS_PER_YEAR as f64 * cfg.soil_capacity_mm.max(1.0));
    let orog_ctx = OrographicContext::new(grad_step_m, climate.moisture.orographic_params);
    let deg_lat_per_m = 180.0 / (std::f64::consts::PI * EARTH_RADIUS_M);

    let sim_ref = &climate.sim_elevation_m;
    let sim_xs: Vec<_> = (0..w)
        .map(|x| {
            let lon = edit_effective_elev_m.lon_deg(x);
            (lon, sim_ref.bilinear_x(lon))
        })
        .collect();

    let mut koppen_out = vec![0_u8; n];
    let mut zone_out = vec![0_u8; n];
    let mut biome_out = vec![0_u8; n];
    let mut annual_precip_out = vec![0.0_f32; n];
    let mut annual_pet_out = vec![0.0_f32; n];
    let mut annual_runoff_out = vec![0.0_f32; n];
    let mut mean_soil_out = vec![0.0_f32; n];

    koppen_out
        .par_chunks_exact_mut(w)
        .zip(zone_out.par_chunks_exact_mut(w))
        .zip(biome_out.par_chunks_exact_mut(w))
        .zip(annual_precip_out.par_chunks_exact_mut(w))
        .zip(annual_pet_out.par_chunks_exact_mut(w))
        .zip(annual_runoff_out.par_chunks_exact_mut(w))
        .zip(mean_soil_out.par_chunks_exact_mut(w))
        .enumerate()
        .for_each(
            |(y, ((((((k_row, z_row), b_row), p_row), pet_row), ro_row), sm_row))| {
                let lat_deg = edit_effective_elev_m.lat_deg(y);
                let lat_rad = lat_deg.to_radians();
                let cos_lat = lat_rad.cos().max(0.08);
                let dlon_per_m = deg_lat_per_m / cos_lat;
                let sim_y = sim_ref.bilinear_y(lat_deg);
                let elev_row = &elev_s[y * w..(y + 1) * w];
                let re_by_month = std::array::from_fn(|m| {
                    extraterrestrial_radiation_mj_m2_day(lat_rad, spinup.dec_by_month[m])
                });
                let summer_by_month = std::array::from_fn(|m| is_summer_month(m, lat_deg));

                for x in 0..w {
                    let elev_m = elev_row[x];
                    let (lon_deg, sim_x) = sim_xs[x];
                    let sim_stencil = BilinearStencil { x: sim_x, y: sim_y };

                    if elev_m < 0.0 {
                        p_row[x] = ocean_annual_precip_mm(climate, sim_stencil);
                        continue;
                    }

                    let cell = OrographicCellGeo {
                        sim_stencil,
                        lat_deg,
                        lon_deg,
                        cos_lat,
                        dlon_per_m,
                        elev_m: f64::from(elev_m),
                    };
                    (
                        k_row[x], z_row[x], b_row[x], p_row[x], pet_row[x], ro_row[x], sm_row[x],
                    ) = eval_fused_land_cell(
                        climate,
                        edit_effective_elev_m,
                        &spinup,
                        cell,
                        &re_by_month,
                        &summer_by_month,
                        (&orog_ctx, cfg, inv_soil_norm),
                    );
                }
            },
        );

    Ok(EditClimatePass {
        classification: ClassificationMaps {
            koppen: Grid::from_vec(w, h, koppen_out)?,
            zone: Grid::from_vec(w, h, zone_out)?,
            biome: Grid::from_vec(w, h, biome_out)?,
        },
        water_balance: WaterBalanceGrids {
            annual_precip_mm: Grid::from_vec(w, h, annual_precip_out)?,
            annual_pet_mm: Grid::from_vec(w, h, annual_pet_out)?,
            annual_runoff_mm: Grid::from_vec(w, h, annual_runoff_out)?,
            mean_soil_moisture: Grid::from_vec(w, h, mean_soil_out)?,
            open_water: Some(OpenWaterClimate::new(climate, spinup.dec_by_month)),
        },
        cfg: *cfg,
        outlet_cuts: Vec::new(),
        downscaled_months: None,
    })
}

fn stream_edit_climate_month_by_month(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
    params: &PlanetParams,
    cfg: &HydrologyConfig,
    keep_months: bool,
) -> Result<EditClimatePass, EngineError> {
    let w = edit_effective_elev_m.width();
    let elev_s = edit_effective_elev_m.as_slice();

    let mut seasonal = EditSeasonalAccumulator::new(edit_effective_elev_m);
    let mut water = WaterBalanceAccumulator::new(climate, edit_effective_elev_m, params, cfg)?;

    let downscaled_months = stream_downscaled_months(
        climate,
        edit_effective_elev_m,
        keep_months,
        |month, temp_c, precip_mm| {
            let (water_month, water_cells) = water.month_cells_mut(month);
            seasonal
                .stats_mut()
                .par_chunks_mut(w)
                .zip(water_cells.par_chunks_mut(w))
                .enumerate()
                .for_each(|(y, (stats_row, water_row))| {
                    let span = y * w..(y + 1) * w;
                    let lat_deg = edit_effective_elev_m.lat_deg(y);
                    let elev_row = &elev_s[span.clone()];
                    let temp_row = &temp_c[span.clone()];
                    let precip_row = &precip_mm[span];
                    EditSeasonalAccumulator::push_month_row(
                        month, lat_deg, stats_row, elev_row, temp_row, precip_row,
                    );
                    water_month.push_row(lat_deg, water_row, elev_row, temp_row, precip_row);
                });
        },
    )?;

    // Classify (and drop the seasonal accumulators) before finalizing the water balance so the
    // two per-cell accumulators are not both alive alongside the output rasters.
    let classification = seasonal.finish(edit_effective_elev_m)?;
    let water_balance = water.finish()?;
    Ok(EditClimatePass {
        classification,
        water_balance,
        cfg: *cfg,
        outlet_cuts: Vec::new(),
        downscaled_months,
    })
}

/// Downscales each month's temperature (`°C`) and precipitation (`mm/month`) onto
/// `edit_effective_elev_m` once, handing row-major slices to `on_month(month, temp_c, precip_mm)`.
///
/// With `keep_months == false` each month is dropped before the next is downscaled, so only one
/// month of full-resolution rasters is alive at a time and `None` is returned. With
/// `keep_months == true` the owned grids are returned instead of dropped.
pub(crate) fn stream_downscaled_months(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
    keep_months: bool,
    mut on_month: impl FnMut(usize, &[f32], &[f32]),
) -> Result<Option<DownscaledMonths>, EngineError> {
    let mut kept = keep_months.then(|| DownscaledMonths {
        temp_c: Vec::with_capacity(MONTHS_PER_YEAR),
        precip_mm: Vec::with_capacity(MONTHS_PER_YEAR),
    });
    for month in 0..MONTHS_PER_YEAR {
        let temp_grid = climate
            .temperature
            .downscale_month_c(month, edit_effective_elev_m)?;
        let precip_grid = climate
            .moisture
            .downscale_precip_month_mm(month, edit_effective_elev_m)?;
        on_month(month, temp_grid.as_slice(), precip_grid.as_slice());
        if let Some(kept) = kept.as_mut() {
            kept.temp_c.push(temp_grid);
            kept.precip_mm.push(precip_grid);
        }
    }
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::climate::{NoopObserver, SimConfig};
    use crate::climate_25d::simulate_climate;
    use crate::terrain::{SyntheticWorldKind, generate_synthetic_world};
    use crate::{classify_edit_grid, compute_hydrology};

    #[test]
    fn fused_edit_products_match_standalone_classification_and_hydrology_exactly() {
        let world = generate_synthetic_world(
            SyntheticWorldKind::Cordillera,
            128,
            64,
            SyntheticWorldKind::Cordillera.default_seed(),
        )
        .unwrap();
        let params = PlanetParams::default();
        let sim =
            simulate_climate(&world, &params, &SimConfig::new(72, 36), &mut NoopObserver).unwrap();
        let edit = world.effective_grid(params.sea_level_offset_m);

        let fused = compute_edit_products(&sim, &edit, &params).unwrap();
        let classification = classify_edit_grid(&sim, &edit).unwrap();
        let hydrology = compute_hydrology(&sim, &edit, &params).unwrap();

        assert!(fused.classification.is_valid_for(128, 64));
        assert!(fused.hydrology.is_valid_for(128, 64));
        assert_eq!(fused.classification, classification);
        // Bit-level comparison so NaN or signed-zero drift cannot hide behind `PartialEq`.
        let bits = |g: &Grid<f32>| g.as_slice().iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        let (a, b) = (&fused.hydrology, &hydrology);
        for (fa, fb) in [
            (&a.annual_precip_mm, &b.annual_precip_mm),
            (&a.annual_pet_mm, &b.annual_pet_mm),
            (&a.annual_runoff_mm, &b.annual_runoff_mm),
            (&a.mean_soil_moisture, &b.mean_soil_moisture),
            (&a.discharge_m3ps, &b.discharge_m3ps),
            (&a.lake_depth_m, &b.lake_depth_m),
        ] {
            assert_eq!(bits(fa), bits(fb));
        }
        assert_eq!(a, b);
    }

    #[test]
    fn kept_months_match_on_demand_downscale_and_leave_products_unchanged() {
        let world = generate_synthetic_world(
            SyntheticWorldKind::Cordillera,
            96,
            48,
            SyntheticWorldKind::Cordillera.default_seed(),
        )
        .unwrap();
        let params = PlanetParams::default();
        let sim =
            simulate_climate(&world, &params, &SimConfig::new(48, 24), &mut NoopObserver).unwrap();
        let edit = world.effective_grid(params.sea_level_offset_m);
        let cfg = HydrologyConfig::default();

        let mut plain = stream_edit_climate(&sim, &edit, &params, &cfg).unwrap();
        assert!(plain.take_downscaled_months().is_none());

        let mut keeping = stream_edit_climate_keeping_months(&sim, &edit, &params, &cfg).unwrap();
        let months = keeping.take_downscaled_months().expect("months kept");
        assert!(keeping.take_downscaled_months().is_none());
        assert_eq!(months.temp_c.len(), MONTHS_PER_YEAR);
        assert_eq!(months.precip_mm.len(), MONTHS_PER_YEAR);
        let bits = |g: &Grid<f32>| g.as_slice().iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        for m in 0..MONTHS_PER_YEAR {
            let t = sim.temperature.downscale_month_c(m, &edit).unwrap();
            let p = sim.moisture.downscale_precip_month_mm(m, &edit).unwrap();
            assert_eq!(bits(&months.temp_c[m]), bits(&t));
            assert_eq!(bits(&months.precip_mm[m]), bits(&p));
        }

        let a = plain.route_hydrology(&edit).unwrap();
        let b = keeping.route_hydrology(&edit).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn route_hydrology_rejects_a_different_edit_grid() {
        let world = generate_synthetic_world(
            SyntheticWorldKind::Cordillera,
            64,
            32,
            SyntheticWorldKind::Cordillera.default_seed(),
        )
        .unwrap();
        let params = PlanetParams::default();
        let sim =
            simulate_climate(&world, &params, &SimConfig::new(36, 18), &mut NoopObserver).unwrap();
        let edit = world.effective_grid(params.sea_level_offset_m);
        let pass = stream_edit_climate(&sim, &edit, &params, &HydrologyConfig::default()).unwrap();
        assert!(pass.classification().is_valid_for(64, 32));

        let other = Grid::new(32, 16, 0.0_f32).unwrap();
        assert!(matches!(
            pass.route_hydrology(&other),
            Err(EngineError::GridDimensionMismatch { .. })
        ));
    }
}
