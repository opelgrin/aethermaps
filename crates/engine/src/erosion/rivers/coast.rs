//! Waves wear down shores and shallows, most where they arrive from open water.

use rayon::prelude::*;

use crate::error::EngineError;
use crate::grid::{EARTH_RADIUS_M, Grid, lat_deg_for_row, lon_deg_for_col, to_f32};

use super::super::drainage::SphericalD8Geometry;
use super::ErosionStep;

/// Rock (`m`) that waves on a straight ocean coast wear off a cell of about 20 km while a river of
/// `K √A S = K` would remove one metre.
pub(crate) const WAVE_CUT_M: f64 = 50.0;
/// Depth below which waves no longer move the sea floor (`m`).
const WAVE_BASE_M: f64 = 40.0;
/// Distance over water (`m`) from which waves stop growing: typical storms are no wider.
const FULL_FETCH_M: f64 = 1.0e6;
/// Directions waves arrive from.
const DIRECTIONS: usize = 16;
/// Gap between looks along one direction, relative to the distance covered. Waves bend around small
/// islands far out, so only large ones need to be seen from afar.
const LOOK_SPACING: f64 = 0.12;
/// Spread of the wind around its monthly mean, per component (`m/s`): passing weather brings waves
/// from every side, also against the prevailing wind.
const WEATHER_WIND_MPS: f64 = 5.0;

/// Energy of the waves that wind raises on open water, by the direction they arrive from.
///
/// Waves gain energy in proportion to the distance over water, which [`OpenWater`] measures, and to
/// the square of the wind speed.
pub(crate) struct Waves {
    /// Energy relative to the average over all seas and directions, one grid per direction.
    from: Vec<Grid<f32>>,
}

