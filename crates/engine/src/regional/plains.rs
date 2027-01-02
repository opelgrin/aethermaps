//! Level ground that streams can cross.
//!
//! Drainage crosses filled hollows in straight lines along the grid. Here they fall towards their
//! outlet instead, at a slope that varies from place to place. Streams follow the easiest way, and
//! so they wind and join like streams on real plains.

use std::sync::atomic::{AtomicU64, Ordering};

use rayon::prelude::*;

use crate::grid::EARTH_RADIUS_M;
use crate::math::cell_u32;
use crate::noise::SphericalNoise;

use super::snapshot::RegionSnapshot;
use super::terrain::Surface;
use super::water::Cover;

/// Usual fall of a filled hollow towards its outlet (`m/m`): `15 cm` per km.
const PLAIN_SLOPE: f64 = 1.5e-4;
/// Fall of main rivers relative to plains, so that they stay below the land beside them.
const RIVER_FALL: f64 = 1.0e-3;
/// Exponent of the noise on the slope. Larger values make streams wind more.
const WINDING: f64 = 5.0;
/// Largest bends of streams on plains, in cells.
const BEND_CELLS: f64 = 24.0;
/// Seed salt of the winding.
const WINDING_SALT: u64 = 0x7769_6e64;

/// Minimum cell count before dispatching to the parallel tiled solver.
const TILED_MIN_CELLS: usize = 65_536;
/// Minimum cell count before splitting Rayon parallel loops across worker threads.
const PAR_MIN_CELLS: usize = 16_384;
/// Minimum grid side before dispatching to the parallel tiled solver.
const TILED_MIN_SIDE: usize = 64;
/// Target tile edge length in cells (`~576×598 = 344k` cells at `16.5M` → `48` tiles: keeps
/// boundary-relaxation diameter small while saturating 18+ cores).
const DEFAULT_TILE_SIDE: usize = 576;

/// 4-ary min-heap of `(f64_bits, cell_u32)` keeping full `f64` precision for gentle river slopes
/// while halving heap depth compared with `std::collections::BinaryHeap`.
#[derive(Default)]
struct LevelQueue(Vec<(u64, u32)>);

