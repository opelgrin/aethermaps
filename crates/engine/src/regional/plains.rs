//! Level ground that streams can cross.
//!
//! Drainage crosses filled hollows in straight lines along the grid. Here they fall towards their
//! outlet instead, at a slope that varies from place to place. Streams follow the easiest way, and
//! so they wind and join like streams on real plains.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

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

/// Raises the ground of all hollows without water, so that every cell falls towards the sea, a lake
/// without outlet, or the edge of the grid. The surface of lakes stays level.
pub(super) fn level_out(world: &RegionSnapshot, variation: u64, surface: &mut Surface) {
    let climb = climbs(world, variation, surface);
    let height_m = &mut surface.height_m;
    let mut reached = vec![false; height_m.len()];
    // Bits of positive numbers sort like the numbers.
    let mut queue = BinaryHeap::new();
    let outlets = surface.geom.open_edges();
    for i in outlets.chain(surface.waters.sinks.iter().map(|&i| i as usize)) {
        if !std::mem::replace(&mut reached[i], true) {
            queue.push(Reverse((height_m[i].max(0.0).to_bits(), cell_u32(i))));
        }
    }
    for i in 0..height_m.len() {
        if surface.waters.cover[i] == Cover::Sea && !std::mem::replace(&mut reached[i], true) {
            queue.push(Reverse((0, cell_u32(i))));
        }
    }
    while let Some(Reverse((level, cell))) = queue.pop() {
        let level_m = f64::from_bits(level);
        surface
            .geom
            .for_each_neighbor(cell as usize, |n, distance_m| {
                if std::mem::replace(&mut reached[n], true) {
                    return;
                }
                let lowest_m = f64::from(climb[n]).mul_add(distance_m, level_m);
                height_m[n] = height_m[n].max(lowest_m);
                queue.push(Reverse((height_m[n].to_bits(), cell_u32(n))));
            });
    }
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
