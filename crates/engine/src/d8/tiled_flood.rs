//! Parallel tiled Priority-Flood (Barnes 2016) for planar, unmerged spherical, and polar-merged
//! spherical grids.
//!
//! Any supported grid is described as a [`TiledTopology`]: one or more latitude bands of uniform
//! row width (`row_w`), with optional east–west antimeridian wrapping (`wraps`).
//!
//! 1. **Per-tile local Priority-Flood (parallel):** Each tile runs Barnes (2014) Priority-Flood
//!    seeded from its global outlets (`label = 0`) and its perimeter cells (`label = 1..=P`),
//!    recording the minimum saddle elevation between every pair of touching local watersheds.
//! 2. **Global perimeter minimax Dijkstra (serial, tiny):** Solves exact global spill elevations on
//!    the compressed CSR tile-perimeter graph (`< 1%` of total cells), including 8-connected
//!    diagonal 4-tile corners, east–west wrap seams, and polar band-transition seams.
//! 3. **Final fill (parallel):** Applies `filled[u] = max(local_filled[u], global_dist[label[u]])`
//!    (bit-for-bit identical to serial Priority-Flood) and releases tile-local buffers immediately.
//! 4. **Flat-hop rank (parallel):** Computes exact unweighted BFS hop distance on equal-`filled`
//!    plateaus (`0` on outlets, `1` on cells with a strictly lower or equal-outlet neighbor,
//!    `>= 2` on interior flats), guaranteeing acyclic D8 routing that is invariant to tile layout
//!    and thread count.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};

use rayon::prelude::*;

use crate::math::cell_u32;

use super::FloodQueue;

/// Sentinel rank for cells not yet reached by the flat-hop BFS.
pub(crate) const NOT_FLOODED: u32 = u32::MAX;
/// Minimum cell count before dispatching to the parallel tiled solver.
pub(crate) const TILED_MIN_CELLS: usize = 65_536;
/// Minimum row count before dispatching to the parallel tiled solver.
pub(crate) const TILED_MIN_ROWS: usize = 64;

/// Local watershed label for cells draining to a global outlet inside the tile.
const GLOBAL_OUTLET: u16 = 0;
/// Sentinel local label for cells not yet visited by the tile's Priority-Flood.
const UNVISITED: u16 = u16::MAX;
/// Empty slot marker in [`EdgeMap`].
const EMPTY_KEY: u32 = u32::MAX;

/// Chooses a deterministic L2-friendly target tile edge length scaled to `total_cells`.
#[inline]
pub(crate) const fn default_tile_side(total_cells: usize) -> usize {
    if total_cells >= 4_000_000 {
        384
    } else if total_cells >= 1_000_000 {
        256
    } else {
        192
    }
}

/// One latitude band of consecutive rows sharing the same cell count `row_w`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BandSpec {
    pub(crate) y_start: usize,
    pub(crate) row_count: usize,
    pub(crate) row_w: usize,
    pub(crate) cell_offset: usize,
}

/// Topology of a planar, unmerged spherical, or polar-merged spherical grid.
#[derive(Debug, Clone)]
pub(crate) struct TiledTopology {
    pub(crate) bands: Vec<BandSpec>,
    pub(crate) wraps: bool,
    pub(crate) total_cells: usize,
    pub(crate) total_rows: usize,
}

impl TiledTopology {
    /// Planar `w × h` grid with open outer edges.
    pub(crate) fn planar(w: usize, h: usize) -> Self {
        Self {
            bands: vec![BandSpec {
                y_start: 0,
                row_count: h,
                row_w: w,
                cell_offset: 0,
            }],
            wraps: false,
            total_cells: w * h,
            total_rows: h,
        }
    }

    /// Unmerged spherical `w × h` grid wrapping east–west across the antimeridian.
    pub(crate) fn spherical_uniform(w: usize, h: usize) -> Self {
        Self {
            bands: vec![BandSpec {
                y_start: 0,
                row_count: h,
                row_w: w,
                cell_offset: 0,
            }],
            wraps: true,
            total_cells: w * h,
            total_rows: h,
        }
    }

    /// Spherical grid with polar row-merging described by `(row_start, row_count)` per raster row.
    pub(crate) fn spherical_banded(row_spans: impl IntoIterator<Item = (usize, usize)>) -> Self {
        let mut bands: Vec<BandSpec> = Vec::new();
        let mut total_rows = 0_usize;
        let mut total_cells = 0_usize;

        for (y, (start, count)) in row_spans.into_iter().enumerate() {
            debug_assert_eq!(start, total_cells);
            total_rows = y + 1;
            total_cells += count;
            if let Some(last) = bands.last_mut()
                && last.row_w == count
            {
                last.row_count += 1;
                continue;
            }
            bands.push(BandSpec {
                y_start: y,
                row_count: 1,
                row_w: count,
                cell_offset: start,
            });
        }

        Self {
            bands,
            wraps: true,
            total_cells,
            total_rows,
        }
    }
}

/// One non-overlapping rectangular tile `[x0..x0+tw) × [y0_in_band..y0_in_band+th)` inside a band.
#[derive(Debug, Clone, Copy)]
struct TileRect {
    band: usize,
    band_w: usize,
    band_offset: usize,
    band_y_start: usize,
    x0: usize,
    y0_in_band: usize,
    tw: usize,
    th: usize,
    tx: usize,
    ty: usize,
}

impl TileRect {
    #[inline]
    const fn cell_count(&self) -> usize {
        self.tw * self.th
    }

    /// Number of cells along the tile's 1-cell-thick perimeter (`tw >= 1, th >= 1`).
    #[inline]
    const fn perim_count(&self) -> usize {
        if self.th == 1 {
            self.tw
        } else if self.tw == 1 {
            self.th
        } else {
            2 * self.tw + 2 * (self.th - 2)
        }
    }

    #[inline]
    const fn top_perim(&self, lx: usize) -> usize {
        if self.tw == 1 { 0 } else { lx }
    }

    #[inline]
    const fn bottom_perim(&self, lx: usize) -> usize {
        if self.th == 1 {
            lx
        } else if self.tw == 1 {
            self.th - 1
        } else {
            self.tw + lx
        }
    }

