//! How close together settlements may stand.

use super::super::travel::{Direction, TravelMode};
use super::{Founding, within_land_and_water};

/// How many times faster than on level open land the best river valley is, to skip
/// searches between places that are too far apart.
const MOST_LAND_GAIN: f32 = 1.6;

impl Founding<'_, '_> {
    /// Whether `a` and `b` are within `max_days` both by land and by water.
    pub(super) fn are_near(&mut self, a: usize, b: usize, max_days: f32) -> bool {
        within_land_and_water(
            self.travel,
            a,
            b,
            max_days,
            &mut self.land_search,
            &mut self.water_search,
        )
    }

    /// Whether `b` is within `max_days` of `a` by land.
    pub(super) fn is_land_near(&mut self, a: usize, b: usize, max_days: f32) -> bool {
        self.land_search.run_to_with_mode(
            self.travel,
            a,
            b,
            Direction::RoundTrip,
            TravelMode::LandOnly,
            max_days,
        )
    }

    /// Whether one of `ports` is too close to `cell` for another port there.
    pub(super) fn is_near_port(&mut self, cell: usize, ports: &[usize]) -> bool {
        let spacing_days = self.cfg.port_spacing_days();
        let max_km = f64::from(spacing_days * self.travel.land_km_per_day() * MOST_LAND_GAIN);
        ports.iter().any(|&port| {
            self.travel.ground.grid.distance_km(cell, port) <= max_km
                && self.are_near(cell, port, spacing_days)
        })
    }

    /// Whether one of `cities` is too close to `cell` for a hub there.
    pub(super) fn is_near_city(&mut self, cell: usize, cities: &[usize]) -> bool {
        let spacing_days = self.cfg.spacing_days;
        let max_km = f64::from(spacing_days * self.travel.land_km_per_day());
        let min_km = self.cfg.closest_share * max_km;
        cities.iter().any(|&city| {
            let km = self.travel.ground.grid.distance_km(cell, city);
            km < min_km || (km < max_km && self.is_land_near(cell, city, spacing_days))
        })
    }
}
