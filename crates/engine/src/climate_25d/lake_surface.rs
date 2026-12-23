//! Lake surface temperature, ice, and monthly evaporation for lake–climate feedback.
//!
//! Lakes are only known after Stage 5 has routed a lake-free climate, so they enter Stages 3 and 4
//! as a correction to that first solution:
//! 1. The water column is a well-mixed layer that follows the lake-free air temperature at the
//!    water surface, `dT_w/dt = (T_air - T_w) / τ` with `τ = ρ c_p H / λ`: deep lakes lag the
//!    seasons and swing less, shallow ones track the air.
//! 2. Ice covers the lake as the unclamped `T_w` drops below `0 °C`, insulating the air from the
//!    water and shutting off evaporation. All lakes freeze as fresh water: salinity is not
//!    simulated and changes monthly temperatures by well under `1 °C` in the default climate.
//! 3. Hydrology fixes the annual evaporation (a closed lake cannot lose more than flows in); the
//!    lake–air vapour pressure deficit only distributes it over the months.

use std::array;

use crate::climate::{
    DAYS_PER_MONTH, MONTHS_PER_YEAR, SECONDS_PER_DAY, TemperatureClimate, apply_lapse_rate_c,
};
use crate::grid::{Grid, to_f32};
use crate::lakes::SimLakes;

use super::moisture::saturation_vapor_pressure_hpa;
use super::ocean::ice_cover_fraction;
use super::temperature::ice_covered_surface_c;

/// Volumetric heat capacity of fresh water (`J / (m³ · K)`).
const WATER_HEAT_CAPACITY_J_M3_K: f64 = 4.19e6;
/// Freshwater freezing temperature (`°C`).
const FRESHWATER_FREEZING_C: f64 = 0.0;

/// Internal physical tuning parameters for lake surfaces (kept separate from
/// [`PlanetParams`](crate::PlanetParams)).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lake25dConfig {
    /// Shallowest water layer (`m`), so puddle-deep lake margins keep a finite response time.
    pub min_mixed_depth_m: f64,
    /// Deepest water layer (`m`) that mixes through the seasons; deeper water stays isolated below
    /// the thermocline.
    pub max_mixed_depth_m: f64,
    /// Bulk lake–air heat exchange coefficient `λ` (`W / (m² · K)`): longwave, sensible, and latent
    /// cooling combined.
    pub heat_exchange_w_m2_k: f64,
    /// How far (`°C`) the unclamped water temperature falls below freezing for full ice cover.
    pub ice_full_cover_deficit_c: f64,
    /// Relative humidity of the air over a lake, for its vapour pressure deficit.
    pub air_relative_humidity: f64,
}

impl Default for Lake25dConfig {
    fn default() -> Self {
        Self {
            min_mixed_depth_m: 1.0,
            max_mixed_depth_m: 50.0,
            heat_exchange_w_m2_k: 30.0,
            ice_full_cover_deficit_c: 2.0,
            air_relative_humidity: 0.7,
        }
    }
}

/// Monthly lake forcing on the sim grid, consumed by Stages 3 and 4.
pub(crate) struct LakeSurface {
    /// Lake-covered fraction of each cell.
    pub(crate) fraction: Vec<f32>,
    /// Surface temperature (`°C`, reduced to sea level) of the water and ice, per month.
    pub(crate) sealevel_temp_c: [Vec<f32>; MONTHS_PER_YEAR],
    /// Lake evaporation averaged over the whole cell (`mm/month`), per month.
    pub(crate) evap_mm: [Vec<f32>; MONTHS_PER_YEAR],
}

