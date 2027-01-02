//! Parallel basin-tree decomposition (wavefront budgeted DFS) for `DrainageNetwork`.
//!
//! A D8 receiver graph is a forest of trees rooted at outlet cells (`receiver == NO_RECEIVER`).
//! This module builds:
//!
//! 1. **Zero-atomic parallel donor adjacency**: compact `1 byte/cell` D8 bitmasks on planar grids
//!    (branchless, zero bounds checks) and flat CSR `(offsets, donors)` on spherical grids.
//! 2. **Wavefront chunked DFS (`BasinWaves`)**: partitions the forest into deterministic waves of
//!    disjoint subtrees stored contiguously inside `flow.order` (upstream → downstream). Small
//!    basins are batched together while giant single-trunk basins (such as the Dnieper or a
//!    single-outlet funnel) fan out within 1–2 waves across all cores.
//!
//! Every downstream → upstream pass (`Rivers::incise`, `riverside::wetness`, `match_gauges`) and
//! every upstream → downstream gather pass (`accumulate_drainage_area`, `downstream_sums`,
//! `lakes::decide`) runs in parallel over waves with zero data races and bit-exact determinism
//! across thread counts (`1T` vs `18T`).

use std::ops::Range;
use std::sync::atomic::{AtomicU32, Ordering};

use rayon::prelude::*;

use crate::grid::to_f32;
use crate::math::cell_u32;

use super::{D8Geometry, DrainageNetwork, NO_RECEIVER};

/// Minimum cell count before running parallel wavefront passes instead of a single serial loop.
const PARALLEL_MIN_CELLS: usize = 32_768;
/// Target parallel chunk batches per wave (enough for work-stealing across 18+ cores without
/// excessive per-chunk allocation overhead).
const TARGET_BATCHES: usize = 128;
/// Small node budget per batch when the active frontier is still narrow (splits giant basins fast).
const FANOUT_BUDGET: usize = 2_048;
/// Larger node budget once plenty of independent subtrees exist (keeps total wave count small).
const STEADY_BUDGET: usize = 65_536;

/// Parallel donor lookup representation for [`DrainageNetwork`].
#[derive(Default)]
pub(crate) struct DonorGraph {
    /// Planar (`!geom.wraps`): 1 byte/cell D8 bitmask in fixed direction order `0..8`.
    planar_mask: Vec<u8>,
    /// Signed cell-index offsets matching D8 directions `0..8` on the current planar grid.
    planar_offsets: [isize; 8],
    /// Spherical (`geom.wraps`): CSR offsets (`len = n + 1`) and flat donor cell indices.
    csr_offsets: Vec<u32>,
    csr_donors: Vec<u32>,
    is_planar: bool,
}

impl DonorGraph {
    /// Number of donors draining directly into `cell`.
    #[inline]
    pub(crate) fn donor_count(&self, cell: usize) -> u8 {
        if self.is_planar {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "u8::count_ones is at most 8"
            )]
            let count = self.planar_mask[cell].count_ones() as u8;
            count
        } else {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "merged-cell donor count is at most ~10"
            )]
            let count = (self.csr_offsets[cell + 1] - self.csr_offsets[cell]) as u8;
            count
        }
    }

    /// Visits every donor `d` of `cell` in deterministic order (`0..8` on planar grids, fixed
    /// neighbor order on spherical grids).
    #[inline]
    pub(crate) fn for_each_donor(&self, cell: usize, mut visit: impl FnMut(usize)) {
        if self.is_planar {
            let mut mask = self.planar_mask[cell];
            while mask != 0 {
                let dir = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                visit(cell.wrapping_add_signed(self.planar_offsets[dir]));
            }
        } else {
            let start = self.csr_offsets[cell] as usize;
            let end = self.csr_offsets[cell + 1] as usize;
            for &donor in &self.csr_donors[start..end] {
                visit(donor as usize);
            }
        }
    }
}

/// Wavefront chunk decomposition backing `flow.order`.
///
/// Waves are numbered `0..wave_chunks.len()` from downstream (closest to outlets) to upstream
/// (headwaters). In `flow.order`, chunks are stored in reverse wave order (wave `W-1` first down
/// to wave `0` last), with each chunk in upstream → downstream order so `&flow.order` remains a
/// valid global upstream → downstream topological ordering for sequential callers.
#[derive(Default)]
pub(crate) struct BasinWaves {
    /// Disjoint slices `(start..end)` into `flow.order`, grouped by wave.
    chunks: Vec<Range<usize>>,
    /// For each wave `w` (`0` = downstream-most, `W-1` = upstream-most), the range of chunk
    /// indices in `chunks`.
    wave_chunks: Vec<Range<usize>>,
    /// Outlet cells (`receiver == NO_RECEIVER`) that have at least one donor.
    outlet_roots: Vec<u32>,
}

