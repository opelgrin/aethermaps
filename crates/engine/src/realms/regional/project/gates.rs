//! Gates at the edge of a regional map, through which world routes leave toward external cities.

use crate::realms::ground::Ground;
use crate::realms::regional::clip::PointM;
use crate::realms::regional::trace::{BOAT_CORRIDOR_M, ROAD_CORRIDOR_M, world_river_floor_m3ps};
use crate::realms::travel::{NO_EXTRA_HARBOURS, Travel};
use crate::realms::{Route, RouteWay};

/// A frame-edge crossing where a world route leaves the regional map toward an external city.
#[derive(Debug, Clone, Copy)]
pub(in crate::realms::regional) struct Gate {
    pub(in crate::realms::regional) external_city_id: u32,
    pub(in crate::realms::regional) way: RouteWay,
    pub(in crate::realms::regional) coarse_cell: usize,
    pub(in crate::realms::regional) map_m: PointM,
    /// Estimated remaining travel time (`days`) outside the frame to `external_city_id`.
    pub(in crate::realms::regional) remaining_days: f64,
}

/// A whole world route in map metres.
pub(super) struct BentRoute<'a> {
    pub(super) route: &'a Route,
    pub(super) line: &'a [PointM],
    pub(super) length_m: f64,
    /// Whether each of its cities is on the map.
    pub(super) in_frame: [bool; 2],
}

impl BentRoute<'_> {
    /// Whether the ends of a clipped run are the cities of the route, and not gates.
    fn ends_at_city(&self, run: &[PointM]) -> [bool; 2] {
        [
            self.in_frame[0] && run.first() == self.line.first(),
            self.in_frame[1] && run.last() == self.line.last(),
        ]
    }
}

pub(super) fn polyline_len_m(pts: &[PointM]) -> f64 {
    pts.windows(2)
        .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
        .sum()
}

fn prefix_len_before(warped: &[PointM], target: PointM) -> f64 {
    let mut best_i = 0;
    let mut best_d = f64::INFINITY;
    for (i, &p) in warped.iter().enumerate() {
        let d = (p.0 - target.0).hypot(p.1 - target.1);
        if d < best_d {
            best_d = d;
            best_i = i;
        }
    }
    polyline_len_m(&warped[..=best_i])
}

/// Snaps a frame-edge gate coordinate along the map edge to the nearest cell of the right surface
/// (`Road` -> dry land, `Boat` -> open water or navigable river) within `max_m`.
fn snap_gate_cell(
    ground: &Ground,
    point_m: PointM,
    way: RouteWay,
    max_m: f64,
) -> Option<(usize, PointM)> {
    let grid = &ground.grid;
    let (w, h) = (grid.geom.w, grid.geom.h);
    let cell_m = grid.cell_m()?;
    let nav_floor = world_river_floor_m3ps();
    let matches = |c: usize| match way {
        RouteWay::Road => !ground.water[c],
        RouteWay::Boat => ground.water[c] || ground.discharge_m3ps[c] >= nav_floor,
    };
    let base = grid.cell_near_map(point_m.0, point_m.1)?;
    let (bx, by) = ((base % w).cast_signed(), (base / w).cast_signed());
    let on_west = base % w == 0;
    let on_east = base % w + 1 == w;
    let on_north = base / w == 0;
    let on_south = base / w + 1 == h;
    // Gates lie flush on the edge of the map that the route crossed.
    let pinned = |c: usize| {
        let mut p = grid.cell_center_m(c).unwrap_or(point_m);
        let half_w = 0.5 * w as f64 * cell_m;
        let half_h = 0.5 * h as f64 * cell_m;
        if on_west {
            p.0 = -half_w;
        } else if on_east {
            p.0 = half_w;
        }
        if on_north {
            p.1 = half_h;
        } else if on_south {
            p.1 = -half_h;
        }
        Some((c, p))
    };
    if matches(base) {
        return pinned(base);
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "clamped positive edge-snap cell search radius"
    )]
    let max_steps = (max_m / cell_m).ceil().clamp(1.0, 128.0) as isize;
    for dist in 1..=max_steps {
        let mut best: Option<(f64, usize)> = None;
        for offset in -dist..=dist {
            let candidates = [
                (on_west || on_east).then_some((bx, by + offset)),
                (on_north || on_south).then_some((bx + offset, by)),
            ];
            for (x, y) in candidates.into_iter().flatten() {
                if x < 0 || y < 0 || x >= w.cast_signed() || y >= h.cast_signed() {
                    continue;
                }
                let c = y.cast_unsigned() * w + x.cast_unsigned();
                if !matches(c) {
                    continue;
                }
                if let Some(at) = grid.cell_center_m(c) {
                    let d = (at.0 - point_m.0).hypot(at.1 - point_m.1);
                    if best.is_none_or(|(bd, _)| d < bd) {
                        best = Some((d, c));
                    }
                }
            }
        }
        if let Some((_, c)) = best {
            return pinned(c);
        }
    }
    None
}

/// Snaps the ends of a clipped run that are not at a city to gates, returning temporary gate
/// harbours for boat runs without mutating `travel`.
///
/// Returns `None` if an end failed to snap to the matching surface (boats that find no water along
/// the edge only graze a dry corner of the map, and must not be drawn across land).
pub(super) fn snap_run_gates(
    travel: &Travel<'_>,
    bent: &BentRoute<'_>,
    run: &mut [PointM],
    gates: &mut Vec<Gate>,
) -> Option<[usize; 2]> {
    let route = bent.route;
    let reach_m = match route.way {
        RouteWay::Boat => BOAT_CORRIDOR_M,
        RouteWay::Road => ROAD_CORRIDOR_M,
    };
    let at_city = bent.ends_at_city(run);
    let mut extra_harbours = NO_EXTRA_HARBOURS;
    for end in [0_usize, 1] {
        if at_city[end] {
            continue;
        }
        let slot = if end == 0 { 0 } else { run.len() - 1 };
        let pt = run[slot];
        let (cell, snapped_m) = snap_gate_cell(travel.ground, pt, route.way, reach_m)?;
        let before_m = prefix_len_before(bent.line, pt);
        let outside_m = if end == 0 {
            before_m
        } else {
            (bent.length_m - before_m).max(0.0)
        };
        gates.push(Gate {
            external_city_id: route.cities[end],
            way: route.way,
            coarse_cell: cell,
            map_m: snapped_m,
            remaining_days: (route.days * outside_m / bent.length_m).max(0.0),
        });
        if route.way == RouteWay::Boat && !travel.harbour[cell] {
            extra_harbours[end] = cell;
        }
        run[slot] = snapped_m;
    }
    Some(extra_harbours)
}
