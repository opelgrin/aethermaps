//! Live projection and snapping of world borders, cities (with organic multi-cell urban
//! footprints), and world main routes onto a region's terrain.

use std::collections::{BTreeMap, HashMap, HashSet};

use rayon::prelude::*;

use crate::d8::FloodQueue;
use crate::grid::to_f32;
use crate::math::cell_u32;
use crate::regional::{Cover, Region, RiverLine};

use super::super::borders::ProvinceFinder;
use super::super::grid::lat_lon_deg_at;
use super::super::grid::unit_at;
use super::super::ground::Ground;
use super::super::travel::Travel;
use super::super::{
    Border, City, Route, RouteLevel, RouteWay, SavedRealms, SiteKind, TravelConfig, WaterSpan,
    WaterSpanKind,
};
use super::banks::WettedChannelMask;
use super::clip::{PointM, clip_runs};
use super::names::place_names;
use super::surface::{CLIFF_SLOPE, RegionalSurface, local_slope};
use super::trace::{BOAT_CORRIDOR_M, ROAD_CORRIDOR_M, RiverCenterlineIndex, trace_leg};
use super::{
    NO_PROVINCE_ID, ProjectedBorder, ProjectedWorldCity, ProjectedWorldPolitical,
    ProjectedWorldRoute, RegionalEndpoint, RegionalRoute, UrbanFootprint,
};

/// Maximum segment length (`m`) before subdividing a world border prior to bending.
const BORDER_SUBDIV_M: f64 = 12_000.0;
/// Maximum distance (`m`) from a warped border vertex to a regional main river for river-snapping.
const BORDER_RIVER_SNAP_FRACTION: f64 = 0.35;
/// Minimum regional river discharge (`m³/s`) eligible to carry a snapped regional border.
const BORDER_RIVER_MIN_M3PS: f32 = 200.0;
/// Minimum footprint cell count on the full regional grid required to emit an [`UrbanFootprint`].
pub(super) const MIN_FOOTPRINT_CELLS: usize = 4;
/// Safety cap on flood-filled footprint cells per settlement.
const MAX_FOOTPRINT_CELLS: usize = 8_000;
/// Bridge penalty added when an interior river-city footprint straddles a main channel.
const INTERIOR_RIVER_BRIDGE_COST: f32 = 1.6;
/// Minimum discharge (`m³/s`) treated as a channel requiring a bridge penalty inside a footprint.
const FOOTPRINT_CHANNEL_M3PS: f32 = 100.0;

/// Flood-fill step-cost multipliers for cells on/beside roads so urban footprints ribbon along
/// entering roads before filling off-road blocks.
const FOOTPRINT_MAIN_ROAD_MULT: f32 = 0.38;
const FOOTPRINT_REGIONAL_ROAD_MULT: f32 = 0.48;
const FOOTPRINT_MINOR_ROAD_MULT: f32 = 0.65;

/// Lightweight fine-grid road-tier mask used to bias urban footprint spread along roads.
///
/// Tier values: `0` = off-road, `1` = minor track or road shoulder, `2` = regional/secondary road,
/// `3` = world main highway.
pub(super) struct RoadMask {
    width: usize,
    height: usize,
    tiers: Vec<u8>,
}

impl RoadMask {
    pub(super) fn from_routes(
        region: &Region,
        world_routes: &[ProjectedWorldRoute],
        regional_routes: &[RegionalRoute],
    ) -> Self {
        let (width, height) = (region.elevation_m.width(), region.elevation_m.height());
        let mut mask = Self {
            width,
            height,
            tiers: vec![0; width * height],
        };
        for route in world_routes {
            let tier = match (route.way, route.level) {
                (RouteWay::Road, RouteLevel::Main) => 3,
                (RouteWay::Road, _) => 2,
                (RouteWay::Boat, _) => continue,
            };
            mask.rasterize_map_line(region, &route.line_m, tier);
        }
        let projection = region.projection();
        for route in regional_routes {
            let tier = match (route.way, route.level) {
                (RouteWay::Road, RouteLevel::Main | RouteLevel::Common) => 2,
                (RouteWay::Road, RouteLevel::Minor) => 1,
                (RouteWay::Boat, _) => continue,
            };
            let pts_m: Vec<[f32; 2]> = route
                .line
                .iter()
                .map(|&[lat, lon]| {
                    let (e, n) = projection.lat_lon_to_map(f64::from(lat), f64::from(lon));
                    [to_f32(e), to_f32(n)]
                })
                .collect();
            mask.rasterize_map_line(region, &pts_m, tier);
        }
        mask
    }

    fn rasterize_map_line(&mut self, region: &Region, pts_m: &[[f32; 2]], tier: u8) {
        let cell_m = region.cell_m.max(1.0);
        for pair in pts_m.windows(2) {
            let (e0, n0) = (f64::from(pair[0][0]), f64::from(pair[0][1]));
            let (e1, n1) = (f64::from(pair[1][0]), f64::from(pair[1][1]));
            let dist_m = (e1 - e0).hypot(n1 - n0);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "polyline segment step count is non-negative and bounded by map size"
            )]
            let steps = ((dist_m / (0.5 * cell_m)).ceil() as usize).clamp(1, 4_096);
            for s in 0..=steps {
                let t = s as f64 / steps as f64;
                let (fx, fy) = fine_cell_clamped(region, e0 + (e1 - e0) * t, n0 + (n1 - n0) * t);
                self.mark(fx, fy, tier);
                if tier >= 2 {
                    for (dx, dy) in [(1_isize, 0), (-1, 0), (0, 1), (0, -1)] {
                        let (nx, ny) = (fx.cast_signed() + dx, fy.cast_signed() + dy);
                        if nx >= 0
                            && ny >= 0
                            && nx < self.width.cast_signed()
                            && ny < self.height.cast_signed()
                        {
                            self.mark(nx.cast_unsigned(), ny.cast_unsigned(), 1);
                        }
                    }
                }
            }
        }
    }

    #[inline]
    fn mark(&mut self, x: usize, y: usize, tier: u8) {
        let idx = y * self.width + x;
        if tier > self.tiers[idx] {
            self.tiers[idx] = tier;
        }
    }

    #[inline]
    pub(super) fn tier_at(&self, x: usize, y: usize) -> u8 {
        self.tiers[y * self.width + x]
    }
}