impl LevelQueue {
    #[inline]
    fn push(&mut self, key: u64, cell: u32) {
        let entry = (key, cell);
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
    fn pop(&mut self) -> Option<(u64, u32)> {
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
}

/// One non-overlapping tile `[x0..x0+tw) × [y0..y0+th)` of a planar grid.
#[derive(Debug, Clone, Copy)]
struct TileRect {
    x0: usize,
    y0: usize,
    tw: usize,
    th: usize,
    tx: usize,
    ty: usize,
}

impl TileRect {
    #[inline]
    const fn perim_count(&self) -> usize {
        2 * self.tw + 2 * (self.th - 2)
    }

    #[inline]
    const fn perim_to_local(&self, k: usize) -> (usize, usize) {
        if k < self.tw {
            (k, 0)
        } else if k < 2 * self.tw {
            (k - self.tw, self.th - 1)
        } else if k < 2 * self.tw + (self.th - 2) {
            (0, 1 + (k - 2 * self.tw))
        } else {
            (self.tw - 1, 1 + (k - 2 * self.tw - (self.th - 2)))
        }
    }
}

struct TileGrid {
    tx_count: usize,
    ty_count: usize,
    tiles: Vec<TileRect>,
}

impl TileGrid {
    fn new(w: usize, h: usize, target_side: usize) -> Self {
        let target = target_side.max(2);
        let tx_count = w.div_ceil(target).clamp(1, (w / 2).max(1));
        let ty_count = h.div_ceil(target).clamp(1, (h / 2).max(1));
        let mut tiles = Vec::with_capacity(tx_count * ty_count);
        for ty in 0..ty_count {
            let y0 = ty * h / ty_count;
            let y1 = (ty + 1) * h / ty_count;
            for tx in 0..tx_count {
                let x0 = tx * w / tx_count;
                let x1 = (tx + 1) * w / tx_count;
                tiles.push(TileRect {
                    x0,
                    y0,
                    tw: x1 - x0,
                    th: y1 - y0,
                    tx,
                    ty,
                });
            }
        }
        Self {
            tx_count,
            ty_count,
            tiles,
        }
    }

    #[inline]
    const fn tile_idx(&self, tx: usize, ty: usize) -> usize {
        ty * self.tx_count + tx
    }
}

#[inline]
const fn is_bit_set(bits: &[u64], idx: usize) -> bool {
    (bits[idx >> 6] & (1_u64 << (idx & 63))) != 0
}

#[inline]
const fn set_bit(bits: &mut [u64], idx: usize) {
    bits[idx >> 6] |= 1_u64 << (idx & 63);
}

struct LevelOutInputs<'a> {
    w: usize,
    h: usize,
    cell_m: f64,
    cover: &'a [Cover],
    sinks: &'a [u32],
    climb: &'a [f32],
}

/// Raises the ground of all hollows without water, so that every cell falls towards the sea, a lake
/// without outlet, or the edge of the grid. The surface of lakes stays level.
pub(super) fn level_out(world: &RegionSnapshot, variation: u64, surface: &mut Surface) {
    let climb = climbs(world, variation, surface);
    let (w, h) = (surface.grid.w, surface.grid.h);
    let n = surface.height_m.len();
    let inputs = LevelOutInputs {
        w,
        h,
        cell_m: surface.grid.cell_m,
        cover: &surface.waters.cover,
        sinks: &surface.waters.sinks,
        climb: &climb,
    };
    if n >= TILED_MIN_CELLS && w >= TILED_MIN_SIDE && h >= TILED_MIN_SIDE {
        level_out_tiled(&inputs, &mut surface.height_m, DEFAULT_TILE_SIDE);
    } else {
        level_out_serial(&inputs, &mut surface.height_m);
    }
}

/// Serial exact Dijkstra `level_out` for small coarse grids and equivalence testing.
fn level_out_serial(inputs: &LevelOutInputs<'_>, height_m: &mut [f64]) {
    let (w, h, cover, climb) = (inputs.w, inputs.h, inputs.cover, inputs.climb);
    let n = height_m.len();
    let mut outlet_bits = vec![0_u64; n.div_ceil(64)];
    let mut dist = vec![f64::INFINITY; n];
    let mut queue = LevelQueue::default();

    mark_outlets_and_init(inputs, height_m, &mut outlet_bits, &mut dist);
    for i in 0..n {
        if !is_bit_set(&outlet_bits, i) {
            continue;
        }
        if cover[i] == Cover::Sea && !touches_non_sea(cover, i, w, h) {
            continue;
        }
        queue.push(dist[i].to_bits(), cell_u32(i));
    }

    let card_m = inputs.cell_m;
    let diag_m = inputs.cell_m.hypot(inputs.cell_m);
    while let Some((level_bits, cell)) = queue.pop() {
        let level_m = f64::from_bits(level_bits);
        let u = cell as usize;
        if level_m > dist[u] {
            continue;
        }
        let x = u % w;
        let y = u / w;
        let y0 = y.saturating_sub(1);
        let y1 = (y + 1).min(h - 1);
        let x0 = x.saturating_sub(1);
        let x1 = (x + 1).min(w - 1);
        for ny in y0..=y1 {
            let row = ny * w;
            let dy = ny != y;
            for nx in x0..=x1 {
                let nb = row + nx;
                if nb == u || is_bit_set(&outlet_bits, nb) {
                    continue;
                }
                let step_m = if dy && nx != x { diag_m } else { card_m };
                let lowest_m = f64::from(climb[nb]).mul_add(step_m, level_m);
                let cand = height_m[nb].max(lowest_m);
                if cand < dist[nb] {
                    dist[nb] = cand;
                    queue.push(cand.to_bits(), cell_u32(nb));
                }
            }
        }
    }

    for i in 0..n {
        if !is_bit_set(&outlet_bits, i) {
            height_m[i] = dist[i];
        }
    }
}

/// Parallel tiled exact `level_out`: solves the unique global `f64` shortest-path fixed point via
/// per-tile monotone Dijkstra + iterative tile-boundary relaxation (invariant to tile size and
/// thread count).
fn level_out_tiled(inputs: &LevelOutInputs<'_>, height_m: &mut [f64], target_tile_side: usize) {
    let (w, h) = (inputs.w, inputs.h);
    let n = height_m.len();
    let card_m = inputs.cell_m;
    let diag_m = inputs.cell_m.hypot(inputs.cell_m);

    let mut outlet_bits = vec![0_u64; n.div_ceil(64)];
    let mut dist = vec![f64::INFINITY; n];
    mark_outlets_and_init(inputs, height_m, &mut outlet_bits, &mut dist);

    let grid = TileGrid::new(w, h, target_tile_side);
    let dist_bits = AtomicU64::from_mut_slice(bytemuck::cast_slice_mut::<f64, u64>(&mut dist));
    let ctx = TileLevelCtx {
        w,
        h,
        card_m,
        diag_m,
        cover: inputs.cover,
        climb: inputs.climb,
        orig_height_m: height_m,
        outlet_bits: &outlet_bits,
        dist_bits,
    };

    // Round 0: every tile with local outlets runs local Dijkstra in parallel.
    let mut prev_changed: Vec<bool> = grid
        .tiles
        .par_iter()
        .map(|&tile| seed_and_relax_tile(tile, &ctx))
        .collect();

    // Rounds 1..K: relax across tile seams until no perimeter cell improves anywhere.
    loop {
        let seam_seeds: Vec<Vec<(u32, u64)>> = grid
            .tiles
            .par_iter()
            .map(|&tile| {
                if !neighbor_tile_changed(&grid, tile, &prev_changed) {
                    return Vec::new();
                }
                collect_tile_seam_seeds(tile, &ctx)
            })
            .collect();

        if seam_seeds.iter().all(Vec::is_empty) {
            break;
        }

        prev_changed = grid
            .tiles
            .par_iter()
            .zip(seam_seeds)
            .map(|(&tile, seeds)| {
                if seeds.is_empty() {
                    false
                } else {
                    relax_tile_from_seeds(tile, &ctx, seeds)
                }
            })
            .collect();
    }

    // Write back leveled elevations for all non-outlet cells in parallel.
    height_m
        .par_iter_mut()
        .zip(&dist)
        .enumerate()
        .for_each(|(i, (h_slot, &d))| {
            if !is_bit_set(&outlet_bits, i) {
                *h_slot = d;
            }
        });
}

struct TileLevelCtx<'a> {
    w: usize,
    h: usize,
    card_m: f64,
    diag_m: f64,
    cover: &'a [Cover],
    climb: &'a [f32],
    orig_height_m: &'a [f64],
    outlet_bits: &'a [u64],
    dist_bits: &'a [AtomicU64],
}

