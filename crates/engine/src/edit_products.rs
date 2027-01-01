//! Stage 1.5 — edit-grid products: Köppen/zone/biome classification and hydrology from a single
//! 12-month downscale pass.
//!
//! Downscaling monthly temperature and Smith–Barstad precipitation onto the edit grid is the most
//! expensive edit-grid work in Stage 1.5, and classification and the soil-water balance both need
//! all 12 months. [`stream_edit_climate`] therefore evaluates both cell by cell: a cell's 12 months
//! stay in stack registers and only the finished products reach memory, which keeps peak RAM
//! bounded to the output rasters even at `4096×2048`.
//!
//! [`stream_edit_climate_keeping_months`] also writes out the 12 downscaled month pairs, for
//! callers that would otherwise downscale them again (the editor's per-month layer caches and
//! exports at up to `1024×512`).

use rayon::prelude::*;

use crate::classification::{
    ClassificationMaps, SeasonalStats, classify_biome_from_stats, classify_koppen_from_stats,
};
use crate::climate::{MONTHS_PER_YEAR, SimClimate};
use crate::climate_25d::moisture::{
    OrographicBudget, OrographicCellGeo, OrographicColumn, OrographicContext, OrographicRow,
    sample_orographic_precip_stencil_mm,
};
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::hydrology::{
    HydrologyConfig, HydrologyMaps, OpenWaterClimate, OutletCut, WaterBalanceGrids,
    WaterBalanceSpinup, route_hydrology_from_water_balance,
};
use crate::params::PlanetParams;
use crate::water_balance::{
    oudin_pet_month_mm, radiation_by_row_mj_m2_day, step_soil_bucket_with_evap,
};

/// Edit-grid classification and hydrology computed from one shared monthly downscale pass.
#[derive(Debug, Clone, PartialEq)]
pub struct EditProducts {
    /// Edit-grid Köppen-Geiger, simplified zone, and biome rasters.
    pub classification: ClassificationMaps,
    /// Edit-grid soil moisture, lakes, and river network.
    pub hydrology: HydrologyMaps,
    /// Balance of the orographic rain modulation over the grid the climate was downscaled on, for
    /// [`MoistureClimate::sample_precip_point_mm`](crate::MoistureClimate::sample_precip_point_mm).
    pub orographic_budget: OrographicBudget,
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
    orographic_budget: OrographicBudget,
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
            orographic_budget: self.orographic_budget,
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

/// Downscales all 12 months onto `edit_effective_elev_m`, then classifies every cell and sums its
/// annual water balance.
pub fn stream_edit_climate(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
    params: &PlanetParams,
    cfg: &HydrologyConfig,
) -> Result<EditClimatePass, EngineError> {
    run_edit_pass(climate, edit_effective_elev_m, params, cfg, false)
}

/// Like [`stream_edit_climate`], but also returns the 12 downscaled month pairs; retrieve them
/// with [`EditClimatePass::take_downscaled_months`].
///
/// Costs `24 × 4 B` per edit cell for as long as the caller keeps them (~48 MB at `1024×512`),
/// so only use it when those rasters would otherwise be downscaled again.
pub fn stream_edit_climate_keeping_months(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
    params: &PlanetParams,
    cfg: &HydrologyConfig,
) -> Result<EditClimatePass, EngineError> {
    run_edit_pass(climate, edit_effective_elev_m, params, cfg, true)
}

fn run_edit_pass(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
    params: &PlanetParams,
    cfg: &HydrologyConfig,
    keep_months: bool,
) -> Result<EditClimatePass, EngineError> {
    let (w, h) = (
        edit_effective_elev_m.width(),
        edit_effective_elev_m.height(),
    );
    let (evaluator, columns) = CellEvaluator::new(climate, edit_effective_elev_m, params, cfg)?;
    let mut rasters = PassRasters::new(w * h, keep_months);
    rasters
        .rows_mut(w)
        .into_par_iter()
        .enumerate()
        .for_each(|(y, mut row)| evaluator.eval_row(y, &columns, &mut row));

    let open_water = OpenWaterClimate::new(climate, evaluator.radiation_by_row);
    rasters.into_pass(w, h, open_water, evaluator.orographic_budget, *cfg)
}

/// Climate and water balance of one land cell in one month.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct LandMonth {
    pub(crate) temp_c: f32,
    pub(crate) precip_mm: f64,
    /// Potential evaporation.
    pub(crate) pet_mm: f64,
    /// Evaporation that rain and soil moisture allow.
    pub(crate) evap_mm: f64,
}

