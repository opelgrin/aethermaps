//! River discharge of a region.
//!
//! The world drains each of its cells into one neighbour. In a region the same land is split by
//! ridges, so small catchments differ. Gauges on the main rivers make up for it: the runoff of the
//! land between two gauges is scaled until the lower one shows the discharge of the world.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use rayon::prelude::*;

use crate::climate::MM_YR_M2_TO_M3PS;
use crate::erosion::DrainageNetwork;
use crate::math::cell_u32;

use super::frame::MapGrid;
use super::snapshot::RegionSnapshot;
use super::terrain::Surface;
use super::trunks::Course;
use super::warp::Bends;
use super::water::curve;

/// Least and greatest change of the runoff between two gauges.
const RUNOFF_CHANGE: (f64, f64) = (0.25, 4.0);
/// Cells that do not drain to a gauge.
const NO_GAUGE: u32 = u32::MAX;

/// A place on a main river, and its discharge in the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Gauge {
    pub(super) cell: u32,
    pub(super) discharge_m3ps: f64,
    /// Level of the river (`m`).
    pub(super) bed_m: f64,
}

/// Gauges where main rivers pass from one world cell to the next, at least `inset` cells inside the
/// edges of `grid`.
pub(super) fn gauges(world: &RegionSnapshot, grid: &MapGrid, inset: usize) -> Vec<Gauge> {
    let bends = Bends::new(world.world_cell_rad);
    let octaves = bends.octaves(grid.cell_m / crate::grid::EARTH_RADIUS_M);
    let mut gauges = Vec::new();
    for river in &world.rivers {
        for (segment, ends) in river.points.windows(2).enumerate() {
            if ends[0].course != Course::Valley {
                continue;
            }
            let place = bends.ragged(curve(&river.points, segment, 0.5), octaves);
            let (east_m, north_m) = world.projection.to_map(place);
            if let Some(cell) = grid.cell_at(east_m, north_m, inset) {
                gauges.push(Gauge {
                    cell: cell_u32(cell),
                    discharge_m3ps: ends[0].discharge_m3ps,
                    bed_m: f64::midpoint(ends[0].bed_m, ends[1].bed_m),
                });
            }
        }
    }
    gauges
}

/// Runoff of every cell of the working area (`m³/s`).
pub(super) fn own_runoff(world: &RegionSnapshot, surface: &Surface) -> Vec<f64> {
    let to_m3ps = MM_YR_M2_TO_M3PS * surface.grid.cell_m.powi(2);
    surface
        .sites
        .par_iter()
        .map(|site| world.runoff_mm(site) * to_m3ps)
        .collect()
}

/// Rivers of the working area.
pub(super) struct Flow {
    pub(super) network: DrainageNetwork,
    /// Discharge of every cell (`m³/s`).
    pub(super) discharge_m3ps: Vec<f64>,
}

/// Finds the way and discharge of all rivers.
pub(super) fn route(world: &RegionSnapshot, surface: &Surface) -> Flow {
    let mut runoff = own_runoff(world, surface);
    let (_, network) = surface.drainage();

    let mut inflow = vec![0.0; runoff.len()];
    for entry in &surface.waters.inflows {
        inflow[entry.cell as usize] += entry.discharge_m3ps;
    }
    let mut gauges = gauges(world, &surface.grid, 1);
    gauges.retain(|gauge| surface.waters.cover[gauge.cell as usize].has_rivers());
    match_gauges(&network, &gauges, &mut runoff, &mut inflow);
    for (own, inflow) in runoff.iter_mut().zip(inflow) {
        *own += inflow;
    }
    Flow {
        discharge_m3ps: downstream_sums(&network, runoff),
        network,
    }
}