impl LakeSurface {
    /// Derives the monthly lake forcing from the lake-free `air` temperature.
    pub(crate) fn new(
        lakes: &SimLakes,
        air: &TemperatureClimate,
        ice_insulation_factor: f64,
        cfg: &Lake25dConfig,
    ) -> Self {
        let n = lakes.fraction.len();
        let mut sealevel_temp_c = array::from_fn(|_| vec![0.0_f32; n]);
        let mut evap_mm = array::from_fn(|_| vec![0.0_f32; n]);
        let at = |grid: &Grid<f32>, i: usize| grid.as_slice()[i];

        for i in (0..n).filter(|&i| at(&lakes.fraction, i) > 0.0) {
            let surface_m = at(&lakes.surface_elev_m, i);
            let lapse_c = -apply_lapse_rate_c(0.0, surface_m, air.lapse_rate_c_per_m);
            let air_c: [f64; MONTHS_PER_YEAR] = array::from_fn(|m| {
                f64::from(at(&air.sealevel_temp_monthly_c[m], i)) - f64::from(lapse_c)
            });
            let year = LakeYear::solve(
                &air_c,
                f64::from(at(&lakes.mean_depth_m, i)),
                ice_insulation_factor,
                cfg,
            );
            let evap_cell_mm =
                f64::from(at(&lakes.fraction, i)) * f64::from(at(&lakes.evap_mm_yr, i));
            for m in 0..MONTHS_PER_YEAR {
                sealevel_temp_c[m][i] = to_f32(year.surface_c[m]) + lapse_c;
                evap_mm[m][i] = to_f32(evap_cell_mm * year.evap_share[m]);
            }
        }
        Self {
            fraction: lakes.fraction.as_slice().to_vec(),
            sealevel_temp_c,
            evap_mm,
        }
    }
}

/// One lake's periodic annual cycle.
struct LakeYear {
    /// Temperature of the water or ice surface (`°C`).
    surface_c: [f64; MONTHS_PER_YEAR],
    /// Share of the annual evaporation in each month (sums to `1`).
    evap_share: [f64; MONTHS_PER_YEAR],
}

impl LakeYear {
    fn solve(
        air_c: &[f64; MONTHS_PER_YEAR],
        depth_m: f64,
        ice_insulation_factor: f64,
        cfg: &Lake25dConfig,
    ) -> Self {
        let water_c = mixed_layer_temperature_c(air_c, depth_m, cfg);
        let mut surface_c = [0.0; MONTHS_PER_YEAR];
        let mut deficit_hpa = [0.0; MONTHS_PER_YEAR];
        for m in 0..MONTHS_PER_YEAR {
            let open_c = water_c[m].max(FRESHWATER_FREEZING_C);
            let ice = ice_cover_fraction(
                FRESHWATER_FREEZING_C - water_c[m],
                cfg.ice_full_cover_deficit_c,
            );
            surface_c[m] = ice_covered_surface_c(
                open_c,
                ice,
                air_c[m],
                FRESHWATER_FREEZING_C,
                ice_insulation_factor,
            );
            let air_vapour_hpa =
                cfg.air_relative_humidity * saturation_vapor_pressure_hpa(air_c[m]);
            deficit_hpa[m] =
                (1.0 - ice) * (saturation_vapor_pressure_hpa(open_c) - air_vapour_hpa).max(0.0);
        }
        let total: f64 = deficit_hpa.iter().sum();
        let evap_share = if total > 0.0 {
            deficit_hpa.map(|d| d / total)
        } else {
            // Frozen all year: the little hydrology lets it lose has no preferred month.
            [1.0 / MONTHS_PER_YEAR as f64; MONTHS_PER_YEAR]
        };
        Self {
            surface_c,
            evap_share,
        }
    }
}

