//! Level ground that streams can cross.
//!
//! Drainage crosses filled hollows in straight lines along the grid. Here they fall towards their
//! outlet instead, at a slope that varies from place to place. Streams follow the easiest way, and
//! so they wind and join like streams on real plains.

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

/// Compact L2-friendly visited bitset (`1 bit / cell`).
struct BitSet(Vec<u64>);

impl BitSet {
    fn new(len: usize) -> Self {
        Self(vec![0; len.div_ceil(64)])
    }

    /// Marks `i` as reached and returns whether it was already reached.
    #[inline]
    fn test_and_set(&mut self, i: usize) -> bool {
        let word = &mut self.0[i >> 6];
        let mask = 1_u64 << (i & 63);
        let was = (*word & mask) != 0;
        *word |= mask;
        was
    }
}

/// Raises the ground of all hollows without water, so that every cell falls towards the sea, a lake
/// without outlet, or the edge of the grid. The surface of lakes stays level.
pub(super) fn level_out(world: &RegionSnapshot, variation: u64, surface: &mut Surface) {
    let climb = climbs(world, variation, surface);
    let (w, h) = (surface.grid.w, surface.grid.h);
    let n = surface.height_m.len();
    let mut reached = BitSet::new(n);
    let mut queue = LevelQueue::default();

    seed_level_out(surface, &mut reached, &mut queue);

    let height_m = &mut surface.height_m;
    let card_m = surface.grid.cell_m;
    let diag_m = card_m.hypot(card_m);

    while let Some((level, cell)) = queue.pop() {
        let level_m = f64::from_bits(level);
        let u = cell as usize;
        let x = u % w;
        let y = u / w;
        if x > 0 && x + 1 < w && y > 0 && y + 1 < h {
            let neighbors = [
                (u - w, card_m),
                (u - w + 1, diag_m),
                (u + 1, card_m),
                (u + w + 1, diag_m),
                (u + w, card_m),
                (u + w - 1, diag_m),
                (u - 1, card_m),
                (u - w - 1, diag_m),
            ];
            for (nb, distance_m) in neighbors {
                if reached.test_and_set(nb) {
                    continue;
                }
                let lowest_m = f64::from(climb[nb]).mul_add(distance_m, level_m);
                height_m[nb] = height_m[nb].max(lowest_m);
                queue.push(height_m[nb].to_bits(), cell_u32(nb));
            }
        } else {
            surface.geom.for_each_neighbor(u, |nb, distance_m| {
                if reached.test_and_set(nb) {
                    return;
                }
                let lowest_m = f64::from(climb[nb]).mul_add(distance_m, level_m);
                height_m[nb] = height_m[nb].max(lowest_m);
                queue.push(height_m[nb].to_bits(), cell_u32(nb));
            });
        }
    }
}

/// Seeds open edges, inland sinks, and coastal sea cells (skipping interior sea cells whose
/// neighbours are all already sea).
fn seed_level_out(surface: &Surface, reached: &mut BitSet, queue: &mut LevelQueue) {
    let cover = &surface.waters.cover;
    let height_m = &surface.height_m;
    let (w, h) = (surface.grid.w, surface.grid.h);

    // Mark all sea cells in parallel word-by-word and collect only coastal sea cells.
    let coastal_sea: Vec<u32> = reached
        .0
        .par_iter_mut()
        .enumerate()
        .map(|(word_idx, word)| {
            let base = word_idx * 64;
            let end = (base + 64).min(cover.len());
            let mut bits = 0_u64;
            let mut seeds = Vec::new();
            for i in base..end {
                if cover[i] == Cover::Sea {
                    bits |= 1_u64 << (i - base);
                    if touches_non_sea(cover, i, w, h) {
                        seeds.push(cell_u32(i));
                    }
                }
            }
            *word = bits;
            seeds
        })
        .reduce(Vec::new, |mut a, b| {
            a.extend(b);
            a
        });

    for idx in coastal_sea {
        queue.push(0, idx);
    }
    let outlets = surface.geom.open_edges();
    for i in outlets.chain(surface.waters.sinks.iter().map(|&i| i as usize)) {
        if !reached.test_and_set(i) {
            queue.push(height_m[i].max(0.0).to_bits(), cell_u32(i));
        }
    }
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