/// Marks sea cells, open edges, and inland sinks in `outlet_bits` and initializes `dist`.
fn mark_outlets_and_init(
    inputs: &LevelOutInputs<'_>,
    height_m: &[f64],
    outlet_bits: &mut [u64],
    dist: &mut [f64],
) {
    let (w, h, cover, sinks) = (inputs.w, inputs.h, inputs.cover, inputs.sinks);
    let n = cover.len();
    outlet_bits
        .par_iter_mut()
        .with_min_len(PAR_MIN_CELLS / 64)
        .enumerate()
        .for_each(|(word_idx, word)| {
            let base = word_idx * 64;
            let end = (base + 64).min(n);
            let mut bits = 0_u64;
            for (offset, &cov) in cover[base..end].iter().enumerate() {
                if cov == Cover::Sea {
                    bits |= 1_u64 << offset;
                }
            }
            *word = bits;
        });

    // Open outer edges of the planar grid.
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
    for &idx in sinks {
        set_bit(outlet_bits, idx as usize);
    }

    dist.par_iter_mut()
        .with_min_len(PAR_MIN_CELLS)
        .enumerate()
        .for_each(|(i, slot)| {
            if is_bit_set(outlet_bits, i) {
                *slot = if cover[i] == Cover::Sea {
                    0.0
                } else {
                    height_m[i].max(0.0)
                };
            } else {
                *slot = f64::INFINITY;
            }
        });
}