/// A frame-edge crossing where a world route leaves the regional map toward an external city.
#[derive(Debug, Clone, Copy)]
pub(super) struct Gate {
    pub(super) external_city_id: u32,
    pub(super) way: RouteWay,
    pub(super) coarse_cell: usize,
    pub(super) map_m: PointM,
    /// Estimated remaining travel time (`days`) outside the frame to `external_city_id`.
    pub(super) remaining_days: f64,
}

/// Cell-level record of a re-traced world route inside the frame, kept for unified routing and
/// shared-stretch smoothing across world + regional legs.
#[derive(Debug, Clone)]
pub(super) struct ProjectedWorldLeg {
    pub(super) route_idx: usize,
    pub(super) endpoints: [RegionalEndpoint; 2],
    pub(super) way: RouteWay,
    pub(super) level: RouteLevel,
    pub(super) days: f64,
    pub(super) cells: Vec<usize>,
    pub(super) cell_water_kinds: Vec<WaterSpanKind>,
    pub(super) start_m: PointM,
    pub(super) end_m: PointM,
}

/// Live projected world features plus helper masks on the regional travel grid.
pub(super) struct ProjectedContext {
    pub(super) political: ProjectedWorldPolitical,
    /// Province ID of each coarse travel cell, or [`NO_PROVINCE_ID`].
    pub(super) province_of_coarse: Vec<u32>,
    /// Coarse travel cell of each projected world city (parallel with `political.cities`).
    pub(super) city_coarse_cells: Vec<usize>,
    /// Frame-edge gates connecting in-frame regional traffic to external world cities.
    pub(super) gates: Vec<Gate>,
    /// Cell-level re-traced world route legs locked into the regional network.
    pub(super) world_legs: Vec<ProjectedWorldLeg>,
    /// Number of world route segments that fell back to an un-traced warped polyline.
    pub(super) trace_fallbacks: usize,
    /// Coarse travel cells covered by a world city's urban footprint.
    pub(super) footprint_blocked: Vec<bool>,
    /// Coarse travel cells traversed by a projected world main road.
    pub(super) main_road_cells: Vec<bool>,
    /// Coarse travel cells traversed by a projected world secondary road.
    pub(super) world_road_cells: Vec<bool>,
    /// Coarse travel cells where a world road or border river creates a road/border crossing.
    pub(super) world_route_junctions: Vec<bool>,
}

/// Projects and snaps world borders, cities + footprints, and main routes onto `region`.
pub(super) fn project_world(
    region: &Region,
    surface: &RegionalSurface,
    travel: &mut Travel<'_>,
    world: &SavedRealms,
) -> ProjectedContext {
    let finder = world.finder();
    let grid = &surface.ground.grid;

    // 1. Live province lookup on every coarse travel cell via the inverse of `Bends::bent`.
    let province_of_coarse: Vec<u32> = (0..grid.len())
        .into_par_iter()
        .map(|c| {
            let unbent = region.unbent_unit(grid.unit(c));
            let (lat, lon) = lat_lon_deg_at(unbent);
            finder.at(lat, lon).unwrap_or(NO_PROVINCE_ID)
        })
        .collect();

    // 2. Project and river-snap world borders intersecting the frame.
    let borders = project_borders(region, &world.borders);

    // 3. Snap world cities inside the frame and mark harbours before re-tracing world roads.
    let (mut cities, city_fine_cells, city_coarse_cells) =
        snap_world_cities(region, surface, &world.cities, &finder);
    for (idx, city) in cities.iter().enumerate() {
        let cell = city_coarse_cells[idx];
        if world
            .cities
            .iter()
            .find(|c| c.id == city.city_id)
            .is_some_and(|c| c.is_port)
        {
            travel.harbour[cell] = true;
        }
    }

    // 4. Re-route world main routes onto the regional travel grid with snapped frame-edge gates.
    let projected_routes = project_routes(
        region,
        surface,
        travel,
        &world.cities,
        &cities,
        &world.routes,
    );
    let routes = projected_routes.routes;
    let main_road_cells = projected_routes.main_road_cells;
    let world_road_cells = projected_routes.world_road_cells;
    let world_route_junctions = projected_routes.world_route_junctions;
    let gates = projected_routes.gates;
    let world_legs = projected_routes.world_legs;
    let trace_fallbacks = projected_routes.trace_fallbacks;

    // 5. Grow organic multi-cell urban footprints biased along entering world roads.
    let road_mask = RoadMask::from_routes(region, &routes, &[]);
    let mut footprint_blocked = vec![false; grid.len()];
    for (idx, city) in cities.iter_mut().enumerate() {
        let pop = world
            .cities
            .iter()
            .find(|c| c.id == city.city_id)
            .map_or(0.0, |c| c.population);
        let (footprint, fine_cells) = grow_urban_footprint(
            region,
            city_fine_cells[idx],
            pop,
            Some(city.province),
            &finder,
            Some(&road_mask),
            Some(&surface.banks),
        );
        for (ux, uy) in fine_cells {
            footprint_blocked[surface.coarse_cell(ux, uy)] = true;
        }
        footprint_blocked[city_coarse_cells[idx]] = true;
        city.footprint = footprint;
    }

    for c in 0..grid.len() {
        if main_road_cells[c] || footprint_blocked[c] {
            travel.road[c] = true;
        } else if world_road_cells[c] {
            travel.regional_road[c] = true;
        }
    }

    let (province_names, realm_names) = place_names(&surface.ground, &province_of_coarse, world);
    ProjectedContext {
        political: ProjectedWorldPolitical {
            cities,
            borders,
            routes,
            province_names,
            realm_names,
        },
        province_of_coarse,
        city_coarse_cells,
        gates,
        world_legs,
        trace_fallbacks,
        footprint_blocked,
        main_road_cells,
        world_road_cells,
        world_route_junctions,
    }
}