/// Where the water of a land cell goes in one month.
#[derive(Debug, Clone, Copy)]
struct SoilMonth {
    runoff_mm: f64,
    /// Soil moisture at the end of the month.
    storage_mm: f64,
}

/// Evaluates `summarize` on the 12 months of every land cell, downscaled like the products of
/// [`stream_edit_climate`]. Sea cells get `sea`.
pub(crate) fn map_land_months<T: Clone + Send + Sync>(
    climate: &SimClimate,
    surface_elev_m: &Grid<f32>,
    params: &PlanetParams,
    sea: T,
    summarize: impl Fn(&[LandMonth; MONTHS_PER_YEAR]) -> T + Sync,
) -> Result<Grid<T>, EngineError> {
    let cfg = HydrologyConfig::default();
    let (evaluator, columns) = CellEvaluator::new(climate, surface_elev_m, params, &cfg)?;
    let (w, h) = (surface_elev_m.width(), surface_elev_m.height());
    Grid::from_par_rows(w, h, sea, |y, row| {
        let geo = evaluator.row_geo(y);
        for (x, (&column, out)) in columns.iter().zip(row).enumerate() {
            let elev_m = *surface_elev_m.get(x, y);
            if elev_m >= 0.0 {
                let cell = geo.cell(column, f64::from(elev_m));
                *out = summarize(&evaluator.land_months(y, cell, elev_m));
            }
        }
    })
}

/// Output rasters of the edit pass, filled one row at a time in parallel.
struct PassRasters {
    koppen: Vec<u8>,
    zone: Vec<u8>,
    biome: Vec<u8>,
    annual_precip_mm: Vec<f32>,
    annual_pet_mm: Vec<f32>,
    annual_runoff_mm: Vec<f32>,
    mean_soil_moisture: Vec<f32>,
    /// Kept `(temperature °C, precipitation mm)` rasters of each month; empty unless requested.
    months: Vec<(Vec<f32>, Vec<f32>)>,
}

/// One row of every raster in [`PassRasters`].
struct PassRow<'a> {
    koppen: &'a mut [u8],
    zone: &'a mut [u8],
    biome: &'a mut [u8],
    annual_precip_mm: &'a mut [f32],
    annual_pet_mm: &'a mut [f32],
    annual_runoff_mm: &'a mut [f32],
    mean_soil_moisture: &'a mut [f32],
    months: Vec<(&'a mut [f32], &'a mut [f32])>,
}

impl PassRow<'_> {
    /// Stores month `month` of column `x` if months are kept.
    #[inline]
    fn keep_month(&mut self, month: usize, x: usize, temp_c: f32, precip_mm: f32) {
        if let Some((temp_row, precip_row)) = self.months.get_mut(month) {
            temp_row[x] = temp_c;
            precip_row[x] = precip_mm;
        }
    }
}

impl PassRasters {
    fn new(len: usize, keep_months: bool) -> Self {
        let kept = if keep_months { MONTHS_PER_YEAR } else { 0 };
        Self {
            koppen: vec![0; len],
            zone: vec![0; len],
            biome: vec![0; len],
            annual_precip_mm: vec![0.0; len],
            annual_pet_mm: vec![0.0; len],
            annual_runoff_mm: vec![0.0; len],
            mean_soil_moisture: vec![0.0; len],
            months: (0..kept)
                .map(|_| (vec![0.0; len], vec![0.0; len]))
                .collect(),
        }
    }