    #[inline]
    const fn left_perim(&self, ly: usize) -> usize {
        if self.th == 1 {
            0
        } else if self.tw == 1 {
            ly
        } else if ly == 0 {
            0
        } else if ly + 1 == self.th {
            self.tw
        } else {
            2 * self.tw + (ly - 1)
        }
    }

    #[inline]
    const fn right_perim(&self, ly: usize) -> usize {
        if self.th == 1 {
            self.tw - 1
        } else if self.tw == 1 {
            ly
        } else if ly == 0 {
            self.tw - 1
        } else if ly + 1 == self.th {
            2 * self.tw - 1
        } else {
            2 * self.tw + (self.th - 2) + (ly - 1)
        }
    }

    #[inline]
    const fn perim_to_local(&self, k: usize) -> (usize, usize) {
        if self.th == 1 {
            (k, 0)
        } else if self.tw == 1 {
            (0, k)
        } else if k < self.tw {
            (k, 0)
        } else if k < 2 * self.tw {
            (k - self.tw, self.th - 1)
        } else if k < 2 * self.tw + (self.th - 2) {
            (0, 1 + (k - 2 * self.tw))
        } else {
            (self.tw - 1, 1 + (k - 2 * self.tw - (self.th - 2)))
        }
    }

    #[inline]
    const fn global_idx(&self, lx: usize, ly: usize) -> usize {
        self.band_offset + (self.y0_in_band + ly) * self.band_w + (self.x0 + lx)
    }
}

/// Tile partition metadata for one latitude band.
struct BandTiles {
    spec: BandSpec,
    tx_count: usize,
    ty_count: usize,
    tile_start: usize,
    /// Local tile row (`ty`) for each row offset `0..spec.row_count` in this band.
    row_to_ty: Vec<usize>,
}

impl BandTiles {
    #[inline]
    const fn tile_idx(&self, tx: usize, ty: usize) -> usize {
        self.tile_start + ty * self.tx_count + tx
    }

    /// Tile column `tx` owning column `x` in `0..self.spec.row_w`.
    #[inline]
    fn tx_for_col(&self, x: usize) -> usize {
        let w = self.spec.row_w;
        let tc = self.tx_count;
        let mut tx = ((x * tc) / w).min(tc - 1);
        while tx + 1 < tc && x >= ((tx + 1) * w) / tc {
            tx += 1;
        }
        while tx > 0 && x < (tx * w) / tc {
            tx -= 1;
        }
        tx
    }
}

/// Full tiled partition across all bands of a [`TiledTopology`].
struct TileGrid {
    wraps: bool,
    total_rows: usize,
    bands: Vec<BandTiles>,
    row_to_band: Vec<usize>,
    tiles: Vec<TileRect>,
    /// Global vertex offset in the boundary graph for each tile (`base + 0` is `GLOBAL_OUTLET`,
    /// `base + 1 + k` is perimeter cell `k`).
    vertex_base: Vec<usize>,
    total_vertices: usize,
}

impl TileGrid {
    fn new(topo: &TiledTopology, target_side: usize) -> Self {
        let target = target_side.max(2);
        let mut bands = Vec::with_capacity(topo.bands.len());
        let mut row_to_band = vec![0_usize; topo.total_rows];
        let mut tiles = Vec::new();
        let mut vertex_base = Vec::new();
        let mut total_vertices = 0_usize;

        for (b_idx, &spec) in topo.bands.iter().enumerate() {
            row_to_band[spec.y_start..spec.y_start + spec.row_count].fill(b_idx);
            let tx_count = spec
                .row_w
                .div_ceil(target)
                .clamp(1, (spec.row_w / 2).max(1));
            let ty_count = if spec.row_count == 1 {
                1
            } else {
                spec.row_count
                    .div_ceil(target)
                    .clamp(1, (spec.row_count / 2).max(1))
            };
            let tile_start = tiles.len();
            let mut row_to_ty = vec![0_usize; spec.row_count];

            for ty in 0..ty_count {
                let y0 = ty * spec.row_count / ty_count;
                let y1 = (ty + 1) * spec.row_count / ty_count;
                row_to_ty[y0..y1].fill(ty);
                for tx in 0..tx_count {
                    let x0 = tx * spec.row_w / tx_count;
                    let x1 = (tx + 1) * spec.row_w / tx_count;
                    let rect = TileRect {
                        band: b_idx,
                        band_w: spec.row_w,
                        band_offset: spec.cell_offset,
                        band_y_start: spec.y_start,
                        x0,
                        y0_in_band: y0,
                        tw: x1 - x0,
                        th: y1 - y0,
                        tx,
                        ty,
                    };
                    debug_assert!(1 + rect.perim_count() < usize::from(UNVISITED));
                    vertex_base.push(total_vertices);
                    total_vertices += 1 + rect.perim_count();
                    tiles.push(rect);
                }
            }

            bands.push(BandTiles {
                spec,
                tx_count,
                ty_count,
                tile_start,
                row_to_ty,
            });
        }

        Self {
            wraps: topo.wraps,
            total_rows: topo.total_rows,
            bands,
            row_to_band,
            tiles,
            vertex_base,
            total_vertices,
        }
    }

    /// Visits every D8 neighbor cell index of `(gx, gy)` in band `b_idx`, matching both
    /// `D8Geometry::for_each_neighbor` and `RoutingGrid::neighbors`.
    #[inline]
    fn for_each_cell_neighbor(
        &self,
        b_idx: usize,
        gy: usize,
        gx: usize,
        mut visit: impl FnMut(usize),
    ) {
        let spec = self.bands[b_idx].spec;
        let w = spec.row_w;
        let row_start = spec.cell_offset + (gy - spec.y_start) * w;

        // West and East in the same row.
        if gx > 0 {
            visit(row_start + gx - 1);
        } else if self.wraps {
            visit(row_start + w - 1);
        }
        if gx + 1 < w {
            visit(row_start + gx + 1);
        } else if self.wraps {
            visit(row_start);
        }

        // North (`gy - 1`) and South (`gy + 1`) rows, including polar band transitions.
        for ny in [
            gy.checked_sub(1),
            (gy + 1 < self.total_rows).then_some(gy + 1),
        ]
        .into_iter()
        .flatten()
        {
            let nb_spec = self.bands[self.row_to_band[ny]].spec;
            let other_w = nb_spec.row_w;
            let other_start = nb_spec.cell_offset + (ny - nb_spec.y_start) * other_w;
            if other_w == w {
                if gx > 0 {
                    visit(other_start + gx - 1);
                } else if self.wraps {
                    visit(other_start + w - 1);
                }
                visit(other_start + gx);
                if gx + 1 < w {
                    visit(other_start + gx + 1);
                } else if self.wraps {
                    visit(other_start);
                }
            } else {
                let west = gx * other_w;
                let first = (west / w).cast_signed() - isize::from(west.is_multiple_of(w));
                let last = ((gx + 1) * other_w / w).cast_signed();
                for j in first..=last {
                    let n = j.rem_euclid(other_w.cast_signed()).cast_unsigned();
                    visit(other_start + n);
                }
            }
        }
    }
}

