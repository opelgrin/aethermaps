//! Tracing of world legs on a region, snapping to fine river centerlines, and planar smoothing that
//! keeps to the fine coast.

use std::collections::HashMap;

use crate::grid::to_f32;
use crate::regional::Region;

use super::super::grid::{TravelGrid, floor_index};
use super::super::ground::Ground;
use super::super::routes::{cells_along, way_to};
use super::super::travel::{Direction, Search, Travel, TravelMode, Trip};
use super::super::{RouteWay, TravelConfig, WaterSpanKind};
use super::banks::RiverBankIndex;
use super::clip::PointM;
use super::fine::{cell_clamped, half_m};
use super::planar::{bin_key, bin_reach, push_unique};

/// Farthest (`m`) that a re-traced world road strays from the warped world line (~1.5 world cells).
pub(super) const ROAD_CORRIDOR_M: f64 = 60_000.0;
/// Farthest (`m`) that a re-traced world boat leg strays from the warped world line (~1 world cell).
pub(super) const BOAT_CORRIDOR_M: f64 = 40_000.0;
/// Speed along navigable rivers (`km/day`) when re-tracing a world river leg through steep gorges.
const GORGE_RIVER_KM_PER_DAY: f64 = 100.0;
/// Discharge factor relative to `navigable_m3ps` tolerated when re-tracing an existing world river
/// leg on finer regional hydrology.
const WORLD_RIVER_DISCHARGE_FACTOR: f32 = 0.5;
/// Minimum river discharge (`m³/s`) that planar road smoothing avoids cutting across when neither
/// endpoint lies on a river crossing.
const RIVER_SMOOTH_GUARD_M3PS: f32 = 15.0;

/// Result of tracing a single pure-mode leg on a regional travel grid.
pub(super) struct TracedLeg {
    pub(super) cells: Vec<usize>,
    /// Per-edge water kind (length `cells.len().saturating_sub(1)`) for `Boat`; empty for `Road`.
    pub(super) cell_water_kinds: Vec<WaterSpanKind>,
    pub(super) line_m: Vec<[f32; 2]>,
    pub(super) days: f64,
}

/// Spatial index of fine-grid navigable river centerline polylines (`[east_m, north_m]`).
struct RiverCenterlineIndex {
    cell_m: f64,
    lines: Vec<Vec<(f64, f64)>>,
    bins: HashMap<(i32, i32), Vec<(u32, u32)>>,
}

impl RiverCenterlineIndex {
    /// Indexes all regional river segments meeting `min_m3ps` for fast polyline snapping.
    fn build(region: &Region, min_m3ps: f32) -> Self {
        let cell_m = (region.cell_m * 4.0).max(500.0);
        let mut lines: Vec<Vec<(f64, f64)>> = Vec::new();
        let mut bins: HashMap<(i32, i32), Vec<(u32, u32)>> = HashMap::new();
        for river in &region.rivers {
            let mut current: Vec<(f64, f64)> = Vec::new();
            let mut flush = |seg: &mut Vec<(f64, f64)>| {
                if seg.is_empty() {
                    return;
                }
                let Ok(li) = u32::try_from(lines.len()) else {
                    seg.clear();
                    return;
                };
                for (pi, &(e, n)) in seg.iter().enumerate() {
                    if let Ok(pi_u32) = u32::try_from(pi) {
                        bins.entry(bin_key((e, n), cell_m))
                            .or_default()
                            .push((li, pi_u32));
                    }
                }
                lines.push(std::mem::take(seg));
            };
            for &pt in &river.points {
                if pt[2] >= min_m3ps {
                    current.push((f64::from(pt[0]), f64::from(pt[1])));
                } else {
                    flush(&mut current);
                }
            }
            flush(&mut current);
        }
        Self {
            cell_m,
            lines,
            bins,
        }
    }

