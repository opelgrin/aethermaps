//! Annual water balance handed to routing, the soil storage that seeds it, and evaporation from
//! open water.

use crate::climate::{MONTHS_PER_YEAR, SimClimate, apply_lapse_rate_c};
use crate::error::EngineError;
use crate::grid::{BilinearStencil, Grid, lat_deg_for_row, to_f32};
use crate::params::PlanetParams;
use crate::solar::solar_declination_rad;
use crate::water_balance::{
    extraterrestrial_radiation_mj_m2_day, oudin_pet_month_mm, step_soil_bucket,
};

use super::HydrologyConfig;

/// Intermediate edit-grid annual water-balance outputs before D8 routing.
#[derive(Debug)]
pub(crate) struct WaterBalanceGrids {
    pub(crate) annual_precip_mm: Grid<f32>,
    pub(crate) annual_pet_mm: Grid<f32>,
    pub(crate) annual_runoff_mm: Grid<f32>,
    pub(crate) mean_soil_moisture: Grid<f32>,
    /// Climate for re-evaluating PET at a lake's water surface; `None` uses `annual_pet_mm` as is.
    pub(crate) open_water: Option<OpenWaterClimate>,
}

/// Compact sim-grid climate (`< 1 MB` at `180×90`) for evaluating PET at a lake's water surface.
///
/// `annual_pet_mm` is downscaled to the terrain, which under a lake is its bed: hundreds of metres
/// lower, and therefore warmer, than the water that actually evaporates.
#[derive(Debug, Clone)]
pub(crate) struct OpenWaterClimate {
    pub(super) sealevel_temp_monthly_c: [Grid<f32>; MONTHS_PER_YEAR],
    pub(super) lapse_rate_c_per_m: f32,
    /// Monthly extraterrestrial radiation (`MJ/m²/day`) of each edit-grid row.
    pub(super) radiation_by_row: Vec<[f64; MONTHS_PER_YEAR]>,
}

impl OpenWaterClimate {
    /// `radiation_by_row` is [`radiation_by_row_mj_m2_day`] for the edit grid.
    pub(crate) fn new(climate: &SimClimate, radiation_by_row: Vec<[f64; MONTHS_PER_YEAR]>) -> Self {
        Self {
            sealevel_temp_monthly_c: climate.temperature.sealevel_temp_monthly_c.clone(),
            lapse_rate_c_per_m: climate.temperature.lapse_rate_c_per_m,
            radiation_by_row,
        }
    }

    /// Annual Oudin PET (`mm/yr`) in edit-grid row `y` at `lon_deg`, for a surface at
    /// `surface_elev_m`.
    pub(super) fn annual_pet_mm(&self, y: usize, lon_deg: f64, surface_elev_m: f32) -> f64 {
        let lat_deg = lat_deg_for_row(y, self.radiation_by_row.len());
        let stencil = self.sealevel_temp_monthly_c[0].bilinear_stencil(lat_deg, lon_deg);
        self.sealevel_temp_monthly_c
            .iter()
            .zip(&self.radiation_by_row[y])
            .map(|(sealevel_c, &re)| {
                let temp_c = apply_lapse_rate_c(
                    sealevel_c.sample_stencil(stencil),
                    surface_elev_m,
                    self.lapse_rate_c_per_m,
                );
                oudin_pet_month_mm(f64::from(temp_c), re)
            })
            .sum()
    }
}

/// Land-weighted bilinear sample of sim-grid soil storage (`mm`) using a precomputed stencil.
#[inline]
fn land_weighted_storage_stencil(
    storage_mm: &Grid<f32>,
    land_weight: &Grid<f32>,
    sim_stencil: BilinearStencil,
    fallback_mm: f64,
) -> f64 {
    let land_w = f64::from(land_weight.sample_stencil(sim_stencil));
    if land_w > 1.0e-6 {
        f64::from(storage_mm.sample_stencil(sim_stencil)) / land_w
    } else {
        fallback_mm
    }
}

/// Land-weighted bilinear sample of sim-grid soil storage (`mm`) at `(lat_deg, lon_deg)`.
///
/// `storage_mm` must hold `0.0` on sim ocean cells and `land_weight` must be `1.0` on land and
/// `0.0` on ocean, so `sample(storage) / sample(land_weight)` is the bilinear blend over land
/// corners only. Returns `fallback_mm` when no land corner contributes.
#[cfg(test)]
fn land_weighted_storage_mm(
    storage_mm: &Grid<f32>,
    land_weight: &Grid<f32>,
    lat_deg: f64,
    lon_deg: f64,
    fallback_mm: f64,
) -> f64 {
    land_weighted_storage_stencil(
        storage_mm,
        land_weight,
        storage_mm.bilinear_stencil(lat_deg, lon_deg),
        fallback_mm,
    )
}