/// Round 0 for one tile: seeds all local outlets (skipping interior sea cells) and runs local
/// Dijkstra strictly inside `tile`. Returns whether any perimeter cell became finite/changed.
fn seed_and_relax_tile(tile: TileRect, ctx: &TileLevelCtx<'_>) -> bool {
    let (tw, th) = (tile.tw, tile.th);
    let mut queue = LevelQueue::default();
    let mut perim_changed = false;

    for ly in 0..th {
        let on_y_edge = ly == 0 || ly + 1 == th;
        let row_g = (tile.y0 + ly) * ctx.w + tile.x0;
        for lx in 0..tw {
            let g = row_g + lx;
            if !is_bit_set(ctx.outlet_bits, g) {
                continue;
            }
            if on_y_edge || lx == 0 || lx + 1 == tw {
                perim_changed = true;
            }
            if ctx.cover[g] == Cover::Sea && !tile_touches_non_sea(ctx.cover, tile, lx, ly, ctx.w) {
                continue;
            }
            let d_bits = ctx.dist_bits[g].load(Ordering::Relaxed);
            queue.push(d_bits, cell_u32(ly * tw + lx));
        }
    }

    if !queue.0.is_empty() {
        perim_changed |= run_tile_dijkstra(tile, ctx, &mut queue);
    }
    perim_changed
}

/// Collects perimeter cells of `tile` that can be strictly lowered across a seam from adjacent
/// tiles.
fn collect_tile_seam_seeds(tile: TileRect, ctx: &TileLevelCtx<'_>) -> Vec<(u32, u64)> {
    let mut seeds = Vec::new();
    let (x0, y0) = (tile.x0, tile.y0);
    let (x1, y1) = (x0 + tile.tw, y0 + tile.th);

    for k in 0..tile.perim_count() {
        let (lx, ly) = tile.perim_to_local(k);
        let gx = x0 + lx;
        let gy = y0 + ly;
        let g = gy * ctx.w + gx;
        if is_bit_set(ctx.outlet_bits, g) {
            continue;
        }
        let cur = f64::from_bits(ctx.dist_bits[g].load(Ordering::Relaxed));
        let climb_g = f64::from(ctx.climb[g]);
        let orig_g = ctx.orig_height_m[g];
        let mut best = cur;

        let ny0 = gy.saturating_sub(1);
        let ny1 = (gy + 1).min(ctx.h - 1);
        let nx0 = gx.saturating_sub(1);
        let nx1 = (gx + 1).min(ctx.w - 1);
        for ny in ny0..=ny1 {
            let nr = ny * ctx.w;
            let dy = ny != gy;
            for nx in nx0..=nx1 {
                if nx >= x0 && nx < x1 && ny >= y0 && ny < y1 {
                    continue;
                }
                let nb = nr + nx;
                let d_nb = f64::from_bits(ctx.dist_bits[nb].load(Ordering::Relaxed));
                if !d_nb.is_finite() {
                    continue;
                }
                let step_m = if dy && nx != gx {
                    ctx.diag_m
                } else {
                    ctx.card_m
                };
                let cand = orig_g.max(climb_g.mul_add(step_m, d_nb));
                if cand < best {
                    best = cand;
                }
            }
        }
        if best < cur {
            seeds.push((cell_u32(ly * tile.tw + lx), best.to_bits()));
        }
    }
    seeds
}

/// Applies improved perimeter `seeds` and propagates them strictly inside `tile`.
fn relax_tile_from_seeds(tile: TileRect, ctx: &TileLevelCtx<'_>, seeds: Vec<(u32, u64)>) -> bool {
    let mut queue = LevelQueue::default();
    let mut perim_changed = false;
    for (local_u, bits) in seeds {
        let u = local_u as usize;
        let (lx, ly) = (u % tile.tw, u / tile.tw);
        let g = (tile.y0 + ly) * ctx.w + (tile.x0 + lx);
        let new_val = f64::from_bits(bits);
        let old_val = f64::from_bits(ctx.dist_bits[g].load(Ordering::Relaxed));
        if new_val < old_val {
            ctx.dist_bits[g].store(bits, Ordering::Relaxed);
            queue.push(bits, local_u);
            perim_changed = true;
        }
    }
    if !queue.0.is_empty() {
        perim_changed |= run_tile_dijkstra(tile, ctx, &mut queue);
    }
    perim_changed
}

