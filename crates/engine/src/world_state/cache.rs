//! Bounded LRU monthly downscale caches and [`SimulationCache`] for [`super::WorldState`].

use std::collections::VecDeque;
use std::sync::Arc;

use crate::climate::{MONTHS_PER_YEAR, SimClimate, check_month};
use crate::edit_products::{DownscaledMonths, EditProducts};
use crate::error::EngineError;
use crate::export::CachedEditClimate;
use crate::grid::Grid;

/// Maximum edit-grid cell count (`1024×512`) that caches all 12 monthly downscaled rasters.
/// Above this threshold (`2K`/`4K`), monthly downscale caches are bounded to 2 entries so peak
/// RAM stays well under 100 MB instead of growing to ~800 MB.
///
/// At or below it, [`execute_simulation`] keeps the months its streaming pass downscales anyway
/// and seeds the caches with them (plus the annual mean temperature), so the first monthly
/// layer view or export does not downscale them again under the session lock.
const FULL_MONTHLY_CACHE_CELL_LIMIT: usize = 524_288;

pub(super) const fn caches_all_months(edit_cells: usize) -> bool {
    edit_cells <= FULL_MONTHLY_CACHE_CELL_LIMIT
}

/// Small LRU cache of monthly edit-grid `f32` rasters bounded to `max_entries`.
#[derive(Debug)]
pub(super) struct MonthlyGridLru {
    entries: VecDeque<(usize, Grid<f32>)>,
    max_entries: usize,
}

impl MonthlyGridLru {
    pub(super) fn new(max_entries: usize) -> Self {
        let cap = max_entries.max(1);
        Self {
            entries: VecDeque::with_capacity(cap),
            max_entries: cap,
        }
    }

    /// Fills the cache with `grids[month]` for each month, oldest first, keeping at most
    /// `max_entries` (the latest months).
    pub(super) fn seed(&mut self, grids: Vec<Grid<f32>>) {
        for (month, grid) in grids.into_iter().enumerate() {
            if self.entries.len() >= self.max_entries {
                self.entries.pop_front();
            }
            self.entries.push_back((month, grid));
        }
    }

    /// Cached grid for `month`, without touching LRU order.
    pub(super) fn peek(&self, month: usize) -> Option<&Grid<f32>> {
        self.entries
            .iter()
            .find_map(|(m, g)| (*m == month).then_some(g))
    }

    pub(super) fn get_or_compute(
        &mut self,
        month: usize,
        compute: impl FnOnce() -> Result<Grid<f32>, EngineError>,
    ) -> Result<&Grid<f32>, EngineError> {
        if let Some(pos) = self.entries.iter().position(|(m, _)| *m == month) {
            if pos + 1 != self.entries.len()
                && let Some(item) = self.entries.remove(pos)
            {
                self.entries.push_back(item);
            }
            return self
                .entries
                .back()
                .map(|(_, g)| g)
                .ok_or(EngineError::SimulationRequired);
        }
        let grid = compute()?;
        if self.entries.len() >= self.max_entries {
            self.entries.pop_front();
        }
        self.entries.push_back((month, grid));
        self.entries
            .back()
            .map(|(_, g)| g)
            .ok_or(EngineError::SimulationRequired)
    }
}

/// Cached climate, classification, and hydrology outputs for the active world.
///
/// The finished results are shared, so that work outside the session lock can hold on to them.
#[derive(Debug)]
pub(super) struct SimulationCache {
    pub(super) climate: Arc<SimClimate>,
    pub(super) edit_products: Arc<EditProducts>,
    pub(super) effective_edit: Arc<Grid<f32>>,
    /// `effective_edit` with the lakes that fed back into `climate` filled to their surface.
    lake_filled_elev_m: Option<Arc<Grid<f32>>>,
    /// Bounded LRU cache of monthly downscaled edit-grid temperature rasters (`°C`).
    pub(super) downscaled_temp_monthly_c: MonthlyGridLru,
    /// Bounded LRU cache of monthly downscaled edit-grid precipitation rasters (`mm/month`).
    pub(super) downscaled_precip_monthly_mm: MonthlyGridLru,
    /// On-demand cached annual mean edit-grid temperature raster (`°C`).
    pub(super) annual_temp_edit_c: Option<Grid<f32>>,
    /// On-demand cached world population density (`people/km²`), keyed by `population_scale.to_bits()`.
    pub(super) world_population: std::sync::Mutex<Option<(u32, Arc<Grid<f32>>)>>,
}

