//! The full-resolution grid of a regional map: its cells, their neighbours, and the world place
//! behind each of them.

use rayon::prelude::*;

use crate::d8::D8_OFFSETS;
use crate::grid::to_f32;
use crate::realms::ProvinceFinder;
use crate::realms::grid::{TravelGrid, floor_index, lat_lon_deg_at};
use crate::regional::{Cover, Region};

use super::NO_PROVINCE_ID;
use super::clip::PointM;

/// Terrain of a region by fine cell.
#[derive(Clone, Copy)]
pub(super) struct FineGrid<'a> {
    region: &'a Region,
    pub(super) width: usize,
    pub(super) height: usize,
    cell_m: f32,
}

impl<'a> FineGrid<'a> {
    pub(super) const fn new(region: &'a Region) -> Self {
        Self {
            region,
            width: region.elevation_m.width(),
            height: region.elevation_m.height(),
            cell_m: to_f32(region.cell_m),
        }
    }

    #[inline]
    pub(super) fn cover(&self, x: usize, y: usize) -> Cover {
        self.region.cover_at(x, y)
    }

    #[inline]
    pub(super) fn discharge_m3ps(&self, x: usize, y: usize) -> f32 {
        self.region.discharge_m3ps.as_slice()[y * self.width + x]
    }

    /// Terrain slope (`m/m`) at a cell.
    pub(super) fn slope(&self, x: usize, y: usize) -> f32 {
        let (elev, w) = (self.region.elevation_m.as_slice(), self.width);
        let xm = x.saturating_sub(1);
        let xp = (x + 1).min(w - 1);
        let ym = y.saturating_sub(1);
        let yp = (y + 1).min(self.height - 1);
        let dx = (elev[y * w + xp] - elev[y * w + xm]) / ((xp - xm).max(1) as f32 * self.cell_m);
        let dy = (elev[yp * w + x] - elev[ym * w + x]) / ((yp - ym).max(1) as f32 * self.cell_m);
        dx.hypot(dy)
    }

    /// The cell `offset` columns and rows away, if it is on the map.
    #[inline]
    pub(super) fn offset(
        &self,
        (x, y): (usize, usize),
        (dx, dy): (isize, isize),
    ) -> Option<(usize, usize)> {
        offset((x, y), (dx, dy), (self.width, self.height))
    }

    /// Cells right beside a cell.
    pub(super) fn neighbors4(&self, x: usize, y: usize) -> impl Iterator<Item = (usize, usize)> {
        neighbors4((x, y), (self.width, self.height))
    }

    /// Cells around a cell, also across its corners.
    pub(super) fn neighbors8(&self, x: usize, y: usize) -> impl Iterator<Item = (usize, usize)> {
        let size = (self.width, self.height);
        D8_OFFSETS
            .iter()
            .filter_map(move |&by| offset((x, y), by, size))
    }
}

/// The cell `(dx, dy)` away on a grid with open edges, or `None` beyond them.
#[inline]
fn offset(
    (x, y): (usize, usize),
    (dx, dy): (isize, isize),
    (w, h): (usize, usize),
) -> Option<(usize, usize)> {
    let x = x.checked_add_signed(dx).filter(|&x| x < w)?;
    let y = y.checked_add_signed(dy).filter(|&y| y < h)?;
    Some((x, y))
}

/// Cells right beside a cell of a `size` grid with open edges.
pub(super) fn neighbors4(
    at: (usize, usize),
    size: (usize, usize),
) -> impl Iterator<Item = (usize, usize)> {
    [(1, 0), (-1, 0), (0, 1), (0, -1)]
        .into_iter()
        .filter_map(move |by| offset(at, by, size))
}

/// Half the width and height of the map (`m`).
pub(super) fn half_m(region: &Region) -> PointM {
    let half = |cells: usize| 0.5 * cells as f64 * region.cell_m;
    (
        half(region.elevation_m.width()),
        half(region.elevation_m.height()),
    )
}

/// Map position (`m` east and north of frame centre) of fine cell `(fx, fy)`.
#[inline]
pub(super) fn center_m(region: &Region, fx: usize, fy: usize) -> PointM {
    let (half_w, half_h) = half_m(region);
    (
        -half_w + (fx as f64 + 0.5) * region.cell_m,
        half_h - (fy as f64 + 0.5) * region.cell_m,
    )
}

/// Clamped fine cell `(fx, fy)` containing map position `(east_m, north_m)`.
#[inline]
pub(super) fn cell_clamped(region: &Region, east_m: f64, north_m: f64) -> (usize, usize) {
    let (half_w, half_h) = half_m(region);
    (
        floor_index(
            (east_m + half_w) / region.cell_m,
            region.elevation_m.width(),
        ),
        floor_index(
            (half_h - north_m) / region.cell_m,
            region.elevation_m.height(),
        ),
    )
}

/// Live province at a map position, or `None` in wilderness.
pub(crate) fn province_at(
    region: &Region,
    finder: &ProvinceFinder,
    (east_m, north_m): PointM,
) -> Option<u32> {
    let unbent = region.unbent_unit(region.projection().to_globe(east_m, north_m));
    let (lat, lon) = lat_lon_deg_at(unbent);
    finder.at(lat, lon)
}

/// The world place behind each cell of a regional travel grid.
pub(super) struct WorldCells {
    /// Latitude and longitude (`deg`) in the world, before the region bent it.
    pub(super) lat_lon_deg: Vec<(f64, f64)>,
    /// Province, or [`NO_PROVINCE_ID`].
    pub(super) province: Vec<u32>,
}

impl WorldCells {
    pub(super) fn new(region: &Region, grid: &TravelGrid, finder: &ProvinceFinder) -> Self {
        let (lat_lon_deg, province) = (0..grid.len())
            .into_par_iter()
            .map(|cell| {
                let (lat, lon) = lat_lon_deg_at(region.unbent_unit(grid.unit(cell)));
                ((lat, lon), finder.at(lat, lon).unwrap_or(NO_PROVINCE_ID))
            })
            .unzip();
        Self {
            lat_lon_deg,
            province,
        }
    }
}
