//! Travel time in days over land, rivers, lakes, and the sea.
//!
//! People are on foot on land and afloat on water. A navigable river has room for both: its cell
//! is one node for its banks and another for its boats. Changing between the two takes time, and
//! so does wading or ferrying from one bank to the other.

mod config;
mod search;
mod steps;

use rayon::prelude::*;

use crate::math::{cell_u32, smoothstep};
use crate::noise::SphericalNoise;

use super::grid::StepKind;
use super::ground::{Ground, NO_RECEIVER, OPEN_SEA_KM};
use crate::grid::{EARTH_RADIUS_KM, to_f32};

pub(super) use config::NAVIGABLE_M3PS;
pub use config::TravelConfig;
pub(super) use search::{NOBODY, Search};

/// Seed of the random differences in speed. They belong to the land, so they are the same for every variation.
const UNEVEN_SEED: u64 = 0x7472_6176;

/// Which transport modes a search may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TravelMode {
    /// Foot, rivers, lakes, and sea with boarding/landing anywhere (catchments & exploratory pass).
    Mixed,
    /// Strictly on land; never enters open water or river-boat nodes.
    LandOnly,
    /// Strictly afloat between ports; boards/lands only at harbours via cardinal steps or rivers.
    WaterOnly,
}

/// Which way the time is counted. Only rivers have a faster direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    /// From everywhere to the start.
    Inbound,
    /// The mean of both directions.
    RoundTrip,
}

/// Travel times between neighbouring nodes. Nodes below [`Ground`]'s cell count are cells; the
/// rest are the boats of navigable rivers.
pub(super) struct Travel<'a> {
    pub(super) ground: &'a Ground,
    cfg: TravelConfig,
    /// Days per kilometre in each cell, infinite where nobody can go.
    pace: Vec<f32>,
    /// Half the time to cross the river in each cell (`days`), spent on each bank.
    half_crossing: Vec<f32>,
    /// Node of the boats in each navigable cell, or zero.
    boats: Vec<u32>,
    /// Cell of each boat node.
    boat_cells: Vec<u32>,
    /// Cells with a harbour.
    pub(super) harbour: Vec<bool>,
    /// Cells on a main road.
    pub(super) road: Vec<bool>,
    /// Cells on a regional road (slower than a main road, faster than cross-country).
    pub(super) regional_road: Vec<bool>,
    /// Adjacent river discharge (`m³/s`) on dry regional bank cells (`0.0` in river channels).
    /// When non-empty, `Travel` applies the river-valley foot bonus on dry banks rather than
    /// inside river-channel cells.
    bank_discharge: Vec<f32>,
}

impl<'a> Travel<'a> {
    pub(super) fn new(ground: &'a Ground, cfg: TravelConfig) -> Self {
        let n = ground.grid.len();
        let noise = SphericalNoise::new(UNEVEN_SEED);
        let pace = (0..n)
            .into_par_iter()
            .map(|c| {
                let uneven = noise.fbm_sphere(
                    ground.grid.unit(c),
                    EARTH_RADIUS_KM / cfg.uneven_km,
                    3,
                    2.0,
                    0.5,
                );
                pace(ground, &cfg, c) * (1.0 + cfg.unevenness * to_f32(uneven))
            })
            .collect();
        let half_crossing = ground
            .discharge_m3ps
            .par_iter()
            .map(|&q| {
                let (ford, widest) = cfg.crossing_range_m3ps;
                let width = ((q - ford) / (widest - ford)).clamp(0.0, 1.0).sqrt();
                0.5 * cfg.crossing_days * width
            })
            .collect();
        let mut boats = vec![0; n];
        let mut boat_cells = Vec::new();
        for (c, node) in boats.iter_mut().enumerate() {
            if ground.discharge_m3ps[c] >= cfg.navigable_m3ps && ground.receiver[c] != NO_RECEIVER {
                *node = cell_u32(n + boat_cells.len());
                boat_cells.push(cell_u32(c));
            }
        }
        Self {
            ground,
            cfg,
            pace,
            half_crossing,
            boats,
            boat_cells,
            harbour: vec![false; n],
            road: vec![false; n],
            regional_road: vec![false; n],
            bank_discharge: Vec::new(),
        }
    }