/// Projects world border polylines through `Bends::bent` and snaps river-following segments to
/// detailed regional rivers without moving shared junctions.
fn project_borders(region: &Region, borders: &[Border]) -> Vec<ProjectedBorder> {
    let half_w = 0.5 * region.frame.width_km * 1.0e3;
    let half_h = 0.5 * region.frame.height_km * 1.0e3;
    let margin = 2.0 * region.world_cell_m();
    let in_margin = |(e, n): (f64, f64)| e.abs() <= half_w + margin && n.abs() <= half_h + margin;
    let river_index = RegionalRiverIndex::build(&region.rivers, BORDER_RIVER_MIN_M3PS);
    let snap_m = BORDER_RIVER_SNAP_FRACTION * region.world_cell_m();
    let projection = region.projection();

    borders
        .par_iter()
        .filter_map(|border| {
            if border.line.len() < 2 {
                return None;
            }
            let mut warped: Vec<(f64, f64)> = Vec::new();
            let mut any_near = false;
            for pair in border.line.windows(2) {
                let a = unit_at((f64::from(pair[0][0]), f64::from(pair[0][1])));
                let b = unit_at((f64::from(pair[1][0]), f64::from(pair[1][1])));
                let chord_m = (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
                    * crate::grid::EARTH_RADIUS_M;
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "clamped positive subdivision count in 1..=64"
                )]
                let steps = ((chord_m / BORDER_SUBDIV_M).ceil().clamp(1.0, 64.0)) as usize;
                let start_i = usize::from(!warped.is_empty());
                for s in start_i..=steps {
                    let t = s as f64 / steps as f64;
                    let mut p = [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t);
                    let norm = p[0].hypot(p[1]).hypot(p[2]).max(f64::MIN_POSITIVE);
                    p = p.map(|v| v / norm);
                    let m = projection.to_map(region.bent_unit(p));
                    any_near |= in_margin(m);
                    warped.push(m);
                }
            }
            if !any_near {
                return None;
            }
            // Snap interior vertices near major regional rivers while keeping endpoints pinned.
            if warped.len() >= 3 && !river_index.is_empty() {
                let is_loop = {
                    let first = warped[0];
                    let last = warped[warped.len() - 1];
                    (first.0 - last.0).hypot(first.1 - last.1) < 10.0
                };
                let end = warped.len() - 1;
                for pt in warped.iter_mut().take(end).skip(1) {
                    if let Some((rx, ry, dist)) = river_index.nearest(pt.0, pt.1, snap_m) {
                        let weight = (1.0 - dist / snap_m).clamp(0.0, 1.0);
                        pt.0 += (rx - pt.0) * weight;
                        pt.1 += (ry - pt.1) * weight;
                    }
                }
                if is_loop {
                    let last = warped.len() - 1;
                    warped[last] = warped[0];
                }
            }
            // Keep only land-touching runs on the map (dropping offshore ocean borders).
            let out: Vec<ProjectedBorder> = clip_runs(&warped, map_half_m(region))
                .iter()
                .flat_map(|run| land_runs(region, run))
                .map(|line_m| ProjectedBorder {
                    provinces: border.provinces,
                    line_m,
                })
                .collect();
            if out.is_empty() { None } else { Some(out) }
        })
        .flatten()
        .collect()
}

/// Half the width and height of the map (`m`).
fn map_half_m(region: &Region) -> PointM {
    let half = |cells: usize| 0.5 * cells as f64 * region.cell_m;
    (
        half(region.elevation_m.width()),
        half(region.elevation_m.height()),
    )
}

/// Splits a border on the map into runs that touch land or freshwater lakes, omitting offshore
/// sea-only segments.
fn land_runs(region: &Region, pts: &[PointM]) -> Vec<Vec<[f32; 2]>> {
    let fw = region.elevation_m.width();
    let cover = region.cover.as_slice();
    let is_land = |pt: PointM| -> bool {
        let (fx, fy) = fine_cell_clamped(region, pt.0, pt.1);
        Cover::from_id(cover[fy * fw + fx]).unwrap_or(Cover::Land) != Cover::Sea
    };
    let on_land: Vec<bool> = pts.iter().copied().map(is_land).collect();
    let mut runs = Vec::new();
    let mut current: Vec<[f32; 2]> = Vec::new();
    for i in 0..pts.len() {
        let keep = on_land[i] || (i > 0 && on_land[i - 1]) || (i + 1 < pts.len() && on_land[i + 1]);
        if keep {
            current.push([to_f32(pts[i].0), to_f32(pts[i].1)]);
        } else if current.len() >= 2 {
            runs.push(std::mem::take(&mut current));
        } else {
            current.clear();
        }
    }
    if current.len() >= 2 {
        runs.push(current);
    }
    runs
}

/// Lightweight spatial grid over regional main river vertices for fast border snapping.
struct RegionalRiverIndex {
    cell_m: f64,
    buckets: HashMap<(i32, i32), Vec<[f32; 2]>>,
}

impl RegionalRiverIndex {
    fn build(rivers: &[RiverLine], min_m3ps: f32) -> Self {
        let cell_m = 5_000.0;
        let mut buckets: HashMap<(i32, i32), Vec<[f32; 2]>> = HashMap::new();
        for river in rivers {
            for &[x, y, q] in &river.points {
                if q < min_m3ps {
                    continue;
                }
                let key = Self::key(f64::from(x), f64::from(y), cell_m);
                buckets.entry(key).or_default().push([x, y]);
            }
        }
        Self { cell_m, buckets }
    }

    fn is_empty(&self) -> bool {
        self.buckets.is_empty()
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "regional map coordinates in 5 km buckets fit comfortably in i32"
    )]
    fn key(x: f64, y: f64, cell_m: f64) -> (i32, i32) {
        ((x / cell_m).floor() as i32, (y / cell_m).floor() as i32)
    }

    fn nearest(&self, x: f64, y: f64, max_dist_m: f64) -> Option<(f64, f64, f64)> {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "bucket search radius is a small positive integer"
        )]
        let reach = (max_dist_m / self.cell_m).ceil().clamp(0.0, 64.0) as i32;
        let (kx, ky) = Self::key(x, y, self.cell_m);
        let mut best: Option<(f64, f64, f64)> = None;
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let Some(pts) = self.buckets.get(&(kx + dx, ky + dy)) else {
                    continue;
                };
                for &[px, py] in pts {
                    let d = (f64::from(px) - x).hypot(f64::from(py) - y);
                    if d <= max_dist_m && best.is_none_or(|(_, _, bd)| d < bd) {
                        best = Some((f64::from(px), f64::from(py), d));
                    }
                }
            }
        }
        best
    }
}

