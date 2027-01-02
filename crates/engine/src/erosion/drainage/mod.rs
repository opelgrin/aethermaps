//! Drainage routing shared by every fluvial solver: depression filling, D8 receivers, an
//! upstream-to-downstream order, and drainage area.

#[cfg(test)]
mod tests;
mod waves;

use std::collections::VecDeque;
use std::ops::Range;

use rayon::prelude::*;

use crate::d8::tiled_flood::{self, NOT_FLOODED, TiledTopology};
use crate::d8::{
    D8_OFFSETS, FloodQueue, d8_neighbor, d8_row_distances, precompute_row_d8_distances,
};
use crate::grid::{Grid, to_f32};
use crate::math::cell_u32;

use super::config::NO_RECEIVER;
use waves::{BasinWaves, DonorGraph};

/// Cells that rivers and landslides work on, on the whole globe or on a flat local map.
///
/// On the globe these are the grid's own cells, merged along parallels near the poles so that every
/// cell is roughly square.
///
/// Meridians converge, so a raster cell near a pole is a full row tall but only a sliver wide.
/// Valleys are at least one cell wide, so slivers would each carve their own, and all of them would
/// point at the pole. Merging gives valleys the same smallest width everywhere.
///
/// A local map has square cells of one size and open edges: rivers leave through any of them.
pub(crate) struct D8Geometry {
    /// Raster size.
    pub(crate) w: usize,
    pub(crate) h: usize,
    /// Whether rows continue from their last cell to their first, as they do around the globe.
    pub(crate) wraps: bool,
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
    /// Area of one merged cell in this row (`m²`).
    merged_area_m2: f64,
    /// Distances to the neighbours of a merged cell (`m`), where the rows beside it merge alike.
    dist_m: [f64; 8],
    /// Reciprocal distances (`1/m`) matching `dist_m`.
    inv_dist_m: [f64; 8],
    /// `true` for interior rows (`0 < y < h - 1`) whose north and south neighbors have the same
    /// cell count, enabling the branchless 8-neighbor fast path.
    uniform_interior: bool,
}

/// Fewest cells around the parallel next to a pole.
const MIN_CELLS_PER_ROW: usize = 4;
/// Minimum cell count before dispatching Rayon parallel workers on simple per-cell passes.
const PAR_MIN_CELLS: usize = 16_384;
/// Largest width of a merged cell relative to its height. Widths double with every merge, so this
/// keeps every merged cell as close to square as possible (`1/√2..=√2`).
const WIDEST_MERGED_CELL: f64 = std::f64::consts::SQRT_2;

impl D8Geometry {
    pub(crate) fn from_grid(grid: &Grid<f32>) -> Self {
        let (w, h) = (grid.width(), grid.height());
        let row_d8_dist = precompute_row_d8_distances(grid);
        let row_area_m2: Vec<f64> = (0..h).map(|y| grid.cell_area_m2(y)).collect();
        let mut start = 0;
        let mut rows: Vec<CellRow> = (0..h)
            .map(|y| {
                let mut merged = 1;
                while w.is_multiple_of(2 * merged)
                    && w / (2 * merged) >= MIN_CELLS_PER_ROW
                    && (2 * merged) as f64 * grid.dx_m(y) <= WIDEST_MERGED_CELL * grid.dy_m()
                {
                    merged *= 2;
                }
                let dist_m = merged_distances(&row_d8_dist, y, merged);
                let row = CellRow {
                    start,
                    count: w / merged,
                    merged,
                    merged_area_m2: row_area_m2[y] * merged as f64,
                    dist_m,
                    inv_dist_m: dist_m.map(|d| 1.0 / d),
                    uniform_interior: false,
                };
                start += row.count;
                row
            })
            .collect();
        for y in 1..h.saturating_sub(1) {
            let count = rows[y].count;
            rows[y].uniform_interior = rows[y - 1].count == count && rows[y + 1].count == count;
        }
        Self {
            w,
            h,
            wraps: true,
            row_d8_dist,
            row_area_m2,
            row_of_cell: rows_of_cells(&rows),
            rows,
        }
    }

