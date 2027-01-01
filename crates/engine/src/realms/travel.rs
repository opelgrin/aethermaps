//! Travel time in days over land, rivers, lakes, and the sea.
//!
//! People are on foot on land and afloat on water. A navigable river has room for both: its cell
//! is one node for its banks and another for its boats. Changing between the two takes time, and
//! so does wading or ferrying from one bank to the other.

use rayon::prelude::*;

use crate::d8::FloodQueue;
use crate::math::{cell_u32, smoothstep};
use crate::noise::SphericalNoise;

use super::grid::{Step, StepKind};
use super::ground::{Ground, NO_RECEIVER, OPEN_SEA_KM, relief_scale};
use crate::grid::{EARTH_RADIUS_KM, to_f32};

/// Speeds, delays, and obstacles of pre-industrial travel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TravelConfig {
    /// Speed on foot on level land (`km/day`).
    pub land_km_per_day: f32,
    /// How many times slower the roughest mountains are.
    pub mountain_drag: f32,
    /// Relief (`m` over 40 km) at which land starts to slow travel, and at which it is roughest.
    pub relief_range_m: (f32, f32),
    /// How many times faster main roads are.
    pub road_gain: f32,
    /// Smallest river that carries boats (`m³/s`).
    pub navigable_m3ps: f32,
    /// Speed on a river with and against the current (`km/day`).
    pub river_km_per_day: (f32, f32),
    /// Fall of a river (`m/km`) at which rapids halve the speed.
    pub rapids_m_per_km: f32,
    /// River (`m³/s`) up to which there are fords, and from which a crossing takes longest.
    pub crossing_range_m3ps: (f32, f32),
    /// Longest crossing (`days`).
    pub crossing_days: f32,
    /// Speed on lakes and along coasts (`km/day`).
    pub coast_km_per_day: f32,
    /// How many times slower the open sea is, since few dare to sail it.
    pub open_sea_drag: f32,
    /// Distance from the shore (`km`) at which the open sea begins.
    pub coast_km: f32,
    /// Time to board or land (`days`) in the wild and in a sea/lake port.
    pub boarding_days: (f32, f32),
    /// Time to board or land (`days`) at a river wharf, where barges tie up directly.
    pub river_boarding_days: f32,
    /// Frozen share of the year from which the sea is closed.
    pub closed_ice_share: f32,
    /// Relative strength of small random differences, which hide the directions of the grid.
    pub unevenness: f32,
    /// Dimensionless land step grade (`m/m`, e.g. `0.055`) at which local slope doubles travel
    /// time. Zero disables per-step grade drag on coarse world grids.
    pub grade_reference: f32,
    /// Extra land pace multiplier on unbuildable steep cliffs (`!ground.buildable[cell]`).
    pub cliff_drag: f32,
}

impl Default for TravelConfig {
    fn default() -> Self {
        Self {
            land_km_per_day: 30.0,
            mountain_drag: 6.0,
            relief_range_m: (80.0, 1_200.0),
            road_gain: 1.5,
            navigable_m3ps: 300.0,
            river_km_per_day: (80.0, 30.0),
            rapids_m_per_km: 1.0,
            crossing_range_m3ps: (50.0, 5_000.0),
            crossing_days: 1.0,
            coast_km_per_day: 100.0,
            open_sea_drag: 4.0,
            coast_km: 100.0,
            boarding_days: (1.0, 0.55),
            river_boarding_days: 0.25,
            closed_ice_share: 0.9,
            unevenness: 0.25,
            grade_reference: 0.0,
            cliff_drag: 1.0,
        }
    }
}