/// Monotone Dijkstra restricted strictly to `tile`. Returns whether any perimeter cell decreased.
fn run_tile_dijkstra(tile: TileRect, ctx: &TileLevelCtx<'_>, queue: &mut LevelQueue) -> bool {
    let (tw, th) = (tile.tw, tile.th);
    let w = ctx.w;
    let card_m = ctx.card_m;
    let diag_m = ctx.diag_m;
    let mut perim_changed = false;

    while let Some((level_bits, local_u)) = queue.pop() {
        let u = local_u as usize;
        let lx = u % tw;
        let ly = u / tw;
        let g = (tile.y0 + ly) * w + (tile.x0 + lx);
        let level_m = f64::from_bits(level_bits);
        if level_m > f64::from_bits(ctx.dist_bits[g].load(Ordering::Relaxed)) {
            continue;
        }

        if lx > 0 && lx + 1 < tw && ly > 0 && ly + 1 < th {
            let neighbors = [
                (g - w, u - tw, card_m, ly - 1 == 0),
                (g - w + 1, u - tw + 1, diag_m, ly - 1 == 0 || lx + 2 == tw),
                (g + 1, u + 1, card_m, lx + 2 == tw),
                (g + w + 1, u + tw + 1, diag_m, ly + 2 == th || lx + 2 == tw),
                (g + w, u + tw, card_m, ly + 2 == th),
                (g + w - 1, u + tw - 1, diag_m, ly + 2 == th || lx - 1 == 0),
                (g - 1, u - 1, card_m, lx - 1 == 0),
                (g - w - 1, u - tw - 1, diag_m, ly - 1 == 0 || lx - 1 == 0),
            ];
            for (nb_g, nb_l, step_m, on_perim) in neighbors {
                if is_bit_set(ctx.outlet_bits, nb_g) {
                    continue;
                }
                let lowest_m = f64::from(ctx.climb[nb_g]).mul_add(step_m, level_m);
                let cand = ctx.orig_height_m[nb_g].max(lowest_m);
                let cur = f64::from_bits(ctx.dist_bits[nb_g].load(Ordering::Relaxed));
                if cand < cur {
                    let bits = cand.to_bits();
                    ctx.dist_bits[nb_g].store(bits, Ordering::Relaxed);
                    queue.push(bits, cell_u32(nb_l));
                    perim_changed |= on_perim;
                }
            }
        } else {
            let y0 = ly.saturating_sub(1);
            let y1 = (ly + 1).min(th - 1);
            let x0 = lx.saturating_sub(1);
            let x1 = (lx + 1).min(tw - 1);
            for ny in y0..=y1 {
                let on_y_edge = ny == 0 || ny + 1 == th;
                let row_g = (tile.y0 + ny) * w + tile.x0;
                let row_l = ny * tw;
                let dy = ny != ly;
                for nx in x0..=x1 {
                    if nx == lx && !dy {
                        continue;
                    }
                    let nb_g = row_g + nx;
                    if is_bit_set(ctx.outlet_bits, nb_g) {
                        continue;
                    }
                    let step_m = if dy && nx != lx { diag_m } else { card_m };
                    let lowest_m = f64::from(ctx.climb[nb_g]).mul_add(step_m, level_m);
                    let cand = ctx.orig_height_m[nb_g].max(lowest_m);
                    let cur = f64::from_bits(ctx.dist_bits[nb_g].load(Ordering::Relaxed));
                    if cand < cur {
                        let bits = cand.to_bits();
                        ctx.dist_bits[nb_g].store(bits, Ordering::Relaxed);
                        queue.push(bits, cell_u32(row_l + nx));
                        if on_y_edge || nx == 0 || nx + 1 == tw {
                            perim_changed = true;
                        }
                    }
                }
            }
        }
    }

    perim_changed
}