/// Snaps world cities inside the visible frame to detailed regional terrain cells.
fn snap_world_cities(
    region: &Region,
    surface: &RegionalSurface,
    world_cities: &[City],
    finder: &ProvinceFinder,
) -> (Vec<ProjectedWorldCity>, Vec<(usize, usize)>, Vec<usize>) {
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let half_w = 0.5 * fw as f64 * region.cell_m;
    let half_h = 0.5 * fh as f64 * region.cell_m;
    let projection = region.projection();

    let mut projected = Vec::new();
    let mut fine_cells = Vec::new();
    let mut coarse_cells = Vec::new();

    for city in world_cities {
        let (east_m, north_m) = region.bent_lat_lon_to_map(city.lat_deg, city.lon_deg);
        if east_m.abs() > half_w || north_m.abs() > half_h {
            continue;
        }
        let (fx, fy) = snap_world_city(region, &surface.banks, city, (east_m, north_m), finder);
        let (snap_e, snap_n) = fine_center_m(region, fx, fy);
        let (snap_lat, snap_lon) = projection.map_to_lat_lon(snap_e, snap_n);
        let coarse = surface.coarse_cell(fx, fy);

        projected.push(ProjectedWorldCity {
            city_id: city.id,
            snapped_lat_deg: snap_lat,
            snapped_lon_deg: snap_lon,
            east_m: snap_e,
            north_m: snap_n,
            province: city.province,
            footprint: None,
        });
        fine_cells.push((fx, fy));
        coarse_cells.push(coarse);
    }
    (projected, fine_cells, coarse_cells)
}

/// Snaps a world city to the best matching fine regional cell within ~0.8 world cells inside its
/// own province. Uses only globe-anchored terrain, rivers, and borders for overlap agreement.
pub(super) fn snap_world_city(
    region: &Region,
    banks: &WettedChannelMask,
    city: &City,
    (east_m, north_m): (f64, f64),
    finder: &ProvinceFinder,
) -> (usize, usize) {
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let (cx, cy) = fine_cell_clamped(region, east_m, north_m);
    let search_m = (0.75 * region.world_cell_m()).min(60_000.0);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "clamped search radius in 2..=120 cells"
    )]
    let radius = ((search_m / region.cell_m).round().clamp(2.0, 120.0)) as isize;
    // Stride fine search on very fine grids so snapping stays < 0.5 ms per city, and separately
    // probe `region.rivers` points within `search_m` so thin rivers are never skipped over.
    let step = (radius / 24).max(1);

    let elev = region.elevation_m.as_slice();
    let cover = region.cover.as_slice();
    let discharge = region.discharge_m3ps.as_slice();
    let cell_m = to_f32(region.cell_m);
    let projection = region.projection();

    let mut best: Option<(f64, usize, usize)> = None;
    let mut best_any: Option<(f64, usize, usize)> = None;
    let mut eval_candidate = |fx: usize, fy: usize, at_confluence: bool| {
        let dist_m = ((fx.cast_signed() - cx.cast_signed()) as f64)
            .hypot((fy.cast_signed() - cy.cast_signed()) as f64)
            * region.cell_m;
        if dist_m > search_m {
            return;
        }
        let idx = fy * fw + fx;
        let cov = Cover::from_id(cover[idx]).unwrap_or(Cover::Land);
        // `Cover::Marsh` can shift under regional `variation` noise, so allow it with a small
        // penalty instead of hard-rejecting and throwing a world city tens of km away.
        if !matches!(cov, Cover::Land | Cover::Marsh)
            || banks.is_wetted(fx, fy)
            || local_slope(elev, fw, fh, fx, fy, cell_m) >= CLIFF_SLOPE
        {
            return;
        }
        let (pe, pn) = fine_center_m(region, fx, fy);
        let unbent = region.unbent_unit(projection.to_globe(pe, pn));
        let (lat, lon) = lat_lon_deg_at(unbent);
        let same_prov = finder.at(lat, lon) == Some(city.province);
        let q = discharge[idx].max(banks.adjacent_river_q(fx, fy));
        let marsh_penalty = if cov == Cover::Marsh { 0.45 } else { 0.0 };
        let score = snap_site_score(
            region,
            banks,
            city.site,
            city.is_port,
            fx,
            fy,
            q,
            at_confluence,
            dist_m / search_m.max(1.0),
        ) - marsh_penalty;
        if same_prov && best.is_none_or(|(b, _, _)| score > b) {
            best = Some((score, fx, fy));
        }
        if best_any.is_none_or(|(b, _, _)| score > b) {
            best_any = Some((score, fx, fy));
        }
    };

    let mut dy = -radius;
    while dy <= radius {
        let fy = (cy.cast_signed() + dy)
            .clamp(0, fh.cast_signed() - 1)
            .cast_unsigned();
        let mut dx = -radius;
        while dx <= radius {
            let fx = (cx.cast_signed() + dx)
                .clamp(0, fw.cast_signed() - 1)
                .cast_unsigned();
            eval_candidate(fx, fy, false);
            dx += step;
        }
        dy += step;
    }

    if step > 1 || city.is_port {
        probe_river_banks(
            region,
            banks,
            (east_m, north_m),
            search_m,
            &mut eval_candidate,
        );
    }

    best.or(best_any).map_or((cx, cy), |(_, fx, fy)| (fx, fy))
}

fn is_confluence_cell(region: &Region, fx: usize, fy: usize) -> bool {
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let discharge = region.discharge_m3ps.as_slice();
    let cover = region.cover.as_slice();
    let mut river_neighbors = 0_u32;
    for dy in -1_isize..=1 {
        for dx in -1_isize..=1 {
            if dx == 0 && dy == 0 {
                continue;
            }
            let (nx, ny) = (fx.cast_signed() + dx, fy.cast_signed() + dy);
            if nx < 0 || ny < 0 || nx >= fw.cast_signed() || ny >= fh.cast_signed() {
                continue;
            }
            let ni = ny.cast_unsigned() * fw + nx.cast_unsigned();
            if Cover::from_id(cover[ni]).unwrap_or(Cover::Land) == Cover::Land
                && discharge[ni] >= 50.0
            {
                river_neighbors += 1;
            }
        }
    }
    river_neighbors >= 3
}