/// Adds up a quantity along rivers in parallel over basin waves (deterministic donor gather).
fn downstream_sums(network: &DrainageNetwork, mut amount: Vec<f64>) -> Vec<f64> {
    let bits = AtomicU64::from_mut_slice(bytemuck::cast_slice_mut::<f64, u64>(&mut amount));
    network.for_each_wave_upstream(|chunk| {
        for &u_u32 in chunk {
            let u = u_u32 as usize;
            let mut sum = f64::from_bits(bits[u].load(Ordering::Relaxed));
            network.for_each_donor(u, |d| {
                sum += f64::from_bits(bits[d].load(Ordering::Relaxed));
            });
            bits[u].store(sum.to_bits(), Ordering::Relaxed);
        }
    });
    for &outlet_u32 in network.outlet_roots() {
        let outlet = outlet_u32 as usize;
        let mut sum = f64::from_bits(bits[outlet].load(Ordering::Relaxed));
        network.for_each_donor(outlet, |d| {
            sum += f64::from_bits(bits[d].load(Ordering::Relaxed));
        });
        bits[outlet].store(sum.to_bits(), Ordering::Relaxed);
    }
    amount
}

/// Scales `runoff` so that gauges show the discharge of the world. Where even the least runoff is
/// too much, the rest is taken out of the river: that is what lakes upstream lose to the air.
fn match_gauges(
    network: &DrainageNetwork,
    gauges: &[Gauge],
    runoff: &mut [f64],
    inflow: &mut [f64],
) {
    const CHUNK: usize = 65_536;
    let mut gauge_at = vec![NO_GAUGE; runoff.len()];
    for (i, gauge) in gauges.iter().enumerate() {
        gauge_at[gauge.cell as usize] = cell_u32(i);
    }
    // First gauge downstream of every cell, itself included.
    let mut below = gauge_at.clone();
    let below_atom = AtomicU32::from_mut_slice(&mut below);
    network.for_each_wave_downstream(|chunk| {
        for &cell_u32 in chunk.iter().rev() {
            let cell = cell_u32 as usize;
            if below_atom[cell].load(Ordering::Relaxed) == NO_GAUGE
                && let Some(next) = network.downstream(cell)
            {
                let next_gauge = below_atom[next].load(Ordering::Relaxed);
                if next_gauge != NO_GAUGE {
                    below_atom[cell].store(next_gauge, Ordering::Relaxed);
                }
            }
        }
    });
    // Runoff of the land between gauges, and rivers that enter there (deterministic chunk sum).
    let gauge_count = gauges.len();
    let partials: Vec<Vec<(f64, f64)>> = below
        .par_chunks(CHUNK)
        .zip(runoff.par_chunks(CHUNK))
        .zip(inflow.par_chunks(CHUNK))
        .map(|((b_chunk, r_chunk), i_chunk)| {
            let mut local = vec![(0.0_f64, 0.0_f64); gauge_count];
            for ((&gauge, &r), &inf) in b_chunk.iter().zip(r_chunk).zip(i_chunk) {
                if gauge != NO_GAUGE {
                    let sums = &mut local[gauge as usize];
                    sums.0 += r;
                    sums.1 += inf;
                }
            }
            local
        })
        .collect();
    let mut between = vec![(0.0_f64, 0.0_f64); gauge_count];
    for part in partials {
        for (dst, src) in between.iter_mut().zip(part) {
            dst.0 += src.0;
            dst.1 += src.1;
        }
    }
    let mut change = vec![1.0_f64; gauges.len()];
    for &cell in &network.order {
        let gauge = gauge_at[cell as usize];
        if gauge == NO_GAUGE {
            continue;
        }
        let i = gauge as usize;
        let (land, rivers) = between[i];
        let wanted = gauges[i].discharge_m3ps - rivers;
        if land > 0.0 {
            change[i] = (wanted / land).clamp(RUNOFF_CHANGE.0, RUNOFF_CHANGE.1);
        }
        let excess = (change[i] * land - wanted).max(0.0);
        inflow[cell as usize] -= excess;
        let shown = change[i] * land + rivers - excess;
        if let Some(next) = network.downstream(cell as usize)
            && below[next] != NO_GAUGE
        {
            between[below[next] as usize].1 += shown;
        }
    }
    runoff
        .par_iter_mut()
        .zip(&below)
        .filter(|(_, gauge)| **gauge != NO_GAUGE)
        .for_each(|(own, &gauge)| *own *= change[gauge as usize]);
}