fn neighbor_tile_changed(grid: &TileGrid, tile: TileRect, prev_changed: &[bool]) -> bool {
    let (tx, ty) = (tile.tx, tile.ty);
    let y0 = ty.saturating_sub(1);
    let y1 = (ty + 1).min(grid.ty_count - 1);
    let x0 = tx.saturating_sub(1);
    let x1 = (tx + 1).min(grid.tx_count - 1);
    for ny in y0..=y1 {
        for nx in x0..=x1 {
            if (nx != tx || ny != ty) && prev_changed[grid.tile_idx(nx, ny)] {
                return true;
            }
        }
    }
    false
}

#[inline]
fn tile_touches_non_sea(cover: &[Cover], tile: TileRect, lx: usize, ly: usize, w: usize) -> bool {
    let y0 = ly.saturating_sub(1);
    let y1 = (ly + 1).min(tile.th - 1);
    let x0 = lx.saturating_sub(1);
    let x1 = (lx + 1).min(tile.tw - 1);
    for ny in y0..=y1 {
        let row_g = (tile.y0 + ny) * w + tile.x0;
        for nx in x0..=x1 {
            if cover[row_g + nx] != Cover::Sea {
                return true;
            }
        }
    }
    false
}

#[inline]
fn touches_non_sea(cover: &[Cover], i: usize, w: usize, h: usize) -> bool {
    let x = i % w;
    let y = i / w;
    if x > 0 && x + 1 < w && y > 0 && y + 1 < h {
        return cover[i - w] != Cover::Sea
            || cover[i - w + 1] != Cover::Sea
            || cover[i + 1] != Cover::Sea
            || cover[i + w + 1] != Cover::Sea
            || cover[i + w] != Cover::Sea
            || cover[i + w - 1] != Cover::Sea
            || cover[i - 1] != Cover::Sea
            || cover[i - w - 1] != Cover::Sea;
    }
    let y0 = y.saturating_sub(1);
    let y1 = (y + 1).min(h - 1);
    let x0 = x.saturating_sub(1);
    let x1 = (x + 1).min(w - 1);
    for ny in y0..=y1 {
        for nx in x0..=x1 {
            if cover[ny * w + nx] != Cover::Sea {
                return true;
            }
        }
    }
    false
}