/// Compact open-addressed map storing the minimum saddle weight per unordered `(a, b)` label pair.
struct EdgeMap {
    slots: Vec<(u32, f32)>,
    mask: usize,
    len: usize,
}

impl EdgeMap {
    fn with_capacity(expected_edges: usize) -> Self {
        let cap = (expected_edges * 2).max(64).next_power_of_two();
        Self {
            slots: vec![(EMPTY_KEY, 0.0); cap],
            mask: cap - 1,
            len: 0,
        }
    }

    #[inline]
    fn insert_min(&mut self, a: u16, b: u16, weight: f32) {
        if self.len * 2 >= self.slots.len() {
            self.grow();
        }
        let (lo, hi) = if a < b { (a, b) } else { (b, a) };
        let key = (u32::from(lo) << 16) | u32::from(hi);
        let mut idx = (key.wrapping_mul(0x9E37_79B9) as usize) & self.mask;
        loop {
            let slot = &mut self.slots[idx];
            if slot.0 == key {
                if weight < slot.1 {
                    slot.1 = weight;
                }
                return;
            }
            if slot.0 == EMPTY_KEY {
                *slot = (key, weight);
                self.len += 1;
                return;
            }
            idx = (idx + 1) & self.mask;
        }
    }

    fn grow(&mut self) {
        let new_cap = self.slots.len() * 2;
        let new_mask = new_cap - 1;
        let mut new_slots = vec![(EMPTY_KEY, 0.0); new_cap];
        for &(key, w) in &self.slots {
            if key == EMPTY_KEY {
                continue;
            }
            let mut idx = (key.wrapping_mul(0x9E37_79B9) as usize) & new_mask;
            while new_slots[idx].0 != EMPTY_KEY {
                idx = (idx + 1) & new_mask;
            }
            new_slots[idx] = (key, w);
        }
        self.slots = new_slots;
        self.mask = new_mask;
    }

    fn into_edges(self) -> Vec<(u16, u16, f32)> {
        let mut out = Vec::with_capacity(self.len);
        for (key, w) in self.slots {
            if key != EMPTY_KEY {
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "key packs two u16 labels into one u32"
                )]
                out.push(((key >> 16) as u16, key as u16, w));
            }
        }
        out
    }
}

/// 4-ary min-heap of `(dist, local_idx)` packed as `(u64::from(dist) << 32) | u64::from(idx)`.
#[derive(Default)]
struct FlatQueue(Vec<u64>);

impl FlatQueue {
    #[inline]
    fn push(&mut self, dist: u32, idx: u32) {
        let entry = (u64::from(dist) << 32) | u64::from(idx);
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

    #[inline]
    fn pop(&mut self) -> Option<(u32, u32)> {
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
        #[expect(
            clippy::cast_possible_truncation,
            reason = "splits the packed (dist: u32, idx: u32) halves"
        )]
        Some(((top >> 32) as u32, top as u32))
    }
}

/// Output of Stage 1 for one tile.
struct TileFloodResult {
    local_filled: Vec<f32>,
    local_label: Vec<u16>,
    edges: Vec<(u16, u16, f32)>,
    has_global_outlet: bool,
}

#[inline]
const fn is_bit_set(bits: &[u64], idx: usize) -> bool {
    (bits[idx >> 6] & (1_u64 << (idx & 63))) != 0
}

#[inline]
const fn set_bit(bits: &mut [u64], idx: usize) {
    bits[idx >> 6] |= 1_u64 << (idx & 63);
}

/// Returns whether two filled elevations lie on the same flat level (matching `!(a < b) && a <= b`).
#[inline]
const fn same_level(a: f32, b: f32) -> bool {
    a <= b && b <= a
}

/// Runs parallel tiled Priority-Flood on `topo`, writing exact filled elevations into `filled_elev`
/// and exact unweighted flat-hop ranks into `flood_rank`. `outlet_bits` is a reusable scratch
/// bitset (`>= eff_m.len().div_ceil(64)` words).
pub(crate) fn priority_flood_tiled(
    eff_m: &[f32],
    topo: &TiledTopology,
    sinks: &[u32],
    target_tile_side: usize,
    outlet_bits: &mut Vec<u64>,
    filled_elev: &mut [f32],
    flood_rank: &mut [u32],
) {
    let n = eff_m.len();
    debug_assert_eq!(n, topo.total_cells);
    debug_assert_eq!(filled_elev.len(), n);
    debug_assert_eq!(flood_rank.len(), n);
    if n == 0 {
        return;
    }

    outlet_bits.resize(n.div_ceil(64), 0);
    mark_outlets(eff_m, topo, sinks, outlet_bits);

    let grid = TileGrid::new(topo, target_tile_side);

    // Stage 1: parallel local Priority-Flood + watershed spill graph per tile.
    let tile_results: Vec<TileFloodResult> = grid
        .tiles
        .par_iter()
        .map(|&tile| flood_tile(tile, eff_m, outlet_bits))
        .collect();

    // Stage 2: exact global minimax Dijkstra on the tiny tile-perimeter graph.
    let global_dist = solve_boundary_graph(&grid, eff_m, outlet_bits, &tile_results);

    // Stage 3: write exact global filled elevations and release tile-local buffers.
    apply_global_fill(
        &grid,
        eff_m,
        outlet_bits,
        &tile_results,
        &global_dist,
        filled_elev,
    );
    drop(tile_results);
    drop(global_dist);

    // Stage 4: compute exact flat-hop `flood_rank` for acyclic flat D8 routing.
    compute_flat_ranks(&grid, filled_elev, outlet_bits, flood_rank);
}

