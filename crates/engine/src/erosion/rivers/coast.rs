//! Waves wear down shores and shallows, most where they arrive from open water.

use rayon::prelude::*;

use crate::grid::EARTH_RADIUS_M;

use super::super::drainage::SphericalD8Geometry;
use super::{ErosionStep, Rivers};

/// Rock (`m`) that waves on a straight ocean coast wear away while a river of `K √A S = K` would
/// remove one metre.
const WAVE_CUT_M: f64 = 50.0;
/// Depth below which waves no longer move the sea floor (`m`).
const WAVE_BASE_M: f64 = 40.0;
/// Distance over water (`m`) from which waves stop growing: typical storms are no wider.
const FULL_FETCH_M: f64 = 1.0e6;
/// Directions waves arrive from.
const DIRECTIONS: usize = 16;
/// Gap between looks along one direction, relative to the distance covered. Waves bend around small
/// islands far out, so only large ones need to be seen from afar.
const LOOK_SPACING: f64 = 0.12;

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
        let cell_m = geom.row_d8_dist[0][0];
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
                    let heading = direction as f64 / DIRECTIONS as f64 * std::f64::consts::TAU;
                    looks_m
                        .iter()
                        .map(move |&d| look_target(geom.w, geom.h, y, heading, d))
                })
            })
            .collect();
        Self { looks_m, targets }
    }

    /// Open water around raster cell `idx`, relative to a straight coast on an ocean. `is_sea`
    /// tells water from land by raster index.
    pub(super) fn around(
        &self,
        geom: &SphericalD8Geometry,
        idx: usize,
        is_sea: impl Fn(usize) -> bool,
    ) -> f64 {
        let (x, y) = (idx % geom.w, idx / geom.w);
        let looks = self.looks_m.len();
        let row = &self.targets[y * DIRECTIONS * looks..(y + 1) * DIRECTIONS * looks];
        let fetch_m: f64 = row
            .chunks_exact(looks)
            .map(|direction| {
                let blocked = direction.iter().position(|&(row, east)| {
                    !is_sea(row as usize * geom.w + (x + east as usize) % geom.w)
                });
                match blocked {
                    Some(0) => 0.0,
                    Some(look) => self.looks_m[look - 1],
                    None => FULL_FETCH_M,
                }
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

impl Rivers {
    /// Waves plane shallows down to their base and cut back the shore, faster in soft rock and
    /// where they arrive from open water. The rubble ends up in deep water.
    pub(super) fn wear_coasts(
        &self,
        elevation_m: &mut [f64],
        lost_m: &mut [f64],
        step: &ErosionStep,
    ) {
        let base_m = step.sea_level_m - WAVE_BASE_M;
        let sea: Vec<bool> = elevation_m.iter().map(|&e| e < step.sea_level_m).collect();
        let is_sea = |i: usize| sea[self.geom.cell_at(i).0];
        elevation_m
            .par_iter_mut()
            .zip(lost_m)
            .enumerate()
            .filter(|(_, (e, _))| **e > base_m)
            .for_each(|(u, (e, lost))| {
                let (mut wet, mut all) = (0.0_f64, 0.0_f64);
                self.geom.for_each_neighbor(u, |n, _| {
                    all += 1.0;
                    wet += f64::from(u8::from(sea[n]));
                });
                if wet == 0.0 {
                    return;
                }
                // Once for how often waves arrive, once for how much of the cell they reach.
                let exposure = (wet / all).powi(2)
                    * self
                        .open_water
                        .around(&self.geom, self.geom.raster_index(u), is_sea);
                let cut = (self.erodibility[u] * WAVE_CUT_M * step.duration_myr * exposure)
                    .min(*e - base_m);
                *e -= cut;
                *lost += cut;
            });
    }
}
