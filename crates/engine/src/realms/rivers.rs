//! The lines that rivers follow, for borders that run along them.

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;

use crate::d8::{D8_OFFSETS, d8_neighbor};
use crate::erosion::D8Geometry;
use crate::grid::wrap_lon_deg;
use crate::math::cell_u32;

use super::ground::GroundRasters;
use super::travel::TravelConfig;

/// A raster cell with a river.
#[derive(Debug, Clone, Copy)]
struct Reach {
    /// Raster cell that the river flows to, if the river goes on there.
    next: Option<u32>,
    /// Where the river line passes (`deg`).
    lat_lon: (f64, f64),
}

/// All rivers that carry boats, by raster cell.
#[derive(Debug, Default)]
pub(super) struct Rivers {
    reaches: HashMap<u32, Reach>,
    /// Raster cell of the largest river in each merged cell.
    largest: HashMap<u32, u32>,
}

impl Rivers {
    /// The line has one point per raster cell, a weighted mean of the cell and those before and
    /// after it. The app draws its rivers with the same points
    /// (`HydrologyMaps::extract_river_polylines`), so borders along rivers lie exactly on them.
    pub(super) fn new(rasters: &GroundRasters<'_>, geom: &D8Geometry) -> Self {
        let discharge = rasters.discharge_m3ps.as_slice();
        let directions = rasters.flow_dir.as_slice();
        let (elevation, lakes) = (rasters.elevation_m.as_slice(), rasters.lake_mask.as_slice());
        let least_m3ps = TravelConfig::default().navigable_m3ps;
        let (w, h) = (geom.w, geom.h);
        let cells: Vec<usize> = (0..w * h)
            .into_par_iter()
            .filter(|&i| {
                discharge[i] >= least_m3ps
                    && usize::from(directions[i]) < D8_OFFSETS.len()
                    && elevation[i] >= 0.0
                    && lakes[i] == 0
            })
            .collect();
        let downstream = |i: usize| {
            d8_neighbor(i % w, i / w, usize::from(directions[i]), w, h).map(|(x, y)| y * w + x)
        };
        let mut upstream: HashMap<usize, usize> = HashMap::new();
        let mut largest: HashMap<u32, u32> = HashMap::new();
        let larger = |new: usize, old: usize| discharge[new] > discharge[old];
        for &i in &cells {
            if let Some(next) = downstream(i) {
                let slot = upstream.entry(next).or_insert(i);
                if larger(i, *slot) {
                    *slot = i;
                }
            }
            let slot = largest
                .entry(cell_u32(geom.cell_at(i).0))
                .or_insert(cell_u32(i));
            if larger(i, *slot as usize) {
                *slot = cell_u32(i);
            }
        }
        let center = |i: usize| {
            let grid = rasters.discharge_m3ps;
            (grid.lat_deg(i / w), grid.lon_deg(i % w))
        };
        let is_river: HashSet<usize> = cells.iter().copied().collect();
        let reaches = cells
            .iter()
            .map(|&i| {
                let next = downstream(i);
                let here = center(i);
                let lat_lon = match (upstream.get(&i), next) {
                    (Some(&before), Some(after)) => {
                        let [before, after] = [before, after].map(center);
                        let east = |other: (f64, f64)| wrap_lon_deg(other.1 - here.1);
                        (
                            0.25 * before.0 + 0.5 * here.0 + 0.25 * after.0,
                            wrap_lon_deg(here.1 + 0.25 * (east(before) + east(after))),
                        )
                    }
                    _ => here,
                };
                let next = next.filter(|n| is_river.contains(n)).map(cell_u32);
                (cell_u32(i), Reach { next, lat_lon })
            })
            .collect();
        Self { reaches, largest }
    }

    /// Raster cell of the largest river in merged cell `cell`.
    pub(super) fn largest_in(&self, cell: usize) -> Option<u32> {
        self.largest.get(&cell_u32(cell)).copied()
    }

    /// Where the river line passes in raster cell `at` (`deg`).
    pub(super) fn lat_lon(&self, at: u32) -> Option<(f64, f64)> {
        self.reaches.get(&at).map(|r| r.lat_lon)
    }

    /// Raster cell that the river in raster cell `at` flows to, if the river goes on there.
    pub(super) fn next(&self, at: u32) -> Option<u32> {
        self.reaches.get(&at)?.next
    }

    /// Raster cells from `from` down to `to`, without `from`, if the river gets there through at
    /// most one other merged cell.
    pub(super) fn way_down(&self, geom: &D8Geometry, from: u32, to: u32) -> Option<Vec<u32>> {
        let merged = |i: u32| geom.cell_at(i as usize).0;
        let (mut at, mut entered) = (from, 0);
        let mut way = Vec::new();
        while at != to {
            let next = self.next(at)?;
            entered += u32::from(merged(next) != merged(at));
            if entered > 2 {
                return None;
            }
            way.push(next);
            at = next;
        }
        Some(way)
    }
}
