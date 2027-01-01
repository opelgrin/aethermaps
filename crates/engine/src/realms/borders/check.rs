//! Finds border lines that cross each other or a coast.

use std::collections::BTreeSet;

use rayon::prelude::*;

use crate::grid::wrap_lon_deg;
use crate::math::cell_u32;
use crate::realms::grid::{floor_index, unit_at};
use crate::realms::ground::Ground;

/// Straight piece of a line on the map of latitude and longitude (`deg`). Its longitudes may
/// leave `-180..180` so that it never jumps.
#[derive(Debug, Clone, Copy)]
pub(super) struct Piece {
    from: (f64, f64),
    to: (f64, f64),
}

impl Piece {
    pub(super) fn new([a, b]: [[f32; 2]; 2]) -> Self {
        let from = (f64::from(a[0]), f64::from(a[1]));
        let east = wrap_lon_deg(f64::from(b[1]) - from.1);
        Self {
            from,
            to: (f64::from(b[0]), from.1 + east),
        }
    }

    /// Moved by whole turns to lie as close to `lon_deg` as possible.
    fn near(self, lon_deg: f64) -> Self {
        let turn = lon_deg + wrap_lon_deg(self.from.1 - lon_deg) - self.from.1;
        Self {
            from: (self.from.0, self.from.1 + turn),
            to: (self.to.0, self.to.1 + turn),
        }
    }

    /// Whether the pieces cross or touch other than at a common end.
    fn crosses(self, other: Self) -> bool {
        let other = other.near(self.from.1);
        let same = |a: (f64, f64), b: (f64, f64)| {
            (a.0 - b.0).abs() < 1.0e-9 && wrap_lon_deg(a.1 - b.1).abs() < 1.0e-9
        };
        let ends = [self.from, self.to];
        if ends
            .iter()
            .any(|&e| same(e, other.from) || same(e, other.to))
        {
            return false;
        }
        let side = |a: (f64, f64), b: (f64, f64), p: (f64, f64)| {
            (b.1 - a.1) * (p.0 - a.0) - (b.0 - a.0) * (p.1 - a.1)
        };
        let apart = |s: f64, t: f64| (s > 0.0 && t > 0.0) || (s < 0.0 && t < 0.0);
        let overlap = |a: (f64, f64), b: (f64, f64)| {
            let (low_a, high_a) = (a.0.min(a.1), a.0.max(a.1));
            let (low_b, high_b) = (b.0.min(b.1), b.0.max(b.1));
            low_a <= high_b && low_b <= high_a
        };
        overlap((self.from.0, self.to.0), (other.from.0, other.to.0))
            && overlap((self.from.1, self.to.1), (other.from.1, other.to.1))
            && !apart(
                side(self.from, self.to, other.from),
                side(self.from, self.to, other.to),
            )
            && !apart(
                side(other.from, other.to, self.from),
                side(other.from, other.to, self.to),
            )
    }

    /// Whether the piece stays on land, or on water, between its ends.
    pub(super) fn stays(self, ground: &Ground, on_water: bool) -> bool {
        /// Distance between the places looked at, in rows of the raster.
        const SPACING_ROWS: f64 = 0.2;
        let row_deg = 180.0 / ground.grid.geom.h as f64;
        let (north, east) = (self.to.0 - self.from.0, self.to.1 - self.from.1);
        let deg = north.hypot(east * self.from.0.to_radians().cos());
        let count = (deg / (SPACING_ROWS * row_deg)).ceil().max(1.0);
        let mut k = 0.5;
        while k < count {
            let t = k / count;
            let place = unit_at((self.from.0 + t * north, self.from.1 + t * east));
            if ground.water[ground.grid.cell_containing(place)] != on_water {
                return false;
            }
            k += 1.0;
        }
        true
    }
}

/// Pairs of pieces that cross or touch, by index. `rows` is the height of the raster.
pub(super) fn crossings(pieces: &[Piece], rows: usize) -> BTreeSet<(u32, u32)> {
    // Squares about two raster cells wide; pieces are not much longer.
    let (down, across) = (rows.div_ceil(2), rows);
    let mut places: Vec<(u32, u32)> = pieces
        .par_iter()
        .enumerate()
        .flat_map_iter(|(i, piece)| {
            let row = |lat: f64| floor_index((90.0 - lat) / 180.0 * down as f64, down);
            let column = |lon: f64| ((lon + 540.0) / 360.0 * across as f64).floor();
            let (north, south) = (piece.from.0.max(piece.to.0), piece.from.0.min(piece.to.0));
            let (west, east) = (piece.from.1.min(piece.to.1), piece.from.1.max(piece.to.1));
            let first = floor_index(column(west), 4 * across);
            let last = floor_index(column(east), 4 * across);
            (row(north)..=row(south)).flat_map(move |y| {
                (first..=last).map(move |x| (cell_u32(y * across + x % across), cell_u32(i)))
            })
        })
        .collect();
    places.par_sort_unstable();
    places
        .par_chunk_by(|a, b| a.0 == b.0)
        .flat_map_iter(|here| {
            here.iter().enumerate().flat_map(move |(k, &(_, a))| {
                here[k + 1..]
                    .iter()
                    .filter(move |&&(_, b)| pieces[a as usize].crosses(pieces[b as usize]))
                    .map(move |&(_, b)| (a, b))
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .collect()
}