    /// Splits every raster into rows of `w` cells, North to South.
    fn rows_mut(&mut self, w: usize) -> Vec<PassRow<'_>> {
        let mut months: Vec<_> = self
            .months
            .iter_mut()
            .map(|(t, p)| t.chunks_exact_mut(w).zip(p.chunks_exact_mut(w)))
            .collect();
        self.koppen
            .chunks_exact_mut(w)
            .zip(self.zone.chunks_exact_mut(w))
            .zip(self.biome.chunks_exact_mut(w))
            .zip(self.annual_precip_mm.chunks_exact_mut(w))
            .zip(self.annual_pet_mm.chunks_exact_mut(w))
            .zip(self.annual_runoff_mm.chunks_exact_mut(w))
            .zip(self.mean_soil_moisture.chunks_exact_mut(w))
            .map(
                |((((((koppen, zone), biome), precip), pet), runoff), soil)| PassRow {
                    koppen,
                    zone,
                    biome,
                    annual_precip_mm: precip,
                    annual_pet_mm: pet,
                    annual_runoff_mm: runoff,
                    mean_soil_moisture: soil,
                    months: months.iter_mut().filter_map(Iterator::next).collect(),
                },
            )
            .collect()
    }

    fn into_pass(
        self,
        w: usize,
        h: usize,
        open_water: OpenWaterClimate,
        orographic_budget: OrographicBudget,
        cfg: HydrologyConfig,
    ) -> Result<EditClimatePass, EngineError> {
        let downscaled_months = if self.months.is_empty() {
            None
        } else {
            let (temp_c, precip_mm): (Vec<_>, Vec<_>) = self.months.into_iter().unzip();
            let to_grids = |rasters: Vec<Vec<f32>>| {
                rasters
                    .into_iter()
                    .map(|raster| Grid::from_vec(w, h, raster))
                    .collect::<Result<Vec<_>, _>>()
            };
            Some(DownscaledMonths {
                temp_c: to_grids(temp_c)?,
                precip_mm: to_grids(precip_mm)?,
            })
        };
        Ok(EditClimatePass {
            classification: ClassificationMaps {
                koppen: Grid::from_vec(w, h, self.koppen)?,
                zone: Grid::from_vec(w, h, self.zone)?,
                biome: Grid::from_vec(w, h, self.biome)?,
            },
            water_balance: WaterBalanceGrids {
                annual_precip_mm: Grid::from_vec(w, h, self.annual_precip_mm)?,
                annual_pet_mm: Grid::from_vec(w, h, self.annual_pet_mm)?,
                annual_runoff_mm: Grid::from_vec(w, h, self.annual_runoff_mm)?,
                mean_soil_moisture: Grid::from_vec(w, h, self.mean_soil_moisture)?,
                open_water: Some(open_water),
            },
            orographic_budget,
            cfg,
            outlet_cuts: Vec::new(),
            downscaled_months,
        })
    }
}

/// Inputs shared by every cell of the edit pass.
struct CellEvaluator<'a> {
    climate: &'a SimClimate,
    edit_effective_elev_m: &'a Grid<f32>,
    orographic: OrographicContext,
    orographic_budget: OrographicBudget,
    cfg: &'a HydrologyConfig,
    /// Scales a 12-month storage sum (`mm`) to mean soil moisture (`0..=1`).
    inv_soil_norm: f64,
    radiation_by_row: Vec<[f64; MONTHS_PER_YEAR]>,
    spinup: WaterBalanceSpinup,
}

impl<'a> CellEvaluator<'a> {
    /// Evaluator of a grid, and what its columns have in common.
    fn new(
        climate: &'a SimClimate,
        edit_effective_elev_m: &'a Grid<f32>,
        params: &PlanetParams,
        cfg: &'a HydrologyConfig,
    ) -> Result<(Self, Vec<OrographicColumn>), EngineError> {
        let spinup = WaterBalanceSpinup::new(climate, params, cfg)?;
        let orographic_budget = climate.moisture.orographic_budget(edit_effective_elev_m)?;
        let columns = (0..edit_effective_elev_m.width())
            .map(|x| {
                OrographicColumn::new(
                    &climate.sim_elevation_m,
                    orographic_budget.month(0),
                    edit_effective_elev_m.lon_deg(x),
                )
            })
            .collect();
        let evaluator = Self {
            climate,
            edit_effective_elev_m,
            orographic: OrographicContext::for_edit_grid(
                edit_effective_elev_m,
                climate.moisture.orographic_params,
            ),
            orographic_budget,
            cfg,
            inv_soil_norm: 1.0 / (MONTHS_PER_YEAR as f64 * cfg.soil_capacity_mm.max(1.0)),
            radiation_by_row: radiation_by_row_mj_m2_day(
                edit_effective_elev_m.height(),
                &spinup.dec_by_month,
            ),
            spinup,
        };
        Ok((evaluator, columns))
    }

    /// What the cells of row `y` have in common.
    fn row_geo(&self, y: usize) -> OrographicRow {
        OrographicRow::new(
            &self.climate.sim_elevation_m,
            self.orographic_budget.month(0),
            self.edit_effective_elev_m.lat_deg(y),
        )
    }

    /// The 12 months of a land cell in row `y`.
    fn land_months(
        &self,
        y: usize,
        cell: OrographicCellGeo,
        elev_m: f32,
    ) -> [LandMonth; MONTHS_PER_YEAR] {
        let mut months = [LandMonth::default(); MONTHS_PER_YEAR];
        self.for_each_land_month(y, cell, elev_m, |m, month, _, _| months[m] = month);
        months
    }