/// Populates the 1-bit outlet mask (`eff_m < 0.0`, planar open edges, `sinks`, or the global
/// minimum cell on an all-land spherical grid without sinks).
fn mark_outlets(eff_m: &[f32], topo: &TiledTopology, sinks: &[u32], outlet_bits: &mut [u64]) {
    let n = eff_m.len();
    let (has_ocean, lowest) = outlet_bits
        .par_iter_mut()
        .enumerate()
        .map(|(word_idx, word)| {
            let base = word_idx * 64;
            let end = (base + 64).min(n);
            let mut bits = 0_u64;
            let mut local_ocean = false;
            let mut local_lowest = (0_usize, f32::INFINITY);
            for (offset, &elev) in eff_m[base..end].iter().enumerate() {
                if elev < local_lowest.1 {
                    local_lowest = (base + offset, elev);
                }
                if elev < 0.0 {
                    bits |= 1_u64 << offset;
                    local_ocean = true;
                }
            }
            *word = bits;
            (local_ocean, local_lowest)
        })
        .reduce(
            || (false, (0_usize, f32::INFINITY)),
            |(oa, la), (ob, lb)| {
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
                (oa || ob, lowest)
            },
        );

    let mut has_outlet = has_ocean;
    if !topo.wraps {
        has_outlet = true;
        let spec = topo.bands[0];
        let (w, h) = (spec.row_w, spec.row_count);
        for y in 0..h {
            let step = if y == 0 || y + 1 == h {
                1
            } else {
                (w - 1).max(1)
            };
            for x in (0..w).step_by(step) {
                set_bit(outlet_bits, y * w + x);
            }
        }
    }
    for &idx in sinks {
        has_outlet = true;
        set_bit(outlet_bits, idx as usize);
    }
    if !has_outlet {
        set_bit(outlet_bits, lowest.0);
    }
}

/// Stage 1: runs Barnes (2014) Priority-Flood inside one tile and records watershed-boundary edges.
fn flood_tile(tile: TileRect, eff_m: &[f32], outlet_bits: &[u64]) -> TileFloodResult {
    let tw = tile.tw;
    let th = tile.th;
    let count = tile.cell_count();
    let mut local_filled = vec![0.0_f32; count];
    let mut local_label = vec![UNVISITED; count];
    let mut heap = FloodQueue::default();
    let mut pit: VecDeque<(f32, u32)> = VecDeque::new();
    let mut edges = EdgeMap::with_capacity(tile.perim_count() * 3);

    // Copy tile elevations into a contiguous L2-friendly slice.
    for ly in 0..th {
        let src = tile.global_idx(0, ly);
        let dst = ly * tw;
        local_filled[dst..dst + tw].copy_from_slice(&eff_m[src..src + tw]);
    }

    let has_global_outlet = seed_tile(
        tile,
        outlet_bits,
        &mut local_filled,
        &mut local_label,
        &mut heap,
    );

    let mut ctx = TileFloodCtx {
        local_filled: &mut local_filled,
        local_label: &mut local_label,
        heap: &mut heap,
        pit: &mut pit,
        edges: &mut edges,
    };

    while let Some((u_fill, u_u32)) = ctx.pit.pop_front().or_else(|| ctx.heap.pop()) {
        let u = u_u32 as usize;
        let u_label = ctx.local_label[u];
        let lx = u % tw;
        let ly = u / tw;
        if lx > 0 && lx + 1 < tw && ly > 0 && ly + 1 < th {
            for v in [
                u - tw,
                u - tw + 1,
                u + 1,
                u + tw + 1,
                u + tw,
                u + tw - 1,
                u - 1,
                u - tw - 1,
            ] {
                ctx.visit_neighbor(v, u_fill, u_label);
            }
        } else {
            let y0 = ly.saturating_sub(1);
            let y1 = (ly + 1).min(th - 1);
            let x0 = lx.saturating_sub(1);
            let x1 = (lx + 1).min(tw - 1);
            for ny in y0..=y1 {
                let row = ny * tw;
                for nx in x0..=x1 {
                    let v = row + nx;
                    if v != u {
                        ctx.visit_neighbor(v, u_fill, u_label);
                    }
                }
            }
        }
    }

    TileFloodResult {
        local_filled,
        local_label,
        edges: edges.into_edges(),
        has_global_outlet,
    }
}

struct TileFloodCtx<'a> {
    local_filled: &'a mut [f32],
    local_label: &'a mut [u16],
    heap: &'a mut FloodQueue,
    pit: &'a mut VecDeque<(f32, u32)>,
    edges: &'a mut EdgeMap,
}

impl TileFloodCtx<'_> {
    #[inline]
    fn visit_neighbor(&mut self, v: usize, u_fill: f32, u_label: u16) {
        let v_label = self.local_label[v];
        if v_label == UNVISITED {
            self.local_label[v] = u_label;
            let e_v = self.local_filled[v];
            if e_v <= u_fill {
                self.local_filled[v] = u_fill;
                self.pit.push_back((u_fill, cell_u32(v)));
            } else {
                self.heap.push(e_v, cell_u32(v));
            }
        } else if v_label != u_label {
            let w = u_fill.max(self.local_filled[v]);
            self.edges.insert_min(u_label, v_label, w);
        }
    }
}

/// Seeds global outlets (label `0`) and non-outlet perimeter cells (`1..=P`) for one tile.
fn seed_tile(
    tile: TileRect,
    outlet_bits: &[u64],
    local_filled: &mut [f32],
    local_label: &mut [u16],
    heap: &mut FloodQueue,
) -> bool {
    let (tw, th) = (tile.tw, tile.th);
    let mut has_global_outlet = false;

    for ly in 0..th {
        let row_local = ly * tw;
        let row_global = tile.global_idx(0, ly);
        for lx in 0..tw {
            let li = row_local + lx;
            if !is_bit_set(outlet_bits, row_global + lx) {
                continue;
            }
            has_global_outlet = true;
            local_label[li] = GLOBAL_OUTLET;
            let e = local_filled[li];
            if e < 0.0 {
                local_filled[li] = 0.0;
                if tile_touches_land(local_filled, local_label, lx, ly, tw, th) {
                    heap.push(0.0, cell_u32(li));
                }
            } else {
                heap.push(e, cell_u32(li));
            }
        }
    }

    for k in 0..tile.perim_count() {
        let (lx, ly) = tile.perim_to_local(k);
        let li = ly * tw + lx;
        if local_label[li] == UNVISITED {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "tile perimeter count is checked to be < u16::MAX"
            )]
            let label = (k + 1) as u16;
            local_label[li] = label;
            heap.push(local_filled[li], cell_u32(li));
        }
    }

    has_global_outlet
}