impl BasinWaves {
    /// Runs `f(chunk)` in parallel over waves from downstream (outlets) to upstream (headwaters).
    /// Within each `chunk`, iterate `.iter().rev()` to visit parents before children.
    pub(crate) fn for_each_wave_downstream<F>(&self, order: &[u32], f: F)
    where
        F: Fn(&[u32]) + Sync,
    {
        if order.len() < PARALLEL_MIN_CELLS {
            f(order);
            return;
        }
        for chunk_range in &self.wave_chunks {
            self.chunks[chunk_range.clone()]
                .par_iter()
                .for_each(|range| f(&order[range.clone()]));
        }
    }

    /// Runs `f(chunk)` in parallel over waves from upstream (headwaters) to downstream (outlets).
    /// Within each `chunk`, iterate `.iter()` to visit children before parents.
    pub(crate) fn for_each_wave_upstream<F>(&self, order: &[u32], f: F)
    where
        F: Fn(&[u32]) + Sync,
    {
        if order.len() < PARALLEL_MIN_CELLS {
            f(order);
            return;
        }
        for chunk_range in self.wave_chunks.iter().rev() {
            self.chunks[chunk_range.clone()]
                .par_iter()
                .for_each(|range| f(&order[range.clone()]));
        }
    }

    /// Outlet cells (`receiver == NO_RECEIVER`) with at least one donor.
    #[inline]
    pub(crate) fn outlet_roots(&self) -> &[u32] {
        &self.outlet_roots
    }
}

/// Builds parallel donor adjacency, wavefront `BasinWaves`, and upstream → downstream `flow.order`.
pub(super) fn build_topological_waves(geom: &D8Geometry, flow: &mut DrainageNetwork) {
    let n = flow.receiver.len();
    if n == 0 {
        flow.order.clear();
        flow.waves.chunks.clear();
        flow.waves.wave_chunks.clear();
        flow.waves.outlet_roots.clear();
        return;
    }

    // 1. Build zero-atomic donor adjacency and collect outlet roots in parallel.
    let outlet_roots = if geom.wraps {
        build_spherical_donors(geom, &flow.receiver, &mut flow.donors)
    } else {
        build_planar_donors(geom, &flow.receiver, &mut flow.donors)
    };
    flow.waves.outlet_roots = outlet_roots;

    // 2. Collect Wave 0 active roots (direct donors of all outlets) in deterministic order.
    let mut frontier: Vec<u32> = Vec::with_capacity(flow.waves.outlet_roots.len() * 2);
    for &outlet in &flow.waves.outlet_roots {
        flow.donors.for_each_donor(outlet as usize, |donor| {
            frontier.push(cell_u32(donor));
        });
    }

    // 3. Wavefront budgeted DFS: parallel across batches, deterministic across thread counts.
    let mut wave_lists: Vec<Vec<Vec<u32>>> = Vec::new();
    let donors = &flow.donors;

    while !frontier.is_empty() {
        let budget = if frontier.len() < TARGET_BATCHES {
            FANOUT_BUDGET
        } else {
            STEADY_BUDGET
        };
        let batch_size = frontier.len().div_ceil(TARGET_BATCHES).max(1);

        let batch_outputs: Vec<(Vec<u32>, Vec<u32>)> =
            if n >= PARALLEL_MIN_CELLS && frontier.len() >= 16 {
                frontier
                    .par_chunks(batch_size)
                    .map(|batch| expand_root_batch(batch, donors, budget))
                    .collect()
            } else {
                frontier
                    .chunks(batch_size)
                    .map(|batch| expand_root_batch(batch, donors, budget))
                    .collect()
            };

        let mut chunks_in_wave = Vec::with_capacity(batch_outputs.len());
        let mut next_frontier = Vec::new();
        for (chunk, spawned) in batch_outputs {
            if !chunk.is_empty() {
                chunks_in_wave.push(chunk);
            }
            next_frontier.extend(spawned);
        }
        if !chunks_in_wave.is_empty() {
            wave_lists.push(chunks_in_wave);
        }
        frontier = next_frontier;
    }

    // 4. Pack waves into `flow.order` (Wave W-1 first down to Wave 0 last, each chunk reversed to
    //    upstream → downstream order) so `&flow.order` stays a valid global topological order.
    pack_waves_into_order(wave_lists, &mut flow.order, &mut flow.waves);
}

