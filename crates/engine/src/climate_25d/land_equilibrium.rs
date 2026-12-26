//! Dry sea-level radiative-equilibrium land temperature `T_rad(φ, m)` shared by Stage 2 and
//! Stage 3 as a common orbital heating baseline.
//!
//! Stage 2 uses `T_rad` directly as the column radiative / moist-static-energy heating potential
//! driving hydrostatic thermal lows and highs (surface evapotranspiration partitions sensible heat
//! into latent heat that is released aloft by convection, sustaining monsoon troughs rather than
//! erasing them). Stage 3 additionally subtracts surface latent heat cooling `ΔT_evap = LE / λ_sfc`
//! over wet land to obtain near-surface 2 m air temperature.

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

/// Clear-sky broadband atmospheric optical depth `τ` for Beer–Lambert airmass attenuation.
const CLEAR_SKY_OPTICAL_DEPTH: f64 = 0.35;

/// Grazing-angle floor on `cos Z + ε` bounding horizon optical path (`~12.5` airmasses).
const AIRMASS_COS_FLOOR: f64 = 0.08;

/// Poleward surface albedo increase (`sin² φ` weight) reflecting snow, ice, and bright high-latitude
/// tundra relative to bare low-latitude land.
const POLAR_ALBEDO_REDUCTION: f64 = 0.48;

/// Evaluates daily-mean absorbed orbital insolation index weighted for continental surface
/// equilibrium (combines exact hour-angle solar integral, Beer–Lambert airmass transmission, and
/// polar surface albedo).
///
/// Unlike a linear `cos Z` transmission factor, Beer–Lambert `exp(-τ / (cos Z + ε))` is flat near
/// zenith (avoiding exaggerated equatorial equinox peaks) while retaining strong low-sun winter
/// attenuation in mid-latitudes.
#[must_use]
pub(crate) fn surface_insolation_index(lat_rad: f64, dec_rad: f64) -> f64 {
    let raw_i = daily_insolation_geom(lat_rad, dec_rad);
    let cos_noon = (lat_rad - dec_rad).cos().max(0.0);
    let transmission = if cos_noon > 0.0 {
        let airmass_excess = 1.0 / (cos_noon + AIRMASS_COS_FLOOR) - 1.0 / (1.0 + AIRMASS_COS_FLOOR);
        (-CLEAR_SKY_OPTICAL_DEPTH * airmass_excess).exp()
    } else {
        0.0
    };
    let sin_lat = lat_rad.sin();
    let albedo_retention = 1.0 - POLAR_ALBEDO_REDUCTION * sin_lat * sin_lat;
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