    /// Snaps `(east_m, north_m)` to the nearest navigable river point within `max_m`, preferring
    /// `prefer_line` when it passes within `max_m` so meanders do not jump onto tributaries.
    fn snap_ref(
        &self,
        east_m: f64,
        north_m: f64,
        max_m: f64,
        prefer_line: Option<usize>,
    ) -> Option<(usize, usize, (f64, f64))> {
        if self.bins.is_empty() {
            return None;
        }
        let (bx, by) = bin_key((east_m, north_m), self.cell_m);
        let reach = bin_reach(max_m, self.cell_m, (1.0, 8.0));
        let max_sq = max_m * max_m;
        let mut best_sq = max_sq;
        let mut best = None;
        let mut pref_sq = max_sq;
        let mut pref = None;
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let Some(refs) = self.bins.get(&(bx + dx, by + dy)) else {
                    continue;
                };
                for &(li, pi) in refs {
                    let (li, pi) = (li as usize, pi as usize);
                    let (pe, pn) = self.lines[li][pi];
                    let d_sq = (pe - east_m).powi(2) + (pn - north_m).powi(2);
                    if d_sq <= best_sq {
                        best_sq = d_sq;
                        best = Some((li, pi, (pe, pn)));
                    }
                    if prefer_line == Some(li) && d_sq <= pref_sq {
                        pref_sq = d_sq;
                        pref = Some((li, pi, (pe, pn)));
                    }
                }
            }
        }
        pref.or(best)
    }

    /// Walks fine polyline vertices between `from_idx` and `to_idx` on `line_idx` (exclusive of
    /// `from_idx`, inclusive of `to_idx`) when arc length is plausible relative to straight line.
    fn span_vertices(
        &self,
        line_idx: usize,
        from_idx: usize,
        to_idx: usize,
        snap_max_m: f64,
    ) -> Option<Vec<(f64, f64)>> {
        if from_idx == to_idx {
            return Some(Vec::new());
        }
        let line = self.lines.get(line_idx)?;
        let (a, b) = (line[from_idx], line[to_idx]);
        let direct = (b.0 - a.0).hypot(b.1 - a.1);
        let max_arc = 4.0 * direct + 2.0 * snap_max_m;
        let mut arc = 0.0;
        let mut out = Vec::new();
        let step_count = from_idx.abs_diff(to_idx);
        let mut prev = a;
        for k in 1..=step_count {
            let idx = if to_idx > from_idx {
                from_idx + k
            } else {
                from_idx - k
            };
            let pt = line[idx];
            arc += (pt.0 - prev.0).hypot(pt.1 - prev.1);
            if arc > max_arc {
                return None;
            }
            out.push(pt);
            prev = pt;
        }
        Some(out)
    }
}

/// Rivers of a region as its routes follow and avoid them.
pub(super) struct RiverLines {
    centerlines: RiverCenterlineIndex,
    banks: RiverBankIndex,
}

impl RiverLines {
    pub(super) fn build(region: &Region) -> Self {
        Self {
            centerlines: RiverCenterlineIndex::build(region, world_river_floor_m3ps()),
            banks: RiverBankIndex::build(region),
        }
    }
}

/// Discharge (`m³/s`) from which a river can carry a boat leg of the world map.
pub(super) fn world_river_floor_m3ps() -> f32 {
    TravelConfig::default().navigable_m3ps * WORLD_RIVER_DISCHARGE_FACTOR
}

/// Reusable generation-stamped corridor mask avoiding per-run `Vec<bool>` allocations.
pub(super) struct CorridorBuf {
    stamps: Vec<u32>,
    epoch: u32,
}

impl CorridorBuf {
    pub(super) fn new(len: usize) -> Self {
        Self {
            stamps: vec![0; len],
            epoch: 0,
        }
    }

    fn mark(&mut self, grid: &TravelGrid, line: &[PointM], reach_m: f64) -> u32 {
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            self.stamps.fill(0);
            self.epoch = 1;
        }
        let epoch = self.epoch;
        let (w, h) = (grid.geom.w, grid.geom.h);
        let (Some(cell_m), Some((west_m, north_m))) = (grid.cell_m(), grid.cell_center_m(0)) else {
            return epoch;
        };
        let reach_sq = reach_m * reach_m;
        for pair in line.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let length_sq = (dx * dx + dy * dy).max(f64::MIN_POSITIVE);
            let column = |east_m: f64| floor_index((east_m - west_m) / cell_m, w);
            let row = |north: f64| floor_index((north_m - north) / cell_m, h);
            for y in row(a.1.max(b.1) + reach_m)..=row(a.1.min(b.1) - reach_m) {
                let row_off = y * w;
                let n = north_m - y as f64 * cell_m;
                let dn_a = n - a.1;
                for x in column(a.0.min(b.0) - reach_m)..=column(a.0.max(b.0) + reach_m) {
                    // Neighbouring segments overlap widely.
                    if self.stamps[row_off + x] == epoch {
                        continue;
                    }
                    let e = west_m + x as f64 * cell_m;
                    let de_a = e - a.0;
                    let t = ((de_a * dx + dn_a * dy) / length_sq).clamp(0.0, 1.0);
                    let de = de_a - t * dx;
                    let dn = dn_a - t * dy;
                    if de * de + dn * dn <= reach_sq {
                        self.stamps[row_off + x] = epoch;
                    }
                }
            }
        }
        epoch
    }
}