/// Expands a batch of independent roots via budgeted DFS (downstream → upstream), returning
/// `(visited_downstream_order, deferred_roots)`.
fn expand_root_batch(batch: &[u32], donors: &DonorGraph, budget: usize) -> (Vec<u32>, Vec<u32>) {
    let mut visited = Vec::with_capacity(batch.len().min(budget));
    let mut stack: Vec<u32> = Vec::new();
    let mut spawned = Vec::new();

    for (idx, &root) in batch.iter().enumerate() {
        if visited.len() >= budget {
            spawned.extend_from_slice(&batch[idx..]);
            break;
        }
        stack.push(root);
        while let Some(u) = stack.pop() {
            visited.push(u);
            donors.for_each_donor(u as usize, |donor| {
                stack.push(cell_u32(donor));
            });
            if visited.len() >= budget {
                // Defer all remaining unexpanded stack nodes and remaining batch roots.
                spawned.append(&mut stack);
                spawned.extend_from_slice(&batch[idx + 1..]);
                return (visited, spawned);
            }
        }
    }

    (visited, spawned)
}

/// Packs wavefront chunks into `order` (reversed to upstream → downstream) and records wave/chunk
/// ranges in `waves`.
fn pack_waves_into_order(
    wave_lists: Vec<Vec<Vec<u32>>>,
    order: &mut Vec<u32>,
    waves: &mut BasinWaves,
) {
    let num_waves = wave_lists.len();
    let total_chunks: usize = wave_lists.iter().map(Vec::len).sum();
    let total_nodes: usize = wave_lists.iter().flat_map(|w| w.iter()).map(Vec::len).sum();

    waves.chunks.clear();
    waves.chunks.reserve(total_chunks);
    waves.wave_chunks.clear();
    waves.wave_chunks.resize(num_waves, 0..0);

    // Assign contiguous ranges in `order` from upstream-most wave (`num_waves - 1`) down to `0`,
    // while storing `waves.wave_chunks[w]` indexed by downstream wave number `0..num_waves`.
    let mut flat_chunks: Vec<(Range<usize>, Vec<u32>)> = Vec::with_capacity(total_chunks);
    let mut cursor = 0_usize;
    for (rev_idx, wave) in wave_lists.into_iter().rev().enumerate() {
        let wave_idx = num_waves - 1 - rev_idx;
        let chunk_start = waves.chunks.len();
        for chunk in wave {
            let end = cursor + chunk.len();
            waves.chunks.push(cursor..end);
            flat_chunks.push((cursor..end, chunk));
            cursor = end;
        }
        waves.wave_chunks[wave_idx] = chunk_start..waves.chunks.len();
    }

    order.resize(total_nodes, 0);
    if total_nodes >= PARALLEL_MIN_CELLS {
        let mut rest = order.as_mut_slice();
        let mut dst_slices = Vec::with_capacity(flat_chunks.len());
        for (range, _) in &flat_chunks {
            let (head, tail) = rest.split_at_mut(range.len());
            dst_slices.push(head);
            rest = tail;
        }
        dst_slices
            .into_par_iter()
            .zip(flat_chunks)
            .for_each(|(dst, (_, src))| {
                for (slot, &u) in dst.iter_mut().zip(src.iter().rev()) {
                    *slot = u;
                }
            });
    } else {
        for (range, src) in flat_chunks {
            for (slot, &u) in order[range].iter_mut().zip(src.iter().rev()) {
                *slot = u;
            }
        }
    }
}

