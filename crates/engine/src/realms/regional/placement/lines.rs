//! Draws the finished lines of world and regional routes together.

use std::collections::HashMap;

use crate::grid::to_f32;
use crate::realms::regional::clip::PointM;
use crate::realms::regional::project::ProjectedContext;
use crate::realms::regional::surface::RegionalSurface;
use crate::realms::regional::trace::smooth_line_planar_fine;
use crate::realms::regional::{RegionalEndpoint, RegionalRoute, RegionalSettlement};
use crate::realms::routes::Link;
use crate::realms::stretches::{Leg, assemble_legs};
use crate::realms::{RouteWay, WaterSpanKind};
use crate::regional::Region;

use super::graph::RegionalGraph;

/// Runs shared-stretch smoothing across projected world legs AND regional town/village legs
/// together, writing back exact polylines and `water_spans` onto both.
pub(super) fn assemble_shared_regional_routes(
    region: &Region,
    surface: &RegionalSurface,
    projected: &mut ProjectedContext<'_>,
    graph: &RegionalGraph,
    settlements: &[RegionalSettlement],
    links: &[Link],
) -> Vec<RegionalRoute> {
    let projection = region.projection();
    let ground = &surface.ground;
    let vertex = |(e, n): PointM| [to_f32(e), to_f32(n)];
    let center_m = |cell: usize| ground.grid.cell_center_m(cell).unwrap_or((0.0, 0.0));
    let settled_m: HashMap<u32, PointM> = settlements
        .iter()
        .map(|s| (s.id, projection.lat_lon_to_map(s.lat_deg, s.lon_deg)))
        .collect();
    let node_m: Vec<PointM> = (graph.places.iter().zip(&graph.endpoints).enumerate())
        .map(|(node, (place, endpoint))| {
            let settled = match endpoint {
                RegionalEndpoint::Regional(id) => settled_m.get(id),
                RegionalEndpoint::WorldCity(_) => graph.world_positions.get(node),
            };
            settled.copied().unwrap_or_else(|| center_m(place.cell))
        })
        .collect();
    let place_m: HashMap<usize, PointM> = graph
        .places
        .iter()
        .map(|place| place.cell)
        .zip(node_m.iter().copied())
        .collect();

    let world_legs = projected.world_legs.iter().map(|leg| Leg {
        way: leg.way,
        level: leg.level,
        cells: &leg.cells,
        cell_water_kinds: &leg.cell_water_kinds,
        ends: [leg.start_m, leg.end_m].map(vertex),
    });
    let regional_legs = links.iter().map(|link| Leg {
        way: link.way,
        level: link.level,
        cells: &link.cells,
        cell_water_kinds: &link.cell_water_kinds,
        ends: link.cities.map(|node| vertex(node_m[node])),
    });
    let legs: Vec<Leg<'_>> = world_legs.chain(regional_legs).collect();
    let mut assembled = assemble_legs(
        &legs,
        |cell| place_m.contains_key(&cell),
        |cell| vertex(center_m(cell)),
        |chain| {
            let kinds = match chain.way {
                RouteWay::Boat => {
                    let kind = chain.water_kind.unwrap_or(WaterSpanKind::OpenWater);
                    vec![kind; chain.cells.len() - 1]
                }
                RouteWay::Road => Vec::new(),
            };
            let position = |cell| place_m.get(&cell).copied();
            smooth_line_planar_fine(
                region,
                ground,
                &projected.rivers,
                &chain.cells,
                &kinds,
                chain.way,
                chain
                    .ends()
                    .map(|c| position(c).unwrap_or_else(|| center_m(c))),
            )
        },
    );

    let regional = assembled.split_off(projected.world_legs.len());
    for (leg, done) in projected.world_legs.iter().zip(assembled) {
        if let Some(route) = projected.political.routes.get_mut(leg.route_idx) {
            route.line_m = done.line;
            route.water_spans = done.water_spans;
        }
    }
    links
        .iter()
        .zip(regional)
        .map(|(link, done)| RegionalRoute {
            endpoints: link.cities.map(|n| graph.endpoints[n]),
            way: link.way,
            level: link.level,
            days: link.days,
            traffic: link.traffic,
            water_spans: done.water_spans,
            line: done
                .line
                .iter()
                .map(|&[e, n]| {
                    let (lat, lon) = projection.map_to_lat_lon(f64::from(e), f64::from(n));
                    [to_f32(lat), to_f32(lon)]
                })
                .collect(),
        })
        .collect()
}