impl Waves {
    /// `east_mps` and `north_mps` are the mean winds of every month. `is_sea` tells water from land
    /// by latitude and longitude (`deg`).
    pub(crate) fn from_wind(
        east_mps: &[Grid<f32>],
        north_mps: &[Grid<f32>],
        is_sea: impl Fn(f64, f64) -> bool,
    ) -> Result<Self, EngineError> {
        if east_mps.is_empty() || east_mps.len() != north_mps.len() {
            return Err(EngineError::InvalidDimensions {
                width: east_mps.len(),
                height: north_mps.len(),
            });
        }
        let (w, h) = (east_mps[0].width(), east_mps[0].height());
        for grid in east_mps.iter().chain(north_mps.iter()) {
            if (grid.width(), grid.height()) != (w, h) {
                return Err(EngineError::InvalidDimensions {
                    width: grid.width(),
                    height: grid.height(),
                });
            }
        }
        let from = (0..DIRECTIONS)
            .map(|direction| {
                let (east, north) = heading(direction).sin_cos();
                Grid::from_par_fn(w, h, |x, y| {
                    let onshore = east_mps.iter().zip(north_mps).map(|(u, v)| {
                        onshore_energy(
                            -f64::from(*u.get(x, y)).mul_add(east, f64::from(*v.get(x, y)) * north),
                        )
                    });
                    to_f32(onshore.sum())
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let (mut sum, mut area) = (0.0, 0.0);
        for (y, x) in (0..h).flat_map(|y| (0..w).map(move |x| (y, x))) {
            if is_sea(lat_deg_for_row(y, h), lon_deg_for_col(x, w)) {
                let cell_m2 = east_mps[0].cell_area_m2(y);
                let energy: f64 = from.iter().map(|grid| f64::from(*grid.get(x, y))).sum();
                sum += cell_m2 * energy / DIRECTIONS as f64;
                area += cell_m2;
            }
        }
        let usual = if sum > 0.0 { to_f32(sum / area) } else { 1.0 };
        let from = from.iter().map(|grid| grid.map(|e| e / usual)).collect();
        Ok(Self { from })
    }

    fn energy(&self, direction: usize, lat_deg: f64, lon_deg: f64) -> f64 {
        f64::from(self.from[direction].sample_bilinear(lat_deg, lon_deg))
    }
}

/// Mean square (`m²/s²`) of the wind blowing towards the shore when its monthly mean is
/// `mean_mps` and weather varies it by [`WEATHER_WIND_MPS`]. Wind off the land raises no waves.
fn onshore_energy(mean_mps: f64) -> f64 {
    let steady = mean_mps / WEATHER_WIND_MPS;
    // Share of time the wind blows onshore; a logistic curve is within 0.01 of the normal one.
    let onshore = 1.0 / (1.0 + (-1.702 * steady).exp());
    let density = (-0.5 * steady * steady).exp() / std::f64::consts::TAU.sqrt();
    WEATHER_WIND_MPS.powi(2) * (steady * steady + 1.0).mul_add(onshore, steady * density)
}

/// Heading of a direction (`rad` from north, clockwise).
fn heading(direction: usize) -> f64 {
    direction as f64 / DIRECTIONS as f64 * std::f64::consts::TAU
}

/// Finds how far wind can blow over water before it reaches a point.
///
/// A look goes the same number of rows and columns away from every cell of a parallel, so the
/// spherical trigonometry is done once per row.
pub(super) struct OpenWater {
    /// Distance of each look (`m`).
    looks_m: Vec<f64>,
    /// Target row and eastward columns, by row, direction, and look.
    targets: Vec<(u32, u32)>,
}

impl OpenWater {
    pub(super) fn new(geom: &SphericalD8Geometry) -> Self {
        let cell_m = geom.dy_m();
        let mut looks_m = Vec::new();
        let mut distance_m = 1.5 * cell_m;
        while distance_m < FULL_FETCH_M {
            looks_m.push(distance_m);
            distance_m += cell_m.max(LOOK_SPACING * distance_m);
        }
        let targets = (0..geom.h)
            .into_par_iter()
            .flat_map_iter(|y| {
                let looks_m = &looks_m;
                (0..DIRECTIONS).flat_map(move |direction| {
                    let heading = heading(direction);
                    looks_m
                        .iter()
                        .map(move |&d| look_target(geom.w, geom.h, y, heading, d))
                })
            })
            .collect();
        Self { looks_m, targets }
    }

    /// Open water around raster cell `idx`, relative to a straight coast on an ocean. `is_sea`
    /// tells water from land by raster index, and `waves` weights every direction.
    pub(super) fn around(
        &self,
        geom: &SphericalD8Geometry,
        idx: usize,
        is_sea: impl Fn(usize) -> bool,
        waves: Option<&Waves>,
    ) -> f64 {
        let (x, y) = (idx % geom.w, idx / geom.w);
        let (lat, lon) = (lat_deg_for_row(y, geom.h), lon_deg_for_col(x, geom.w));
        let looks = self.looks_m.len();
        let row = &self.targets[y * DIRECTIONS * looks..(y + 1) * DIRECTIONS * looks];
        let fetch_m: f64 = row
            .chunks_exact(looks)
            .enumerate()
            .map(|(direction, targets)| {
                let blocked = targets.iter().position(|&(row, east)| {
                    !is_sea(row as usize * geom.w + (x + east as usize) % geom.w)
                });
                let fetch_m = match blocked {
                    Some(0) => return 0.0,
                    Some(look) => self.looks_m[look - 1],
                    None => FULL_FETCH_M,
                };
                fetch_m * waves.map_or(1.0, |waves| waves.energy(direction, lat, lon))
            })
            .sum();
        // Waves reach a straight coast from half of all directions.
        2.0 * fetch_m / (DIRECTIONS as f64 * FULL_FETCH_M)
    }
}

/// Row and eastward column offset of the cell `distance_m` away from row `y` along `heading`
/// (`rad` from north).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "both are clamped to the raster, which is far smaller than u32::MAX"
)]
fn look_target(w: usize, h: usize, y: usize, heading: f64, distance_m: f64) -> (u32, u32) {
    let lat = (0.5 - (y as f64 + 0.5) / h as f64) * std::f64::consts::PI;
    let (sin_d, cos_d) = (distance_m / EARTH_RADIUS_M).sin_cos();
    let sin_to = lat.sin() * cos_d + lat.cos() * sin_d * heading.cos();
    let to_lat = sin_to.clamp(-1.0, 1.0).asin();
    let east = (heading.sin() * sin_d * lat.cos()).atan2(cos_d - lat.sin() * sin_to);
    let row = (0.5 - to_lat / std::f64::consts::PI) * h as f64;
    let columns = (east / std::f64::consts::TAU * w as f64).round();
    (
        (row as u32).min(h as u32 - 1),
        columns.rem_euclid(w as f64) as u32,
    )
}

/// Shores and shallows of one grid, and the waves that reach them.
pub(crate) struct Coasts {
    pub(super) open_water: OpenWater,
    /// Strength of waves, usually [`WAVE_CUT_M`].
    wave_cut_m: f64,
    /// Wind-driven waves; without them, waves are alike everywhere.
    waves: Option<Waves>,
}

impl Coasts {
    /// `wave_cut_m` is usually [`WAVE_CUT_M`]. Without `waves`, they are alike everywhere.
    pub(crate) fn new(geom: &SphericalD8Geometry, wave_cut_m: f64, waves: Option<Waves>) -> Self {
        Self {
            open_water: OpenWater::new(geom),
            wave_cut_m,
            waves,
        }
    }

    /// Waves plane shallows down to their base and cut back the shore, faster in soft rock and
    /// where they arrive from open water. The rubble ends up in deep water.
    ///
    /// Works on merged cells and adds the rock removed (`m`) to `lost_m`. When `skip_submerged` is
    /// `true`, cells below `step.sea_level_m` are skipped without ray-marching.
    pub(crate) fn wear(
        &self,
        geom: &SphericalD8Geometry,
        erodibility: &[f64],
        elevation_m: &mut [f64],
        lost_m: &mut [f64],
        step: &ErosionStep,
        skip_submerged: bool,
    ) {
        let base_m = step.sea_level_m - WAVE_BASE_M;
        let min_elev_m = if skip_submerged {
            step.sea_level_m
        } else {
            base_m
        };
        let sea: Vec<bool> = elevation_m.iter().map(|&e| e < step.sea_level_m).collect();
        let is_sea = |i: usize| sea[geom.cell_at(i).0];
        elevation_m
            .par_iter_mut()
            .zip(lost_m)
            .enumerate()
            .filter(|(_, (e, _))| {
                if skip_submerged {
                    **e >= min_elev_m
                } else {
                    **e > min_elev_m
                }
            })
            .for_each(|(u, (e, lost))| {
                let (mut wet, mut all) = (0.0_f64, 0.0_f64);
                geom.for_each_neighbor(u, |n, _| {
                    all += 1.0;
                    wet += f64::from(u8::from(sea[n]));
                });
                if wet == 0.0 {
                    return;
                }
                let around =
                    self.open_water
                        .around(geom, geom.raster_index(u), is_sea, self.waves.as_ref());
                // Once for how often waves arrive, once for how much of the cell they reach.
                let exposure = (wet / all).powi(2) * around;
                let cut = (erodibility[u] * self.wave_cut_m * step.duration_myr * exposure)
                    .min(*e - base_m);
                *e -= cut;
                *lost += cut;
            });
    }
}