impl TravelConfig {
    /// Travel parameters calibrated for a regional planar grid whose local relief is sampled at
    /// `relief_reach_m` (typically `5 km`) instead of the world grid's `40 km` reach.
    #[must_use]
    pub fn regional(relief_reach_m: f64) -> Self {
        let base = Self::default();
        let scale = to_f32(relief_scale(relief_reach_m));
        Self {
            mountain_drag: 8.0,
            relief_range_m: (base.relief_range_m.0 * scale, base.relief_range_m.1 * scale),
            // Regional maps render much smaller streams (~1–6 m³/s) and show individual river
            // crossings clearly, so ford/ferry delays begin at smaller discharges than on the
            // coarse world grid.
            crossing_range_m3ps: (15.0, 2_500.0),
            crossing_days: 1.0,
            grade_reference: 0.055,
            cliff_drag: 6.0,
            ..base
        }
    }
}

/// Wavelength of the random differences in speed (`km`) on globe and planar regional grids.
const UNEVEN_KM: f64 = 250.0;
const REGIONAL_UNEVEN_KM: f64 = 24.0;
/// Seed of these differences. They belong to the land, so they are the same for every variation.
const UNEVEN_SEED: u64 = 0x7472_6176;
/// Discharge (`m³/s`) at which river-valley land travel begins to benefit from gentle grades and
/// watered banks, and at which the full corridor bonus applies.
const VALLEY_RIVER_M3PS: (f32, f32) = (50.0, 300.0);
/// Speedup factor for travelling along a river valley or towpath on foot.
const VALLEY_GAIN: f32 = 1.2;
/// Share of desert/forest climate drag removed along a watered river valley.
const VALLEY_DRAG_RELIEF: f32 = 0.65;

