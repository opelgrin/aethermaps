//! Traces the lines between provinces along the edges of the raster.

use crate::erosion::D8Geometry;
use crate::grid::Grid;
use crate::math::cell_u32;

/// Directions along the edges of the raster: north, east, south, and west.
const DIRECTIONS: [usize; 4] = [0, 1, 2, 3];

/// Line between two provinces, from one junction to the next or back to its start.
#[derive(Debug, Clone)]
pub(super) struct Arc {
    /// Corners of the raster in order; see [`corner_lat_lon`]. A closed line repeats its first.
    pub(super) corners: Vec<u32>,
    /// Raster cells to the left and to the right of every edge between two corners.
    pub(super) beside: Vec<[u32; 2]>,
}

/// Latitude and longitude (`deg`) of a corner of a raster of `w x h` cells.
pub(super) fn corner_lat_lon(corner: u32, w: usize, h: usize) -> (f64, f64) {
    let (x, y) = (corner as usize % w, corner as usize / w);
    (
        90.0 - y as f64 * 180.0 / h as f64,
        x as f64 * 360.0 / w as f64 - 180.0,
    )
}

/// All lines between different values of `owner`. Every edge between two owners is part of exactly
/// one line. Lines that reach a pole end there, each at its own longitude.
pub(super) fn trace(owner: &Grid<u16>, geom: &D8Geometry) -> Vec<Arc> {
    let (w, h) = (owner.width(), owner.height());
    let mut tracer = Tracer {
        owner: owner.as_slice(),
        geom,
        w,
        h,
        walked: vec![0; w * (h + 1)],
    };
    let mut arcs = Vec::new();
    // Lines between junctions first, so that only closed lines are left.
    for closed in [false, true] {
        for corner in 0..w * (h + 1) {
            let (x, y) = (corner % w, corner / w);
            let ways = DIRECTIONS
                .iter()
                .filter(|&&d| tracer.beside(x, y, d).is_some());
            let ways = ways.count();
            let is_start = if closed {
                ways == 2 && x.is_multiple_of(tracer.stride(y))
            } else {
                ways != 2
            };
            if ways == 0 || !is_start {
                continue;
            }
            for direction in DIRECTIONS {
                arcs.extend(tracer.walk(x, y, direction));
            }
        }
    }
    arcs
}

struct Tracer<'a> {
    owner: &'a [u16],
    geom: &'a D8Geometry,
    w: usize,
    h: usize,
    /// Bits of the directions already walked from each corner.
    walked: Vec<u8>,
}

impl Tracer<'_> {
    /// Cells to the left and right of the edge that leaves corner `(x, y)`, if it is a border.
    fn beside(&self, x: usize, y: usize, direction: usize) -> Option<[u32; 2]> {
        let west = if x == 0 { self.w - 1 } else { x - 1 };
        let cell = |column: usize, row: usize| row * self.w + column;
        let [left, right] = match direction {
            0 if y > 0 => [cell(west, y - 1), cell(x, y - 1)],
            1 if y > 0 && y < self.h => [cell(x, y - 1), cell(x, y)],
            2 if y < self.h => [cell(x, y), cell(west, y)],
            3 if y > 0 && y < self.h => [cell(west, y), cell(west, y - 1)],
            _ => return None,
        };
        (self.owner[left] != self.owner[right]).then(|| [cell_u32(left), cell_u32(right)])
    }

    /// Columns between two corners along the parallel at the top of row `y`: the narrower of the
    /// merged cells on either side.
    fn stride(&self, y: usize) -> usize {
        let merged = |row: usize| self.geom.cell_at(row * self.w).1;
        match y {
            0 => 1,
            _ if y == self.h => 1,
            _ => merged(y - 1).min(merged(y)),
        }
    }

    /// Follows a border to the next junction, or around to its start.
    fn walk(&mut self, x: usize, y: usize, direction: usize) -> Option<Arc> {
        let start = y * self.w + x;
        if self.walked[start] & (1 << direction) != 0 {
            return None;
        }
        let mut arc = Arc {
            corners: vec![cell_u32(start)],
            beside: Vec::new(),
        };
        let (mut x, mut y, mut direction) = (x, y, direction);
        let mut beside = self.beside(x, y, direction)?;
        loop {
            self.walked[y * self.w + x] |= 1 << direction;
            let stride = self.stride(y);
            match direction {
                0 => y -= 1,
                1 => x = (x + stride) % self.w,
                2 => y += 1,
                _ => x = (x + self.w - stride) % self.w,
            }
            let back = (direction + 2) % 4;
            let corner = y * self.w + x;
            self.walked[corner] |= 1 << back;
            arc.corners.push(cell_u32(corner));
            arc.beside.push(beside);
            let mut onward = DIRECTIONS
                .into_iter()
                .filter(|&d| d != back)
                .filter_map(|d| self.beside(x, y, d).map(|cells| (d, cells)));
            let (Some(next), None) = (onward.next(), onward.next()) else {
                return Some(arc);
            };
            if corner == start {
                return Some(arc);
            }
            (direction, beside) = next;
        }
    }
}
