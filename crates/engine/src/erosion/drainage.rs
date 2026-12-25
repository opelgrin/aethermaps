//! Drainage routing shared by every fluvial solver: depression filling, D8 receivers, an
//! upstream-to-downstream order, and drainage area.

use rayon::prelude::*;

use crate::d8::{D8_OFFSETS, FloodQueue, d8_neighbor, precompute_row_d8_distances};
use crate::grid::{Grid, to_f32};
use crate::math::cell_u32;

use super::config::NO_RECEIVER;

/// Cells that rivers and landslides work on: the grid's own cells, merged along parallels near the
/// poles so that every cell is roughly square.
///
/// Meridians converge, so a raster cell near a pole is a full row tall but only a sliver wide.
/// Valleys are at least one cell wide, so slivers would each carve their own, and all of them would
/// point at the pole. Merging gives valleys the same smallest width everywhere.
pub(crate) struct SphericalD8Geometry {
    /// Raster size.
    pub(crate) w: usize,
    pub(crate) h: usize,
    /// Raster step distances (`m`) and cell areas (`m²`) per row.
    pub(crate) row_d8_dist: Vec<[f64; 8]>,
    pub(crate) row_area_m2: Vec<f64>,
    rows: Vec<CellRow>,
    row_of_cell: Vec<u16>,
}

/// Merged cells of one raster row.
#[derive(Debug, Clone, Copy)]
struct CellRow {
    /// Index of the first cell.
    start: usize,
    /// Number of cells around the parallel.
    count: usize,
    /// Raster cells per merged cell.
    merged: usize,
    /// Distances to the neighbours of a merged cell (`m`), where the rows beside it merge alike.
    dist_m: [f64; 8],
}

/// Fewest cells around the parallel next to a pole.
const MIN_CELLS_PER_ROW: usize = 4;
/// Largest width of a merged cell relative to its height. Widths double with every merge, so this
/// keeps every merged cell as close to square as possible (`1/√2..=√2`).
const WIDEST_MERGED_CELL: f64 = std::f64::consts::SQRT_2;

impl SphericalD8Geometry {
    pub(crate) fn from_grid(grid: &Grid<f32>) -> Self {
        let (w, h) = (grid.width(), grid.height());
        let row_d8_dist = precompute_row_d8_distances(grid);
        let mut start = 0;
        let rows: Vec<CellRow> = (0..h)
            .map(|y| {
                let mut merged = 1;
                while w.is_multiple_of(2 * merged)
                    && w / (2 * merged) >= MIN_CELLS_PER_ROW
                    && (2 * merged) as f64 * grid.dx_m(y) <= WIDEST_MERGED_CELL * grid.dy_m()
                {
                    merged *= 2;
                }
                let row = CellRow {
                    start,
                    count: w / merged,
                    merged,
                    dist_m: merged_distances(&row_d8_dist, y, merged),
                };
                start += row.count;
                row
            })
            .collect();
        let row_of_cell = rows
            .iter()
            .enumerate()
            .flat_map(|(y, row)| {
                std::iter::repeat_n(u16::try_from(y).unwrap_or(u16::MAX), row.count)
            })
            .collect();
        Self {
            w,
            h,
            row_d8_dist,
            row_area_m2: (0..h).map(|y| grid.cell_area_m2(y)).collect(),
            rows,
            row_of_cell,
        }
    }

    /// Height of every cell (`m`).
    pub(crate) fn dy_m(&self) -> f64 {
        self.row_d8_dist[0][0]
    }

    /// Number of merged cells.
    pub(crate) const fn cell_count(&self) -> usize {
        self.row_of_cell.len()
    }

    /// Area of merged cell `cell` (`m²`).
    #[inline]
    pub(crate) fn cell_area_m2(&self, cell: usize) -> f64 {
        let y = usize::from(self.row_of_cell[cell]);
        self.row_area_m2[y] * self.rows[y].merged as f64
    }

    /// Merged cell that contains raster cell `idx`, and how many raster cells it spans.
    #[inline]
    pub(crate) fn cell_at(&self, idx: usize) -> (usize, usize) {
        let row = &self.rows[idx / self.w];
        (row.start + idx % self.w / row.merged, row.merged)
    }