fn probe_river_banks(
    region: &Region,
    banks: &WettedChannelMask,
    (east_m, north_m): (f64, f64),
    search_m: f64,
    eval: &mut impl FnMut(usize, usize, bool),
) {
    const MIN_Q: f32 = 50.0;
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    for river in &region.rivers {
        for &pt in &river.points {
            if pt[2] < MIN_Q {
                continue;
            }
            let (re, rn) = (f64::from(pt[0]), f64::from(pt[1]));
            if (re - east_m).hypot(rn - north_m) > search_m {
                continue;
            }
            let (rx, ry) = fine_cell_clamped(region, re, rn);
            let at_conf = is_confluence_cell(region, rx, ry);
            if !banks.is_wetted(rx, ry) {
                eval(rx, ry, at_conf);
                continue;
            }
            // Step outward across the wetted channel onto the nearest dry bank cells, preserving
            // confluence status from the underlying river centerline point.
            #[expect(
                clippy::cast_possible_truncation,
                reason = "bounded positive bank-step limit fits in isize"
            )]
            let max_bank = (f64::from(crate::regional::river_half_width_m(pt[2])) / region.cell_m)
                .ceil()
                .clamp(1.0, 24.0) as isize
                + 1;
            for (dx, dy) in [(1_isize, 0_isize), (-1, 0), (0, 1), (0, -1)] {
                for s in 1..=max_bank {
                    let nx = rx.cast_signed() + dx * s;
                    let ny = ry.cast_signed() + dy * s;
                    if nx < 0 || ny < 0 || nx >= fw.cast_signed() || ny >= fh.cast_signed() {
                        break;
                    }
                    let (ux, uy) = (nx.cast_unsigned(), ny.cast_unsigned());
                    if !banks.is_wetted(ux, uy) {
                        eval(ux, uy, at_conf);
                        break;
                    }
                }
            }
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "scores fine candidate cells combining site kind, port status, wetted banks, and distance"
)]
fn snap_site_score(
    region: &Region,
    banks: &WettedChannelMask,
    site: SiteKind,
    is_port: bool,
    fx: usize,
    fy: usize,
    q: f32,
    at_confluence: bool,
    norm_dist: f64,
) -> f64 {
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let cover = region.cover.as_slice();
    let mut touches_sea = false;
    let mut touches_lake = false;
    let mut river_neighbors = 0_u32;
    let mut nav_river_near = q >= 150.0 || banks.borders_navigable(fx, fy);
    let discharge = region.discharge_m3ps.as_slice();
    for dy in -1_isize..=1 {
        for dx in -1_isize..=1 {
            if dx == 0 && dy == 0 {
                continue;
            }
            let (nx, ny) = (fx.cast_signed() + dx, fy.cast_signed() + dy);
            if nx < 0 || ny < 0 || nx >= fw.cast_signed() || ny >= fh.cast_signed() {
                continue;
            }
            let ni = ny.cast_unsigned() * fw + nx.cast_unsigned();
            match Cover::from_id(cover[ni]).unwrap_or(Cover::Land) {
                Cover::Sea => touches_sea = true,
                Cover::Lake | Cover::ClosedLake => touches_lake = true,
                Cover::Land if discharge[ni] >= 50.0 => {
                    river_neighbors += 1;
                    if discharge[ni] >= 150.0 {
                        nav_river_near = true;
                    }
                }
                _ => {}
            }
        }
    }
    // Logarithmic discharge scaling distinguishes mainstems from tributaries without growing
    // unboundedly on great rivers and pulling cities tens of kilometres downstream.
    let river_term = (f64::from(q).max(1.0).log10() - 1.5).max(0.0) * 0.25;
    let site_bonus = match site {
        SiteKind::RiverMouth => {
            if touches_sea || touches_lake {
                2.0 + 2.0 * river_term
            } else {
                0.5 * river_term
            }
        }
        SiteKind::Confluence => {
            river_term
                + if at_confluence || river_neighbors >= 3 {
                    1.5
                } else {
                    0.0
                }
        }
        SiteKind::River | SiteKind::HeadOfNavigation => river_term,
        SiteKind::Coast | SiteKind::ShelteredCoast => {
            if touches_sea {
                2.0
            } else {
                0.0
            }
        }
        SiteKind::LakeShore => {
            if touches_lake {
                2.0
            } else {
                0.0
            }
        }
        _ => 0.1 * river_term,
    };
    let port_bonus = if is_port && (touches_sea || touches_lake || nav_river_near) {
        2.5
    } else {
        0.0
    };
    site_bonus + port_bonus - 2.5 * norm_dist
}

/// Pre-industrial urban density (`people/km²`), scaling smoothly from `~6,000` for towns and small
/// cities up to `~18,000` for crowded imperial capitals.
#[must_use]
pub(super) fn urban_density_per_km2(population: f64) -> f64 {
    let t = ((population.max(1_000.0).log10() - 3.7) / 2.0).clamp(0.0, 1.0);
    6_000.0 + 12_000.0 * t
}

/// Grows an organic multi-cell urban footprint on the full regional terrain grid via weighted
/// flood-fill, returning `None` if the physical area spans fewer than [`MIN_FOOTPRINT_CELLS`].
///
/// Stops hard at water, marshes, pans, cliffs, and (when `province` is `Some`) province borders,
/// prefers spreading along entering roads and waterfronts first, and straddles interior rivers
/// with a mild bridge cost.
pub(super) fn grow_urban_footprint(
    region: &Region,
    (start_x, start_y): (usize, usize),
    population: f64,
    province: Option<u32>,
    finder: &ProvinceFinder,
    roads: Option<&RoadMask>,
    banks: Option<&WettedChannelMask>,
) -> (Option<UrbanFootprint>, Vec<(usize, usize)>) {
    let cell_area_km2 = (region.cell_m * region.cell_m) * 1.0e-6;
    if cell_area_km2 <= 0.0 || population <= 0.0 {
        return (None, Vec::new());
    }
    let target_km2 = population / urban_density_per_km2(population);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "target cell count is clamped to MAX_FOOTPRINT_CELLS"
    )]
    let target_cells = ((target_km2 / cell_area_km2).round() as usize).min(MAX_FOOTPRINT_CELLS);
    if target_cells < MIN_FOOTPRINT_CELLS {
        return (None, Vec::new());
    }

    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let elev = region.elevation_m.as_slice();
    let cover = region.cover.as_slice();
    let discharge = region.discharge_m3ps.as_slice();
    let cell_m = to_f32(region.cell_m);
    let projection = region.projection();

    let mut queue = FloodQueue::default();
    let mut visited: HashSet<usize> = HashSet::with_capacity(target_cells * 2);
    let mut best_cost: HashMap<usize, f32> = HashMap::with_capacity(target_cells * 2);
    let mut claimed: Vec<(usize, usize)> = Vec::with_capacity(target_cells);

    let start = start_y * fw + start_x;
    best_cost.insert(start, 0.0);
    queue.push(0.0, cell_u32(start));

    while let Some((cost, node)) = queue.pop() {
        let idx = node as usize;
        if !visited.insert(idx) {
            continue;
        }
        let (x, y) = (idx % fw, idx / fw);
        if banks.is_some_and(|b| b.is_wetted(x, y)) {
            continue;
        }
        claimed.push((x, y));
        if claimed.len() >= target_cells {
            break;
        }
        for (dx, dy, dist) in FOOTPRINT_STEPS {
            let Some((ux, uy, extra_bridge)) =
                footprint_neighbor(banks, cover, fw, fh, x, y, dx, dy)
            else {
                continue;
            };
            let ni = uy * fw + ux;
            if visited.contains(&ni) {
                continue;
            }
            let slope = local_slope(elev, fw, fh, ux, uy, cell_m);
            if slope >= CLIFF_SLOPE {
                continue;
            }
            if let Some(prov_id) = province {
                let (pe, pn) = fine_center_m(region, ux, uy);
                let unbent = region.unbent_unit(projection.to_globe(pe, pn));
                let (lat, lon) = lat_lon_deg_at(unbent);
                if finder.at(lat, lon) != Some(prov_id) {
                    continue;
                }
            }
            let step =
                footprint_step_cost(cover, discharge, banks, fw, fh, ux, uy, dist, slope, roads)
                    + extra_bridge;
            let next_cost = cost + step;
            if best_cost.get(&ni).is_none_or(|&prev| next_cost < prev) {
                best_cost.insert(ni, next_cost);
                queue.push(next_cost, cell_u32(ni));
            }
        }
    }

    if claimed.len() < MIN_FOOTPRINT_CELLS {
        return (None, claimed);
    }
    let rings_m = trace_footprint_rings(region, &claimed);
    let footprint = UrbanFootprint {
        area_km2: claimed.len() as f64 * cell_area_km2,
        cell_count: claimed.len(),
        rings_m,
    };
    (Some(footprint), claimed)
}