/// Traces a world leg again on the travel grid of a region.
///
/// Always stays strictly land-only (`RouteWay::Road`) or water-only (`RouteWay::Boat`). Never
/// drags boats across dry land. River legs fall back to discharge-based navigable river continuity
/// (`0.5 × navigable_m3ps`) only when coarse sills break `receiver` links.
#[expect(
    clippy::too_many_arguments,
    reason = "reuses per-worker Search and CorridorBuf across parallel route runs"
)]
pub(super) fn trace_leg(
    region: &Region,
    travel: &Travel<'_>,
    search: &mut Search,
    corridor_buf: &mut CorridorBuf,
    rivers: &RiverLines,
    way: RouteWay,
    run: &[PointM],
    extra_harbours: [usize; 2],
) -> Option<TracedLeg> {
    let grid = &travel.ground.grid;
    let (start_m, end_m) = (*run.first()?, *run.last()?);
    let start = grid.cell_near_map(start_m.0, start_m.1)?;
    let end = grid.cell_near_map(end_m.0, end_m.1)?;
    if start == end {
        return None;
    }
    let goal = match way {
        RouteWay::Road => trace_road(travel, search, corridor_buf, run, start, end)?,
        RouteWay::Boat => trace_boat(
            travel,
            search,
            corridor_buf,
            run,
            start,
            end,
            extra_harbours,
        )?,
    };
    let days = f64::from(search.days(goal));
    let (cells, cell_water_kinds) = cells_along(travel, &way_to(search, goal), way);
    let line_m = smooth_line_planar_fine(
        region,
        travel.ground,
        rivers,
        &cells,
        &cell_water_kinds,
        way,
        [start_m, end_m],
    );
    Some(TracedLeg {
        cells,
        cell_water_kinds,
        line_m,
        days,
    })
}

/// Node at which a road from `start` reaches `end`, near `run` if possible.
fn trace_road(
    travel: &Travel<'_>,
    search: &mut Search,
    corridor_buf: &mut CorridorBuf,
    run: &[PointM],
    start: usize,
    end: usize,
) -> Option<usize> {
    let grid = &travel.ground.grid;
    let max_days = to_f32((grid.distance_km(start, end) / 2.5).max(8.0));
    let epoch = corridor_buf.mark(grid, run, ROAD_CORRIDOR_M);
    let stamps = &corridor_buf.stamps;
    let in_corridor = |_: usize, to: usize, days: f32| {
        if stamps[travel.cell_of(to)] != epoch || travel.is_afloat(to) {
            f32::INFINITY
        } else {
            days
        }
    };
    let by = Direction::RoundTrip;
    if let Some(goal) = search.run_to_first(travel, start, by, max_days, in_corridor, |n| n == end)
    {
        return Some(goal);
    }
    search
        .run_to_with_mode(travel, start, end, by, TravelMode::LandOnly, max_days)
        .then_some(end)
}

/// Node at which a boat from `start` reaches `end`, near `run` if possible.
fn trace_boat(
    travel: &Travel<'_>,
    search: &mut Search,
    corridor_buf: &mut CorridorBuf,
    run: &[PointM],
    start: usize,
    end: usize,
    extra_harbours: [usize; 2],
) -> Option<usize> {
    let grid = &travel.ground.grid;
    let max_days = to_f32((grid.distance_km(start, end) / 8.0).max(8.0));
    let epoch = corridor_buf.mark(grid, run, BOAT_CORRIDOR_M);
    if let Some(goal) = search_boat_gorge(
        travel,
        search,
        start,
        end,
        max_days,
        extra_harbours,
        Some((&corridor_buf.stamps, epoch)),
    ) {
        return Some(goal);
    }
    let afloat = Trip {
        direction: Direction::RoundTrip,
        mode: TravelMode::WaterOnly,
        max_days,
        extra_harbours,
    };
    if search.run_trip_to(travel, start, end, afloat) {
        return Some(end);
    }
    // Relax corridor while staying strictly on water or navigable river channels (never land).
    search_boat_gorge(travel, search, start, end, max_days, extra_harbours, None)
}

