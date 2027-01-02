//! Ground that rivers and lakes keep wet: green valleys in dry land and marshes in wet land.

use std::sync::atomic::{AtomicU32, Ordering};

use rayon::prelude::*;

use crate::grid::{EARTH_RADIUS_M, to_f32};
use crate::noise::SphericalNoise;

use super::discharge::Flow;
use super::snapshot::RegionSnapshot;
use super::terrain::Surface;
use super::water::Cover;

/// Smallest river (`m³/s`) that keeps ground wet all year.
const SMALLEST_RIVER_M3PS: f32 = 3.0;
/// Lakes keep their shores as wet as a river of this size (`m³/s`).
const SHORE_M3PS: f32 = 30.0;
/// Reach of floods to either side of a river of `1 m³/s` (`m`). It grows with the square root of
/// discharge, like the width of rivers: about 8 km for the Nile.
const FLOOD_REACH_M: f32 = 150.0;
/// Height that floods and groundwater reach above a small river (`m`), and what a river of
/// `1 m³/s` adds, which grows like the reach.
const FLOOD_HEIGHT_M: (f32, f32) = (1.5, 0.12);

/// Runoff relative to potential evaporation at which level ground is as marshy as it gets.
const MARSH_RUNOFF: f64 = 0.6;
/// Wetness of hollows that filled up with sediment, from 0 to 1.
const SILTED_WETNESS: f64 = 0.8;
/// Wetness from 0 to 1 above which ground is marsh, and how much this varies from place to place.
const MARSH_WETNESS: (f64, f64) = (0.45, 0.9);
/// Least wetness of marsh, wherever noise would allow for less.
const DRIEST_MARSH: f64 = 0.05;
/// Width of the largest patches of marsh (`km`).
const MARSH_KM: f64 = 12.0;
/// Seed salt of the marshes.
const MARSH_SALT: u64 = 0x6d61_7273;

/// Cells without water that may flood them.
const NO_WATER: u32 = u32::MAX;

/// Water that may flood a cell.
#[derive(Debug, Clone, Copy)]
struct NearWater {
    cell: usize,
    level_m: f32,
    /// How far (`m`) and how high (`m`) floods reach.
    reach_m: f32,
    rise_m: f32,
}

impl NearWater {
    fn new(cell: usize, level_m: f32, discharge_m3ps: f32) -> Self {
        let size = discharge_m3ps.sqrt();
        Self {
            cell,
            level_m,
            reach_m: FLOOD_REACH_M * size,
            rise_m: FLOOD_HEIGHT_M.1.mul_add(size, FLOOD_HEIGHT_M.0),
        }
    }

    /// How wet the water keeps ground at `height_m`, from 0 at the end of its reach to 1 beside it.
    fn wetness(&self, distance_m: f32, height_m: f32) -> f32 {
        let far = distance_m / self.reach_m;
        let high = (height_m - self.level_m) / self.rise_m;
        (1.0 - far.max(high)).clamp(0.0, 1.0)
    }
}