const FOOTPRINT_STEPS: [(isize, isize, f32); 8] = [
    (1, 0, 1.0),
    (-1, 0, 1.0),
    (0, 1, 1.0),
    (0, -1, 1.0),
    (1, 1, std::f32::consts::SQRT_2),
    (-1, 1, std::f32::consts::SQRT_2),
    (1, -1, std::f32::consts::SQRT_2),
    (-1, -1, std::f32::consts::SQRT_2),
];

#[expect(
    clippy::too_many_arguments,
    reason = "resolves one 8-way footprint neighbour, bridging wetted interior rivers without claiming them"
)]
fn footprint_neighbor(
    banks: Option<&WettedChannelMask>,
    cover: &[u8],
    fw: usize,
    fh: usize,
    x: usize,
    y: usize,
    dx: isize,
    dy: isize,
) -> Option<(usize, usize, f32)> {
    let (nx, ny) = (x.cast_signed() + dx, y.cast_signed() + dy);
    if nx < 0 || ny < 0 || nx >= fw.cast_signed() || ny >= fh.cast_signed() {
        return None;
    }
    let (mut ux, mut uy) = (nx.cast_unsigned(), ny.cast_unsigned());
    let mut extra_bridge = 0.0_f32;
    if let Some(bm) = banks
        && bm.is_wetted(ux, uy)
    {
        (ux, uy) = step_across_wetted_river(bm, cover, fw, fh, ux, uy, dx, dy)?;
        extra_bridge = INTERIOR_RIVER_BRIDGE_COST;
    }
    let cov = Cover::from_id(cover[uy * fw + ux]).unwrap_or(Cover::Land);
    (cov == Cover::Land).then_some((ux, uy, extra_bridge))
}

#[expect(
    clippy::too_many_arguments,
    reason = "steps across a wetted river channel along one grid direction"
)]
fn step_across_wetted_river(
    banks: &WettedChannelMask,
    cover: &[u8],
    fw: usize,
    fh: usize,
    start_x: usize,
    start_y: usize,
    dx: isize,
    dy: isize,
) -> Option<(usize, usize)> {
    const MAX_BRIDGE_CELLS: isize = 24;
    for s in 1..=MAX_BRIDGE_CELLS {
        let nx = start_x.cast_signed() + dx * s;
        let ny = start_y.cast_signed() + dy * s;
        if nx < 0 || ny < 0 || nx >= fw.cast_signed() || ny >= fh.cast_signed() {
            return None;
        }
        let (ux, uy) = (nx.cast_unsigned(), ny.cast_unsigned());
        if banks.is_wetted(ux, uy) {
            continue;
        }
        let cov = Cover::from_id(cover[uy * fw + ux]).unwrap_or(Cover::Land);
        return (cov == Cover::Land).then_some((ux, uy));
    }
    None
}

#[expect(
    clippy::too_many_arguments,
    reason = "inner flood-fill step cost kernel combining terrain slope, water, bridge, and road tier"
)]
fn footprint_step_cost(
    cover: &[u8],
    discharge: &[f32],
    banks: Option<&WettedChannelMask>,
    fw: usize,
    fh: usize,
    ux: usize,
    uy: usize,
    dist: f32,
    slope: f32,
    roads: Option<&RoadMask>,
) -> f32 {
    let bridge = if discharge[uy * fw + ux] >= FOOTPRINT_CHANNEL_M3PS {
        INTERIOR_RIVER_BRIDGE_COST
    } else {
        0.0
    };
    let waterfront = if is_waterfront(cover, discharge, banks, fw, fh, ux, uy) {
        -0.25
    } else {
        0.0
    };
    let road_mult = match roads.map_or(0, |r| r.tier_at(ux, uy)) {
        3 => FOOTPRINT_MAIN_ROAD_MULT,
        2 => FOOTPRINT_REGIONAL_ROAD_MULT,
        1 => FOOTPRINT_MINOR_ROAD_MULT,
        _ => 1.0,
    };
    (dist * road_mult * (1.0 + 8.0 * slope + waterfront)).max(0.18) + bridge
}

fn is_waterfront(
    cover: &[u8],
    discharge: &[f32],
    banks: Option<&WettedChannelMask>,
    w: usize,
    h: usize,
    x: usize,
    y: usize,
) -> bool {
    if discharge[y * w + x] >= 30.0 || banks.is_some_and(|b| b.borders_wetted(x, y)) {
        return true;
    }
    for (dx, dy) in [(1_isize, 0_isize), (-1, 0), (0, 1), (0, -1)] {
        let (nx, ny) = (x.cast_signed() + dx, y.cast_signed() + dy);
        if nx < 0 || ny < 0 || nx >= w.cast_signed() || ny >= h.cast_signed() {
            continue;
        }
        let ni = ny.cast_unsigned() * w + nx.cast_unsigned();
        if matches!(
            Cover::from_id(cover[ni]).unwrap_or(Cover::Land),
            Cover::Sea | Cover::Lake | Cover::ClosedLake
        ) || discharge[ni] >= 30.0
        {
            return true;
        }
    }
    false
}