    /// Raster cell in the middle of merged cell `cell`.
    #[inline]
    pub(crate) fn raster_index(&self, cell: usize) -> usize {
        let y = usize::from(self.row_of_cell[cell]);
        let row = &self.rows[y];
        y * self.w + (cell - row.start) * row.merged + row.merged / 2
    }

    /// Averages a raster field over the merged cells.
    pub(crate) fn merge<T: Copy + Send + Sync + Into<f64>>(&self, raster: &[T]) -> Vec<f64> {
        self.row_of_cell
            .par_iter()
            .enumerate()
            .map(|(cell, &y)| {
                let y = usize::from(y);
                let row = &self.rows[y];
                let first = y * self.w + (cell - row.start) * row.merged;
                let sum: f64 = raster[first..first + row.merged]
                    .iter()
                    .map(|&v| v.into())
                    .sum();
                sum / row.merged as f64
            })
            .collect()
    }

    /// Value of a merged-cell field at raster cell `idx`, interpolated along the parallel. The
    /// total over every parallel is conserved.
    pub(crate) fn interpolate(&self, field: &[f64], idx: usize) -> f64 {
        let row = &self.rows[idx / self.w];
        let position = ((idx % self.w) as f64 + 0.5) / row.merged as f64 - 0.5;
        let left = position.floor();
        let t = position - left;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "cell positions are far below i64::MAX"
        )]
        let left = (left as isize)
            .rem_euclid(row.count.cast_signed())
            .cast_unsigned();
        let right = if left + 1 == row.count { 0 } else { left + 1 };
        field[row.start + left] * (1.0 - t) + field[row.start + right] * t
    }

    /// [`Self::interpolate`] at every raster cell.
    pub(crate) fn to_raster(&self, field: &[f64]) -> Vec<f64> {
        (0..self.w * self.h)
            .into_par_iter()
            .map(|idx| self.interpolate(field, idx))
            .collect()
    }

    /// Interpolates `after_m - before_m` from merged cells to every raster cell.
    pub(crate) fn delta_to_raster(&self, before_m: &[f64], after_m: &[f64]) -> Vec<f64> {
        let delta: Vec<f64> = after_m
            .iter()
            .zip(before_m)
            .map(|(after, before)| after - before)
            .collect();
        self.to_raster(&delta)
    }

    /// Calls `visit(neighbor, distance_m)` for every cell that touches `cell`, corners included.
    #[inline]
    pub(crate) fn for_each_neighbor(&self, cell: usize, mut visit: impl FnMut(usize, f64)) {
        let y = usize::from(self.row_of_cell[cell]);
        let row = &self.rows[y];
        let k = cell - row.start;
        let above = y.checked_sub(1).map(|n| &self.rows[n]);
        let below = self.rows.get(y + 1);
        if [above, below]
            .iter()
            .flatten()
            .all(|n| n.count == row.count)
        {
            for (dir, &dist_m) in row.dist_m.iter().enumerate() {
                let Some((nx, ny)) = d8_neighbor(k, y, dir, row.count, self.h) else {
                    continue;
                };
                visit(self.rows[ny].start + nx, dist_m);
            }
            return;
        }
        let east_m = row.dist_m[2];
        visit(
            row.start + if k + 1 == row.count { 0 } else { k + 1 },
            east_m,
        );
        visit(
            row.start + if k == 0 { row.count - 1 } else { k - 1 },
            east_m,
        );
        for (ny, other) in [(y.wrapping_sub(1), above), (y + 1, below)] {
            let Some(other) = other else { continue };
            // Cells of the other row whose edges touch this one, counted from its first cell.
            let west = k * other.count;
            let first =
                (west / row.count).cast_signed() - isize::from(west.is_multiple_of(row.count));
            let last = ((k + 1) * other.count / row.count).cast_signed();
            for j in first..=last {
                // Twice the distance between centers, in raster cells.
                let shift = (2 * j + 1) * other.merged.cast_signed()
                    - ((2 * k + 1) * row.merged).cast_signed();
                let n = j.rem_euclid(other.count.cast_signed()).cast_unsigned();
                visit(
                    other.start + n,
                    half_step_m(&self.row_d8_dist, y, ny, shift.unsigned_abs()),
                );
            }
        }
    }
}