#[inline]
fn tile_touches_land(
    local_filled: &[f32],
    local_label: &[u16],
    lx: usize,
    ly: usize,
    tw: usize,
    th: usize,
) -> bool {
    let y0 = ly.saturating_sub(1);
    let y1 = (ly + 1).min(th - 1);
    let x0 = lx.saturating_sub(1);
    let x1 = (lx + 1).min(tw - 1);
    for ny in y0..=y1 {
        let row = ny * tw;
        for nx in x0..=x1 {
            let v = row + nx;
            if local_label[v] == UNVISITED && local_filled[v] >= 0.0 {
                return true;
            }
        }
    }
    false
}

/// Stage 2: builds the compressed global perimeter graph in CSR form and solves exact global spill
/// elevations via minimax Dijkstra.
fn solve_boundary_graph(
    grid: &TileGrid,
    eff_m: &[f32],
    outlet_bits: &[u64],
    tile_results: &[TileFloodResult],
) -> Vec<f32> {
    let n_verts = grid.total_vertices;
    let (offsets, adj) = build_boundary_csr(grid, tile_results);

    let mut node_elev = vec![f32::NEG_INFINITY; n_verts];
    let mut dist = vec![f32::INFINITY; n_verts];
    let mut heap = FloodQueue::default();

    for (t_idx, (&tile, res)) in grid.tiles.iter().zip(tile_results).enumerate() {
        let base = grid.vertex_base[t_idx];
        if res.has_global_outlet {
            dist[base] = f32::NEG_INFINITY;
            heap.push(f32::NEG_INFINITY, cell_u32(base));
        }
        for k in 0..tile.perim_count() {
            let (lx, ly) = tile.perim_to_local(k);
            let g = tile.global_idx(lx, ly);
            let v = base + 1 + k;
            let e = eff_m[g];
            if is_bit_set(outlet_bits, g) {
                let s = e.max(0.0);
                node_elev[v] = s;
                dist[v] = s;
                heap.push(s, cell_u32(v));
            } else {
                node_elev[v] = e;
            }
        }
    }

    while let Some((d, u_u32)) = heap.pop() {
        let u = u_u32 as usize;
        if d > dist[u] {
            continue;
        }
        for &(v_u32, edge_w) in &adj[offsets[u]..offsets[u + 1]] {
            let v = v_u32 as usize;
            let cand = d.max(edge_w).max(node_elev[v]);
            if cand < dist[v] {
                dist[v] = cand;
                heap.push(cand, v_u32);
            }
        }
    }

    dist
}

/// Builds a flat CSR adjacency representation of internal watershed edges and cross-tile seams.
fn build_boundary_csr(
    grid: &TileGrid,
    tile_results: &[TileFloodResult],
) -> (Vec<usize>, Vec<(u32, f32)>) {
    let n_verts = grid.total_vertices;
    let mut degrees = vec![0_usize; n_verts];

    for (t_idx, res) in tile_results.iter().enumerate() {
        let base = grid.vertex_base[t_idx];
        for &(a, b, _) in &res.edges {
            degrees[base + usize::from(a)] += 1;
            degrees[base + usize::from(b)] += 1;
        }
    }
    for_each_seam_edge(grid, |u, v| {
        degrees[u] += 1;
        degrees[v] += 1;
    });

    let mut offsets = Vec::with_capacity(n_verts + 1);
    let mut total = 0_usize;
    offsets.push(0);
    for &deg in &degrees {
        total += deg;
        offsets.push(total);
    }

    let mut cursor = offsets[..n_verts].to_vec();
    let mut adj = vec![(0_u32, 0.0_f32); total];

    for (t_idx, res) in tile_results.iter().enumerate() {
        let base = grid.vertex_base[t_idx];
        for &(a, b, w) in &res.edges {
            let u = base + usize::from(a);
            let v = base + usize::from(b);
            adj[cursor[u]] = (cell_u32(v), w);
            cursor[u] += 1;
            adj[cursor[v]] = (cell_u32(u), w);
            cursor[v] += 1;
        }
    }
    for_each_seam_edge(grid, |u, v| {
        adj[cursor[u]] = (cell_u32(v), f32::NEG_INFINITY);
        cursor[u] += 1;
        adj[cursor[v]] = (cell_u32(u), f32::NEG_INFINITY);
        cursor[v] += 1;
    });

    (offsets, adj)
}

