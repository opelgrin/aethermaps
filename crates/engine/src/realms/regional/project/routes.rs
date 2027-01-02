//! World routes traced again on the travel grid of a region.

use std::collections::HashMap;

use rayon::prelude::*;

use crate::grid::to_f32;
use crate::math::cell_u32;
use crate::realms::grid::unit_at;
use crate::realms::ground::Ground;
use crate::realms::regional::clip::{PointM, clip_runs};
use crate::realms::regional::fine::half_m;
use crate::realms::regional::trace::{CorridorBuf, RiverLines, TracedLeg, trace_leg};
use crate::realms::regional::{ProjectedWorldCity, ProjectedWorldRoute, RegionalEndpoint};
use crate::realms::travel::{Search, Travel};
use crate::realms::{City, Route, RouteLevel, RouteWay, SavedRealms, WaterSpan, WaterSpanKind};
use crate::regional::Region;

use super::gates::{BentRoute, Gate, polyline_len_m, snap_run_gates};

/// Cell-level record of a re-traced world route inside the frame, kept for unified routing and
/// shared-stretch smoothing across world + regional legs.
#[derive(Debug, Clone)]
pub(in crate::realms::regional) struct ProjectedWorldLeg {
    pub(in crate::realms::regional) route_idx: usize,
    pub(in crate::realms::regional) endpoints: [RegionalEndpoint; 2],
    pub(in crate::realms::regional) way: RouteWay,
    pub(in crate::realms::regional) level: RouteLevel,
    pub(in crate::realms::regional) days: f64,
    pub(in crate::realms::regional) cells: Vec<usize>,
    pub(in crate::realms::regional) cell_water_kinds: Vec<WaterSpanKind>,
    pub(in crate::realms::regional) start_m: PointM,
    pub(in crate::realms::regional) end_m: PointM,
}

pub(super) struct ProjectedRoutes {
    pub(super) routes: Vec<ProjectedWorldRoute>,
    pub(super) main_road_cells: Vec<bool>,
    pub(super) world_road_cells: Vec<bool>,
    pub(super) world_route_junctions: Vec<bool>,
    pub(super) gates: Vec<Gate>,
    pub(super) world_legs: Vec<ProjectedWorldLeg>,
    pub(super) trace_fallbacks: usize,
}

struct TraceJob<'a> {
    route: &'a Route,
    run: Vec<PointM>,
    extra_harbours: [usize; 2],
}

/// Re-traces the parts of world routes on the map onto the regional travel grid using unified
/// `trace_leg`, snapping frame-edge gates to the matching land or water surface.
pub(super) fn project_routes(
    region: &Region,
    travel: &Travel<'_>,
    world: &SavedRealms,
    projected_cities: &[ProjectedWorldCity],
    rivers: &RiverLines,
) -> ProjectedRoutes {
    let cell_count = travel.ground.grid.len();
    let half = half_m(region);
    let snapped_by_id: HashMap<u32, PointM> = projected_cities
        .iter()
        .map(|c| (c.city_id, (c.east_m, c.north_m)))
        .collect();
    let city_by_id: HashMap<u32, &City> = world.cities.iter().map(|c| (c.id, c)).collect();
    // Bending is slow, and covers every route of the world.
    let lines: Vec<(&Route, Vec<PointM>)> = world
        .routes
        .par_iter()
        .filter(|route| route.line.len() >= 2)
        .map(|route| {
            (
                route,
                warp_route(region, route, &snapped_by_id, &city_by_id),
            )
        })
        .collect();

    let mut gates = Vec::new();
    let mut jobs: Vec<TraceJob<'_>> = Vec::new();
    for (route, line) in &lines {
        let bent = BentRoute {
            route,
            line,
            length_m: polyline_len_m(line).max(1.0),
            in_frame: route.cities.map(|id| snapped_by_id.contains_key(&id)),
        };
        for mut run in clip_runs(line, half) {
            let Some(extra_harbours) = snap_run_gates(travel, &bent, &mut run, &mut gates) else {
                continue;
            };
            if is_single_cell(travel.ground, &run) {
                continue;
            }
            jobs.push(TraceJob {
                route,
                run,
                extra_harbours,
            });
        }
    }

    let traced = trace_jobs_parallel(region, travel, rivers, &jobs);

    let mut road_count = vec![0_u8; cell_count];
    let mut out = ProjectedRoutes {
        routes: Vec::with_capacity(jobs.len()),
        main_road_cells: vec![false; cell_count],
        world_road_cells: vec![false; cell_count],
        world_route_junctions: Vec::new(),
        gates,
        world_legs: Vec::with_capacity(jobs.len()),
        trace_fallbacks: 0,
    };
    let ground = travel.ground;
    for (job, traced_leg) in jobs.into_iter().zip(traced) {
        let route = job.route;
        let (line_m, water_spans) = if let Some(leg) = traced_leg {
            record_leg(ground, route, &job.run, leg, &mut road_count, &mut out)
        } else {
            out.trace_fallbacks += 1;
            (
                job.run
                    .iter()
                    .map(|&(e, n)| [to_f32(e), to_f32(n)])
                    .collect(),
                route.water_spans.clone(),
            )
        };
        out.routes.push(ProjectedWorldRoute {
            cities: route.cities,
            way: route.way,
            level: route.level,
            days: route.days,
            traffic: route.traffic,
            water_spans,
            line_m,
        });
    }
    out.world_route_junctions = road_count.into_iter().map(|n| n >= 2).collect();
    out
}