/// Speedup factor for travelling along a regional road.
const REGIONAL_ROAD_GAIN: f32 = 1.3;
/// Remaining share of river-crossing delay when using an existing main or regional road bridge.
/// Encourages new regional roads and village spurs to converge on established crossings instead
/// of fording in parallel nearby, without erasing the river's barrier effect for market radii.
const MAIN_BRIDGE_CROSSING_SCALE: f32 = 0.2;
const REGIONAL_BRIDGE_CROSSING_SCALE: f32 = 0.4;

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
        let uneven_km = if ground.grid.cell_m().is_some() {
            REGIONAL_UNEVEN_KM
        } else {
            UNEVEN_KM
        };
        let pace = (0..n)
            .into_par_iter()
            .map(|c| {
                let uneven = noise.fbm_sphere(
                    ground.grid.unit(c),
                    EARTH_RADIUS_KM / uneven_km,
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
        if !self.ground.water[from] {
            self.regional_road[from] = true;
        }
        if !self.ground.water[to] {
            self.regional_road[to] = true;
        }
        let road = &mut self.regional_road;
        let water = &self.ground.water;
        self.ground.grid.for_each_step(from, |step| {
            if step.to as usize == to && step.kind == StepKind::Long {
                for &v in &step.via {
                    let v = v as usize;
                    if !water[v] {
                        road[v] = true;
                    }
                }
            }
        });
    }

    /// Marks `from`, `to`, and any intermediate `via` cells of a `StepKind::Long` step as main
    /// road so highway speed bonuses apply to 16-direction steps too.
    pub(super) fn mark_main_road_step(&mut self, from: usize, to: usize) {
        if !self.ground.water[from] {
            self.road[from] = true;
        }
        if !self.ground.water[to] {
            self.road[to] = true;
        }
        let road = &mut self.road;
        let water = &self.ground.water;
        self.ground.grid.for_each_step(from, |step| {
            if step.to as usize == to && step.kind == StepKind::Long {
                for &v in &step.via {
                    let v = v as usize;
                    if !water[v] {
                        road[v] = true;
                    }
                }
            }
        });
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
        let mut touches_water = false;
        self.ground.grid.for_each_step(cell, |step| {
            if step.kind == StepKind::Side && self.ground.water[step.to as usize] {
                touches_water = true;
            }
        });
        if touches_water || !self.is_navigable(cell) {
            self.cfg.boarding_days.1
        } else {
            self.cfg.river_boarding_days
        }
    }

    /// Calls `visit(neighbor, days)` for every node next to `node`.
    #[inline]
    pub(super) fn for_each_way(
        &self,
        node: usize,
        direction: Direction,
        visit: impl FnMut(u32, f32),
    ) {
        self.for_each_way_mode::<true>(node, direction, TravelMode::Mixed, visit);
    }

    /// Calls `visit(neighbor, days)` for every node next to `node` allowed by `mode`.
    #[inline]
    pub(super) fn for_each_way_with_mode(
        &self,
        node: usize,
        direction: Direction,
        mode: TravelMode,
        visit: impl FnMut(u32, f32),
    ) {
        self.for_each_way_mode::<true>(node, direction, mode, visit);
    }

    /// Like [`Self::for_each_way`], restricting traversal to `mode` and optionally dropping
    /// climate drag / open water (`WITH_CLIMATE == false`).
    #[inline]
    fn for_each_way_mode<const WITH_CLIMATE: bool>(
        &self,
        node: usize,
        direction: Direction,
        mode: TravelMode,
        mut visit: impl FnMut(u32, f32),
    ) {
        match mode {
            TravelMode::LandOnly => {
                if !self.is_afloat(node) {
                    self.visit_land_steps::<WITH_CLIMATE>(self.cell_of(node), &mut visit);
                }
            }
            TravelMode::WaterOnly => {
                self.visit_water_only::<WITH_CLIMATE>(node, direction, &mut visit);
            }
            TravelMode::Mixed => {
                self.visit_mixed::<WITH_CLIMATE>(node, direction, &mut visit);
            }
        }
    }

    #[inline]
    fn visit_land_steps<const WITH_CLIMATE: bool>(
        &self,
        cell: usize,
        visit: &mut impl FnMut(u32, f32),
    ) {
        self.ground.grid.for_each_step(cell, |step| {
            if self.ground.water[step.to as usize] {
                return;
            }
            let days = self.step_days(cell, &step, WITH_CLIMATE);
            if days.is_finite() {
                visit(step.to, days);
            }
        });
    }

    #[inline]
    fn visit_water_only<const WITH_CLIMATE: bool>(
        &self,
        node: usize,
        direction: Direction,
        visit: &mut impl FnMut(u32, f32),
    ) {
        let cell = self.cell_of(node);
        let on_river = node >= self.pace.len();
        if on_river {
            if self.harbour[cell] {
                visit(cell_u32(cell), self.river_boarding_days(cell));
            }
        } else if !self.is_afloat(node) {
            if !self.harbour[cell] {
                return;
            }
            if self.boats[cell] != 0 {
                visit(self.boats[cell], self.river_boarding_days(cell));
            }
            self.ground.grid.for_each_step(cell, |step| {
                let to = step.to as usize;
                if step.kind == StepKind::Side && self.ground.water[to] {
                    let days = self.step_days(cell, &step, WITH_CLIMATE);
                    if days.is_finite() {
                        visit(step.to, days);
                    }
                }
            });
            return;
        }
        self.ground.grid.for_each_step(cell, |step| {
            let to = step.to as usize;
            if step.kind != StepKind::Long
                && (on_river || self.boats[to] != 0)
                && self.ground.linked(cell, to)
            {
                let next = if self.ground.water[to] {
                    step.to
                } else {
                    self.boats[to]
                };
                if next != 0 {
                    let downstream = self.ground.receiver[cell] == step.to;
                    visit(
                        next,
                        self.river_days(cell, to, step.km, downstream, direction),
                    );
                }
            }
            if !on_river {
                let entering_port =
                    !self.ground.water[to] && step.kind == StepKind::Side && self.harbour[to];
                if self.ground.water[to] || entering_port {
                    let days = self.step_days(cell, &step, WITH_CLIMATE);
                    if days.is_finite() {
                        visit(step.to, days);
                    }
                }
            }
        });
    }

    #[inline]
    fn visit_mixed<const WITH_CLIMATE: bool>(
        &self,
        node: usize,
        direction: Direction,
        visit: &mut impl FnMut(u32, f32),
    ) {
        let cell = self.cell_of(node);
        let afloat = self.is_afloat(node);
        let on_river = node >= self.pace.len();
        if on_river {
            visit(cell_u32(cell), self.river_boarding_days(cell));
        } else if self.boats[cell] != 0 {
            visit(self.boats[cell], self.river_boarding_days(cell));
        }
        self.ground.grid.for_each_step(cell, |step| {
            let to = step.to as usize;
            if !WITH_CLIMATE && self.ground.water[to] {
                return;
            }
            if afloat && step.kind != StepKind::Long && (on_river || self.boats[to] != 0) {
                let next = if self.ground.water[to] {
                    step.to
                } else {
                    self.boats[to]
                };
                if next != 0 && self.ground.linked(cell, to) {
                    let downstream = self.ground.receiver[cell] == step.to;
                    visit(
                        next,
                        self.river_days(cell, to, step.km, downstream, direction),
                    );
                }
            }
            if !on_river {
                let days = self.step_days(cell, &step, WITH_CLIMATE);
                if days.is_finite() {
                    visit(step.to, days);
                }
            }
        });
    }

    /// Days between two cells of a river, `downstream` if it flows from `from` to `to`.
    fn river_days(
        &self,
        from: usize,
        to: usize,
        km: f32,
        downstream: bool,
        direction: Direction,
    ) -> f32 {
        let (with, against) = self.cfg.river_km_per_day;
        let fall_m =
            (self.ground.elevation_m[from].max(0.0) - self.ground.elevation_m[to].max(0.0)).abs();
        let rapids = 1.0 + (fall_m / km / self.cfg.rapids_m_per_km).powi(2);
        let days_per_km = match direction {
            Direction::RoundTrip => 0.5 / with + 0.5 / against,
            // The traveller comes from `to`.
            Direction::Inbound if downstream => 1.0 / against,
            Direction::Inbound => 1.0 / with,
        };
        km * days_per_km * rapids
    }

    /// Days per kilometre in `cell`, optionally without climate drag.
    #[inline]
    fn cell_pace(&self, cell: usize, with_climate: bool) -> f32 {
        if with_climate || self.ground.water[cell] {
            self.pace[cell]
        } else {
            self.pace[cell] / self.ground.drag[cell].max(1.0)
        }
    }

    /// Days for a step that starts on foot on land or by boat on open water.
    #[inline]
    fn step_days(&self, from: usize, step: &Step, with_climate: bool) -> f32 {
        let to = step.to as usize;
        let via = step.via.map(|v| v as usize);
        let water = &self.ground.water;
        let (pace_from, pace_to) = (
            self.cell_pace(from, with_climate),
            self.cell_pace(to, with_climate),
        );
        let ends = f32::midpoint(pace_from, pace_to);
        if water[from] != water[to] {
            let land = if water[from] { to } else { from };
            return if step.kind == StepKind::Side {
                step.km * ends + self.boarding_days(land)
            } else {
                f32::INFINITY
            };
        }
        let on_land = !water[from];
        let (mean, mut crossing) = match step.kind {
            StepKind::Side => (ends, 0.0),
            StepKind::Corner => {
                if via.iter().all(|&v| water[v] == on_land)
                    && self.is_water_at_corner(from, to, via) == on_land
                {
                    return f32::INFINITY;
                }
                // Two slow cells that meet at the corner leave no gap between them.
                let gap = self
                    .cell_pace(via[0], with_climate)
                    .min(self.cell_pace(via[1], with_climate));
                let gap = if gap.is_finite() { gap } else { ends };
                let passes_river = on_land && self.ground.linked(via[0], via[1]);
                let river = self.half_crossing[via[0]].min(self.half_crossing[via[1]]);
                (
                    f32::midpoint(ends, ends.max(gap)),
                    if passes_river { 2.0 * river } else { 0.0 },
                )
            }
            StepKind::Long => {
                let blocked = |&v: &usize| {
                    water[v] == on_land
                        || self.half_crossing[v] > 0.0
                        || (on_land && self.cfg.grade_reference > 0.0 && !self.ground.buildable[v])
                };
                if via.iter().any(blocked) {
                    return f32::INFINITY;
                }
                let middle = f32::midpoint(
                    self.cell_pace(via[0], with_climate),
                    self.cell_pace(via[1], with_climate),
                );
                (f32::midpoint(ends, middle), 0.0)
            }
        };
        let mut pace = mean;
        if on_land {
            let (a, b) = (self.half_crossing[from], self.half_crossing[to]);
            // Along a river, travellers stay on their bank and benefit from gentle valley grades,
            // towpaths, and watered/cleared corridors without weakening perpendicular crossings.
            // On regional maps (`bank_discharge` populated), the bonus sits on dry bank cells
            // beside the river rather than inside wetted river-channel cells.
            if self.ground.linked(from, to) {
                crossing += (a - b).abs();
                if with_climate && step.kind != StepKind::Long && self.bank_discharge.is_empty() {
                    let q = self.ground.discharge_m3ps[from].min(self.ground.discharge_m3ps[to]);
                    apply_valley_bonus(&mut pace, self.ground, from, to, q);
                }
            } else {
                crossing += a + b;
                if with_climate
                    && step.kind != StepKind::Long
                    && !self.bank_discharge.is_empty()
                    && crossing == 0.0
                {
                    let q = self.bank_discharge[from].min(self.bank_discharge[to]);
                    apply_valley_bonus(&mut pace, self.ground, from, to, q);
                }
            }
            if self.cfg.grade_reference > 0.0 {
                let climb_m = (self.ground.elevation_m[to].max(0.0)
                    - self.ground.elevation_m[from].max(0.0))
                .abs();
                let grade = climb_m / (step.km * 1_000.0).max(1.0);
                let grade_drag = (1.0 + (grade / self.cfg.grade_reference).powi(2)).min(16.0);
                pace *= grade_drag;
            }
            let on_main = self.road[from]
                && self.road[to]
                && (step.kind != StepKind::Long || via.iter().all(|&v| self.road[v]));
            let on_reg = (self.road[from] || self.regional_road[from])
                && (self.road[to] || self.regional_road[to])
                && (step.kind != StepKind::Long
                    || via.iter().all(|&v| self.road[v] || self.regional_road[v]));
            if on_main {
                pace /= self.cfg.road_gain;
                crossing *= MAIN_BRIDGE_CROSSING_SCALE;
            } else if on_reg {
                pace /= REGIONAL_ROAD_GAIN;
                crossing *= REGIONAL_BRIDGE_CROSSING_SCALE;
            }
        }
        step.km * pace + crossing
    }

    /// Whether the corner where land touches land and water touches water lies below the sea.
    fn is_water_at_corner(&self, from: usize, to: usize, via: [usize; 2]) -> bool {
        [from, to, via[0], via[1]]
            .iter()
            .map(|&c| self.ground.elevation_m[c])
            .sum::<f32>()
            < 0.0
    }
}

/// Applies the river-valley foot speedup and climate-drag relief along watered river corridors.
#[inline]
fn apply_valley_bonus(pace: &mut f32, ground: &Ground, from: usize, to: usize, q: f32) {
    let valley =
        ((q - VALLEY_RIVER_M3PS.0) / (VALLEY_RIVER_M3PS.1 - VALLEY_RIVER_M3PS.0)).clamp(0.0, 1.0);
    if valley > 0.0 {
        *pace /= 1.0 + (VALLEY_GAIN - 1.0) * valley;
        let drag = f32::midpoint(ground.drag[from], ground.drag[to]).max(1.0);
        let eased = 1.0 + (1.0 - VALLEY_DRAG_RELIEF * valley) * (drag - 1.0);
        *pace *= eased / drag;
    }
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

/// Node or label that is not set.
pub(super) const NOBODY: u32 = u32::MAX;

/// Shortest times from a set of starts, with buffers that are reused between searches.
///
/// Times are stored so that zeroed memory means "not reached": the system hands out such memory
/// without touching it, which keeps many small searches on a large grid cheap.
pub(super) struct Search {
    time_bits: Vec<u32>,
    parent: Vec<u32>,
    reached: Vec<u32>,
    queue: FloodQueue,
}

const UNREACHED_BITS: u32 = f32::INFINITY.to_bits();

impl Search {
    pub(super) fn new(travel: &Travel<'_>) -> Self {
        Self {
            time_bits: vec![0; travel.node_count()],
            parent: vec![0; travel.node_count()],
            reached: Vec::new(),
            queue: FloodQueue::default(),
        }
    }

    /// Days to `node`, infinite if it was not reached.
    #[inline]
    pub(super) fn days(&self, node: usize) -> f32 {
        f32::from_bits(self.time_bits[node] ^ UNREACHED_BITS)
    }

    /// Node before `node` on the way from the start; starts lead to themselves.
    #[inline]
    pub(super) fn parent(&self, node: usize) -> usize {
        self.parent[node] as usize
    }

    /// Nodes in the order they were reached, nearest first.
    pub(super) fn reached(&self) -> &[u32] {
        &self.reached
    }

    /// Finds the shortest path from `start` to `goal` within `max_days` using `mode`.
    pub(super) fn run_to_with_mode(
        &mut self,
        travel: &Travel<'_>,
        start: usize,
        goal: usize,
        direction: Direction,
        mode: TravelMode,
        max_days: f32,
    ) -> bool {
        self.clear();
        self.time_bits[start] = UNREACHED_BITS;
        self.parent[start] = cell_u32(start);
        self.queue.push(0.0, cell_u32(start));
        while let Some((days, node)) = self.queue.pop() {
            let at = node as usize;
            if days > self.days(at) {
                continue;
            }
            self.reached.push(node);
            if at == goal {
                return true;
            }
            if mode == TravelMode::WaterOnly && at != start && !travel.is_afloat(at) {
                continue;
            }
            travel.for_each_way_mode::<true>(at, direction, mode, |next, step_days| {
                let n = next as usize;
                let total = days + step_days;
                if total <= max_days && total < f32::from_bits(self.time_bits[n] ^ UNREACHED_BITS) {
                    self.time_bits[n] = total.to_bits() ^ UNREACHED_BITS;
                    self.parent[n] = node;
                    self.queue.push(total, next);
                }
            });
        }
        false
    }

    /// Finds the shortest path from `start` to `goal` within `max_days`, stopping as soon as
    /// `goal` is settled. Returns whether `goal` was reached.
    #[cfg(test)]
    pub(super) fn run_to(
        &mut self,
        travel: &Travel<'_>,
        start: usize,
        goal: usize,
        direction: Direction,
        max_days: f32,
    ) -> bool {
        self.run_to_with_mode(travel, start, goal, direction, TravelMode::Mixed, max_days)
    }

    /// Finds the nearest node to `start` within `max_days` that `is_goal` accepts, and the shortest
    /// path to it. A step counts as `weigh(from, to, days)`, which must not be less than zero and
    /// closes the way if it is infinite.
    pub(super) fn run_to_first(
        &mut self,
        travel: &Travel<'_>,
        start: usize,
        direction: Direction,
        max_days: f32,
        weigh: impl Fn(usize, usize, f32) -> f32,
        is_goal: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        self.clear();
        self.time_bits[start] = UNREACHED_BITS;
        self.parent[start] = cell_u32(start);
        self.queue.push(0.0, cell_u32(start));
        while let Some((days, node)) = self.queue.pop() {
            let at = node as usize;
            if days > self.days(at) {
                continue;
            }
            self.reached.push(node);
            if is_goal(at) {
                return Some(at);
            }
            travel.for_each_way(at, direction, |next, step_days| {
                let n = next as usize;
                let total = days + weigh(at, n, step_days);
                if total <= max_days && total < f32::from_bits(self.time_bits[n] ^ UNREACHED_BITS) {
                    self.time_bits[n] = total.to_bits() ^ UNREACHED_BITS;
                    self.parent[n] = node;
                    self.queue.push(total, next);
                }
            });
        }
        None
    }

    /// Finds all nodes within `max_days` of the starts, passing only through those that `enter`.
    pub(super) fn run(
        &mut self,
        travel: &Travel<'_>,
        starts: impl IntoIterator<Item = usize>,
        direction: Direction,
        max_days: f32,
        enter: impl Fn(usize) -> bool,
    ) {
        self.run_mode::<true>(
            travel,
            starts,
            direction,
            TravelMode::Mixed,
            max_days,
            enter,
        );
    }

    /// Like [`Self::run`], restricting steps to `mode`.
    pub(super) fn run_with_mode(
        &mut self,
        travel: &Travel<'_>,
        starts: impl IntoIterator<Item = usize>,
        direction: Direction,
        mode: TravelMode,
        max_days: f32,
        enter: impl Fn(usize) -> bool,
    ) {
        self.run_mode::<true>(travel, starts, direction, mode, max_days, enter);
    }

    /// Like [`Self::run`], using terrain relief and river crossings without climate drag.
    pub(super) fn run_terrain(
        &mut self,
        travel: &Travel<'_>,
        starts: impl IntoIterator<Item = usize>,
        direction: Direction,
        max_days: f32,
        enter: impl Fn(usize) -> bool,
    ) {
        self.run_mode::<false>(
            travel,
            starts,
            direction,
            TravelMode::Mixed,
            max_days,
            enter,
        );
    }

    fn run_mode<const WITH_CLIMATE: bool>(
        &mut self,
        travel: &Travel<'_>,
        starts: impl IntoIterator<Item = usize>,
        direction: Direction,
        mode: TravelMode,
        max_days: f32,
        enter: impl Fn(usize) -> bool,
    ) {
        self.clear();
        for start in starts {
            self.time_bits[start] = UNREACHED_BITS;
            self.parent[start] = cell_u32(start);
            self.queue.push(0.0, cell_u32(start));
        }
        while let Some((days, node)) = self.queue.pop() {
            let at = node as usize;
            if days > self.days(at) {
                continue;
            }
            self.reached.push(node);
            if !enter(at) {
                continue;
            }
            if mode == TravelMode::WaterOnly && self.parent(at) != at && !travel.is_afloat(at) {
                continue;
            }
            travel.for_each_way_mode::<WITH_CLIMATE>(at, direction, mode, |next, step_days| {
                let total = days + step_days;
                let n = next as usize;
                if total <= max_days && total < f32::from_bits(self.time_bits[n] ^ UNREACHED_BITS) {
                    self.time_bits[n] = total.to_bits() ^ UNREACHED_BITS;
                    self.parent[n] = node;
                    self.queue.push(total, next);
                }
            });
        }
    }

    /// Start that each node was reached from, or [`NOBODY`].
    pub(super) fn origins(&self) -> Vec<u32> {
        let mut origin = vec![NOBODY; self.time_bits.len()];
        for &node in &self.reached {
            let n = node as usize;
            let parent = self.parent(n);
            origin[n] = if parent == n { node } else { origin[parent] };
        }
        origin
    }

    fn clear(&mut self) {
        // Every node with a time was reached, or is still queued if the search stopped at a goal.
        for node in self.reached.drain(..).chain(self.queue.drain_indices()) {
            self.time_bits[node as usize] = 0;
        }
    }
}
