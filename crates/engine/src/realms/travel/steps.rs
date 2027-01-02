//! The steps between neighbouring nodes, and how long each takes.

use super::super::grid::{Step, StepKind};
use super::super::ground::Ground;
use super::{Direction, NO_EXTRA_HARBOURS, Travel, TravelMode};
use crate::math::cell_u32;

/// Discharge (`m³/s`) at which river-valley land travel begins to benefit from gentle grades and
/// watered banks, and at which the full corridor bonus applies.
const VALLEY_RIVER_M3PS: (f32, f32) = (50.0, 300.0);
/// Speedup factor for travelling along a river valley or towpath on foot.
const VALLEY_GAIN: f32 = 1.2;
/// Share of desert/forest climate drag removed along a watered river valley.
const VALLEY_DRAG_RELIEF: f32 = 0.65;
/// Most that a steep slope slows travel.
const STEEPEST_GRADE_DRAG: f32 = 16.0;

impl Travel<'_> {
    /// Calls `visit(neighbor, days)` for every node next to `node`.
    #[inline]
    pub(in crate::realms) fn for_each_way(
        &self,
        node: usize,
        direction: Direction,
        visit: impl FnMut(u32, f32),
    ) {
        self.for_each_way_mode::<true>(
            node,
            direction,
            TravelMode::Mixed,
            NO_EXTRA_HARBOURS,
            visit,
        );
    }

    /// Calls `visit(neighbor, days)` for every node next to `node` allowed by `mode`.
    #[inline]
    pub(in crate::realms) fn for_each_way_with_mode(
        &self,
        node: usize,
        direction: Direction,
        mode: TravelMode,
        visit: impl FnMut(u32, f32),
    ) {
        self.for_each_way_mode::<true>(node, direction, mode, NO_EXTRA_HARBOURS, visit);
    }

    /// Like [`Self::for_each_way`], restricting traversal to `mode`, treating `extra_harbours` as
    /// temporary harbours, and optionally dropping climate drag / open water (`WITH_CLIMATE == false`).
    #[inline]
    pub(super) fn for_each_way_mode<const WITH_CLIMATE: bool>(
        &self,
        node: usize,
        direction: Direction,
        mode: TravelMode,
        extra_harbours: [usize; 2],
        mut visit: impl FnMut(u32, f32),
    ) {
        match mode {
            TravelMode::LandOnly => {
                if !self.is_afloat(node) {
                    self.visit_land_steps::<WITH_CLIMATE>(self.cell_of(node), &mut visit);
                }
            }
            TravelMode::WaterOnly => {
                self.visit_water_only::<WITH_CLIMATE>(node, direction, extra_harbours, &mut visit);
            }
            TravelMode::Mixed => {
                self.visit_mixed::<WITH_CLIMATE>(node, direction, extra_harbours, &mut visit);
            }
        }
    }

    /// Computes the 16 cached outgoing step durations (`days`) for a planar cell (`WITH_CLIMATE`).
    pub(super) fn compute_planar_cell_edges(&self, cell: usize) -> [f32; 16] {
        let mut out = [f32::INFINITY; 16];
        let water = &self.ground.water;
        let from_water = water[cell];
        self.ground.grid.for_each_planar_step(cell, |i, step| {
            let to = step.to as usize;
            if from_water == water[to] {
                out[i] = self.step_days(cell, &step, true);
            } else if step.kind == StepKind::Side {
                let ends = f32::midpoint(self.pace[cell], self.pace[to]);
                let base = step.km * ends;
                if base.is_finite() {
                    // Negative finite sentinel: caller adds dynamic `boarding_days(land)`.
                    out[i] = -base;
                }
            }
        });
        out
    }

    /// Index offsets and cached durations of the steps that leave `cell`, encoded as in
    /// [`Self::compute_planar_cell_edges`]; `None` on the globe and for travel without climate.
    #[inline]
    fn cached_edges<const WITH_CLIMATE: bool>(
        &self,
        cell: usize,
    ) -> Option<(&[isize; 16], &[f32; 16])> {
        if !WITH_CLIMATE {
            return None;
        }
        self.planar_deltas.as_ref().zip(self.planar_edges.get(cell))
    }

    #[inline]
    fn visit_land_steps<const WITH_CLIMATE: bool>(
        &self,
        cell: usize,
        visit: &mut impl FnMut(u32, f32),
    ) {
        if let Some((deltas, edges)) = self.cached_edges::<WITH_CLIMATE>(cell) {
            for i in 0..16 {
                let d = edges[i];
                if d >= 0.0 && d.is_finite() {
                    visit(cell_u32(cell.wrapping_add_signed(deltas[i])), d);
                }
            }
            return;
        }
        self.ground.grid.for_each_step(cell, |step| {
            if !self.ground.water[step.to as usize] {
                self.visit_step::<WITH_CLIMATE>(cell, &step, visit);
            }
        });
    }

    #[inline]
    fn visit_water_only<const WITH_CLIMATE: bool>(
        &self,
        node: usize,
        direction: Direction,
        extra_harbours: [usize; 2],
        visit: &mut impl FnMut(u32, f32),
    ) {
        let cell = self.cell_of(node);
        let on_river = node >= self.pace.len();
        if on_river {
            if self.is_harbour(cell, extra_harbours) {
                visit(
                    cell_u32(cell),
                    self.river_boarding_days_with(cell, extra_harbours),
                );
            }
        } else if !self.is_afloat(node) {
            if !self.is_harbour(cell, extra_harbours) {
                return;
            }
            if self.boats[cell] != 0 {
                visit(
                    self.boats[cell],
                    self.river_boarding_days_with(cell, extra_harbours),
                );
            }
            if let Some((deltas, edges)) = self.cached_edges::<WITH_CLIMATE>(cell) {
                let board = self.boarding_days_with(cell, extra_harbours);
                for i in 0..4 {
                    let d = edges[i];
                    if d < 0.0 && d.is_finite() {
                        visit(cell_u32(cell.wrapping_add_signed(deltas[i])), -d + board);
                    }
                }
                return;
            }
            self.ground.grid.for_each_step(cell, |step| {
                let to = step.to as usize;
                if step.kind == StepKind::Side && self.ground.water[to] {
                    self.visit_step_with::<WITH_CLIMATE>(cell, &step, extra_harbours, visit);
                }
            });
            return;
        }
        if !on_river && let Some((deltas, edges)) = self.cached_edges::<WITH_CLIMATE>(cell) {
            for i in 0..16 {
                let d = edges[i];
                if !d.is_finite() {
                    continue;
                }
                let to = cell.wrapping_add_signed(deltas[i]);
                if d >= 0.0 {
                    visit(cell_u32(to), d);
                } else if self.is_harbour(to, extra_harbours) {
                    visit(
                        cell_u32(to),
                        -d + self.boarding_days_with(to, extra_harbours),
                    );
                }
            }
            if self.has_navigable_rivers() {
                self.ground.grid.for_each_step(cell, |step| {
                    self.visit_river_step(cell, false, &step, direction, visit);
                });
            }
            return;
        }
        self.ground.grid.for_each_step(cell, |step| {
            let to = step.to as usize;
            self.visit_river_step(cell, on_river, &step, direction, visit);
            if !on_river {
                let entering_port = !self.ground.water[to]
                    && step.kind == StepKind::Side
                    && self.is_harbour(to, extra_harbours);
                if self.ground.water[to] || entering_port {
                    self.visit_step_with::<WITH_CLIMATE>(cell, &step, extra_harbours, visit);
                }
            }
        });
    }

    #[inline]
    fn visit_mixed<const WITH_CLIMATE: bool>(
        &self,
        node: usize,
        direction: Direction,
        extra_harbours: [usize; 2],
        visit: &mut impl FnMut(u32, f32),
    ) {
        let cell = self.cell_of(node);
        let afloat = self.is_afloat(node);
        let on_river = node >= self.pace.len();
        if on_river {
            visit(
                cell_u32(cell),
                self.river_boarding_days_with(cell, extra_harbours),
            );
        } else if self.boats[cell] != 0 {
            visit(
                self.boats[cell],
                self.river_boarding_days_with(cell, extra_harbours),
            );
        }
        if !on_river && let Some((deltas, edges)) = self.cached_edges::<WITH_CLIMATE>(cell) {
            let from_water = self.ground.water[cell];
            for i in 0..16 {
                let d = edges[i];
                if !d.is_finite() {
                    continue;
                }
                let to = cell.wrapping_add_signed(deltas[i]);
                let days = if d >= 0.0 {
                    d
                } else {
                    let land = if from_water { to } else { cell };
                    -d + self.boarding_days_with(land, extra_harbours)
                };
                visit(cell_u32(to), days);
            }
            if from_water && self.has_navigable_rivers() {
                self.ground.grid.for_each_step(cell, |step| {
                    self.visit_river_step(cell, false, &step, direction, visit);
                });
            }
            return;
        }
        self.ground.grid.for_each_step(cell, |step| {
            let to = step.to as usize;
            if !WITH_CLIMATE && self.ground.water[to] {
                return;
            }
            if afloat {
                self.visit_river_step(cell, on_river, &step, direction, visit);
            }
            if !on_river {
                self.visit_step_with::<WITH_CLIMATE>(cell, &step, extra_harbours, visit);
            }
        });
    }

    /// Follows a river from the boats or the open water in `cell` if `step` leads along it.
    #[inline]
    fn visit_river_step(
        &self,
        cell: usize,
        on_river: bool,
        step: &Step,
        direction: Direction,
        visit: &mut impl FnMut(u32, f32),
    ) {
        let to = step.to as usize;
        if step.kind == StepKind::Long
            || !(on_river || self.boats[to] != 0)
            || !self.ground.linked(cell, to)
        {
            return;
        }
        let next = if self.ground.water[to] {
            step.to
        } else {
            self.boats[to]
        };
        if next != 0 {
            let downstream = self.ground.receiver[cell] == step.to;
            let days = self.river_days(cell, to, step.km, downstream, direction);
            visit(next, days);
        }
    }

    /// Takes `step` on foot or over open water if it is possible.
    #[inline]
    fn visit_step<const WITH_CLIMATE: bool>(
        &self,
        cell: usize,
        step: &Step,
        visit: &mut impl FnMut(u32, f32),
    ) {
        self.visit_step_with::<WITH_CLIMATE>(cell, step, NO_EXTRA_HARBOURS, visit);
    }

    #[inline]
    fn visit_step_with<const WITH_CLIMATE: bool>(
        &self,
        cell: usize,
        step: &Step,
        extra_harbours: [usize; 2],
        visit: &mut impl FnMut(u32, f32),
    ) {
        let days = self.step_days_with(cell, step, WITH_CLIMATE, extra_harbours);
        if days.is_finite() {
            visit(step.to, days);
        }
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
        self.step_days_with(from, step, with_climate, NO_EXTRA_HARBOURS)
    }

    #[inline]
    fn step_days_with(
        &self,
        from: usize,
        step: &Step,
        with_climate: bool,
        extra_harbours: [usize; 2],
    ) -> f32 {
        let to = step.to as usize;
        let water = &self.ground.water;
        let (pace_from, pace_to) = (
            self.cell_pace(from, with_climate),
            self.cell_pace(to, with_climate),
        );
        let ends = f32::midpoint(pace_from, pace_to);
        if water[from] != water[to] {
            let land = if water[from] { to } else { from };
            return if step.kind == StepKind::Side {
                step.km * ends + self.boarding_days_with(land, extra_harbours)
            } else {
                f32::INFINITY
            };
        }
        let Some((mean, crossing)) = self.pace_across(from, step, ends, with_climate) else {
            return f32::INFINITY;
        };
        let (pace, crossing) = if water[from] {
            (mean, crossing)
        } else {
            self.on_foot(from, step, (mean, crossing), with_climate)
        };
        step.km * pace + crossing
    }

    /// Mean pace (`days/km`) of a step that stays on land or on open water, and the delay (`days`)
    /// by a river that it passes between its ends. `None` if something is in the way.
    #[inline]
    fn pace_across(
        &self,
        from: usize,
        step: &Step,
        ends: f32,
        with_climate: bool,
    ) -> Option<(f32, f32)> {
        let to = step.to as usize;
        let via = step.via.map(|v| v as usize);
        let water = &self.ground.water;
        let on_land = !water[from];
        match step.kind {
            StepKind::Side => Some((ends, 0.0)),
            StepKind::Corner => {
                if via.iter().all(|&v| water[v] == on_land)
                    && self.is_water_at_corner(from, to, via) == on_land
                {
                    return None;
                }
                // Two slow cells that meet at the corner leave no gap between them.
                let gap = self
                    .cell_pace(via[0], with_climate)
                    .min(self.cell_pace(via[1], with_climate));
                let gap = if gap.is_finite() { gap } else { ends };
                let passes_river = on_land && self.ground.linked(via[0], via[1]);
                let river = self.half_crossing[via[0]].min(self.half_crossing[via[1]]);
                Some((
                    f32::midpoint(ends, ends.max(gap)),
                    if passes_river { 2.0 * river } else { 0.0 },
                ))
            }
            StepKind::Long => {
                let blocked = |&v: &usize| {
                    water[v] == on_land
                        || self.half_crossing[v] > 0.0
                        || (on_land && !self.ground.buildable[v])
                };
                if via.iter().any(blocked) {
                    return None;
                }
                let middle = f32::midpoint(
                    self.cell_pace(via[0], with_climate),
                    self.cell_pace(via[1], with_climate),
                );
                Some((f32::midpoint(ends, middle), 0.0))
            }
        }
    }

    /// Adds rivers, slopes, and roads to the pace (`days/km`) and delay (`days`) of a step on land.
    #[inline]
    fn on_foot(
        &self,
        from: usize,
        step: &Step,
        (mut pace, mut crossing): (f32, f32),
        with_climate: bool,
    ) -> (f32, f32) {
        let to = step.to as usize;
        let is_long = step.kind == StepKind::Long;
        let (a, b) = (self.half_crossing[from], self.half_crossing[to]);
        // Along a river, travellers stay on their bank and benefit from gentle valley grades,
        // towpaths, and watered/cleared corridors without weakening perpendicular crossings.
        // On regional maps (`bank_discharge` populated), the bonus sits on dry bank cells
        // beside the river rather than inside wetted river-channel cells.
        let on_banks = !self.bank_discharge.is_empty();
        let valley_discharge = if self.ground.linked(from, to) {
            crossing += (a - b).abs();
            (!on_banks).then_some(&self.ground.discharge_m3ps)
        } else {
            crossing += a + b;
            (on_banks && crossing == 0.0).then_some(&self.bank_discharge)
        };
        if let Some(discharge) = valley_discharge.filter(|_| with_climate && !is_long) {
            let q = discharge[from].min(discharge[to]);
            apply_valley_bonus(&mut pace, self.ground, from, to, q);
        }
        if self.cfg.grade_reference > 0.0 {
            let climb_m = (self.ground.elevation_m[to].max(0.0)
                - self.ground.elevation_m[from].max(0.0))
            .abs();
            let grade = climb_m / (step.km * 1_000.0).max(1.0);
            let grade_drag =
                (1.0 + (grade / self.cfg.grade_reference).powi(2)).min(STEEPEST_GRADE_DRAG);
            pace *= grade_drag;
        }
        let (main_bridge, regional_bridge) = self.cfg.bridge_crossing_scale;
        if stays_on(from, step, |c| self.road[c]) {
            pace /= self.cfg.road_gain;
            crossing *= main_bridge;
        } else if stays_on(from, step, |c| self.road[c] || self.regional_road[c]) {
            pace /= self.cfg.regional_road_gain;
            crossing *= regional_bridge;
        }
        (pace, crossing)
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

/// Whether `is_road` holds for both ends of a step and for the cells that a long step passes.
#[inline]
fn stays_on(from: usize, step: &Step, is_road: impl Fn(usize) -> bool) -> bool {
    is_road(from)
        && is_road(step.to as usize)
        && (step.kind != StepKind::Long || step.via.iter().all(|&v| is_road(v as usize)))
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
