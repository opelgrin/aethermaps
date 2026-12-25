//! Sea-level radiative-equilibrium land temperature shared by Stage 2 (land–sea thermal pressure
//! contrast) and Stage 3 (surface air temperature), so both stages see the same continents.

use crate::climate::MONTHS_PER_YEAR;
use crate::params::PlanetParams;
use crate::solar::{daily_insolation_geom, solar_declination_rad};
use crate::spherical_pde::SphericalGeometry;

/// Parameters of the sea-level continental radiative equilibrium temperature.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LandRadiativeParams {
    pub(crate) seasonal_lag_days: f64,
    pub(crate) t_rad_peak_c: f64,
    pub(crate) t_rad_polar_night_c: f64,
    pub(crate) t_rad_insol_power: f64,
    pub(crate) seasonal_insol_buffering: f64,
}

/// Precomputed sea-level land equilibrium temperature `T_rad(φ, m)` (`°C`, including
/// `global_temp_offset_c`) for every month and latitude row of a simulation grid.
pub(crate) struct LandEquilibrium {
    monthly_by_row_c: [Vec<f64>; MONTHS_PER_YEAR],
}

impl LandEquilibrium {
    #[must_use]
    pub(crate) fn new(
        geom: &SphericalGeometry,
        planet: &PlanetParams,
        params: &LandRadiativeParams,
    ) -> Self {
        let dec_months: [f64; MONTHS_PER_YEAR] = std::array::from_fn(|m| {
            solar_declination_rad(m, planet.axial_tilt_deg, params.seasonal_lag_days)
        });
        let temp_offset_c = f64::from(planet.global_temp_offset_c);
        let mut monthly_by_row_c: [Vec<f64>; MONTHS_PER_YEAR] =
            std::array::from_fn(|_| Vec::with_capacity(geom.height()));
        for y in 0..geom.height() {
            let lat_rad = geom.lat_rad(y);
            let monthly_insol = dec_months.map(|dec| surface_insolation_index(lat_rad, dec));
            let annual_mean_insol = monthly_insol.iter().sum::<f64>() / MONTHS_PER_YEAR as f64;
            for (row_c, insol) in monthly_by_row_c.iter_mut().zip(monthly_insol) {
                row_c.push(radiative_land_equilibrium_c(
                    insol,
                    annual_mean_insol,
                    temp_offset_c,
                    params,
                ));
            }
        }
        Self { monthly_by_row_c }
    }

    /// Equilibrium temperature (`°C`) of every latitude row in `month`.
    #[must_use]
    pub(crate) fn month_c(&self, month: usize) -> &[f64] {
        &self.monthly_by_row_c[month]
    }

    /// Annual-mean equilibrium temperature (`°C`) of latitude row `y`.
    #[must_use]
    pub(crate) fn annual_mean_c(&self, y: usize) -> f64 {
        let inv_months = 1.0 / MONTHS_PER_YEAR as f64;
        self.monthly_by_row_c.iter().map(|row| row[y]).sum::<f64>() * inv_months
    }
}

/// Evaluates daily-mean absorbed orbital insolation index weighted for continental surface
/// equilibrium (combines exact hour-angle solar integral, noon zenith transmission, and polar
/// surface albedo).
#[must_use]
fn surface_insolation_index(lat_rad: f64, dec_rad: f64) -> f64 {
    let raw_i = daily_insolation_geom(lat_rad, dec_rad);
    let cos_noon = (lat_rad - dec_rad).cos().max(0.0);
    let transmission = 0.40 + 0.60 * cos_noon;
    let sin_lat = lat_rad.sin();
    let albedo_retention = 1.0 - 0.35 * sin_lat * sin_lat;
    raw_i * transmission * albedo_retention
}

/// Evaluates sea-level radiative equilibrium land temperature (`°C`), blending monthly orbital
/// insolation with annual-mean insolation (`seasonal_insol_buffering`) to represent soil heat
/// capacity and atmospheric meridional heat buffering.
#[must_use]
fn radiative_land_equilibrium_c(
    monthly_insol: f64,
    annual_mean_insol: f64,
    global_temp_offset_c: f64,
    params: &LandRadiativeParams,
) -> f64 {
    let buf = params.seasonal_insol_buffering.clamp(0.0, 0.75);
    let eff_insol = (1.0 - buf) * monthly_insol + buf * annual_mean_insol;
    // Keep Earth-obliquity normalization anchored at 1.02 so seasonal buffering preserves
    // realistic global mean surface temperature (~15 °C).
    let norm = (eff_insol / 1.02).clamp(0.0, 1.35);
    let span = params.t_rad_peak_c - params.t_rad_polar_night_c;
    params.t_rad_polar_night_c + span * norm.powf(params.t_rad_insol_power) + global_temp_offset_c
}
