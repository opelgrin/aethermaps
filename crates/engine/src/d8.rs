//! D8 grid topology shared by river routing and erosion: wrapped neighbors, spherical step
//! distances, and the Priority-Flood queue.

use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;

use crate::grid::Grid;

/// 8-connected D8 neighbor offsets `(dx, dy)` in clockwise order starting from North.
///
/// Remember universal grid orientation: `y = 0` is North (`+90°`), `y = height - 1` is South.
pub const D8_OFFSETS: [(isize, isize); 8] = [
    (0, -1),  // 0: N
    (1, -1),  // 1: NE
    (1, 0),   // 2: E
    (1, 1),   // 3: SE
    (0, 1),   // 4: S
    (-1, 1),  // 5: SW
    (-1, 0),  // 6: W
    (-1, -1), // 7: NW
];

/// Precomputed spherical step distances (`m`) to each of the 8 D8 neighbors, per row.
pub(crate) fn precompute_row_d8_distances<T>(grid: &Grid<T>) -> Vec<[f64; 8]> {
    let h = grid.height();
    let dy_m = grid.dy_m();
    (0..h)
        .map(|y| {
            let dx_row = grid.dx_m(y).max(1.0);
            let dx_n = if y > 0 {
                f64::midpoint(dx_row, grid.dx_m(y - 1).max(1.0))
            } else {
                dx_row
            };
            let dx_s = if y + 1 < h {
                f64::midpoint(dx_row, grid.dx_m(y + 1).max(1.0))
            } else {
                dx_row
            };
            let diag_n = dx_n.hypot(dy_m);
            let diag_s = dx_s.hypot(dy_m);
            [
                dy_m,   // 0: N
                diag_n, // 1: NE
                dx_row, // 2: E
                diag_s, // 3: SE
                dy_m,   // 4: S
                diag_s, // 5: SW
                dx_row, // 6: W
                diag_n, // 7: NW
            ]
        })
        .collect()
}

/// Resolves wrapped D8 neighbor `(nx, ny)` for `(x, y)` and direction `dir in 0..8`.
#[inline]
pub(crate) const fn d8_neighbor(
    x: usize,
    y: usize,
    dir: usize,
    w: usize,
    h: usize,
) -> Option<(usize, usize)> {
    let (dx, dy) = D8_OFFSETS[dir];
    let ny_i = y.cast_signed() + dy;
    if ny_i < 0 || ny_i >= h.cast_signed() {
        return None;
    }
    let ny = ny_i.cast_unsigned();
    let nx = match dx {
        ..0 => {
            if x == 0 {
                w - 1
            } else {
                x - 1
            }
        }
        1.. => {
            if x + 1 == w {
                0
            } else {
                x + 1
            }
        }
        0 => x,
    };
    Some((nx, ny))
}

/// Wrapped D8 neighbors `(dir, neighbor_idx)` of flat row-major cell `(x, y)`, in direction order.
#[inline]
pub(crate) fn d8_neighbor_indices_xy(
    x: usize,
    y: usize,
    w: usize,
    h: usize,
) -> impl Iterator<Item = (usize, usize)> {
    (0..8).filter_map(move |dir| d8_neighbor(x, y, dir, w, h).map(|(nx, ny)| (dir, ny * w + nx)))
}

/// Wrapped D8 neighbors `(dir, neighbor_idx)` of flat row-major cell `idx`, in direction order.
#[inline]
pub(crate) fn d8_neighbor_indices(
    idx: usize,
    w: usize,
    h: usize,
) -> impl Iterator<Item = (usize, usize)> {
    d8_neighbor_indices_xy(idx % w, idx / w, w, h)
}

/// Narrows a D8 direction index (`0..8`) to its `u8` flow-direction code.
#[inline]
pub(crate) const fn d8_dir_code(dir: usize) -> u8 {
    debug_assert!(dir < 8);
    #[expect(clippy::cast_possible_truncation, reason = "D8 direction is in 0..8")]
    let code = dir as u8;
    code
}

/// Cell waiting in a [`FloodQueue`], ordered by ascending elevation, then cell index for exact
/// determinism across ties.
#[derive(Debug, Clone, Copy)]
struct FloodEntry {
    elev_m: f32,
    idx: u32,
}

impl PartialEq for FloodEntry {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for FloodEntry {}

impl PartialOrd for FloodEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for FloodEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.elev_m
            .total_cmp(&other.elev_m)
            .then_with(|| self.idx.cmp(&other.idx))
    }
}

/// Priority-Flood min-queue: pops the lowest cell first, and the lowest index among equals.
#[derive(Debug, Default)]
pub(crate) struct FloodQueue(BinaryHeap<Reverse<FloodEntry>>);

impl FloodQueue {
    pub(crate) fn push(&mut self, elev_m: f32, idx: u32) {
        self.0.push(Reverse(FloodEntry { elev_m, idx }));
    }

    /// Removes and returns the lowest `(elev_m, idx)`.
    pub(crate) fn pop(&mut self) -> Option<(f32, u32)> {
        self.0
            .pop()
            .map(|Reverse(FloodEntry { elev_m, idx })| (elev_m, idx))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flood_queue_pops_by_elevation_then_index() {
        let elevations_m = [
            f32::NEG_INFINITY,
            -8_000.5,
            -1.0,
            -f32::MIN_POSITIVE,
            -0.0,
            0.0,
            f32::MIN_POSITIVE,
            1.0,
            8_848.0,
            f32::INFINITY,
        ];
        let mut expected = Vec::new();
        for elev_m in elevations_m {
            for idx in [0, 7, u32::MAX] {
                expected.push((elev_m.to_bits(), idx));
            }
        }

        let mut queue = FloodQueue::default();
        for &(bits, idx) in expected.iter().rev() {
            queue.push(f32::from_bits(bits), idx);
        }
        let popped: Vec<_> = std::iter::from_fn(|| queue.pop())
            .map(|(elev_m, idx)| (elev_m.to_bits(), idx))
            .collect();
        assert_eq!(popped, expected);
        assert!(queue.is_empty());
    }
}