impl SimulationCache {
    /// `downscaled_months` and `annual_temp_edit_c` must have been downscaled from `climate` over
    /// [`Self::climate_elev_m`]; they pre-fill the on-demand caches.
    pub(super) fn new(
        climate: SimClimate,
        edit_products: EditProducts,
        effective_edit: Grid<f32>,
        lake_filled_elev_m: Option<Grid<f32>>,
        downscaled_months: Option<DownscaledMonths>,
        annual_temp_edit_c: Option<Grid<f32>>,
    ) -> Self {
        let max_monthly = if caches_all_months(effective_edit.len()) {
            MONTHS_PER_YEAR
        } else {
            2
        };
        let mut downscaled_temp_monthly_c = MonthlyGridLru::new(max_monthly);
        let mut downscaled_precip_monthly_mm = MonthlyGridLru::new(max_monthly);
        if let Some(months) = downscaled_months {
            downscaled_temp_monthly_c.seed(months.temp_c);
            downscaled_precip_monthly_mm.seed(months.precip_mm);
        }
        Self {
            climate: Arc::new(climate),
            edit_products: Arc::new(edit_products),
            effective_edit: Arc::new(effective_edit),
            lake_filled_elev_m: lake_filled_elev_m.map(Arc::new),
            downscaled_temp_monthly_c,
            downscaled_precip_monthly_mm,
            annual_temp_edit_c,
            world_population: std::sync::Mutex::new(None),
        }
    }

    /// Elevation (`m`) to downscale `climate` over: water surface on lakes, terrain elsewhere.
    pub(super) fn climate_elev_m(&self) -> &Arc<Grid<f32>> {
        self.lake_filled_elev_m
            .as_ref()
            .unwrap_or(&self.effective_edit)
    }

    /// Borrows every cached downscaled edit-grid raster for the export pipeline.
    pub(super) fn cached_edit_climate(&self) -> CachedEditClimate<'_> {
        CachedEditClimate {
            temp_monthly_c: std::array::from_fn(|m| self.downscaled_temp_monthly_c.peek(m)),
            precip_monthly_mm: std::array::from_fn(|m| self.downscaled_precip_monthly_mm.peek(m)),
            annual_temp_c: self.annual_temp_edit_c.as_ref(),
        }
    }

    pub(super) fn temp_month_c(&mut self, month: usize) -> Result<&Grid<f32>, EngineError> {
        check_month(month)?;
        let temperature = &self.climate.temperature;
        let climate_elev_m = self
            .lake_filled_elev_m
            .as_ref()
            .unwrap_or(&self.effective_edit);
        self.downscaled_temp_monthly_c.get_or_compute(month, || {
            temperature.downscale_month_c(month, climate_elev_m)
        })
    }

    pub(super) fn precip_month_mm(&mut self, month: usize) -> Result<&Grid<f32>, EngineError> {
        check_month(month)?;
        let moisture = &self.climate.moisture;
        let climate_elev_m = self
            .lake_filled_elev_m
            .as_ref()
            .unwrap_or(&self.effective_edit);
        self.downscaled_precip_monthly_mm.get_or_compute(month, || {
            moisture.downscale_precip_month_mm(month, climate_elev_m)
        })
    }

    pub(super) fn annual_temp_c(&mut self) -> Result<&Grid<f32>, EngineError> {
        if self.annual_temp_edit_c.is_none() {
            let annual = self
                .climate
                .temperature
                .downscale_annual_mean_c(self.climate_elev_m())?;
            self.annual_temp_edit_c = Some(annual);
        }
        self.annual_temp_edit_c
            .as_ref()
            .ok_or(EngineError::SimulationRequired)
    }
}