/// Traces all clipped world-route runs in parallel using per-worker reusable `Search` and
/// `CorridorBuf` scratch buffers, preserving input job order.
fn trace_jobs_parallel(
    region: &Region,
    travel: &Travel<'_>,
    rivers: &RiverLines,
    jobs: &[TraceJob<'_>],
) -> Vec<Option<TracedLeg>> {
    let cell_count = travel.ground.grid.len();
    let run_slice = |slice: &[TraceJob<'_>]| {
        let mut search = Search::new(travel);
        let mut corridor_buf = CorridorBuf::new(cell_count);
        slice
            .iter()
            .map(|job| {
                trace_leg(
                    region,
                    travel,
                    &mut search,
                    &mut corridor_buf,
                    rivers,
                    job.route.way,
                    &job.run,
                    job.extra_harbours,
                )
            })
            .collect::<Vec<_>>()
    };
    if jobs.len() <= 1 {
        return run_slice(jobs);
    }
    let chunk = jobs
        .len()
        .div_ceil(rayon::current_num_threads().max(1))
        .max(1);
    jobs.par_chunks(chunk).flat_map(run_slice).collect()
}

/// Map position (`m`) of each point of a world route, which ends at its cities.
fn warp_route(
    region: &Region,
    route: &Route,
    snapped_by_id: &HashMap<u32, (f64, f64)>,
    city_by_id: &HashMap<u32, &City>,
) -> Vec<(f64, f64)> {
    let projection = region.projection();
    let mut warped: Vec<(f64, f64)> = route
        .line
        .iter()
        .map(|&[lat, lon]| {
            let p = unit_at((f64::from(lat), f64::from(lon)));
            projection.to_map(region.bent_unit(p))
        })
        .collect();
    let city_m = |id: u32| {
        snapped_by_id.get(&id).copied().or_else(|| {
            let city = city_by_id.get(&id)?;
            Some(region.bent_lat_lon_to_map(city.lat_deg, city.lon_deg))
        })
    };
    if let (Some(first), Some(at)) = (warped.first_mut(), city_m(route.cities[0])) {
        *first = at;
    }
    if let (Some(last), Some(at)) = (warped.last_mut(), city_m(route.cities[1])) {
        *last = at;
    }
    warped
}

/// Keeps the cells of a traced leg, and returns its line and water spans.
fn record_leg(
    ground: &Ground,
    route: &Route,
    run: &[PointM],
    leg: TracedLeg,
    road_count: &mut [u8],
    out: &mut ProjectedRoutes,
) -> (Vec<[f32; 2]>, Vec<WaterSpan>) {
    if route.way == RouteWay::Road {
        for &c in leg.cells.iter().filter(|&&c| !ground.water[c]) {
            if route.level == RouteLevel::Main {
                out.main_road_cells[c] = true;
            } else {
                out.world_road_cells[c] = true;
            }
            road_count[c] = road_count[c].saturating_add(1);
        }
    }
    let spans = spans_from_cell_kinds(route.way, &leg.cell_water_kinds);
    out.world_legs.push(ProjectedWorldLeg {
        route_idx: out.routes.len(),
        endpoints: route.cities.map(RegionalEndpoint::WorldCity),
        way: route.way,
        level: route.level,
        days: leg.days,
        cells: leg.cells,
        cell_water_kinds: leg.cell_water_kinds,
        start_m: run[0],
        end_m: run[run.len() - 1],
    });
    (leg.line_m, spans)
}

fn is_single_cell(ground: &Ground, run: &[PointM]) -> bool {
    let cell = |p: Option<&PointM>| p.and_then(|p| ground.grid.cell_near_map(p.0, p.1));
    let first = cell(run.first());
    first.is_some() && first == cell(run.last())
}

fn spans_from_cell_kinds(way: RouteWay, kinds: &[WaterSpanKind]) -> Vec<WaterSpan> {
    if way != RouteWay::Boat {
        return Vec::new();
    }
    let mut spans = Vec::new();
    for (i, &kind) in kinds.iter().enumerate() {
        if spans.last().is_none_or(|s: &WaterSpan| s.kind != kind) {
            spans.push(WaterSpan {
                kind,
                start: cell_u32(i),
            });
        }
    }
    if spans.is_empty() {
        spans.push(WaterSpan {
            kind: WaterSpanKind::OpenWater,
            start: 0,
        });
    }
    spans
}