/// Visits every undirected cross-tile seam edge: within-band horizontal/vertical/diagonal seams,
/// east–west antimeridian wrap seams (when `grid.wraps`), and inter-band polar transitions.
fn for_each_seam_edge(grid: &TileGrid, mut emit: impl FnMut(usize, usize)) {
    for band in &grid.bands {
        // 1. Horizontal seams within `band`.
        for ty in 0..band.ty_count.saturating_sub(1) {
            for tx in 0..band.tx_count {
                let top_t = band.tile_idx(tx, ty);
                let bot_t = band.tile_idx(tx, ty + 1);
                let top_rect = grid.tiles[top_t];
                let bot_rect = grid.tiles[bot_t];
                let top_base = grid.vertex_base[top_t];
                let bot_base = grid.vertex_base[bot_t];
                let tw = top_rect.tw;
                for lx in 0..tw {
                    let u = top_base + 1 + top_rect.bottom_perim(lx);
                    for nx in lx.saturating_sub(1)..=(lx + 1).min(tw - 1) {
                        let v = bot_base + 1 + bot_rect.top_perim(nx);
                        emit(u, v);
                    }
                }
            }
        }

        // 2. Vertical seams within `band` (including east–west wrap when `grid.wraps`).
        let v_seams = if grid.wraps {
            band.tx_count
        } else {
            band.tx_count.saturating_sub(1)
        };
        for ty in 0..band.ty_count {
            for tx in 0..v_seams {
                let next_tx = if tx + 1 == band.tx_count { 0 } else { tx + 1 };
                let left_t = band.tile_idx(tx, ty);
                let right_t = band.tile_idx(next_tx, ty);
                let left_rect = grid.tiles[left_t];
                let right_rect = grid.tiles[right_t];
                let left_base = grid.vertex_base[left_t];
                let right_base = grid.vertex_base[right_t];
                let th = left_rect.th;
                for ly in 0..th {
                    let u = left_base + 1 + left_rect.right_perim(ly);
                    for ny in ly.saturating_sub(1)..=(ly + 1).min(th - 1) {
                        let v = right_base + 1 + right_rect.left_perim(ny);
                        emit(u, v);
                    }
                }
            }
        }

        // 3. Diagonal 4-tile corners within `band` (including wrapped antimeridian corners).
        for ty in 0..band.ty_count.saturating_sub(1) {
            for tx in 0..v_seams {
                let next_tx = if tx + 1 == band.tx_count { 0 } else { tx + 1 };
                let nw = band.tile_idx(tx, ty);
                let ne = band.tile_idx(next_tx, ty);
                let sw = band.tile_idx(tx, ty + 1);
                let se = band.tile_idx(next_tx, ty + 1);

                let u_nw =
                    grid.vertex_base[nw] + 1 + grid.tiles[nw].bottom_perim(grid.tiles[nw].tw - 1);
                let v_se = grid.vertex_base[se] + 1 + grid.tiles[se].top_perim(0);
                emit(u_nw, v_se);

                let u_ne = grid.vertex_base[ne] + 1 + grid.tiles[ne].bottom_perim(0);
                let v_sw =
                    grid.vertex_base[sw] + 1 + grid.tiles[sw].top_perim(grid.tiles[sw].tw - 1);
                emit(u_ne, v_sw);
            }
        }
    }

    // 4. Inter-band horizontal seams (polar row-merging transitions).
    for b_idx in 0..grid.bands.len().saturating_sub(1) {
        let top_band = &grid.bands[b_idx];
        let bot_band = &grid.bands[b_idx + 1];
        let top_ty = top_band.ty_count - 1;
        let top_w = top_band.spec.row_w;
        let bot_w = bot_band.spec.row_w;

        for k in 0..top_w {
            let top_tx = top_band.tx_for_col(k);
            let top_t = top_band.tile_idx(top_tx, top_ty);
            let top_rect = grid.tiles[top_t];
            let u = grid.vertex_base[top_t] + 1 + top_rect.bottom_perim(k - top_rect.x0);

            let west = k * bot_w;
            let first = (west / top_w).cast_signed() - isize::from(west.is_multiple_of(top_w));
            let last = ((k + 1) * bot_w / top_w).cast_signed();
            for j in first..=last {
                let n = j.rem_euclid(bot_w.cast_signed()).cast_unsigned();
                let bot_tx = bot_band.tx_for_col(n);
                let bot_t = bot_band.tile_idx(bot_tx, 0);
                let bot_rect = grid.tiles[bot_t];
                let v = grid.vertex_base[bot_t] + 1 + bot_rect.top_perim(n - bot_rect.x0);
                emit(u, v);
            }
        }
    }
}

/// Stage 3: raises each tile's local filled elevation to its exact global spill level.
fn apply_global_fill(
    grid: &TileGrid,
    eff_m: &[f32],
    outlet_bits: &[u64],
    tile_results: &[TileFloodResult],
    global_dist: &[f32],
    filled_elev: &mut [f32],
) {
    let mut rest = filled_elev;
    for band in &grid.bands {
        let band_len = band.spec.row_count * band.spec.row_w;
        let (band_out, next_rest) = rest.split_at_mut(band_len);
        rest = next_rest;
        let w = band.spec.row_w;

        let write_row = |(ry, out_row): (usize, &mut [f32])| {
            let ty = band.row_to_ty[ry];
            let row_global = band.spec.cell_offset + ry * w;
            for tx in 0..band.tx_count {
                let t_idx = band.tile_idx(tx, ty);
                let tile = grid.tiles[t_idx];
                let res = &tile_results[t_idx];
                let base = grid.vertex_base[t_idx];
                let ly = ry - tile.y0_in_band;
                let local_row = ly * tile.tw;
                for lx in 0..tile.tw {
                    let gx = tile.x0 + lx;
                    let g = row_global + gx;
                    if is_bit_set(outlet_bits, g) {
                        out_row[gx] = eff_m[g];
                    } else {
                        let li = local_row + lx;
                        let label = res.local_label[li];
                        let local_f = res.local_filled[li];
                        out_row[gx] = if label == GLOBAL_OUTLET {
                            local_f
                        } else {
                            local_f.max(global_dist[base + usize::from(label)])
                        };
                    }
                }
            }
        };

        if band_len >= 16_384 {
            band_out.par_chunks_mut(w).enumerate().for_each(write_row);
        } else {
            band_out.chunks_mut(w).enumerate().for_each(write_row);
        }
    }
}