/// Distances (`m`) from a cell of row `y` to its eight neighbours when `merged` raster cells form
/// one cell in all three rows.
fn merged_distances(row_d8_dist: &[[f64; 8]], y: usize, merged: usize) -> [f64; 8] {
    if merged == 1 {
        return row_d8_dist[y];
    }
    D8_OFFSETS.map(|(dx, dy)| {
        // Steps across a pole are never taken.
        let ny = y.saturating_add_signed(dy).min(row_d8_dist.len() - 1);
        half_step_m(row_d8_dist, y, ny, 2 * dx.unsigned_abs() * merged)
    })
}

/// Distance (`m`) between rows `y` and `ny` with centers `half_columns` half raster cells apart.
fn half_step_m(row_d8_dist: &[[f64; 8]], y: usize, ny: usize, half_columns: usize) -> f64 {
    let dx_m = f64::midpoint(row_d8_dist[y][2], row_d8_dist[ny][2]);
    let north_m = if y == ny { 0.0 } else { row_d8_dist[y][0] };
    (0.5 * half_columns as f64 * dx_m).hypot(north_m)
}

/// Rank of a cell that the flood has not reached yet.
const NOT_FLOODED: u32 = u32::MAX;

/// Drainage network of one surface; buffers are reused between iterations.
pub(crate) struct DrainageNetwork {
    /// Surface with depressions filled to their spill level (`m`).
    pub(crate) filled_elev: Vec<f32>,
    /// Order in which the flood reached each cell, zero where rivers end.
    flood_rank: Vec<u32>,
    /// Downstream neighbor of each cell, or [`NO_RECEIVER`].
    pub(crate) receiver: Vec<u32>,
    /// Distance to the receiver (`m`).
    pub(crate) receiver_dist_m: Vec<f32>,
    donor_count: Vec<u8>,
    /// Cells with a receiver, upstream before downstream.
    pub(crate) order: Vec<u32>,
    /// Rainfall-weighted upstream area including the cell itself (`m²`).
    pub(crate) drainage_m2: Vec<f32>,
}

impl DrainageNetwork {
    pub(crate) fn new(n: usize) -> Self {
        Self {
            filled_elev: vec![0.0; n],
            flood_rank: vec![NOT_FLOODED; n],
            receiver: vec![NO_RECEIVER; n],
            receiver_dist_m: vec![1.0; n],
            donor_count: vec![0; n],
            order: Vec::with_capacity(n),
            drainage_m2: vec![0.0; n],
        }
    }

    /// Routes water over `eff_m`. Cells below `0.0` are the sea that all rivers end in; without any,
    /// everything drains to the lowest cell.
    pub(crate) fn route(
        &mut self,
        eff_m: &[f32],
        geom: &SphericalD8Geometry,
        rain_weights: &[f32],
    ) {
        priority_flood_order(eff_m, geom, self);
        assign_d8_receivers(geom, self);
        build_topological_order(self);
        accumulate_drainage_area(geom, rain_weights, self);
    }
}

/// Seeds the Barnes (2014) Priority-Flood heap from coastal ocean cells (or the global minimum).
fn seed_priority_flood(
    eff_m: &[f32],
    geom: &SphericalD8Geometry,
    flow: &mut DrainageNetwork,
) -> FloodQueue {
    let mut heap = FloodQueue::default();
    let mut has_ocean = false;
    let mut lowest = (0_usize, f32::INFINITY);

    for (idx, &elev) in eff_m.iter().enumerate() {
        if elev < lowest.1 {
            lowest = (idx, elev);
        }
        if elev < 0.0 {
            has_ocean = true;
            flow.flood_rank[idx] = 0;
            let mut touches_land = false;
            geom.for_each_neighbor(idx, |n, _| touches_land |= eff_m[n] >= 0.0);
            if touches_land {
                heap.push(0.0, cell_u32(idx));
            }
        }
    }

    if !has_ocean {
        flow.flood_rank[lowest.0] = 0;
        heap.push(lowest.1, cell_u32(lowest.0));
    }

    heap
}