fn search_boat_gorge(
    travel: &Travel<'_>,
    search: &mut Search,
    start: usize,
    end: usize,
    max_days: f32,
    extra_harbours: [usize; 2],
    corridor: Option<(&[u32], u32)>,
) -> Option<usize> {
    let nav_floor = world_river_floor_m3ps();
    let ground = travel.ground;
    let grid = &ground.grid;
    let trip = Trip {
        extra_harbours,
        ..Trip::mixed(Direction::RoundTrip, max_days)
    };
    search.run_trip_to_first(
        travel,
        start,
        trip,
        |from, to, days| {
            let (a, b) = (travel.cell_of(from), travel.cell_of(to));
            if let Some((stamps, epoch)) = corridor
                && stamps[b] != epoch
            {
                return f32::INFINITY;
            }
            if b == end {
                return if travel.is_afloat(from)
                    || ground.water[a]
                    || ground.discharge_m3ps[a] >= nav_floor
                {
                    days
                } else {
                    f32::INFINITY
                };
            }
            if a == start && !travel.is_afloat(from) {
                return if travel.is_afloat(to)
                    || ground.water[b]
                    || ground.discharge_m3ps[b] >= nav_floor
                {
                    days
                } else {
                    f32::INFINITY
                };
            }
            // Pure water continuity across steep-gorge river cells without dry-land portage.
            let a_wet = travel.is_afloat(from) || ground.discharge_m3ps[a] >= nav_floor;
            let b_wet = travel.is_afloat(to) || ground.discharge_m3ps[b] >= nav_floor;
            if !a_wet || !b_wet {
                return f32::INFINITY;
            }
            if ground.discharge_m3ps[a] >= nav_floor
                && ground.discharge_m3ps[b] >= nav_floor
                && !ground.water[a]
                && !ground.water[b]
            {
                to_f32(grid.distance_km(a, b) / GORGE_RIVER_KM_PER_DAY)
            } else {
                days
            }
        },
        |node| travel.cell_of(node) == end,
    )
}

/// Smooths a planar route polyline (`m` east and north of centre) snapping riverboat interior
/// vertices onto fine river centerlines and guarding both corners and segment midpoints against
/// the fine-grid coastline so sea legs never clip capes and roads never dip into bays.
pub(super) fn smooth_line_planar_fine(
    region: &Region,
    ground: &Ground,
    rivers: &RiverLines,
    cells: &[usize],
    cell_water_kinds: &[WaterSpanKind],
    way: RouteWay,
    [start_m, end_m]: [PointM; 2],
) -> Vec<[f32; 2]> {
    let is_pure_river = way == RouteWay::Boat
        && !cell_water_kinds.is_empty()
        && cell_water_kinds.iter().all(|&k| k == WaterSpanKind::River);
    let snap_max_m = ground.grid.cell_m().unwrap_or(800.0) * 1.1;
    let mut points: Vec<((f64, f64), bool)> = Vec::with_capacity(cells.len());
    let mut prev_ref: Option<(usize, usize)> = None;
    let mut walked_fine_river = false;
    for (i, &cell) in cells.iter().enumerate() {
        let is_end = i == 0 || i + 1 == cells.len();
        let Some(raw_p) = (if i == 0 {
            Some(start_m)
        } else if i + 1 == cells.len() {
            Some(end_m)
        } else {
            ground.grid.cell_center_m(cell)
        }) else {
            continue;
        };
        let water = ground.water[cell];
        let on_river = way == RouteWay::Boat
            && !water
            && (cell_water_kinds.get(i) == Some(&WaterSpanKind::River)
                || i.checked_sub(1).and_then(|k| cell_water_kinds.get(k))
                    == Some(&WaterSpanKind::River));
        if on_river
            && !is_end
            && let Some((li, pi, snapped)) = rivers.centerlines.snap_ref(
                raw_p.0,
                raw_p.1,
                snap_max_m,
                prev_ref.map(|(pl, _)| pl),
            )
        {
            if let Some((pl, pp)) = prev_ref
                && pl == li
                && let Some(span) = rivers.centerlines.span_vertices(li, pp, pi, snap_max_m)
            {
                if !span.is_empty() {
                    walked_fine_river = true;
                }
                for pt in span {
                    push_unique(&mut points, pt, false);
                }
            } else {
                push_unique(&mut points, snapped, false);
            }
            prev_ref = Some((li, pi));
            continue;
        }
        prev_ref = None;
        push_unique(&mut points, raw_p, water);
    }
    if way == RouteWay::Road {
        points = rivers.banks.keep_road_on_banks(&points);
    }
    // Fine `RiverLine` polylines are already smoothed during region generation, so skip Chaikin
    // when following them directly to avoid chording back across tight river meanders.
    if points.len() >= 3 && !(is_pure_river && walked_fine_river) {
        let (passes, corner) = if is_pure_river { (1, 0.18) } else { (2, 0.25) };
        let guard_banks = (way == RouteWay::Road).then_some(&rivers.banks);
        for _ in 0..passes {
            points =
                chaikin_planar_fine(region, ground, guard_banks, &points, corner, is_pure_river);
        }
    }
    points
        .into_iter()
        .map(|((e, n), _)| [to_f32(e), to_f32(n)])
        .collect()
}