    /// Flat map of `w x h` square cells of `cell_m` with open edges.
    pub(crate) fn planar(w: usize, h: usize, cell_m: f64) -> Self {
        let dist_m = d8_row_distances(cell_m, cell_m, cell_m, cell_m);
        let area_m2 = cell_m * cell_m;
        let rows: Vec<CellRow> = (0..h)
            .map(|y| CellRow {
                start: y * w,
                count: w,
                merged: 1,
                merged_area_m2: area_m2,
                dist_m,
                inv_dist_m: dist_m.map(|d| 1.0 / d),
                uniform_interior: y > 0 && y + 1 < h,
            })
            .collect();
        Self {
            w,
            h,
            wraps: false,
            row_d8_dist: vec![dist_m; h],
            row_area_m2: vec![area_m2; h],
            // Planar grids have uniform rows (`y = cell / w`), so omit the `2 B/cell` table.
            row_of_cell: Vec::new(),
            rows,
        }
    }

    /// Topology descriptor for the parallel tiled Priority-Flood solver.
    pub(crate) fn tiled_topology(&self) -> TiledTopology {
        if self.wraps {
            TiledTopology::spherical_banded(self.rows.iter().map(|r| (r.start, r.count)))
        } else {
            TiledTopology::planar(self.w, self.h)
        }
    }

    /// Cells along the open edges of a flat map; none on the globe.
    pub(crate) fn open_edges(&self) -> impl Iterator<Item = usize> {
        let (w, h) = (self.w, self.h);
        let rows = if self.wraps { 0..0 } else { 0..h };
        rows.flat_map(move |y| {
            let step = if y == 0 || y + 1 == h {
                1
            } else {
                (w - 1).max(1)
            };
            (0..w).step_by(step).map(move |x| y * w + x)
        })
    }

    /// Whether every neighbor of cell `k` of `row` is found by plain index offsets.
    #[inline]
    const fn has_plain_neighbors(&self, row: &CellRow, k: usize) -> bool {
        row.uniform_interior && (self.wraps || (k > 0 && k + 1 < row.count))
    }

    /// Height of every cell (`m`).
    pub(crate) fn dy_m(&self) -> f64 {
        self.row_d8_dist[0][0]
    }

    /// Number of merged cells.
    pub(crate) const fn cell_count(&self) -> usize {
        if self.wraps {
            self.row_of_cell.len()
        } else {
            self.w * self.h
        }
    }

    /// Area of merged cell `cell` (`m²`).
    #[inline]
    pub(crate) fn cell_area_m2(&self, cell: usize) -> f64 {
        if self.wraps {
            self.rows[usize::from(self.row_of_cell[cell])].merged_area_m2
        } else {
            self.row_area_m2[0]
        }
    }

    /// Merged cell that contains raster cell `idx`, and how many raster cells it spans.
    #[inline]
    pub(crate) fn cell_at(&self, idx: usize) -> (usize, usize) {
        if self.wraps {
            let row = &self.rows[idx / self.w];
            (row.start + idx % self.w / row.merged, row.merged)
        } else {
            (idx, 1)
        }
    }

    /// Raster row of merged cell `cell`.
    #[inline]
    pub(crate) fn row_of(&self, cell: usize) -> usize {
        if self.wraps {
            usize::from(self.row_of_cell[cell])
        } else {
            cell / self.w
        }
    }

    /// Index of the first merged cell of row `y`, and the number of merged cells in the row.
    #[inline]
    pub(crate) fn row_span(&self, y: usize) -> (usize, usize) {
        (self.rows[y].start, self.rows[y].count)
    }

    /// Raster cells that merged cell `cell` spans.
    #[inline]
    pub(crate) fn raster_span(&self, cell: usize) -> Range<usize> {
        let y = self.row_of(cell);
        let row = &self.rows[y];
        let first = y * self.w + (cell - row.start) * row.merged;
        first..first + row.merged
    }

