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

/// Sentinel array indicating no temporary per-search harbour overrides.
pub(in crate::realms) const NO_EXTRA_HARBOURS: [usize; 2] = [usize::MAX; 2];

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
    road: Vec<bool>,
    /// Cells on a regional road (slower than a main road, faster than cross-country).
    regional_road: Vec<bool>,
    /// Adjacent river discharge (`m³/s`) on dry regional bank cells (`0.0` in river channels).
    /// When non-empty, `Travel` applies the river-valley foot bonus on dry banks rather than
    /// inside river-channel cells.
    bank_discharge: Vec<f32>,
    /// Precomputed 16-direction planar step durations (`days`) for `WITH_CLIMATE == true`.
    /// Finite `>= 0.0` values are same-medium steps; finite `< 0.0` values encode `-(km * ends)`
    /// for cardinal shore transitions so `harbour` stays dynamic; `INFINITY` means blocked/OOB.
    planar_edges: Vec<[f32; 16]>,
    /// Flat index deltas matching [`super::grid::OFFSETS`] on planar grids.
    planar_deltas: Option<[isize; 16]>,
}

impl<'a> Travel<'a> {
    pub(super) fn new(ground: &'a Ground, cfg: TravelConfig) -> Self {
        Self::with_bank_discharge(ground, cfg, Vec::new())
    }

    /// Builds a [`Travel`] graph with optional dry-bank river discharges for regional maps,
    /// constructing the planar edge-weight cache once.
    pub(super) fn with_bank_discharge(
        ground: &'a Ground,
        cfg: TravelConfig,
        bank_discharge: Vec<f32>,
    ) -> Self {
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
        let planar_deltas = ground.grid.planar_deltas();
        let mut travel = Self {
            ground,
            cfg,
            pace,
            half_crossing,
            boats,
            boat_cells,
            harbour: vec![false; n],
            road: vec![false; n],
            regional_road: vec![false; n],
            bank_discharge,
            planar_edges: Vec::new(),
            planar_deltas,
        };
        if travel.planar_deltas.is_some() {
            travel.rebuild_planar_edges();
        }
        travel
    }