fn fine_is_water(region: &Region, east_m: f64, north_m: f64) -> Option<bool> {
    let half = half_m(region);
    let (fx, fy) = (
        (east_m + half.0) / region.cell_m,
        (half.1 - north_m) / region.cell_m,
    );
    if fx < 0.0
        || fy < 0.0
        || fx >= region.elevation_m.width() as f64
        || fy >= region.elevation_m.height() as f64
    {
        return None;
    }
    let (x, y) = cell_clamped(region, east_m, north_m);
    Some(region.cover_at(x, y).is_water())
}

fn chaikin_planar_fine(
    region: &Region,
    ground: &Ground,
    river_banks: Option<&RiverBankIndex>,
    points: &[((f64, f64), bool)],
    corner: f64,
    is_pure_river: bool,
) -> Vec<((f64, f64), bool)> {
    let mut out = Vec::with_capacity(points.len() * 2);
    out.push(points[0]);
    for pair in points.windows(2) {
        let ((a, wa), (b, wb)) = (pair[0], pair[1]);
        if wa != wb {
            push_unique(&mut out, a, wa);
            out.push((b, wb));
            continue;
        }
        let mix = |t: f64| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        let q0 = mix(corner);
        let q1 = mix(1.0 - corner);
        let mid = mix(0.5);
        let cell_a = ground.grid.cell_at_map(a.0, a.1);
        let cell_b = ground.grid.cell_at_map(b.0, b.1);
        let both_buildable = cell_a.is_some_and(|c| ground.buildable[c])
            && cell_b.is_some_and(|c| ground.buildable[c]);
        let both_off_river = !wa
            && !is_pure_river
            && cell_a.is_some_and(|c| ground.discharge_m3ps[c] < RIVER_SMOOTH_GUARD_M3PS)
            && cell_b.is_some_and(|c| ground.discharge_m3ps[c] < RIVER_SMOOTH_GUARD_M3PS);
        let both_off_channel = river_banks
            .is_some_and(|rb| !rb.inside_channel(a.0, a.1) && !rb.inside_channel(b.0, b.1));
        let safe = |p: (f64, f64), w: bool| {
            let coarse_ok = ground.grid.cell_at_map(p.0, p.1).is_some_and(|c| {
                ground.water[c] == w
                    && (!both_buildable || ground.buildable[c])
                    && (!both_off_river || ground.discharge_m3ps[c] < RIVER_SMOOTH_GUARD_M3PS)
            });
            if !coarse_ok {
                return false;
            }
            if both_off_channel && river_banks.is_some_and(|rb| rb.inside_channel(p.0, p.1)) {
                return false;
            }
            if is_pure_river {
                return true;
            }
            // Guard against fine-grid headlands/bays when coarse cells mix land and water.
            fine_is_water(region, p.0, p.1).is_none_or(|fw| fw == w)
        };
        let seg_safe = safe(q0, wa) && safe(q1, wb) && safe(mid, wa);
        push_unique(&mut out, if seg_safe { q0 } else { a }, wa);
        push_unique(&mut out, if seg_safe { q1 } else { b }, wb);
    }
    if let Some(&(last, lw)) = points.last() {
        push_unique(&mut out, last, lw);
    }
    out
}