/// Monthly mean temperature (`°C`, not clamped at freezing) of a mixed layer relaxing toward
/// piecewise-constant monthly `air_c`, in its exact periodic state.
fn mixed_layer_temperature_c(
    air_c: &[f64; MONTHS_PER_YEAR],
    depth_m: f64,
    cfg: &Lake25dConfig,
) -> [f64; MONTHS_PER_YEAR] {
    let mixed_depth_m = depth_m.clamp(cfg.min_mixed_depth_m, cfg.max_mixed_depth_m);
    let tau_s = WATER_HEAT_CAPACITY_J_M3_K * mixed_depth_m / cfg.heat_exchange_w_m2_k;
    let months_per_tau = DAYS_PER_MONTH * SECONDS_PER_DAY / tau_s;
    let decay = (-months_per_tau).exp();

    // One year maps the January 1 temperature `T0` to `decay^12 · T0 + offset`, so the periodic
    // state solves a linear equation instead of needing a spin-up.
    let offset = air_c.iter().fold(0.0, |t, &air| air + (t - air) * decay);
    let mut start_c = offset / (1.0 - (-months_per_tau * MONTHS_PER_YEAR as f64).exp());
    air_c.map(|air| {
        let mean_c = air + (start_c - air) * (1.0 - decay) / months_per_tau;
        start_c = air + (start_c - air) * decay;
        mean_c
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seasonal_air_c(mean_c: f64, amplitude_c: f64) -> [f64; MONTHS_PER_YEAR] {
        // Warmest in July (`m = 6`), coldest in January.
        array::from_fn(|m| mean_c - amplitude_c * (std::f64::consts::TAU * m as f64 / 12.0).cos())
    }

    fn argmax(values: &[f64; MONTHS_PER_YEAR]) -> usize {
        (0..MONTHS_PER_YEAR)
            .max_by(|&a, &b| values[a].total_cmp(&values[b]))
            .unwrap()
    }

    #[test]
    fn deeper_lakes_swing_less_lag_more_and_keep_the_annual_mean() {
        let cfg = Lake25dConfig::default();
        let air = seasonal_air_c(12.0, 10.0);
        let swing = |t: &[f64; MONTHS_PER_YEAR]| {
            t.iter().copied().fold(f64::MIN, f64::max) - t.iter().copied().fold(f64::MAX, f64::min)
        };
        let shallow = mixed_layer_temperature_c(&air, 2.0, &cfg);
        let deep = mixed_layer_temperature_c(&air, 40.0, &cfg);
        assert!(swing(&shallow) > 0.9 * swing(&air));
        assert!(swing(&deep) < 0.75 * swing(&shallow));
        assert!(argmax(&deep) > argmax(&air));
        for t in [&shallow, &deep] {
            let mean: f64 = t.iter().sum::<f64>() / 12.0;
            assert!((mean - 12.0).abs() < 1.0e-9, "annual mean drifted: {mean}");
        }
        // Water below the thermocline does not take part.
        let very_deep = mixed_layer_temperature_c(&air, 1_500.0, &cfg);
        let capped = mixed_layer_temperature_c(&air, cfg.max_mixed_depth_m, &cfg);
        assert!(
            very_deep
                .iter()
                .zip(&capped)
                .all(|(a, b)| (a - b).abs() < 1.0e-12)
        );
    }

    #[test]
    fn deep_lakes_evaporate_later_in_the_year_and_ice_stops_evaporation() {
        let cfg = Lake25dConfig::default();
        let air = seasonal_air_c(8.0, 14.0);
        let shallow = LakeYear::solve(&air, 2.0, 0.72, &cfg);
        let deep = LakeYear::solve(&air, 50.0, 0.72, &cfg);
        for year in [&shallow, &deep] {
            assert!((year.evap_share.iter().sum::<f64>() - 1.0).abs() < 1.0e-12);
        }
        assert!(argmax(&deep.evap_share) > argmax(&shallow.evap_share));

        let frozen = LakeYear::solve(&seasonal_air_c(-2.0, 18.0), 5.0, 0.72, &cfg);
        assert!(frozen.surface_c[0] < -5.0, "winter ice skin should be cold");
        assert!(frozen.evap_share[0] < 1.0e-12);
        assert!(frozen.evap_share[6] > 0.1);
    }
}