/// Stage 4: computes exact unweighted flat-hop distance (`flood_rank`) on equal-`filled_elev`
/// plateaus so D8 receivers are strictly acyclic and invariant to tile layout and thread count.
fn compute_flat_ranks(
    grid: &TileGrid,
    filled_elev: &[f32],
    outlet_bits: &[u64],
    flood_rank: &mut [u32],
) {
    // Step 4a: mark outlets (`0`), cells with a strictly lower or equal-outlet neighbor (`1`), and
    // interior flat cells (`NOT_FLOODED`).
    let mut any_flats = false;
    let mut rest = &mut *flood_rank;
    for (b_idx, band) in grid.bands.iter().enumerate() {
        let band_len = band.spec.row_count * band.spec.row_w;
        let (band_rank, next_rest) = rest.split_at_mut(band_len);
        rest = next_rest;
        let w = band.spec.row_w;

        let band_has_flats = if band_len >= 16_384 {
            band_rank
                .par_chunks_mut(w)
                .enumerate()
                .map(|(ry, rank_row)| {
                    classify_flat_row(grid, b_idx, ry, filled_elev, outlet_bits, rank_row)
                })
                .reduce(|| false, |a, b| a || b)
        } else {
            band_rank
                .chunks_mut(w)
                .enumerate()
                .fold(false, |acc, (ry, rank_row)| {
                    acc | classify_flat_row(grid, b_idx, ry, filled_elev, outlet_bits, rank_row)
                })
        };
        any_flats |= band_has_flats;
    }

    if !any_flats {
        return;
    }

    // Step 4b: parallel per-tile initial BFS, followed by tiled boundary relaxation until exact.
    let atomic_rank = AtomicU32::from_mut_slice(flood_rank);
    let perim_has_flats: Vec<bool> = grid
        .tiles
        .par_iter()
        .map(|&tile| init_tile_flat_bfs(tile, filled_elev, atomic_rank))
        .collect();

    if !perim_has_flats.iter().any(|&v| v) {
        return;
    }
    let mut prev_changed = vec![true; grid.tiles.len()];

    loop {
        let updates: Vec<Vec<(u32, u32)>> = grid
            .tiles
            .par_iter()
            .enumerate()
            .map(|(t_idx, &tile)| {
                if !perim_has_flats[t_idx] || !neighbor_tile_changed(grid, tile, &prev_changed) {
                    return Vec::new();
                }
                collect_tile_seam_updates(grid, tile, filled_elev, atomic_rank)
            })
            .collect();

        if updates.iter().all(Vec::is_empty) {
            break;
        }

        prev_changed = grid
            .tiles
            .par_iter()
            .zip(updates)
            .map(|(&tile, seeds)| {
                if seeds.is_empty() {
                    false
                } else {
                    relax_tile_flat_ranks(tile, filled_elev, atomic_rank, seeds)
                }
            })
            .collect();
    }
}

/// Classifies one row into outlets (`0`), spill-adjacent cells (`1`), and interior flats.
fn classify_flat_row(
    grid: &TileGrid,
    b_idx: usize,
    ry: usize,
    filled_elev: &[f32],
    outlet_bits: &[u64],
    rank_row: &mut [u32],
) -> bool {
    let spec = grid.bands[b_idx].spec;
    let gy = spec.y_start + ry;
    let w = spec.row_w;
    let row_off = spec.cell_offset + ry * w;
    let uniform_interior = gy > 0
        && gy + 1 < grid.total_rows
        && grid.row_to_band[gy - 1] == b_idx
        && grid.row_to_band[gy + 1] == b_idx;

    let mut has_flat = false;
    if uniform_interior && w >= 3 {
        // Branchless fast path for `x in 1..w-1`.
        for (x, slot) in rank_row.iter_mut().enumerate().take(w - 1).skip(1) {
            let u = row_off + x;
            if is_bit_set(outlet_bits, u) {
                *slot = 0;
                continue;
            }
            let f = filled_elev[u];
            let drains = [
                u - w,
                u - w + 1,
                u + 1,
                u + w + 1,
                u + w,
                u + w - 1,
                u - 1,
                u - w - 1,
            ]
            .into_iter()
            .any(|v| filled_elev[v] < f || (filled_elev[v] <= f && is_bit_set(outlet_bits, v)));
            if drains {
                *slot = 1;
            } else {
                *slot = NOT_FLOODED;
                has_flat = true;
            }
        }
        // Leftmost and rightmost columns of this uniform row.
        for x in [0, w - 1] {
            has_flat |= classify_general_cell(
                grid,
                b_idx,
                gy,
                x,
                row_off + x,
                filled_elev,
                outlet_bits,
                &mut rank_row[x],
            );
        }
    } else {
        for (x, slot) in rank_row.iter_mut().enumerate() {
            has_flat |= classify_general_cell(
                grid,
                b_idx,
                gy,
                x,
                row_off + x,
                filled_elev,
                outlet_bits,
                slot,
            );
        }
    }
    has_flat
}

#[inline]
#[expect(
    clippy::too_many_arguments,
    reason = "compact cell classifier called on boundary rows and band edges"
)]
fn classify_general_cell(
    grid: &TileGrid,
    b_idx: usize,
    gy: usize,
    gx: usize,
    u: usize,
    filled_elev: &[f32],
    outlet_bits: &[u64],
    slot: &mut u32,
) -> bool {
    if is_bit_set(outlet_bits, u) {
        *slot = 0;
        return false;
    }
    let f = filled_elev[u];
    let mut drains = false;
    grid.for_each_cell_neighbor(b_idx, gy, gx, |v| {
        if filled_elev[v] < f || (filled_elev[v] <= f && is_bit_set(outlet_bits, v)) {
            drains = true;
        }
    });
    if drains {
        *slot = 1;
        false
    } else {
        *slot = NOT_FLOODED;
        true
    }
}

/// Runs initial unweighted BFS inside one tile from its `rank == 1` cells into local flats.
/// Returns whether any perimeter cell of the tile is an interior flat cell (`rank > 1`).
fn init_tile_flat_bfs(tile: TileRect, filled_elev: &[f32], atomic_rank: &[AtomicU32]) -> bool {
    let (tw, th) = (tile.tw, tile.th);
    let mut tile_has_flats = false;
    let mut perim_has_flats = false;

    for ly in 0..th {
        let on_y_edge = ly == 0 || ly + 1 == th;
        let row_g = tile.global_idx(0, ly);
        for lx in 0..tw {
            if atomic_rank[row_g + lx].load(Ordering::Relaxed) == NOT_FLOODED {
                tile_has_flats = true;
                if on_y_edge || lx == 0 || lx + 1 == tw {
                    perim_has_flats = true;
                }
            }
        }
    }

    if !tile_has_flats {
        return false;
    }

    let mut queue: VecDeque<u32> = VecDeque::new();
    for ly in 0..th {
        let row_g = tile.global_idx(0, ly);
        for lx in 0..tw {
            let g = row_g + lx;
            if atomic_rank[g].load(Ordering::Relaxed) != 1 {
                continue;
            }
            let f = filled_elev[g];
            let y0 = ly.saturating_sub(1);
            let y1 = (ly + 1).min(th - 1);
            let x0 = lx.saturating_sub(1);
            let x1 = (lx + 1).min(tw - 1);
            let mut touches_flat = false;
            'nbr: for ny in y0..=y1 {
                let nr = tile.global_idx(0, ny);
                for nx in x0..=x1 {
                    let vg = nr + nx;
                    if atomic_rank[vg].load(Ordering::Relaxed) == NOT_FLOODED
                        && same_level(filled_elev[vg], f)
                    {
                        touches_flat = true;
                        break 'nbr;
                    }
                }
            }
            if touches_flat {
                queue.push_back(cell_u32(ly * tw + lx));
            }
        }
    }

    while let Some(u_u32) = queue.pop_front() {
        let u = u_u32 as usize;
        let lx = u % tw;
        let ly = u / tw;
        let g = tile.global_idx(lx, ly);
        let f = filled_elev[g];
        let next_d = atomic_rank[g].load(Ordering::Relaxed) + 1;
        let y0 = ly.saturating_sub(1);
        let y1 = (ly + 1).min(th - 1);
        let x0 = lx.saturating_sub(1);
        let x1 = (lx + 1).min(tw - 1);
        for ny in y0..=y1 {
            let nr = tile.global_idx(0, ny);
            for nx in x0..=x1 {
                let vg = nr + nx;
                if atomic_rank[vg].load(Ordering::Relaxed) == NOT_FLOODED
                    && same_level(filled_elev[vg], f)
                {
                    atomic_rank[vg].store(next_d, Ordering::Relaxed);
                    queue.push_back(cell_u32(ny * tw + nx));
                }
            }
        }
    }

    perim_has_flats
}

