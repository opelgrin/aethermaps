//! D8 grid topology shared by river routing and erosion: wrapped neighbors, spherical step
//! distances, the Priority-Flood queue, and parallel tiled Priority-Flood.

pub(crate) mod tiled_flood;
pub(crate) mod tiles;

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

/// Spherical step distances (`m`) to each of the 8 D8 neighbors for one row.
pub(crate) fn d8_row_distances(dx_row: f64, dx_north: f64, dx_south: f64, dy_m: f64) -> [f64; 8] {
    let diag_n = dx_north.hypot(dy_m);
    let diag_s = dx_south.hypot(dy_m);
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
}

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
            d8_row_distances(dx_row, dx_n, dx_s, dy_m)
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

/// Cells along the open edges of a planar `w x h` grid, in index order.
pub(crate) fn open_edges(w: usize, h: usize) -> impl Iterator<Item = usize> {
    (0..h).flat_map(move |y| {
        let step = if y == 0 || y + 1 == h {
            1
        } else {
            (w - 1).max(1)
        };
        (0..w).step_by(step).map(move |x| y * w + x)
    })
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

/// Cell waiting in a [`FloodQueue`]: elevation in the high 32 bits, cell index in the low 32.
///
/// The elevation bits are mapped so that unsigned order equals [`f32::total_cmp`]. One integer
/// comparison then orders by elevation and breaks ties by index, which keeps results deterministic
/// and heap sifts cheap at `4096×2048`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct FloodEntry(u64);

impl FloodEntry {
    const SIGN_BIT: u32 = 1 << 31;

    #[inline]
    fn new(elev_m: f32, idx: u32) -> Self {
        let bits = elev_m.to_bits();
        // Larger magnitudes sort lower among negatives, so those flip every bit.
        let key = if bits & Self::SIGN_BIT == 0 {
            bits | Self::SIGN_BIT
        } else {
            !bits
        };
        Self(u64::from(key) << 32 | u64::from(idx))
    }

    #[inline]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "splits the two packed 32-bit halves"
    )]
    const fn unpack(self) -> (f32, u32) {
        let (key, idx) = ((self.0 >> 32) as u32, self.0 as u32);
        let bits = if key & Self::SIGN_BIT == 0 {
            !key
        } else {
            key ^ Self::SIGN_BIT
        };
        (f32::from_bits(bits), idx)
    }
}

/// 4-ary min-heap with deterministic pop order for totally ordered entries.
///
/// A 4-ary heap halves tree depth and improves cache locality over a binary heap when routing
/// millions of cells at `4096×2048`.
#[derive(Debug)]
pub(crate) struct QuadHeap<T>(Vec<T>);

impl<T> Default for QuadHeap<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T: Copy + Ord> QuadHeap<T> {
    #[inline]
    pub(crate) fn push(&mut self, entry: T) {
        let mut i = self.0.len();
        self.0.push(entry);
        while i > 0 {
            let parent = (i - 1) >> 2;
            let parent_val = self.0[parent];
            if entry >= parent_val {
                break;
            }
            self.0[i] = parent_val;
            i = parent;
        }
        self.0[i] = entry;
    }

    /// Removes and returns the lowest entry.
    #[inline]
    pub(crate) fn pop(&mut self) -> Option<T> {
        let top = *self.0.first()?;
        let last = self.0.pop()?;
        let len = self.0.len();
        if len > 0 {
            let mut i = 0;
            loop {
                let first = (i << 2) + 1;
                if first >= len {
                    break;
                }
                let end = (first + 4).min(len);
                let mut best = first;
                let mut best_val = self.0[first];
                for (offset, &v) in self.0[first + 1..end].iter().enumerate() {
                    if v < best_val {
                        best = first + 1 + offset;
                        best_val = v;
                    }
                }
                if last <= best_val {
                    break;
                }
                self.0[i] = best_val;
                i = best;
            }
            self.0[i] = last;
        }
        Some(top)
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Priority-Flood min-queue: pops the lowest cell first, and the lowest index among equals.
#[derive(Debug, Default)]
pub(crate) struct FloodQueue(QuadHeap<FloodEntry>);

impl FloodQueue {
    pub(crate) fn clear(&mut self) {
        self.0.0.clear();
    }

    /// Empties the queue and returns the indices that were left, in no particular order.
    pub(crate) fn drain_indices(&mut self) -> impl Iterator<Item = u32> + '_ {
        self.0.0.drain(..).map(|entry| entry.unpack().1)
    }

    #[inline]
    pub(crate) fn push(&mut self, elev_m: f32, idx: u32) {
        self.0.push(FloodEntry::new(elev_m, idx));
    }

    /// Removes and returns the lowest `(elev_m, idx)`.
    #[inline]
    pub(crate) fn pop(&mut self) -> Option<(f32, u32)> {
        self.0.pop().map(FloodEntry::unpack)
    }

    pub(crate) const fn is_empty(&self) -> bool {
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