/// Builds `1 byte/cell` D8 donor bitmasks on planar grids in parallel and returns outlet roots.
fn build_planar_donors(geom: &D8Geometry, receiver: &[u32], donors: &mut DonorGraph) -> Vec<u32> {
    let (w, h) = (geom.w, geom.h);
    let wi = w.cast_signed();
    donors.is_planar = true;
    donors.planar_offsets = [-wi, -wi + 1, 1, wi + 1, wi, wi - 1, -1, -wi - 1];
    donors.planar_mask.resize(w * h, 0);

    let build_row = |(y, mask_row): (usize, &mut [u8])| -> Vec<u32> {
        let row_off = y * w;
        let mut roots = Vec::new();
        if y > 0 && y + 1 < h && w >= 2 {
            // Leftmost column (`x = 0`).
            let m0 = planar_border_donor_mask(0, y, w, h, receiver);
            mask_row[0] = m0;
            if m0 != 0 && receiver[row_off] == NO_RECEIVER {
                roots.push(cell_u32(row_off));
            }

            // Branchless interior columns (`x in 1..w - 1`).
            for (x, slot) in mask_row.iter_mut().enumerate().take(w - 1).skip(1) {
                let v = row_off + x;
                let v_u32 = cell_u32(v);
                let mut mask = 0_u8;
                if receiver[v - w] == v_u32 {
                    mask |= 1 << 0;
                }
                if receiver[v - w + 1] == v_u32 {
                    mask |= 1 << 1;
                }
                if receiver[v + 1] == v_u32 {
                    mask |= 1 << 2;
                }
                if receiver[v + w + 1] == v_u32 {
                    mask |= 1 << 3;
                }
                if receiver[v + w] == v_u32 {
                    mask |= 1 << 4;
                }
                if receiver[v + w - 1] == v_u32 {
                    mask |= 1 << 5;
                }
                if receiver[v - 1] == v_u32 {
                    mask |= 1 << 6;
                }
                if receiver[v - w - 1] == v_u32 {
                    mask |= 1 << 7;
                }
                *slot = mask;
                if mask != 0 && receiver[v] == NO_RECEIVER {
                    roots.push(v_u32);
                }
            }

            // Rightmost column (`x = w - 1`).
            let ml = planar_border_donor_mask(w - 1, y, w, h, receiver);
            mask_row[w - 1] = ml;
            if ml != 0 && receiver[row_off + w - 1] == NO_RECEIVER {
                roots.push(cell_u32(row_off + w - 1));
            }
        } else {
            for (x, slot) in mask_row.iter_mut().enumerate() {
                let v = row_off + x;
                let mask = planar_border_donor_mask(x, y, w, h, receiver);
                *slot = mask;
                if mask != 0 && receiver[v] == NO_RECEIVER {
                    roots.push(cell_u32(v));
                }
            }
        }
        roots
    };

    if w * h >= PARALLEL_MIN_CELLS {
        let per_row: Vec<Vec<u32>> = donors
            .planar_mask
            .par_chunks_mut(w)
            .enumerate()
            .map(build_row)
            .collect();
        let total_roots: usize = per_row.iter().map(Vec::len).sum();
        let mut all = Vec::with_capacity(total_roots);
        for r in per_row {
            all.extend(r);
        }
        all
    } else {
        let mut all = Vec::new();
        for (y, row) in donors.planar_mask.chunks_mut(w).enumerate() {
            all.extend(build_row((y, row)));
        }
        all
    }
}

#[inline]
const fn planar_border_donor_mask(x: usize, y: usize, w: usize, h: usize, receiver: &[u32]) -> u8 {
    let v = y * w + x;
    let v_u32 = cell_u32(v);
    let mut mask = 0_u8;
    if y > 0 && receiver[v - w] == v_u32 {
        mask |= 1 << 0;
    }
    if y > 0 && x + 1 < w && receiver[v - w + 1] == v_u32 {
        mask |= 1 << 1;
    }
    if x + 1 < w && receiver[v + 1] == v_u32 {
        mask |= 1 << 2;
    }
    if y + 1 < h && x + 1 < w && receiver[v + w + 1] == v_u32 {
        mask |= 1 << 3;
    }
    if y + 1 < h && receiver[v + w] == v_u32 {
        mask |= 1 << 4;
    }
    if y + 1 < h && x > 0 && receiver[v + w - 1] == v_u32 {
        mask |= 1 << 5;
    }
    if x > 0 && receiver[v - 1] == v_u32 {
        mask |= 1 << 6;
    }
    if y > 0 && x > 0 && receiver[v - w - 1] == v_u32 {
        mask |= 1 << 7;
    }
    mask
}