fn neighbor_tile_changed(grid: &TileGrid, tile: TileRect, prev_changed: &[bool]) -> bool {
    let band = &grid.bands[tile.band];
    let (tx, ty) = (tile.tx, tile.ty);
    let y0 = ty.saturating_sub(1);
    let y1 = (ty + 1).min(band.ty_count - 1);

    // Same-band neighboring tiles (including east–west wrap, and self-wrap when `tx_count == 1`).
    for ny in y0..=y1 {
        if grid.wraps && band.tx_count == 1 {
            if prev_changed[band.tile_idx(0, ny)] {
                return true;
            }
            continue;
        }
        let x_offsets: [isize; 3] = [-1, 0, 1];
        for dx in x_offsets {
            let nx = if grid.wraps {
                (tx.cast_signed() + dx)
                    .rem_euclid(band.tx_count.cast_signed())
                    .cast_unsigned()
            } else {
                let cand = tx.cast_signed() + dx;
                if cand < 0 || cand >= band.tx_count.cast_signed() {
                    continue;
                }
                cand.cast_unsigned()
            };
            if (nx != tx || ny != ty) && prev_changed[band.tile_idx(nx, ny)] {
                return true;
            }
        }
    }

    // Touching row of the band above or below.
    if ty == 0 && tile.band > 0 {
        let above = &grid.bands[tile.band - 1];
        let bottom_ty = above.ty_count - 1;
        for nx in 0..above.tx_count {
            if prev_changed[above.tile_idx(nx, bottom_ty)] {
                return true;
            }
        }
    }
    if ty + 1 == band.ty_count && tile.band + 1 < grid.bands.len() {
        let below = &grid.bands[tile.band + 1];
        for nx in 0..below.tx_count {
            if prev_changed[below.tile_idx(nx, 0)] {
                return true;
            }
        }
    }

    false
}

/// Checks tile perimeter flat cells against all grid neighbors (including wrap and inter-band
/// seams) for shorter flat-hop distances.
fn collect_tile_seam_updates(
    grid: &TileGrid,
    tile: TileRect,
    filled_elev: &[f32],
    atomic_rank: &[AtomicU32],
) -> Vec<(u32, u32)> {
    let mut updates = Vec::new();
    for k in 0..tile.perim_count() {
        let (lx, ly) = tile.perim_to_local(k);
        let gx = tile.x0 + lx;
        let gy = tile.band_y_start + tile.y0_in_band + ly;
        let g = tile.global_idx(lx, ly);
        let cur = atomic_rank[g].load(Ordering::Relaxed);
        if cur <= 1 {
            continue;
        }
        let f = filled_elev[g];
        let mut best = cur;
        grid.for_each_cell_neighbor(tile.band, gy, gx, |nb| {
            if same_level(filled_elev[nb], f) {
                let nb_r = atomic_rank[nb].load(Ordering::Relaxed);
                if nb_r < NOT_FLOODED {
                    best = best.min(nb_r + 1);
                }
            }
        });
        if best < cur {
            updates.push((cell_u32(ly * tile.tw + lx), best));
        }
    }
    updates
}

/// Propagates improved perimeter distances strictly inside `tile` via monotone Dijkstra.
/// Returns `true` if any perimeter cell of `tile` decreased its rank.
fn relax_tile_flat_ranks(
    tile: TileRect,
    filled_elev: &[f32],
    atomic_rank: &[AtomicU32],
    seeds: Vec<(u32, u32)>,
) -> bool {
    let (tw, th) = (tile.tw, tile.th);
    let mut heap = FlatQueue::default();
    let mut perim_changed = false;

    for (local_u, dist) in seeds {
        let u = local_u as usize;
        let (lx, ly) = (u % tw, u / tw);
        let g = tile.global_idx(lx, ly);
        if dist < atomic_rank[g].load(Ordering::Relaxed) {
            atomic_rank[g].store(dist, Ordering::Relaxed);
            heap.push(dist, local_u);
            perim_changed = true;
        }
    }

    while let Some((d, u_u32)) = heap.pop() {
        let u = u_u32 as usize;
        let (lx, ly) = (u % tw, u / tw);
        let g = tile.global_idx(lx, ly);
        if d > atomic_rank[g].load(Ordering::Relaxed) {
            continue;
        }
        let f = filled_elev[g];
        let next_d = d + 1;
        let y0 = ly.saturating_sub(1);
        let y1 = (ly + 1).min(th - 1);
        let x0 = lx.saturating_sub(1);
        let x1 = (lx + 1).min(tw - 1);
        for ny in y0..=y1 {
            let on_y_edge = ny == 0 || ny + 1 == th;
            let nr = tile.global_idx(0, ny);
            for nx in x0..=x1 {
                let vg = nr + nx;
                if same_level(filled_elev[vg], f)
                    && next_d < atomic_rank[vg].load(Ordering::Relaxed)
                {
                    atomic_rank[vg].store(next_d, Ordering::Relaxed);
                    heap.push(next_d, cell_u32(ny * tw + nx));
                    if on_y_edge || nx == 0 || nx + 1 == tw {
                        perim_changed = true;
                    }
                }
            }
        }
    }

    perim_changed
}