    /// Raster cell in the middle of merged cell `cell`.
    #[inline]
    pub(crate) fn raster_index(&self, cell: usize) -> usize {
        if !self.wraps {
            return cell;
        }
        let y = usize::from(self.row_of_cell[cell]);
        let row = &self.rows[y];
        y * self.w + (cell - row.start) * row.merged + row.merged / 2
    }

    /// Averages a raster field over the merged cells into `out` (reusing its allocation).
    pub(crate) fn merge_into<T: Copy + Send + Sync + Into<f64>>(
        &self,
        raster: &[T],
        out: &mut Vec<f64>,
    ) {
        if !self.wraps {
            out.resize(self.w * self.h, 0.0);
            out.par_iter_mut()
                .zip(raster)
                .with_min_len(PAR_MIN_CELLS)
                .for_each(|(slot, &v)| *slot = v.into());
            return;
        }
        out.resize(self.row_of_cell.len(), 0.0);
        out.par_iter_mut()
            .zip(&self.row_of_cell)
            .with_min_len(PAR_MIN_CELLS)
            .enumerate()
            .for_each(|(cell, (slot, &y))| {
                let y = usize::from(y);
                let row = &self.rows[y];
                let first = y * self.w + (cell - row.start) * row.merged;
                let sum: f64 = raster[first..first + row.merged]
                    .iter()
                    .map(|&v| v.into())
                    .sum();
                *slot = sum / row.merged as f64;
            });
    }

    /// Averages a `f32` raster field over the merged cells directly into `out`.
    pub(crate) fn merge_into_f32(&self, raster: &[f32], out: &mut Vec<f32>) {
        if !self.wraps {
            out.resize(self.w * self.h, 0.0);
            out.copy_from_slice(raster);
            return;
        }
        out.resize(self.row_of_cell.len(), 0.0);
        out.par_iter_mut()
            .zip(&self.row_of_cell)
            .with_min_len(PAR_MIN_CELLS)
            .enumerate()
            .for_each(|(cell, (slot, &y))| {
                let y = usize::from(y);
                let row = &self.rows[y];
                let first = y * self.w + (cell - row.start) * row.merged;
                let sum: f64 = raster[first..first + row.merged]
                    .iter()
                    .map(|&v| f64::from(v))
                    .sum();
                *slot = to_f32(sum / row.merged as f64);
            });
    }