    /// Whether any cell on the grid has a navigable river boat node.
    pub(super) const fn has_navigable_rivers(&self) -> bool {
        !self.boat_cells.is_empty()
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

    /// Marks a single cell as part of a main road and refreshes any affected cached planar edges.
    #[cfg(test)]
    pub(super) fn mark_main_road_cell(&mut self, cell: usize) {
        if !self.road[cell] {
            self.road[cell] = true;
            self.refresh_planar_edges_around(&[cell]);
        }
    }

    /// Marks cells from boolean masks as main or regional roads and refreshes affected cached
    /// planar edges in one pass.
    pub(super) fn mark_road_masks(
        &mut self,
        main_roads: &[bool],
        footprint_blocked: &[bool],
        world_roads: &[bool],
    ) {
        let mut changed = Vec::new();
        for c in 0..self.road.len() {
            if main_roads[c] || footprint_blocked[c] {
                if !self.road[c] {
                    self.road[c] = true;
                    changed.push(c);
                }
            } else if world_roads[c] && !self.regional_road[c] {
                self.regional_road[c] = true;
                changed.push(c);
            }
        }
        self.refresh_planar_edges_around(&changed);
    }

    /// Marks `from`, `to`, and any intermediate `via` cells of a `StepKind::Long` step as
    /// regional road so highway speed bonuses apply to 16-direction steps too.
    #[cfg(test)]
    pub(super) fn mark_regional_road_step(&mut self, from: usize, to: usize) {
        let mut changed = Vec::new();
        mark_step(self.ground, &mut self.regional_road, from, to, &mut changed);
        self.refresh_planar_edges_around(&changed);
    }

    /// Marks `from`, `to`, and any intermediate `via` cells of a `StepKind::Long` step as main
    /// road so highway speed bonuses apply to 16-direction steps too.
    pub(super) fn mark_main_road_step(&mut self, from: usize, to: usize) {
        let mut changed = Vec::new();
        mark_step(self.ground, &mut self.road, from, to, &mut changed);
        self.refresh_planar_edges_around(&changed);
    }

    fn rebuild_planar_edges(&mut self) {
        let n = self.pace.len();
        self.planar_edges = (0..n)
            .into_par_iter()
            .map(|cell| self.compute_planar_cell_edges(cell))
            .collect();
    }

    /// Marks the land cells of many regional road steps in one batch and refreshes cached planar
    /// edges once per affected cell.
    pub(in crate::realms) fn mark_regional_road_steps(
        &mut self,
        steps: impl IntoIterator<Item = (usize, usize)>,
    ) {
        let mut changed = Vec::new();
        for (from, to) in steps {
            mark_step(self.ground, &mut self.regional_road, from, to, &mut changed);
        }
        if !changed.is_empty() {
            self.refresh_planar_edges_around(&changed);
        }
    }

    /// Recomputes cached planar edges for every cell within `±2` of `changed` (the maximum reach
    /// of [`super::grid::OFFSETS`] and its `via` cells), deduplicating overlapping neighbourhoods.
    fn refresh_planar_edges_around(&mut self, changed: &[usize]) {
        if self.planar_edges.is_empty() || changed.is_empty() {
            return;
        }
        let (w, h) = (self.ground.grid.geom.w, self.ground.grid.geom.h);
        if changed.len() <= 8 {
            for &center in changed {
                let (cx, cy) = (center % w, center / w);
                let y0 = cy.saturating_sub(2);
                let y1 = (cy + 2).min(h - 1);
                let x0 = cx.saturating_sub(2);
                let x1 = (cx + 2).min(w - 1);
                for y in y0..=y1 {
                    for x in x0..=x1 {
                        let cell = y * w + x;
                        self.planar_edges[cell] = self.compute_planar_cell_edges(cell);
                    }
                }
            }
            return;
        }
        let mut dirty = vec![false; w * h];
        for &center in changed {
            let (cx, cy) = (center % w, center / w);
            let y0 = cy.saturating_sub(2);
            let y1 = (cy + 2).min(h - 1);
            let x0 = cx.saturating_sub(2);
            let x1 = (cx + 2).min(w - 1);
            for y in y0..=y1 {
                dirty[y * w + x0..=y * w + x1].fill(true);
            }
        }
        let updated: Vec<(usize, [f32; 16])> = dirty
            .par_iter()
            .enumerate()
            .filter_map(|(cell, &is_dirty)| {
                is_dirty.then(|| (cell, self.compute_planar_cell_edges(cell)))
            })
            .collect();
        for (cell, edges) in updated {
            self.planar_edges[cell] = edges;
        }
    }

    #[inline]
    pub(super) fn is_harbour(&self, cell: usize, extra: [usize; 2]) -> bool {
        self.harbour[cell] || cell == extra[0] || cell == extra[1]
    }

    #[inline]
    fn boarding_days_with(&self, cell: usize, extra: [usize; 2]) -> f32 {
        let (wild, city) = self.cfg.boarding_days;
        if self.is_harbour(cell, extra) {
            city
        } else {
            wild
        }
    }

    #[inline]
    fn river_boarding_days_with(&self, cell: usize, extra: [usize; 2]) -> f32 {
        if self.is_harbour(cell, extra) {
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

/// Marks the land cells of the step between two cells, and those that a long step passes,
/// recording any cells whose road flag changed.
fn mark_step(ground: &Ground, road: &mut [bool], from: usize, to: usize, changed: &mut Vec<usize>) {
    let mut mark = |cell: usize| {
        if !ground.water[cell] && !road[cell] {
            road[cell] = true;
            changed.push(cell);
        }
    };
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::realms::grid::TravelGrid;
    use crate::realms::ground::PlanarGroundInput;
    use crate::regional::Projection;

    #[test]
    fn planar_edge_cache_matches_uncached_steps_across_roads_and_harbours() {
        let (w, h) = (12, 10);
        let n = w * h;
        let grid = TravelGrid::planar(w, h, 1_000.0, Projection::new(40.0, 10.0));
        let mut elevation_m = vec![100.0_f32; n];
        let mut water = vec![false; n];
        let mut buildable = vec![true; n];
        let mut discharge_m3ps = vec![0.0_f32; n];
        let mut receiver = vec![NO_RECEIVER; n];
        for y in 0..h {
            for x in 0..w {
                let c = y * w + x;
                if x < 3 {
                    water[c] = true;
                    buildable[c] = false;
                    elevation_m[c] = -50.0;
                } else {
                    elevation_m[c] = 50.0 + (x * 15 + y * 5) as f32;
                }
                if x == 6 && y + 1 < h {
                    discharge_m3ps[c] = 400.0;
                    receiver[c] = cell_u32((y + 1) * w + x);
                }
            }
        }
        let ground = Ground::from_planar(PlanarGroundInput {
            grid,
            elevation_m,
            water,
            buildable,
            discharge_m3ps,
            receiver,
            drag: vec![1.2; n],
            ice_share: vec![0.0; n],
            relief_reach_m: 5_000.0,
        });
        let bank_q: Vec<f32> = (0..n)
            .map(|c| if c % w == 5 { 400.0 } else { 0.0 })
            .collect();
        let mut cached =
            Travel::with_bank_discharge(&ground, TravelConfig::regional(5_000.0), bank_q.clone());
        let mut uncached =
            Travel::with_bank_discharge(&ground, TravelConfig::regional(5_000.0), bank_q);
        uncached.planar_edges.clear();

        // Mark harbour, main road, and regional road steps; verify incremental refresh stays exact.
        cached.harbour[4 * w + 3] = true;
        uncached.harbour[4 * w + 3] = true;
        for t in [&mut cached, &mut uncached] {
            t.mark_main_road_step(5 * w + 4, 5 * w + 6);
            t.mark_regional_road_step(2 * w + 4, 3 * w + 6);
        }
        uncached.planar_edges.clear();

        for mode in [
            TravelMode::LandOnly,
            TravelMode::WaterOnly,
            TravelMode::Mixed,
        ] {
            for node in 0..cached.node_count() {
                let mut a = Vec::new();
                let mut b = Vec::new();
                cached.for_each_way_with_mode(node, Direction::RoundTrip, mode, |to, d| {
                    a.push((to, d.to_bits()));
                });
                uncached.for_each_way_with_mode(node, Direction::RoundTrip, mode, |to, d| {
                    b.push((to, d.to_bits()));
                });
                a.sort_unstable();
                b.sort_unstable();
                assert_eq!(a, b, "mismatch for mode={mode:?} node={node}");
            }
        }
    }
}