    /// Moves the river-valley foot bonus onto dry bank cells bordering wide rivers (regional maps).
    pub(super) fn set_bank_discharge(&mut self, bank_discharge: Vec<f32>) {
        self.bank_discharge = bank_discharge;
    }

    pub(super) const fn node_count(&self) -> usize {
        self.pace.len() + self.boat_cells.len()
    }

    /// Cell that `node` belongs to.
    #[inline]
    pub(super) fn cell_of(&self, node: usize) -> usize {
        let n = self.pace.len();
        if node < n {
            node
        } else {
            self.boat_cells[node - n] as usize
        }
    }

    /// Whether `node` is on the water.
    #[inline]
    pub(super) fn is_afloat(&self, node: usize) -> bool {
        node >= self.pace.len() || self.ground.water[node]
    }

    /// Whether boats can travel on the river in `cell`.
    pub(super) fn is_navigable(&self, cell: usize) -> bool {
        self.boats[cell] != 0
    }

    /// Speed on foot on level open land (`km/day`).
    pub(super) const fn land_km_per_day(&self) -> f32 {
        self.cfg.land_km_per_day
    }

    /// Marks `from`, `to`, and any intermediate `via` cells of a `StepKind::Long` step as
    /// regional road so highway speed bonuses apply to 16-direction steps too.
    pub(super) fn mark_regional_road_step(&mut self, from: usize, to: usize) {
        mark_step(self.ground, &mut self.regional_road, from, to);
    }

    /// Marks `from`, `to`, and any intermediate `via` cells of a `StepKind::Long` step as main
    /// road so highway speed bonuses apply to 16-direction steps too.
    pub(super) fn mark_main_road_step(&mut self, from: usize, to: usize) {
        mark_step(self.ground, &mut self.road, from, to);
    }

    #[inline]
    fn boarding_days(&self, cell: usize) -> f32 {
        let (wild, city) = self.cfg.boarding_days;
        if self.harbour[cell] { city } else { wild }
    }

    #[inline]
    fn river_boarding_days(&self, cell: usize) -> f32 {
        if self.harbour[cell] {
            self.cfg.river_boarding_days
        } else {
            self.cfg.boarding_days.0
        }
    }

    /// Fixed boarding/landing turnaround (`days`) for a cell treated as a port: sea/lake ports
    /// use `boarding_days.1`, while inland navigable river wharves use `river_boarding_days`.
    pub(super) fn port_turnaround_days(&self, cell: usize) -> f32 {
        if self.ground.touches_water(cell) || !self.is_navigable(cell) {
            self.cfg.boarding_days.1
        } else {
            self.cfg.river_boarding_days
        }
    }
}

/// Marks the land cells of the step between two cells, and those that a long step passes.
fn mark_step(ground: &Ground, road: &mut [bool], from: usize, to: usize) {
    let mut mark = |cell: usize| road[cell] |= !ground.water[cell];
    mark(from);
    mark(to);
    ground.grid.for_each_step(from, |step| {
        if step.to as usize == to && step.kind == StepKind::Long {
            step.via.iter().for_each(|&v| mark(v as usize));
        }
    });
}

/// Days per kilometre in `cell`, before random differences.
fn pace(ground: &Ground, cfg: &TravelConfig, cell: usize) -> f32 {
    if ground.water[cell] {
        let ice = ground.ice_share[cell];
        if ice >= cfg.closed_ice_share {
            return f32::INFINITY;
        }
        let out = smoothstep(
            f64::from(cfg.coast_km),
            f64::from(OPEN_SEA_KM),
            f64::from(ground.shore_km[cell]),
        );
        let drag = 1.0 + (cfg.open_sea_drag - 1.0) * to_f32(out);
        return drag / (1.0 - ice) / cfg.coast_km_per_day;
    }
    let (level, rough) = cfg.relief_range_m;
    let relief = ((ground.relief_m[cell] - level) / (rough - level)).clamp(0.0, 1.0);
    let cliff = if ground.buildable[cell] {
        1.0
    } else {
        cfg.cliff_drag
    };
    (1.0 + (cfg.mountain_drag - 1.0) * relief) * cliff * ground.drag[cell] / cfg.land_km_per_day
}