/// Least slope at every cell (`m/m`).
fn climbs(world: &RegionSnapshot, variation: u64, surface: &Surface) -> Vec<f32> {
    let noise = SphericalNoise::new(variation.wrapping_add(WINDING_SALT));
    let bend_rad = BEND_CELLS * surface.grid.cell_m / EARTH_RADIUS_M;
    let waters = &surface.waters;
    (0..waters.cover.len())
        .into_par_iter()
        .with_min_len(PAR_MIN_CELLS)
        .map(|i| {
            if waters.cover[i] != Cover::Land {
                return 0.0;
            }
            if waters.is_fixed(i) {
                return crate::grid::to_f32(PLAIN_SLOPE * RIVER_FALL);
            }
            let p = world.point(&surface.grid, i).map(|c| c / bend_rad);
            let rough = noise.fbm_sphere(p, 1.0, 4, 2.0, 0.7);
            crate::grid::to_f32(PLAIN_SLOPE * (WINDING * rough).exp())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::grid::to_f32;

    use super::*;

    fn assert_tiled_level_out_exact(
        inputs: &LevelOutInputs<'_>,
        initial_height_m: &[f64],
        tile_sides: &[usize],
    ) {
        let mut serial = initial_height_m.to_vec();
        level_out_serial(inputs, &mut serial);

        for &tile_side in tile_sides {
            let mut tiled = initial_height_m.to_vec();
            level_out_tiled(inputs, &mut tiled, tile_side);
            for (i, (&got, &want)) in tiled.iter().zip(&serial).enumerate() {
                assert_eq!(
                    got.to_bits(),
                    want.to_bits(),
                    "level_out mismatch at cell {i} ({}, {}) for tile_side={tile_side}: got {got}, want {want}",
                    i % inputs.w,
                    i / inputs.w
                );
            }
        }
    }

    #[test]
    fn tiled_level_out_matches_serial_on_multi_tile_basins_lakes_and_rivers() {
        let (w, h) = (73, 61);
        let cell_m = 190.0;
        let mut cover = vec![Cover::Land; w * h];
        let mut climb = vec![to_f32(PLAIN_SLOPE); w * h];
        let mut height_m = vec![2_500.0_f64; w * h];

        // Multi-tile deep hollow spanning across internal tile seams.
        for y in 6..55 {
            for x in 6..67 {
                height_m[y * w + x] = 2_100.0;
                climb[y * w + x] =
                    to_f32(PLAIN_SLOPE * (0.2 + ((x * 7 + y * 13) % 11) as f64 * 0.3));
            }
        }
        // Flat lake (`climb == 0.0`) straddling tile boundaries inside the hollow.
        for y in 22..38 {
            for x in 26..48 {
                cover[y * w + x] = Cover::Lake;
                climb[y * w + x] = 0.0;
                height_m[y * w + x] = 2_150.0;
            }
        }
        // High-altitude main river (`climb = 1.5e-7`) winding out to the east edge.
        for x in 48..w {
            let y = 30 + ((x / 5) % 3);
            climb[y * w + x] = to_f32(PLAIN_SLOPE * RIVER_FALL);
            height_m[y * w + x] = 2_150.0;
        }
        // Sea corner in the northwest (testing ocean-only tiles and negative bathymetry preservation).
        for y in 0..18 {
            for x in 0..20 {
                cover[y * w + x] = Cover::Sea;
                climb[y * w + x] = 0.0;
                height_m[y * w + x] = -400.0;
            }
        }

        let sinks = [cell_u32(45 * w + 20)];
        let no_sinks = LevelOutInputs {
            w,
            h,
            cell_m,
            cover: &cover,
            sinks: &[],
            climb: &climb,
        };
        assert_tiled_level_out_exact(&no_sinks, &height_m, &[8, 12, 19, 37]);

        let with_sinks = LevelOutInputs {
            sinks: &sinks,
            ..no_sinks
        };
        assert_tiled_level_out_exact(&with_sinks, &height_m, &[8, 12, 19, 37]);
    }

    #[test]
    fn tiled_level_out_matches_serial_on_diagonal_4_tile_corridor_and_random_relief() {
        // Diagonal 1-cell corridor through the exact 4-tile corner `(15,15) <-> (16,16)`.
        let (w, h) = (32, 32);
        let cover = vec![Cover::Land; w * h];
        let climb = vec![to_f32(PLAIN_SLOPE * 2.0); w * h];
        let mut height_m = vec![900.0_f64; w * h];
        for y in 2..16 {
            for x in 2..16 {
                height_m[y * w + x] = 100.0;
            }
        }
        for y in 16..32 {
            for x in 16..32 {
                height_m[y * w + x] = 200.0;
            }
        }
        height_m[15 * w + 15] = 150.0;
        height_m[16 * w + 16] = 160.0;
        let diag_inputs = LevelOutInputs {
            w,
            h,
            cell_m: 150.0,
            cover: &cover,
            sinks: &[],
            climb: &climb,
        };
        assert_tiled_level_out_exact(&diag_inputs, &height_m, &[4, 8, 16, 32]);

        // Random terrain with ocean, sinks, and varying climbs.
        let (rw, rh) = (67, 53);
        let mut state = 0x9988_7766_5544_3322_u64;
        let mut next_u32 = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 32) as u32
        };
        let mut r_cover = vec![Cover::Land; rw * rh];
        let mut r_climb = vec![0.0_f32; rw * rh];
        let mut r_height = vec![0.0_f64; rw * rh];
        for i in 0..rw * rh {
            let v = (f64::from(next_u32()) / f64::from(u32::MAX)) * 600.0 - 100.0;
            if v < 0.0 {
                r_cover[i] = Cover::Sea;
                r_height[i] = v;
            } else {
                r_height[i] = v.max(0.5);
                r_climb[i] = to_f32(PLAIN_SLOPE * (0.1 + f64::from(next_u32() % 20) * 0.2));
            }
        }
        let r_sinks = [cell_u32(25 * rw + 33)];
        let rand_inputs = LevelOutInputs {
            w: rw,
            h: rh,
            cell_m: 200.0,
            cover: &r_cover,
            sinks: &r_sinks,
            climb: &r_climb,
        };
        assert_tiled_level_out_exact(&rand_inputs, &r_height, &[8, 13, 21, 34]);
    }
}