/// Traces smoothed outer boundary polygon ring(s) around a set of fine regional grid cells.
fn trace_footprint_rings(region: &Region, cells: &[(usize, usize)]) -> Vec<Vec<[f32; 2]>> {
    let set: HashSet<(usize, usize)> = cells.iter().copied().collect();
    let mut edges: BTreeMap<(usize, usize), Vec<(usize, usize)>> = BTreeMap::new();
    for &(x, y) in cells {
        if y == 0 || !set.contains(&(x, y - 1)) {
            edges.entry((x, y)).or_default().push((x + 1, y));
        }
        if !set.contains(&(x + 1, y)) {
            edges.entry((x + 1, y)).or_default().push((x + 1, y + 1));
        }
        if !set.contains(&(x, y + 1)) {
            edges.entry((x + 1, y + 1)).or_default().push((x, y + 1));
        }
        if x == 0 || !set.contains(&(x - 1, y)) {
            edges.entry((x, y + 1)).or_default().push((x, y));
        }
    }

    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let west_m = -0.5 * fw as f64 * region.cell_m;
    let north_m = 0.5 * fh as f64 * region.cell_m;
    let to_m = |(vx, vy): (usize, usize)| {
        (
            west_m + vx as f64 * region.cell_m,
            north_m - vy as f64 * region.cell_m,
        )
    };

    let mut rings = Vec::new();
    while let Some((&start, _)) = edges.iter().find(|(_, v)| !v.is_empty()) {
        let mut ring = Vec::new();
        let mut cur = start;
        loop {
            ring.push(cur);
            let next = edges.get_mut(&cur).and_then(Vec::pop);
            let Some(next) = next else {
                break;
            };
            cur = next;
            if cur == start {
                break;
            }
        }
        if ring.len() < 3 {
            continue;
        }
        // Drop collinear grid steps before Chaikin smoothing so straight edges stay compact.
        let mut simplified = Vec::with_capacity(ring.len());
        let n = ring.len();
        for i in 0..n {
            let prev = ring[(i + n - 1) % n];
            let curr = ring[i];
            let next = ring[(i + 1) % n];
            let colinear =
                (prev.0 == curr.0 && curr.0 == next.0) || (prev.1 == curr.1 && curr.1 == next.1);
            if !colinear {
                simplified.push(to_m(curr));
            }
        }
        if simplified.len() < 3 {
            continue;
        }
        // One gentle closed Chaikin pass gives organic urban outlines.
        let m = simplified.len();
        let mut smoothed = Vec::with_capacity(m * 2);
        for i in 0..m {
            let a = simplified[i];
            let b = simplified[(i + 1) % m];
            smoothed.push([
                to_f32(0.75 * a.0 + 0.25 * b.0),
                to_f32(0.75 * a.1 + 0.25 * b.1),
            ]);
            smoothed.push([
                to_f32(0.25 * a.0 + 0.75 * b.0),
                to_f32(0.25 * a.1 + 0.75 * b.1),
            ]);
        }
        rings.push(smoothed);
    }
    rings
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

struct ProjectRoutesOut {
    routes: Vec<ProjectedWorldRoute>,
    main_road_cells: Vec<bool>,
    world_road_cells: Vec<bool>,
    world_route_junctions: Vec<bool>,
    gates: Vec<Gate>,
    world_legs: Vec<ProjectedWorldLeg>,
    trace_fallbacks: usize,
}

fn polyline_len_m(pts: &[PointM]) -> f64 {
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
    let nav_floor = TravelConfig::default().navigable_m3ps * 0.5;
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
    let pin_edge = |mut p: PointM| {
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
        p
    };
    if matches(base) {
        return Some((base, pin_edge(grid.cell_center_m(base).unwrap_or(point_m))));
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "clamped positive edge-snap cell search radius"
    )]
    let max_steps = (max_m / cell_m).ceil().clamp(1.0, 128.0) as isize;
    let mut best: Option<(f64, usize)> = None;
    for dist in 1..=max_steps {
        for offset in -dist..=dist {
            let candidates = [
                (on_west || on_east).then_some((bx, by + offset)),
                (on_north || on_south).then_some((bx + offset, by)),
            ];
            for cand in candidates.into_iter().flatten() {
                if cand.0 < 0
                    || cand.1 < 0
                    || cand.0 >= w.cast_signed()
                    || cand.1 >= h.cast_signed()
                {
                    continue;
                }
                let c = cand.1.cast_unsigned() * w + cand.0.cast_unsigned();
                if !matches(c) {
                    continue;
                }
                if let Some(cm) = grid.cell_center_m(c) {
                    let d = (cm.0 - point_m.0).hypot(cm.1 - point_m.1);
                    if best.is_none_or(|(bd, _)| d < bd) {
                        best = Some((d, c));
                    }
                }
            }
        }
        if best.is_some() {
            break;
        }
    }
    let (_, c) = best?;
    let mut snapped = grid.cell_center_m(c).unwrap_or(point_m);
    // Keep the gate coordinate pinned flush to the frame boundary axis it crossed.
    let half_w = 0.5 * w as f64 * cell_m;
    let half_h = 0.5 * h as f64 * cell_m;
    if on_west {
        snapped.0 = -half_w;
    } else if on_east {
        snapped.0 = half_w;
    }
    if on_north {
        snapped.1 = half_h;
    } else if on_south {
        snapped.1 = -half_h;
    }
    Some((c, snapped))
}