/// Compact sim-grid soil-storage spinup state (`< 0.3 ms`, `< 200 KB`) used to seed edit-grid
/// land cells with accurate Jan-1 soil storage without allocating full-grid accumulators.
pub(crate) struct WaterBalanceSpinup {
    sim_init_grid: Grid<f32>,
    sim_land_weight: Grid<f32>,
    pub(crate) dec_by_month: [f64; MONTHS_PER_YEAR],
    fallback_storage_mm: f64,
    soil_capacity_mm: f64,
}

impl WaterBalanceSpinup {
    /// Runs a 2-year periodic soil-moisture spin-up on the tiny simulation grid (`< 0.3 ms`).
    pub(crate) fn new(
        climate: &SimClimate,
        params: &PlanetParams,
        cfg: &HydrologyConfig,
    ) -> Result<Self, EngineError> {
        let sw = climate.sim_elevation_m.width();
        let sh = climate.sim_elevation_m.height();
        let sn = sw * sh;
        let sim_mask = climate.ocean_mask.as_slice();

        let mut dec_by_month = [0.0_f64; MONTHS_PER_YEAR];
        for (m, dec) in dec_by_month.iter_mut().enumerate() {
            // Astronomical insolation has zero thermal lag (`lag_days = 0.0`).
            *dec = solar_declination_rad(m, params.axial_tilt_deg, 0.0);
        }

        let mut sim_storage = vec![cfg.soil_capacity_mm * 0.5; sn];
        for _year in 0..2 {
            for (m, &dec_rad) in dec_by_month.iter().enumerate() {
                let t_s = climate.temperature.surface_temp_monthly_c[m].as_slice();
                let p_s = climate.moisture.precip_synoptic_monthly_mm[m].as_slice();
                for y in 0..sh {
                    let re = extraterrestrial_radiation_mj_m2_day(
                        climate.sim_elevation_m.lat_deg(y).to_radians(),
                        dec_rad,
                    );
                    let row_off = y * sw;
                    for x in 0..sw {
                        let idx = row_off + x;
                        if sim_mask[idx] == 0 {
                            let pet = oudin_pet_month_mm(f64::from(t_s[idx]), re);
                            let _ = step_soil_bucket(
                                &mut sim_storage[idx],
                                f64::from(p_s[idx]),
                                pet,
                                cfg.soil_bucket_params(),
                            );
                        } else {
                            sim_storage[idx] = 0.0;
                        }
                    }
                }
            }
        }
        let sim_init_grid = Grid::from_vec(sw, sh, sim_storage.into_iter().map(to_f32).collect())?;
        let sim_land_weight = climate.ocean_mask.map(|&is_ocean| f32::from(is_ocean == 0));

        Ok(Self {
            sim_init_grid,
            sim_land_weight,
            dec_by_month,
            fallback_storage_mm: cfg.soil_capacity_mm * 0.5,
            soil_capacity_mm: cfg.soil_capacity_mm,
        })
    }

    /// Seeds one edit-grid land cell's Jan-1 soil water storage (`mm`) using a precomputed
    /// sim-grid [`BilinearStencil`].
    #[inline]
    #[must_use]
    pub(crate) fn seed_land_storage_stencil(&self, sim_stencil: BilinearStencil) -> f64 {
        land_weighted_storage_stencil(
            &self.sim_init_grid,
            &self.sim_land_weight,
            sim_stencil,
            self.fallback_storage_mm,
        )
        .clamp(0.0, self.soil_capacity_mm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coastal_soil_seed_ignores_sim_ocean_cells() {
        // West half land holding 100 mm, east half ocean (storage 0, weight 0).
        let (sw, sh) = (8, 4);
        let storage = Grid::from_fn(sw, sh, |x, _| if x < 4 { 100.0_f32 } else { 0.0 }).unwrap();
        let land = Grid::from_fn(sw, sh, |x, _| if x < 4 { 1.0_f32 } else { 0.0 }).unwrap();

        // Point between the last land column (x = 3) and the first ocean column (x = 4).
        let lat = storage.lat_deg(1);
        let lon = f64::midpoint(storage.lon_deg(3), storage.lon_deg(4));
        assert!(
            storage.sample_bilinear(lat, lon) < 60.0,
            "plain bilinear blends ocean zeros into coastal storage"
        );
        let seeded = land_weighted_storage_mm(&storage, &land, lat, lon, 75.0);
        assert!((seeded - 100.0).abs() < 1.0e-4, "got {seeded}");

        // Fully ocean stencil falls back to the provided seed.
        let open_ocean_lon = f64::midpoint(storage.lon_deg(5), storage.lon_deg(6));
        let fallback = land_weighted_storage_mm(&storage, &land, lat, open_ocean_lon, 75.0);
        assert!((fallback - 75.0).abs() < 1.0e-12);
    }
}