/// Wetness of all cells from the rivers and lakes they drain to, from 0 to 1.
pub(super) fn wetness(surface: &Surface, flow: &Flow) -> Vec<f32> {
    let grid = surface.grid;
    let distance_m = |a: usize, b: usize| {
        let (dx, dy) = (
            (a % grid.w).abs_diff(b % grid.w),
            (a / grid.w).abs_diff(b / grid.w),
        );
        to_f32((dx as f64).hypot(dy as f64) * grid.cell_m)
    };
    let water_for = |cell: usize| {
        let discharge_m3ps = match surface.waters.cover[cell] {
            Cover::Lake => SHORE_M3PS,
            Cover::Land | Cover::Marsh => to_f32(flow.discharge_m3ps[cell]),
            _ => 0.0,
        };
        NearWater::new(cell, to_f32(surface.height_m[cell]), discharge_m3ps)
    };
    // `near[cell]` stores the grid index of the controlling river/lake cell (or `NO_WATER`).
    let mut near = vec![NO_WATER; surface.height_m.len()];
    let mut wetness = vec![0.0_f32; near.len()];
    let near_atom = AtomicU32::from_mut_slice(&mut near);
    let wet_bits = AtomicU32::from_mut_slice(bytemuck::cast_slice_mut::<f32, u32>(&mut wetness));

    // Downstream first in parallel over basin waves, caching the last resolved `NearWater` per
    // chunk (consecutive cells along a DFS branch usually share the same controlling river cell).
    flow.network.for_each_wave_downstream(|chunk| {
        let mut cached: Option<(u32, NearWater)> = None;
        for &cell_u32 in chunk.iter().rev() {
            let cell = cell_u32 as usize;
            let discharge_m3ps = match surface.waters.cover[cell] {
                Cover::Lake => SHORE_M3PS,
                Cover::Land | Cover::Marsh => to_f32(flow.discharge_m3ps[cell]),
                _ => continue,
            };
            let height_m = to_f32(surface.height_m[cell]);
            let near_below = flow
                .network
                .downstream(cell)
                .map_or(NO_WATER, |next| near_atom[next].load(Ordering::Relaxed));
            let below = if near_below == NO_WATER {
                None
            } else if let Some((id, w)) = cached
                && id == near_below
            {
                Some(w)
            } else {
                let w = water_for(near_below as usize);
                cached = Some((near_below, w));
                Some(w)
            };
            let far_m = below.map_or(0.0, |water| distance_m(cell, water.cell));
            let from_below = below.map_or(0.0, |water| water.wetness(far_m, height_m));
            let mut chosen_near = near_below;
            let mut chosen_wet = from_below;
            if discharge_m3ps >= SMALLEST_RIVER_M3PS {
                let own = NearWater::new(cell, height_m, discharge_m3ps);
                // Streams on the floodplain of a larger river do not hold back its floods.
                let left_m = below.map_or(0.0, |water| water.reach_m - far_m);
                if from_below <= 0.0 || own.reach_m >= left_m {
                    chosen_near = cell_u32;
                    cached = Some((cell_u32, own));
                }
                chosen_wet = 1.0;
            }
            near_atom[cell].store(chosen_near, Ordering::Relaxed);
            wet_bits[cell].store(chosen_wet.to_bits(), Ordering::Relaxed);
        }
    });
    wetness
}

/// Turns level, wet ground by the water into marsh where the climate is wet, too.
pub(super) fn add_marshes(
    world: &RegionSnapshot,
    variation: u64,
    surface: &mut Surface,
    wetness: &[f32],
) {
    let noise = SphericalNoise::new(variation.wrapping_add(MARSH_SALT));
    let patch_rad = 1.0e3 * MARSH_KM / EARTH_RADIUS_M;
    let silted_bits = if surface.silted.is_empty() {
        Vec::new()
    } else {
        let mut bits = vec![0_u64; wetness.len().div_ceil(64)];
        for &cell in &surface.silted {
            let idx = cell as usize;
            bits[idx >> 6] |= 1_u64 << (idx & 63);
        }
        bits
    };
    let (grid, sites) = (surface.grid, &surface.sites);
    surface
        .waters
        .cover
        .par_iter_mut()
        .enumerate()
        .filter(|(i, cover)| {
            **cover == Cover::Land
                && (wetness[*i] > 0.0
                    || (!silted_bits.is_empty()
                        && (silted_bits[*i >> 6] & (1_u64 << (*i & 63))) != 0))
        })
        .for_each(|(i, cover)| {
            let is_silted =
                !silted_bits.is_empty() && (silted_bits[i >> 6] & (1_u64 << (i & 63))) != 0;
            let wet = if is_silted {
                f64::from(wetness[i]).max(SILTED_WETNESS)
            } else {
                f64::from(wetness[i])
            };
            let humidity = world.runoff_mm(&sites[i]) / world.pet_mm(&sites[i]).max(1.0);
            let climate = (humidity / MARSH_RUNOFF).min(1.0);
            let p = world.point(&grid, i).map(|c| c / patch_rad);
            let rough = noise.fbm_sphere(p, 1.0, 5, 2.1, 0.55);
            let needed = MARSH_WETNESS.1.mul_add(rough, MARSH_WETNESS.0);
            if climate * wet > needed.max(DRIEST_MARSH) {
                *cover = Cover::Marsh;
            }
        });
}