    /// Averages a raster field over the merged cells.
    pub(crate) fn merge<T: Copy + Send + Sync + Into<f64>>(&self, raster: &[T]) -> Vec<f64> {
        let mut out = Vec::new();
        self.merge_into(raster, &mut out);
        out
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

    /// Calls `visit(neighbor, inv_distance_m)` for every cell touching `cell`, avoiding divisions
    /// in hot callers that only need `1.0 / distance_m`.
    #[inline]
    pub(crate) fn for_each_neighbor_inv(&self, cell: usize, mut visit: impl FnMut(usize, f64)) {
        if !self.wraps {
            let w = self.w;
            let y = cell / w;
            let x = cell - y * w;
            if y > 0 && y + 1 < self.h && x > 0 && x + 1 < w {
                let inv = self.rows[0].inv_dist_m;
                visit(cell - w, inv[0]);
                visit(cell - w + 1, inv[1]);
                visit(cell + 1, inv[2]);
                visit(cell + w + 1, inv[3]);
                visit(cell + w, inv[4]);
                visit(cell + w - 1, inv[5]);
                visit(cell - 1, inv[6]);
                visit(cell - w - 1, inv[7]);
                return;
            }
            self.for_each_neighbor(cell, |n, dist_m| visit(n, 1.0 / dist_m));
            return;
        }
        let y = usize::from(self.row_of_cell[cell]);
        let row = &self.rows[y];
        let k = cell - row.start;
        if self.has_plain_neighbors(row, k) {
            let count = row.count;
            let kw = if k == 0 { count - 1 } else { k - 1 };
            let ke = if k + 1 == count { 0 } else { k + 1 };
            let n_start = self.rows[y - 1].start;
            let s_start = self.rows[y + 1].start;
            let inv = row.inv_dist_m;
            visit(n_start + k, inv[0]);
            visit(n_start + ke, inv[1]);
            visit(row.start + ke, inv[2]);
            visit(s_start + ke, inv[3]);
            visit(s_start + k, inv[4]);
            visit(s_start + kw, inv[5]);
            visit(row.start + kw, inv[6]);
            visit(n_start + kw, inv[7]);
            return;
        }
        self.for_each_neighbor(cell, |n, dist_m| visit(n, 1.0 / dist_m));
    }

    /// Calls `visit(neighbor, distance_m)` for every cell that touches `cell`, corners included.
    #[inline]
    pub(crate) fn for_each_neighbor(&self, cell: usize, mut visit: impl FnMut(usize, f64)) {
        let y = self.row_of(cell);
        if !self.wraps {
            let w = self.w;
            let x = cell - y * w;
            if y > 0 && y + 1 < self.h && x > 0 && x + 1 < w {
                let d = self.rows[0].dist_m;
                visit(cell - w, d[0]);
                visit(cell - w + 1, d[1]);
                visit(cell + 1, d[2]);
                visit(cell + w + 1, d[3]);
                visit(cell + w, d[4]);
                visit(cell + w - 1, d[5]);
                visit(cell - 1, d[6]);
                visit(cell - w - 1, d[7]);
                return;
            }
        }
        let row = &self.rows[y];
        let k = cell - row.start;
        if self.has_plain_neighbors(row, k) {
            let count = row.count;
            let kw = if k == 0 { count - 1 } else { k - 1 };
            let ke = if k + 1 == count { 0 } else { k + 1 };
            let n_start = self.rows[y - 1].start;
            let s_start = self.rows[y + 1].start;
            let d = row.dist_m;
            visit(n_start + k, d[0]);
            visit(n_start + ke, d[1]);
            visit(row.start + ke, d[2]);
            visit(s_start + ke, d[3]);
            visit(s_start + k, d[4]);
            visit(s_start + kw, d[5]);
            visit(row.start + kw, d[6]);
            visit(n_start + kw, d[7]);
            return;
        }
        let above = y.checked_sub(1).map(|n| &self.rows[n]);
        let below = self.rows.get(y + 1);
        if [above, below]
            .iter()
            .flatten()
            .all(|n| n.count == row.count)
        {
            for (dir, &dist_m) in row.dist_m.iter().enumerate() {
                let beyond_edge = match D8_OFFSETS[dir].0 {
                    ..0 => k == 0,
                    0 => false,
                    1.. => k + 1 == row.count,
                };
                if beyond_edge && !self.wraps {
                    continue;
                }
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

/// Row of every cell.
fn rows_of_cells(rows: &[CellRow]) -> Vec<u16> {
    rows.iter()
        .enumerate()
        .flat_map(|(y, row)| std::iter::repeat_n(u16::try_from(y).unwrap_or(u16::MAX), row.count))
        .collect()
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
    /// Parallel donor adjacency (planar `u8` bitmask or spherical CSR).
    donors: DonorGraph,
    /// Wavefront chunk decomposition backing [`Self::order`].
    waves: BasinWaves,
    /// Cells with a receiver, upstream before downstream.
    pub(crate) order: Vec<u32>,
    /// Rainfall-weighted upstream area including the cell itself (`m²`).
    pub(crate) drainage_m2: Vec<f32>,
    /// Cells on land where rivers end, such as lakes without an outlet.
    pub(crate) sinks: Vec<u32>,
    /// Reusable Priority-Flood open queue.
    heap: FloodQueue,
    /// Reusable Barnes (2014) FIFO pit queue for depression/flat cells.
    pit: VecDeque<(f32, u32)>,
    /// Compact `1 bit / cell` visited mask used by the planar Priority-Flood fast path.
    visited_bits: Vec<u64>,
}

impl DrainageNetwork {
    pub(crate) fn new(n: usize) -> Self {
        Self {
            filled_elev: vec![0.0; n],
            flood_rank: vec![NOT_FLOODED; n],
            receiver: vec![NO_RECEIVER; n],
            receiver_dist_m: vec![1.0; n],
            donors: DonorGraph::default(),
            waves: BasinWaves::default(),
            order: Vec::with_capacity(n),
            drainage_m2: vec![0.0; n],
            sinks: Vec::new(),
            heap: FloodQueue::default(),
            pit: VecDeque::new(),
            visited_bits: vec![0; n.div_ceil(64)],
        }
    }

    /// Routes water over `eff_m`. Rivers end in the sea (cells below `0.0`), in [`Self::sinks`], and at
    /// the open edges of a flat map. Without any of these, everything drains to the lowest cell.
    pub(crate) fn route(&mut self, eff_m: &[f32], geom: &D8Geometry, rain_weights: &[f32]) {
        self.find_ways(eff_m, geom);
        waves::accumulate_drainage_area_parallel(geom, rain_weights, self);
    }

    /// [`Self::route`] for callers that add up water themselves: leaves [`Self::drainage_m2`] alone.
    pub(crate) fn find_ways(&mut self, eff_m: &[f32], geom: &D8Geometry) {
        priority_flood_order(eff_m, geom, self);
        assign_d8_receivers(geom, self);
        waves::build_topological_waves(geom, self);
    }

    /// Number of donors draining directly into `cell`.
    #[inline]
    pub(crate) fn donor_count(&self, cell: usize) -> u8 {
        self.donors.donor_count(cell)
    }

    /// Visits every donor draining into `cell` in deterministic direction order.
    #[inline]
    pub(crate) fn for_each_donor(&self, cell: usize, visit: impl FnMut(usize)) {
        self.donors.for_each_donor(cell, visit);
    }

    /// Runs `f(chunk)` in parallel over waves from downstream (outlets) to upstream (headwaters).
    /// Within each `chunk`, iterate `.iter().rev()` to visit parents before children.
    pub(crate) fn for_each_wave_downstream(&self, f: impl Fn(&[u32]) + Sync) {
        self.waves.for_each_wave_downstream(&self.order, f);
    }

    /// Runs `f(chunk)` in parallel over waves from upstream (headwaters) to downstream (outlets).
    /// Within each `chunk`, iterate `.iter()` to visit children before parents.
    pub(crate) fn for_each_wave_upstream(&self, f: impl Fn(&[u32]) + Sync) {
        self.waves.for_each_wave_upstream(&self.order, f);
    }

    /// Outlet cells (`receiver == NO_RECEIVER`) that receive inflow from at least one donor.
    #[inline]
    pub(crate) fn outlet_roots(&self) -> &[u32] {
        self.waves.outlet_roots()
    }

    /// Cell that `cell` drains into; `None` where rivers end.
    pub(crate) fn downstream(&self, cell: usize) -> Option<usize> {
        let next = self.receiver[cell];
        (next != NO_RECEIVER).then_some(next as usize)
    }
}

/// Seeds the Barnes (2014) Priority-Flood heap from coastal ocean cells, sinks, and open edges (or
/// the global minimum).
fn seed_priority_flood(eff_m: &[f32], geom: &D8Geometry, flow: &mut DrainageNetwork) {
    flow.heap.clear();
    flow.pit.clear();

    // Mark ocean cells (`rank = 0`) and collect coastal seeds (serial on tiny coarse grids).
    let (seeds, has_ocean, lowest) = if eff_m.len() < PAR_MIN_CELLS {
        let mut local_seeds = Vec::new();
        let mut local_ocean = false;
        let mut local_lowest = (0_usize, f32::INFINITY);
        for (idx, rank) in flow.flood_rank.iter_mut().enumerate() {
            let elev = eff_m[idx];
            if elev < local_lowest.1 {
                local_lowest = (idx, elev);
            }
            if elev < 0.0 {
                local_ocean = true;
                *rank = 0;
                let mut touches_land = false;
                geom.for_each_neighbor(idx, |n, _| touches_land |= eff_m[n] >= 0.0);
                if touches_land {
                    local_seeds.push(cell_u32(idx));
                }
            } else {
                *rank = NOT_FLOODED;
            }
        }
        (local_seeds, local_ocean, local_lowest)
    } else {
        flow.flood_rank
            .par_chunks_mut(4096)
            .enumerate()
            .map(|(chunk_idx, ranks)| {
                let base = chunk_idx * 4096;
                let mut local_seeds = Vec::new();
                let mut local_ocean = false;
                let mut local_lowest = (0_usize, f32::INFINITY);
                for (offset, rank) in ranks.iter_mut().enumerate() {
                    let idx = base + offset;
                    let elev = eff_m[idx];
                    if elev < local_lowest.1 {
                        local_lowest = (idx, elev);
                    }
                    if elev < 0.0 {
                        local_ocean = true;
                        *rank = 0;
                        let mut touches_land = false;
                        geom.for_each_neighbor(idx, |n, _| touches_land |= eff_m[n] >= 0.0);
                        if touches_land {
                            local_seeds.push(cell_u32(idx));
                        }
                    } else {
                        *rank = NOT_FLOODED;
                    }
                }
                (local_seeds, local_ocean, local_lowest)
            })
            .reduce(
                || (Vec::new(), false, (0_usize, f32::INFINITY)),
                |(mut sa, oa, la), (sb, ob, lb)| {
                    sa.extend(sb);
                    let lowest = match la.1.total_cmp(&lb.1) {
                        std::cmp::Ordering::Less => la,
                        std::cmp::Ordering::Greater => lb,
                        std::cmp::Ordering::Equal => {
                            if la.0 <= lb.0 {
                                la
                            } else {
                                lb
                            }
                        }
                    };
                    (sa, oa || ob, lowest)
                },
            )
    };

    for idx in seeds {
        flow.heap.push(0.0, idx);
    }
    let mut has_outlet = has_ocean;
    let sinks = flow.sinks.iter().map(|&i| i as usize);
    for idx in geom.open_edges().chain(sinks) {
        has_outlet = true;
        if flow.flood_rank[idx] != 0 {
            flow.flood_rank[idx] = 0;
            flow.heap.push(eff_m[idx], cell_u32(idx));
        }
    }
    if !has_outlet {
        flow.flood_rank[lowest.0] = 0;
        flow.heap.push(lowest.1, cell_u32(lowest.0));
    }
}

/// Barnes (2014/2016) Priority-Flood pass filling depressions and assigning strict monotone
/// `flood_rank` for acyclic flat D8 routing. Uses the parallel tiled solver for large planar and
/// spherical grids.
fn priority_flood_order(eff_m: &[f32], geom: &D8Geometry, flow: &mut DrainageNetwork) {
    if eff_m.len() >= tiled_flood::TILED_MIN_CELLS && geom.h >= tiled_flood::TILED_MIN_ROWS {
        let topo = geom.tiled_topology();
        tiled_flood::priority_flood_tiled(
            eff_m,
            &topo,
            &flow.sinks,
            tiled_flood::default_tile_side(eff_m.len()),
            &mut flow.visited_bits,
            &mut flow.filled_elev,
            &mut flow.flood_rank,
        );
        return;
    }
    priority_flood_serial(eff_m, geom, flow);
}

/// Serial Barnes (2014) Priority-Flood (spherical grids and small planar grids).
fn priority_flood_serial(eff_m: &[f32], geom: &D8Geometry, flow: &mut DrainageNetwork) {
    flow.filled_elev.copy_from_slice(eff_m);
    seed_priority_flood(eff_m, geom, flow);
    if !geom.wraps {
        priority_flood_planar(eff_m, geom, flow);
        return;
    }
    let mut rank_counter = 1_u32;

    while let Some((u_fill, u_idx)) = flow.pit.pop_front().or_else(|| flow.heap.pop()) {
        geom.for_each_neighbor(u_idx as usize, |v, _| {
            if flow.flood_rank[v] != NOT_FLOODED {
                return;
            }
            let e_v = eff_m[v];
            flow.flood_rank[v] = rank_counter;
            rank_counter += 1;
            if e_v <= u_fill {
                flow.filled_elev[v] = u_fill;
                flow.pit.push_back((u_fill, cell_u32(v)));
            } else {
                flow.filled_elev[v] = e_v;
                flow.heap.push(e_v, cell_u32(v));
            }
        });
    }
}

/// Planar fast path for [`priority_flood_order`]: checks an L2-resident 1-bit visited mask before
/// touching `flood_rank` / `eff_m` / `filled_elev`, and uses direct index offsets on interior cells
/// to avoid per-cell `row_of_cell` table lookups.
fn priority_flood_planar(eff_m: &[f32], geom: &D8Geometry, flow: &mut DrainageNetwork) {
    let (w, h) = (geom.w, geom.h);
    let n = eff_m.len();
    flow.visited_bits.resize(n.div_ceil(64), 0);
    let flood_rank = &flow.flood_rank;
    flow.visited_bits
        .par_iter_mut()
        .enumerate()
        .for_each(|(word_idx, word)| {
            let base = word_idx * 64;
            let end = (base + 64).min(n);
            let mut bits = 0_u64;
            for (offset, &rank) in flood_rank[base..end].iter().enumerate() {
                if rank != NOT_FLOODED {
                    bits |= 1_u64 << offset;
                }
            }
            *word = bits;
        });

    let mut rank_counter = 1_u32;
    while let Some((u_fill, u_idx)) = flow.pit.pop_front().or_else(|| flow.heap.pop()) {
        let u = u_idx as usize;
        let x = u % w;
        let y = u / w;
        if x > 0 && x + 1 < w && y > 0 && y + 1 < h {
            for v in [
                u - w,
                u - w + 1,
                u + 1,
                u + w + 1,
                u + w,
                u + w - 1,
                u - 1,
                u - w - 1,
            ] {
                visit_planar_neighbor(eff_m, v, u_fill, &mut rank_counter, flow);
            }
        } else {
            geom.for_each_neighbor(u, |v, _| {
                visit_planar_neighbor(eff_m, v, u_fill, &mut rank_counter, flow);
            });
        }
    }
}

#[inline]
fn visit_planar_neighbor(
    eff_m: &[f32],
    v: usize,
    u_fill: f32,
    rank_counter: &mut u32,
    flow: &mut DrainageNetwork,
) {
    let word = &mut flow.visited_bits[v >> 6];
    let mask = 1_u64 << (v & 63);
    if (*word & mask) != 0 {
        return;
    }
    *word |= mask;
    let e_v = eff_m[v];
    flow.flood_rank[v] = *rank_counter;
    *rank_counter += 1;
    if e_v <= u_fill {
        flow.filled_elev[v] = u_fill;
        flow.pit.push_back((u_fill, cell_u32(v)));
    } else {
        flow.filled_elev[v] = e_v;
        flow.heap.push(e_v, cell_u32(v));
    }
}

/// Selects each active cell's steepest-descent D8 receiver on `(filled_elev, flood_rank)`.
fn assign_d8_receivers(geom: &D8Geometry, flow: &mut DrainageNetwork) {
    let filled = &flow.filled_elev;
    let rank = &flow.flood_rank;

    flow.receiver
        .par_iter_mut()
        .zip(flow.receiver_dist_m.par_iter_mut())
        .with_min_len(PAR_MIN_CELLS)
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
                } else if f_n <= f_self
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

/// Builds the parallel wavefront topological ordering (`flow.order`, upstream → downstream).
#[cfg(test)]
fn build_topological_order(geom: &D8Geometry, flow: &mut DrainageNetwork) {
    waves::build_topological_waves(geom, flow);
}