/// Builds CSR donor adjacency on spherical grids in parallel (zero atomics) and returns outlet
/// roots.
fn build_spherical_donors(
    geom: &D8Geometry,
    receiver: &[u32],
    donors: &mut DonorGraph,
) -> Vec<u32> {
    let n = receiver.len();
    donors.is_planar = false;

    // Pass 1: count donors per cell in parallel without atomics.
    let counts: Vec<u8> = if n >= PARALLEL_MIN_CELLS {
        (0..n)
            .into_par_iter()
            .map(|v| {
                let v_u32 = cell_u32(v);
                let mut c = 0_u8;
                geom.for_each_neighbor(v, |nb, _| {
                    if receiver[nb] == v_u32 {
                        c = c.saturating_add(1);
                    }
                });
                c
            })
            .collect()
    } else {
        (0..n)
            .map(|v| {
                let v_u32 = cell_u32(v);
                let mut c = 0_u8;
                geom.for_each_neighbor(v, |nb, _| {
                    if receiver[nb] == v_u32 {
                        c = c.saturating_add(1);
                    }
                });
                c
            })
            .collect()
    };

    // Prefix sum into `csr_offsets` and collect outlet roots.
    donors.csr_offsets.clear();
    donors.csr_offsets.reserve(n + 1);
    let mut total = 0_u32;
    let mut outlet_roots = Vec::new();
    donors.csr_offsets.push(0);
    for (v, &c) in counts.iter().enumerate() {
        if c > 0 && receiver[v] == NO_RECEIVER {
            outlet_roots.push(cell_u32(v));
        }
        total += u32::from(c);
        donors.csr_offsets.push(total);
    }

    // Pass 2: fill each cell's disjoint CSR donor slice in parallel using `AtomicU32`.
    donors.csr_donors.resize(total as usize, 0);
    let offsets = &donors.csr_offsets;
    let fill_cell = |v: usize, dst: &[AtomicU32]| {
        let start = offsets[v] as usize;
        let end = offsets[v + 1] as usize;
        if start == end {
            return;
        }
        let v_u32 = cell_u32(v);
        let mut cur = start;
        geom.for_each_neighbor(v, |nb, _| {
            if receiver[nb] == v_u32 && cur < end {
                dst[cur].store(cell_u32(nb), Ordering::Relaxed);
                cur += 1;
            }
        });
    };

    let atomic_donors = AtomicU32::from_mut_slice(&mut donors.csr_donors);
    if n >= PARALLEL_MIN_CELLS {
        (0..n)
            .into_par_iter()
            .for_each(|v| fill_cell(v, atomic_donors));
    } else {
        for v in 0..n {
            fill_cell(v, atomic_donors);
        }
    }

    outlet_roots
}

/// Parallel deterministic upstream → downstream accumulation of rainfall-weighted drainage area
/// (`m²`). Each cell gathers its own donors in fixed order, guaranteeing bit-exact results across
/// thread counts (`1T` vs `18T`).
pub(super) fn accumulate_drainage_area_parallel(
    geom: &D8Geometry,
    rain_weights: &[f32],
    flow: &mut DrainageNetwork,
) {
    let receiver = &flow.receiver;
    flow.drainage_m2
        .par_iter_mut()
        .enumerate()
        .for_each(|(idx, drainage_m2)| {
            *drainage_m2 = if receiver[idx] == NO_RECEIVER {
                0.0
            } else {
                to_f32(geom.cell_area_m2(idx) * f64::from(rain_weights[idx]))
            };
        });

    let area_bits =
        AtomicU32::from_mut_slice(bytemuck::cast_slice_mut::<f32, u32>(&mut flow.drainage_m2));
    let donors = &flow.donors;

    flow.waves.for_each_wave_upstream(&flow.order, |chunk| {
        for &u_u32 in chunk {
            let u = u_u32 as usize;
            let mut sum = f32::from_bits(area_bits[u].load(Ordering::Relaxed));
            donors.for_each_donor(u, |d| {
                sum += f32::from_bits(area_bits[d].load(Ordering::Relaxed));
            });
            area_bits[u].store(sum.to_bits(), Ordering::Relaxed);
        }
    });

    // Outlets also collect inflow from their direct donors.
    for &outlet_u32 in flow.waves.outlet_roots() {
        let outlet = outlet_u32 as usize;
        let mut sum = f32::from_bits(area_bits[outlet].load(Ordering::Relaxed));
        donors.for_each_donor(outlet, |d| {
            sum += f32::from_bits(area_bits[d].load(Ordering::Relaxed));
        });
        area_bits[outlet].store(sum.to_bits(), Ordering::Relaxed);
    }
}