    /// Calls `visit(m, month, sampled_precip_mm, soil)` for the 12 months of a land cell in row `y`.
    /// Rain as sampled may be slightly negative, unlike that of `month`.
    #[inline]
    fn for_each_land_month(
        &self,
        y: usize,
        cell: OrographicCellGeo,
        elev_m: f32,
        mut visit: impl FnMut(usize, LandMonth, f32, SoilMonth),
    ) {
        let soil_params = self.cfg.soil_bucket_params();
        let mut storage_mm = self.spinup.seed_land_storage_stencil(cell.sim_stencil);
        for (m, &radiation) in self.radiation_by_row[y].iter().enumerate() {
            let temp_c =
                self.climate
                    .temperature
                    .sample_point_stencil_c(m, cell.sim_stencil, elev_m);
            let sampled_precip_mm = self.precip_mm(m, cell);
            let precip_mm = f64::from(sampled_precip_mm).max(0.0);
            let pet_mm = oudin_pet_month_mm(f64::from(temp_c), radiation);
            let (runoff_mm, evap_mm) =
                step_soil_bucket_with_evap(&mut storage_mm, precip_mm, pet_mm, soil_params);
            let month = LandMonth {
                temp_c,
                precip_mm,
                pet_mm,
                evap_mm,
            };
            let soil = SoilMonth {
                runoff_mm,
                storage_mm,
            };
            visit(m, month, sampled_precip_mm, soil);
        }
    }

    /// Evaluates edit-grid row `y`.
    fn eval_row(&self, y: usize, columns: &[OrographicColumn], row: &mut PassRow<'_>) {
        let geo = self.row_geo(y);
        for (x, &column) in columns.iter().enumerate() {
            let elev_m = *self.edit_effective_elev_m.get(x, y);
            let cell = geo.cell(column, f64::from(elev_m));
            if elev_m < 0.0 {
                self.eval_ocean_cell((x, y), cell, elev_m, row);
            } else {
                self.eval_land_cell((x, y), cell, elev_m, row);
            }
        }
    }

    /// Ocean cells only sum rain; their class and soil products stay zero.
    #[inline]
    fn eval_ocean_cell(
        &self,
        (x, y): (usize, usize),
        cell: OrographicCellGeo,
        elev_m: f32,
        row: &mut PassRow<'_>,
    ) {
        let synoptic_mm = &self.climate.moisture.precip_synoptic_monthly_mm;
        let open_sea = self.orographic_budget.is_open_sea(x, y);
        let mut sum_precip_mm = 0.0_f64;
        for (m, synoptic_mm) in synoptic_mm.iter().enumerate() {
            let precip_mm = if open_sea {
                synoptic_mm.sample_stencil(cell.sim_stencil).max(0.0)
            } else {
                self.precip_mm(m, cell)
            };
            sum_precip_mm += f64::from(precip_mm);
            if !row.months.is_empty() {
                let temp_c =
                    self.climate
                        .temperature
                        .sample_point_stencil_c(m, cell.sim_stencil, elev_m);
                row.keep_month(m, x, temp_c, precip_mm);
            }
        }
        row.annual_precip_mm[x] = to_f32(sum_precip_mm);
    }

    /// Rain of month `m` (`mm`) with the effect of mountains.
    #[inline]
    fn precip_mm(&self, m: usize, cell: OrographicCellGeo) -> f32 {
        let moisture = &self.climate.moisture;
        sample_orographic_precip_stencil_mm(
            &moisture.orographic_fields(m, self.edit_effective_elev_m),
            self.orographic_budget.month(m),
            cell,
            &self.orographic,
        )
    }