/// Barnes (2014) Priority-Flood pass filling depressions and assigning strict monotone `flood_rank`.
fn priority_flood_order(eff_m: &[f32], geom: &SphericalD8Geometry, flow: &mut DrainageNetwork) {
    flow.filled_elev.copy_from_slice(eff_m);
    flow.flood_rank.fill(NOT_FLOODED);

    let mut heap = seed_priority_flood(eff_m, geom, flow);
    let mut rank_counter = 1_u32;

    while let Some((u_fill, u_idx)) = heap.pop() {
        geom.for_each_neighbor(u_idx as usize, |v, _| {
            if flow.flood_rank[v] != NOT_FLOODED {
                return;
            }
            let fill_v = eff_m[v].max(u_fill);
            flow.filled_elev[v] = fill_v;
            flow.flood_rank[v] = rank_counter;
            rank_counter += 1;
            heap.push(fill_v, cell_u32(v));
        });
    }
}

/// Selects each active cell's steepest-descent D8 receiver on `(filled_elev, flood_rank)`.
fn assign_d8_receivers(geom: &SphericalD8Geometry, flow: &mut DrainageNetwork) {
    let filled = &flow.filled_elev;
    let rank = &flow.flood_rank;

    flow.receiver
        .par_iter_mut()
        .zip(flow.receiver_dist_m.par_iter_mut())
        .enumerate()
        .for_each(|(idx, (receiver, receiver_dist_m))| {
            *receiver = NO_RECEIVER;
            *receiver_dist_m = 1.0;
            if rank[idx] == 0 {
                return;
            }
            let f_self = filled[idx];
            let r_self = rank[idx];
            let mut best = (NO_RECEIVER, -1.0_f64, u32::MAX, f64::INFINITY);
            geom.for_each_neighbor(idx, |n_idx, dist_m| {
                let (f_n, r_n) = (filled[n_idx], rank[n_idx]);
                if f_n < f_self {
                    let slope = f64::from(f_self - f_n) / dist_m;
                    if slope > best.1 + 1.0e-12 {
                        best = (cell_u32(n_idx), slope, r_n, dist_m);
                    }
                } else if f_n.to_bits() == f_self.to_bits()
                    && r_n < r_self
                    && best.1 <= 0.0
                    && (r_n < best.2 || (r_n == best.2 && dist_m < best.3))
                {
                    best = (cell_u32(n_idx), 0.0, r_n, dist_m);
                }
            });
            if best.0 != NO_RECEIVER {
                *receiver = best.0;
                *receiver_dist_m = to_f32(best.3.max(1.0));
            }
        });
}

/// Builds an `O(N)` Kahn topological ordering (`flow.order`, upstream → downstream).
fn build_topological_order(flow: &mut DrainageNetwork) {
    flow.donor_count.fill(0);
    for &receiver in &flow.receiver {
        if receiver != NO_RECEIVER {
            let donors = &mut flow.donor_count[receiver as usize];
            *donors = donors.saturating_add(1);
        }
    }

    flow.order.clear();
    for (idx, &receiver) in flow.receiver.iter().enumerate() {
        if receiver != NO_RECEIVER && flow.donor_count[idx] == 0 {
            flow.order.push(cell_u32(idx));
        }
    }

    let mut head = 0_usize;
    while head < flow.order.len() {
        let receiver = flow.receiver[flow.order[head] as usize];
        head += 1;
        let r = receiver as usize;
        if flow.receiver[r] == NO_RECEIVER {
            continue;
        }
        flow.donor_count[r] = flow.donor_count[r].saturating_sub(1);
        if flow.donor_count[r] == 0 {
            flow.order.push(receiver);
        }
    }
}

/// Accumulates rainfall-weighted spherical drainage area (`m²`) upstream → downstream.
fn accumulate_drainage_area(
    geom: &SphericalD8Geometry,
    rain_weights: &[f32],
    flow: &mut DrainageNetwork,
) {
    for (idx, drainage_m2) in flow.drainage_m2.iter_mut().enumerate() {
        *drainage_m2 = if flow.receiver[idx] == NO_RECEIVER {
            0.0
        } else {
            to_f32(geom.cell_area_m2(idx) * f64::from(rain_weights[idx]))
        };
    }
    for &u_u32 in &flow.order {
        let u = u_u32 as usize;
        let receiver = flow.receiver[u] as usize;
        flow.drainage_m2[receiver] += flow.drainage_m2[u];
    }
}
