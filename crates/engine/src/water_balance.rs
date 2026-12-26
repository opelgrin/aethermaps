//! Shared Oudin (2005) potential evapotranspiration and root-zone soil-bucket primitives.
//!
//! Kept in a leaf module so Stage 1.4 (`climate_25d::moisture`), Stage 1.5 (`hydrology`,
//! `edit_products`), and `export::bundle` share one implementation without earlier climate
//! stages depending on Stage 5 hydrology.

use std::f64::consts::PI;

use crate::climate::{DAYS_PER_MONTH, MONTHS_PER_YEAR};
use crate::grid::lat_deg_for_row;
use crate::solar::daily_insolation_geom;

/// Solar constant in `MJ / (m² · min)` for extraterrestrial solar radiation `R_e`.
pub(crate) const SOLAR_CONST_MJ_M2_MIN: f64 = 0.0820;
/// Latent heat × water density `λ ρ_w` (`MJ / (m² · mm)`).
pub(crate) const LATENT_HEAT_MJ_M2_MM: f64 = 2.45;

/// Default root-zone soil water storage capacity (`mm`).
pub(crate) const DEFAULT_SOIL_CAPACITY_MM: f64 = 150.0;
/// Default direct surface stormflow fraction of wet-month precipitation surplus `(P - PET)+`.
pub(crate) const DEFAULT_DIRECT_STORMFLOW_FRACTION: f64 = 0.12;

/// Root-zone soil-moisture bucket parameters shared between climate and hydrology stages.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SoilBucketParams {
    /// Root-zone soil water storage capacity (`mm`).
    pub(crate) soil_capacity_mm: f64,
    /// Direct surface stormflow fraction of wet-month precipitation surplus `(P - PET)+`.
    pub(crate) direct_stormflow_fraction: f64,
}

impl Default for SoilBucketParams {
    fn default() -> Self {
        Self {
            soil_capacity_mm: DEFAULT_SOIL_CAPACITY_MM,
            direct_stormflow_fraction: DEFAULT_DIRECT_STORMFLOW_FRACTION,
        }
    }
}

/// Evaluates daily-mean extraterrestrial solar radiation `R_e` (`MJ / (m² · day)`) for
/// latitude `lat_rad` and solar declination `dec_rad` (FAO-56 / Oudin 2005).
#[inline]
#[must_use]
pub(crate) fn extraterrestrial_radiation_mj_m2_day(lat_rad: f64, dec_rad: f64) -> f64 {
    let geom_term = daily_insolation_geom(lat_rad, dec_rad);
    (24.0 * 60.0 / PI) * SOLAR_CONST_MJ_M2_MIN * geom_term
}

/// Monthly [`extraterrestrial_radiation_mj_m2_day`] of every row of a grid `height` rows tall.
pub(crate) fn radiation_by_row_mj_m2_day(
    height: usize,
    dec_by_month: &[f64; MONTHS_PER_YEAR],
) -> Vec<[f64; MONTHS_PER_YEAR]> {
    (0..height)
        .map(|y| {
            let lat_rad = lat_deg_for_row(y, height).to_radians();
            dec_by_month.map(|dec_rad| extraterrestrial_radiation_mj_m2_day(lat_rad, dec_rad))
        })
        .collect()
}

/// Oudin et al. (2005) monthly potential evapotranspiration (`mm/month`).
#[inline]
#[must_use]
pub(crate) fn oudin_pet_month_mm(temp_c: f64, re_mj_m2_day: f64) -> f64 {
    if temp_c <= -5.0 || re_mj_m2_day <= 0.0 {
        return 0.0;
    }
    let pet_day = (re_mj_m2_day / LATENT_HEAT_MJ_M2_MM) * ((temp_c + 5.0) / 100.0);
    (pet_day * DAYS_PER_MONTH).max(0.0)
}

/// Advances one month of the root-zone soil moisture bucket (`W` in `mm`), returning
/// `(runoff_mm, actual_evap_mm)`.
#[inline]
#[must_use]
pub(crate) fn step_soil_bucket_with_evap(
    storage_mm: &mut f64,
    precip_mm: f64,
    pet_mm: f64,
    params: SoilBucketParams,
) -> (f64, f64) {
    let p = precip_mm.max(0.0);
    let pet = pet_mm.max(0.0);
    let cap = params.soil_capacity_mm.max(1.0);

    if p >= pet {
        let surplus = p - pet;
        let direct_runoff = surplus * params.direct_stormflow_fraction;
        let infil = surplus - direct_runoff;
        let w_new = *storage_mm + infil;
        let overflow = (w_new - cap).max(0.0);
        *storage_mm = w_new.min(cap);
        (direct_runoff + overflow, pet)
    } else {
        let deficit = pet - p;
        let draw = (deficit * (*storage_mm / cap)).min(*storage_mm);
        *storage_mm = (*storage_mm - draw).max(0.0);
        (0.0, p + draw)
    }
}

/// Advances one month of the root-zone soil moisture bucket (`W` in `mm`), returning monthly
/// runoff (`mm/month`).
#[inline]
pub(crate) fn step_soil_bucket(
    storage_mm: &mut f64,
    precip_mm: f64,
    pet_mm: f64,
    params: SoilBucketParams,
) -> f64 {
    step_soil_bucket_with_evap(storage_mm, precip_mm, pet_mm, params).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soil_bucket_conserves_water_across_wet_and_dry_months() {
        let params = SoilBucketParams::default();
        let mut storage = 75.0_f64;
        for (precip, pet) in [
            (220.0, 110.0),
            (180.0, 120.0),
            (30.0, 140.0),
            (0.0, 160.0),
            (15.0, 90.0),
            (-5.0, 50.0),
        ] {
            let before = storage;
            let (runoff, aet) = step_soil_bucket_with_evap(&mut storage, precip, pet, params);
            let p_eff = precip.max(0.0);
            let balance = p_eff - runoff - aet - (storage - before);
            assert!(
                balance.abs() < 1.0e-10,
                "water balance error {balance} for P={precip}, PET={pet}"
            );
            assert!(
                storage >= 0.0 && storage <= params.soil_capacity_mm + 1.0e-10,
                "storage out of bounds: {storage}"
            );
            assert!(runoff >= 0.0 && aet >= 0.0);
            if p_eff >= pet {
                assert!((aet - pet).abs() < 1.0e-10);
            } else {
                assert!(aet <= p_eff + before + 1.0e-10);
            }
        }
    }
}