/// Re-traces the parts of world routes on the map onto the regional travel grid using unified
/// `trace_leg`, snapping frame-edge gates to the matching land or water surface.
fn project_routes(
    region: &Region,
    surface: &RegionalSurface,
    travel: &mut Travel<'_>,
    world_cities: &[City],
    projected_cities: &[ProjectedWorldCity],
    world_routes: &[Route],
) -> ProjectRoutesOut {
    let cell_count = surface.ground.grid.len();
    let half = map_half_m(region);
    let snapped_by_id: HashMap<u32, PointM> = projected_cities
        .iter()
        .map(|c| (c.city_id, (c.east_m, c.north_m)))
        .collect();
    let city_by_id: HashMap<u32, &City> = world_cities.iter().map(|c| (c.id, c)).collect();
    let nav_floor = TravelConfig::default().navigable_m3ps * 0.5;
    let river_index = RiverCenterlineIndex::build(region, nav_floor);
    let river_banks = super::banks::RiverBankIndex::build(region);

    let mut out = ProjectRoutesOut {
        routes: Vec::new(),
        main_road_cells: vec![false; cell_count],
        world_road_cells: vec![false; cell_count],
        world_route_junctions: Vec::new(),
        gates: Vec::new(),
        world_legs: Vec::new(),
        trace_fallbacks: 0,
    };
    let mut road_count = vec![0_u8; cell_count];
    let mut search = super::super::travel::Search::new(travel);

    for route in world_routes {
        if route.line.len() < 2 {
            continue;
        }
        let warped = warp_route(region, route, &snapped_by_id, &city_by_id);
        let total_len_m = polyline_len_m(&warped).max(1.0);
        let in_frame = route.cities.map(|id| snapped_by_id.contains_key(&id));
        let last_pt = warped.last().copied();
        let snap_reach = if route.way == RouteWay::Boat {
            BOAT_CORRIDOR_M
        } else {
            ROAD_CORRIDOR_M
        };

        for mut run in clip_runs(&warped, half) {
            if run.len() < 2 {
                continue;
            }
            let at_city = [
                in_frame[0] && run.first() == warped.first(),
                in_frame[1] && run.last().copied() == last_pt,
            ];
            let Some(temp_harbours) = snap_run_gates(
                &surface.ground,
                travel,
                route,
                &warped,
                total_len_m,
                at_city,
                snap_reach,
                &mut run,
                &mut out.gates,
            ) else {
                continue;
            };
            // Check after gate snapping too: two clipped corner points can snap onto the same
            // coarse water cell (e.g. a corner grazing a frame boundary).
            if run_is_single_cell(&surface.ground, &run) {
                for cell in temp_harbours {
                    travel.harbour[cell] = false;
                }
                continue;
            }
            let traced = trace_leg(
                region,
                travel,
                &mut search,
                &river_index,
                &river_banks,
                route.way,
                &run,
                true,
            );
            for cell in temp_harbours {
                travel.harbour[cell] = false;
            }
            let (line_m, water_spans) = record_traced_world_run(
                &surface.ground,
                route,
                &run,
                traced,
                &mut road_count,
                &mut out,
            );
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
    }

    out.world_route_junctions = road_count.into_iter().map(|n| n >= 2).collect();
    out
}

fn run_is_single_cell(ground: &Ground, run: &[PointM]) -> bool {
    run.first()
        .zip(run.last())
        .and_then(|(a, b)| {
            Some((
                ground.grid.cell_near_map(a.0, a.1)?,
                ground.grid.cell_near_map(b.0, b.1)?,
            ))
        })
        .is_some_and(|(a, b)| a == b)
}

#[expect(
    clippy::too_many_arguments,
    reason = "snaps both out-of-frame endpoints of one clipped world route run to frame-edge gates"
)]
fn snap_run_gates(
    ground: &Ground,
    travel: &mut Travel<'_>,
    route: &Route,
    warped: &[PointM],
    total_len_m: f64,
    at_city: [bool; 2],
    snap_reach: f64,
    run: &mut [PointM],
    gates: &mut Vec<Gate>,
) -> Option<Vec<usize>> {
    let mut temp_harbours = Vec::new();
    for end in [0_usize, 1] {
        if at_city[end] {
            continue;
        }
        let slot_idx = if end == 0 { 0 } else { run.len() - 1 };
        let pt = run[slot_idx];
        let Some((cell, snapped_m)) = snap_gate_cell(ground, pt, route.way, snap_reach) else {
            // If an out-of-frame boat endpoint cannot snap to any water/river cell along the
            // frame edge, this clipped run grazes a dry frame corner and must not draw across land.
            for h in temp_harbours {
                travel.harbour[h] = false;
            }
            return None;
        };
        let before_m = prefix_len_before(warped, pt);
        let outside_m = if end == 0 {
            before_m
        } else {
            (total_len_m - before_m).max(0.0)
        };
        gates.push(Gate {
            external_city_id: route.cities[end],
            way: route.way,
            coarse_cell: cell,
            map_m: snapped_m,
            remaining_days: (route.days * outside_m / total_len_m).max(0.0),
        });
        if route.way == RouteWay::Boat && !travel.harbour[cell] {
            travel.harbour[cell] = true;
            temp_harbours.push(cell);
        }
        run[slot_idx] = snapped_m;
    }
    Some(temp_harbours)
}

fn record_traced_world_run(
    ground: &Ground,
    route: &Route,
    run: &[PointM],
    traced: Option<super::trace::TracedLeg>,
    road_count: &mut [u8],
    out: &mut ProjectRoutesOut,
) -> (Vec<[f32; 2]>, Vec<WaterSpan>) {
    let Some(leg) = traced else {
        out.trace_fallbacks += 1;
        return (
            run.iter().map(|&(e, n)| [to_f32(e), to_f32(n)]).collect(),
            route.water_spans.clone(),
        );
    };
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
    let start_m = *run.first().unwrap_or(&(0.0, 0.0));
    let end_m = *run.last().unwrap_or(&start_m);
    out.world_legs.push(ProjectedWorldLeg {
        route_idx: out.routes.len(),
        endpoints: route.cities.map(RegionalEndpoint::WorldCity),
        way: route.way,
        level: route.level,
        days: leg.days,
        cells: leg.cells,
        cell_water_kinds: leg.cell_water_kinds,
        start_m,
        end_m,
    });
    (leg.line_m, spans)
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

/// Map position (`m` east and north of frame centre) of fine cell `(fx, fy)`.
#[inline]
pub(super) fn fine_center_m(region: &Region, fx: usize, fy: usize) -> (f64, f64) {
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    (
        -0.5 * fw as f64 * region.cell_m + (fx as f64 + 0.5) * region.cell_m,
        0.5 * fh as f64 * region.cell_m - (fy as f64 + 0.5) * region.cell_m,
    )
}

/// Clamped fine cell `(fx, fy)` containing map position `(east_m, north_m)`.
#[inline]
pub(super) fn fine_cell_clamped(region: &Region, east_m: f64, north_m: f64) -> (usize, usize) {
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let west_m = -0.5 * fw as f64 * region.cell_m;
    let north_top_m = 0.5 * fh as f64 * region.cell_m;
    let fx = super::super::grid::floor_index((east_m - west_m) / region.cell_m, fw);
    let fy = super::super::grid::floor_index((north_top_m - north_m) / region.cell_m, fh);
    (fx, fy)
}