    #[inline]
    fn eval_land_cell(
        &self,
        (x, y): (usize, usize),
        cell: OrographicCellGeo,
        elev_m: f32,
        row: &mut PassRow<'_>,
    ) {
        let mut stats = SeasonalStats::default();
        let (mut sum_precip_mm, mut sum_pet_mm, mut sum_runoff_mm, mut sum_storage_mm) =
            (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);

        self.for_each_land_month(y, cell, elev_m, |m, month, sampled_precip_mm, soil| {
            row.keep_month(m, x, month.temp_c, sampled_precip_mm);
            stats.push_month(m, month.temp_c, sampled_precip_mm);
            sum_runoff_mm += soil.runoff_mm;
            sum_precip_mm += month.precip_mm;
            sum_pet_mm += month.pet_mm;
            sum_storage_mm += soil.storage_mm;
        });

        let koppen = classify_koppen_from_stats(&stats);
        row.koppen[x] = koppen.id();
        row.zone[x] = koppen.zone().id();
        row.biome[x] = classify_biome_from_stats(koppen, &stats, elev_m).id();
        row.annual_precip_mm[x] = to_f32(sum_precip_mm);
        row.annual_pet_mm[x] = to_f32(sum_pet_mm);
        row.annual_runoff_mm[x] = to_f32(sum_runoff_mm);
        row.mean_soil_moisture[x] = to_f32((sum_storage_mm * self.inv_soil_norm).clamp(0.0, 1.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::climate::{NoopObserver, SimConfig};
    use crate::climate_25d::simulate_climate;
    use crate::terrain::{SyntheticWorldKind, generate_synthetic_world};
    use crate::water_balance::{extraterrestrial_radiation_mj_m2_day, step_soil_bucket};
    use crate::{classify_biome, classify_koppen};

    /// Rebuilds every cell's products from whole-month rasters, without the
    /// cell-by-cell pass, and expects exactly the same values.
    #[test]
    fn pass_matches_products_rebuilt_from_monthly_rasters() {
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
        let cfg = HydrologyConfig::default();
        let pass = stream_edit_climate(&sim, &edit, &params, &cfg).unwrap();
        let (class, water) = (&pass.classification, &pass.water_balance);
        assert!(class.is_valid_for(128, 64));

        let temp_c: [Grid<f32>; MONTHS_PER_YEAR] =
            std::array::from_fn(|m| sim.temperature.downscale_month_c(m, &edit).unwrap());
        let precip_mm: [Grid<f32>; MONTHS_PER_YEAR] =
            std::array::from_fn(|m| sim.moisture.downscale_precip_month_mm(m, &edit).unwrap());
        let spinup = WaterBalanceSpinup::new(&sim, &params, &cfg).unwrap();
        let mut land_cells = 0;
        for (y, x) in (0..64).flat_map(|y| (0..128).map(move |x| (y, x))) {
            let (lat_deg, elev_m) = (edit.lat_deg(y), *edit.get(x, y));
            let temps: [f32; MONTHS_PER_YEAR] = std::array::from_fn(|m| *temp_c[m].get(x, y));
            let precips: [f32; MONTHS_PER_YEAR] = std::array::from_fn(|m| *precip_mm[m].get(x, y));
            let precip_sum: f64 = precips.iter().map(|&p| f64::from(p)).sum();
            let bits = |g: &Grid<f32>| g.get(x, y).to_bits();
            assert_eq!(bits(&water.annual_precip_mm), to_f32(precip_sum).to_bits());

            if elev_m < 0.0 {
                assert_eq!(*class.koppen.get(x, y), 0);
                assert_eq!(bits(&water.annual_runoff_mm), 0);
                continue;
            }
            land_cells += 1;
            let koppen = classify_koppen(&temps, &precips);
            let biome = classify_biome(koppen, &temps, &precips, elev_m);
            assert_eq!(*class.koppen.get(x, y), koppen.id());
            assert_eq!(*class.zone.get(x, y), koppen.zone().id());
            assert_eq!(*class.biome.get(x, y), biome.id());

            let stencil = sim
                .sim_elevation_m
                .bilinear_stencil(lat_deg, edit.lon_deg(x));
            let mut storage_mm = spinup.seed_land_storage_stencil(stencil);
            let (mut pet_sum, mut runoff_sum, mut storage_sum) = (0.0_f64, 0.0_f64, 0.0_f64);
            for m in 0..MONTHS_PER_YEAR {
                let re = extraterrestrial_radiation_mj_m2_day(
                    lat_deg.to_radians(),
                    spinup.dec_by_month[m],
                );
                let pet = oudin_pet_month_mm(f64::from(temps[m]), re);
                pet_sum += pet;
                runoff_sum += step_soil_bucket(
                    &mut storage_mm,
                    f64::from(precips[m]),
                    pet,
                    cfg.soil_bucket_params(),
                );
                storage_sum += storage_mm;
            }
            let soil = storage_sum * (1.0 / (12.0 * cfg.soil_capacity_mm));
            assert_eq!(bits(&water.annual_pet_mm), to_f32(pet_sum).to_bits());
            assert_eq!(bits(&water.annual_runoff_mm), to_f32(runoff_sum).to_bits());
            assert_eq!(bits(&water.mean_soil_moisture), to_f32(soil).to_bits());
        }
        assert!(land_cells > 500, "only {land_cells} land cells compared");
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
