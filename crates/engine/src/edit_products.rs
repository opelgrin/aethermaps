//! Stage 1.5 — fused edit-grid products: Köppen/zone/biome classification and hydrology from a
//! single 12-month streaming downscale pass.
//!
//! Downscaling monthly temperature and Smith–Barstad precipitation onto the edit grid is the most
//! expensive edit-grid work in Stage 1.5. [`classify_edit_grid`](crate::classify_edit_grid) and
//! [`compute_hydrology`](crate::compute_hydrology) each need all 12 months, so running them
//! separately downscales every month twice. [`compute_edit_products`] downscales each month once
//! and feeds both the per-cell seasonal classification accumulators and the soil-bucket /
//! annual water-balance sums in one parallel row pass. Only one month of downscaled `T`/`P` is
//! alive at a time (never 12 full-resolution monthly rasters).
//!
//! Memory trade-off: both per-cell accumulators are alive together (~88 B/cell vs a ~48 B/cell
//! peak when run separately), i.e. roughly +20 MB at `1024×512` but ~+340 MB at `4096×2048`.
//! Callers that must minimize peak memory at the largest grids can still run the standalone
//! functions one after the other.
//!
//! Outputs are bit-identical to calling the two standalone functions.

use rayon::prelude::*;

use crate::classification::{ClassificationMaps, EditSeasonalAccumulator};
use crate::climate::{MONTHS_PER_YEAR, SimClimate};
use crate::error::EngineError;
use crate::grid::Grid;
use crate::hydrology::{
    HydrologyConfig, HydrologyMaps, WaterBalanceAccumulator, WaterBalanceGrids,
    route_hydrology_from_water_balance,
};
use crate::params::PlanetParams;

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
}

impl EditClimatePass {
    /// Edit-grid classification, final after the streaming pass.
    #[must_use]
    pub const fn classification(&self) -> &ClassificationMaps {
        &self.classification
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
pub fn stream_edit_climate(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
    params: &PlanetParams,
    cfg: &HydrologyConfig,
) -> Result<EditClimatePass, EngineError> {
    let w = edit_effective_elev_m.width();
    let elev_s = edit_effective_elev_m.as_slice();

    let mut seasonal = EditSeasonalAccumulator::new(edit_effective_elev_m);
    let mut water = WaterBalanceAccumulator::new(climate, edit_effective_elev_m, params, cfg)?;

    stream_downscaled_months(
        climate,
        edit_effective_elev_m,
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
    })
}

/// Downscales each month's temperature (`°C`) and precipitation (`mm/month`) onto
/// `edit_effective_elev_m` once, handing row-major slices to `on_month(month, temp_c, precip_mm)`
/// before moving on, so only one month of full-resolution rasters is alive at a time.
pub(crate) fn stream_downscaled_months(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
    mut on_month: impl FnMut(usize, &[f32], &[f32]),
) -> Result<(), EngineError> {
    for month in 0..MONTHS_PER_YEAR {
        let temp_grid = climate
            .temperature
            .downscale_month_c(month, edit_effective_elev_m)?;
        let precip_grid = climate
            .moisture
            .downscale_precip_month_mm(month, edit_effective_elev_m)?;
        on_month(month, temp_grid.as_slice(), precip_grid.as_slice());
    }
    Ok(())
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
