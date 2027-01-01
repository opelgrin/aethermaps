//! Live projection and snapping of world borders, cities, and routes onto a region's terrain.
//!
//! - `borders`: lines between provinces, snapped to regional rivers
//! - `cities`: where a world city stands on the detailed terrain
//! - `gates`: where world routes leave the map
//! - `routes`: world routes traced again on the travel grid

mod borders;
mod cities;
mod gates;
mod routes;

use rayon::prelude::*;

use crate::realms::travel::Travel;
use crate::realms::{ProvinceFinder, SavedRealms};
use crate::regional::Region;

use super::ProjectedWorldPolitical;
use super::fine::WorldCells;
use super::footprint::{RoadMask, grow_urban_footprint};
use super::names::place_names;
use super::surface::RegionalSurface;
use super::trace::RiverLines;
use routes::ProjectedRoutes;

pub(super) use cities::CityAnchor;
#[cfg(test)]
pub(super) use cities::snap_world_city;
pub(super) use gates::Gate;
pub(super) use routes::ProjectedWorldLeg;

/// Live projected world features plus helper masks on the regional travel grid.
pub(super) struct ProjectedContext<'w> {
    pub(super) political: ProjectedWorldPolitical,
    /// World place and province of each travel cell.
    pub(super) world_cells: WorldCells,
    /// Provinces of the world.
    pub(super) finder: ProvinceFinder,
    /// Wide and navigable rivers that routes follow and avoid.
    pub(super) rivers: RiverLines,
    /// World cities on the map (parallel with `political.cities`).
    pub(super) cities: Vec<CityAnchor<'w>>,
    /// Frame-edge gates connecting in-frame regional traffic to external world cities.
    pub(super) gates: Vec<Gate>,
    /// Cell-level re-traced world route legs locked into the regional network.
    pub(super) world_legs: Vec<ProjectedWorldLeg>,
    /// Number of world route segments that fell back to an un-traced warped polyline.
    pub(super) trace_fallbacks: usize,
    /// Travel cells covered by a world city's urban footprint.
    pub(super) footprint_blocked: Vec<bool>,
    /// Travel cells traversed by a projected world main road.
    pub(super) main_road_cells: Vec<bool>,
    /// Travel cells traversed by a projected world secondary road.
    pub(super) world_road_cells: Vec<bool>,
    /// Travel cells that several world roads share.
    pub(super) world_route_junctions: Vec<bool>,
}

/// Projects and snaps world borders, cities + footprints, and main routes onto `region`.
pub(super) fn project_world<'w>(
    region: &Region,
    surface: &RegionalSurface,
    travel: &mut Travel<'_>,
    world: &'w SavedRealms,
) -> ProjectedContext<'w> {
    let grid = &surface.ground.grid;
    let finder = world.finder();
    let world_cells = WorldCells::new(region, grid, &finder);
    let borders = borders::project_borders(region, &world.borders);

    // Harbours of world cities are needed before their boat routes are traced again.
    let (anchors, mut cities) = cities::snap_world_cities(region, surface, &world.cities, &finder);
    for anchor in anchors.iter().filter(|a| a.city.is_port) {
        travel.harbour[anchor.cell] = true;
    }
    let rivers = RiverLines::build(region);
    let ProjectedRoutes {
        routes,
        main_road_cells,
        world_road_cells,
        world_route_junctions,
        gates,
        world_legs,
        trace_fallbacks,
    } = routes::project_routes(region, travel, world, &cities, &rivers);

    // Footprints come after the routes, because cities grow along entering roads.
    let roads = RoadMask::from_routes(region, &routes, &[]);
    let footprints: Vec<_> = anchors
        .par_iter()
        .map(|anchor| {
            grow_urban_footprint(
                region,
                anchor.fine,
                anchor.city.population,
                Some(anchor.city.province),
                &finder,
                Some(&roads),
                Some(&surface.banks),
            )
        })
        .collect();
    let mut footprint_blocked = vec![false; grid.len()];
    for ((anchor, city), (footprint, fine_cells)) in anchors.iter().zip(&mut cities).zip(footprints)
    {
        for (x, y) in fine_cells {
            footprint_blocked[surface.coarse_cell(x, y)] = true;
        }
        footprint_blocked[anchor.cell] = true;
        city.footprint = footprint;
    }
    for c in 0..grid.len() {
        if main_road_cells[c] || footprint_blocked[c] {
            travel.road[c] = true;
        } else if world_road_cells[c] {
            travel.regional_road[c] = true;
        }
    }

    let (province_names, realm_names) = place_names(&surface.ground, &world_cells.province, world);
    ProjectedContext {
        political: ProjectedWorldPolitical {
            cities,
            borders,
            routes,
            province_names,
            realm_names,
        },
        world_cells,
        finder,
        rivers,
        cities: anchors,
        gates,
        world_legs,
        trace_fallbacks,
        footprint_blocked,
        main_road_cells,
        world_road_cells,
        world_route_junctions,
    }
}
