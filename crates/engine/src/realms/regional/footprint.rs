//! Organic built-up areas of cities and towns, grown over the full-resolution terrain.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::f32::consts::SQRT_2;

use rayon::prelude::*;

use crate::d8::FloodQueue;
use crate::grid::to_f32;
use crate::math::cell_u32;
use crate::realms::{ProvinceFinder, RouteLevel, RouteWay};
use crate::regional::{Cover, Region};

use super::banks::WettedChannelMask;
use super::fine::{FineGrid, cell_clamped, center_m, half_m, neighbors4, province_at};
use super::surface::CLIFF_SLOPE;
use super::{ProjectedWorldRoute, RegionalRoute, RegionalSettlement, UrbanFootprint};

/// Minimum footprint cell count on the full regional grid required to emit an [`UrbanFootprint`].
const MIN_FOOTPRINT_CELLS: usize = 4;
/// Safety cap on flood-filled footprint cells per settlement.
const MAX_FOOTPRINT_CELLS: usize = 8_000;
/// Bridge penalty added when an interior river-city footprint straddles a main channel.
const INTERIOR_RIVER_BRIDGE_COST: f32 = 1.6;
/// Widest wetted channel (cells) that a footprint bridges.
const MAX_BRIDGE_CELLS: isize = 24;
/// Minimum discharge (`m³/s`) treated as a channel requiring a bridge penalty inside a footprint.
const FOOTPRINT_CHANNEL_M3PS: f32 = 100.0;
/// Minimum discharge (`m³/s`) of a river whose banks draw a footprint along them.
const WATERFRONT_M3PS: f32 = 30.0;

/// Flood-fill step-cost multipliers for cells on/beside roads so urban footprints ribbon along
/// entering roads before filling off-road blocks.
const FOOTPRINT_MAIN_ROAD_MULT: f32 = 0.38;
const FOOTPRINT_REGIONAL_ROAD_MULT: f32 = 0.48;
const FOOTPRINT_MINOR_ROAD_MULT: f32 = 0.65;

const FOOTPRINT_STEPS: [(isize, isize, f32); 8] = [
    (1, 0, 1.0),
    (-1, 0, 1.0),
    (0, 1, 1.0),
    (0, -1, 1.0),
    (1, 1, SQRT_2),
    (-1, 1, SQRT_2),
    (1, -1, SQRT_2),
    (-1, -1, SQRT_2),
];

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
                let (fx, fy) = cell_clamped(region, e0 + (e1 - e0) * t, n0 + (n1 - n0) * t);
                self.mark(fx, fy, tier);
                if tier >= 2 {
                    for (nx, ny) in neighbors4((fx, fy), (self.width, self.height)) {
                        self.mark(nx, ny, 1);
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
    fn tier_at(&self, x: usize, y: usize) -> u8 {
        self.tiers[y * self.width + x]
    }
}

/// Pre-industrial urban density (`people/km²`), scaling smoothly from `~6,000` for towns and small
/// cities up to `~18,000` for crowded imperial capitals.
fn urban_density_per_km2(population: f64) -> f64 {
    let t = ((population.max(1_000.0).log10() - 3.7) / 2.0).clamp(0.0, 1.0);
    6_000.0 + 12_000.0 * t
}

/// What a footprint grows over.
struct Site<'a> {
    fine: FineGrid<'a>,
    roads: Option<&'a RoadMask>,
    banks: Option<&'a WettedChannelMask>,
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

    let fine = FineGrid::new(region);
    let site = Site { fine, roads, banks };
    let mut queue = FloodQueue::default();
    let mut visited: HashSet<usize> = HashSet::with_capacity(target_cells * 2);
    let mut best_cost: HashMap<usize, f32> = HashMap::with_capacity(target_cells * 2);
    let mut claimed: Vec<(usize, usize)> = Vec::with_capacity(target_cells);

    let start = start_y * fine.width + start_x;
    best_cost.insert(start, 0.0);
    queue.push(0.0, cell_u32(start));

    while let Some((cost, node)) = queue.pop() {
        let idx = node as usize;
        if !visited.insert(idx) {
            continue;
        }
        let (x, y) = (idx % fine.width, idx / fine.width);
        if site.is_wetted(x, y) {
            continue;
        }
        claimed.push((x, y));
        if claimed.len() >= target_cells {
            break;
        }
        for (dx, dy, dist) in FOOTPRINT_STEPS {
            let Some(((ux, uy), bridge)) = site.neighbor((x, y), (dx, dy)) else {
                continue;
            };
            let ni = uy * fine.width + ux;
            if visited.contains(&ni) {
                continue;
            }
            let slope = fine.slope(ux, uy);
            if slope >= CLIFF_SLOPE {
                continue;
            }
            if province.is_some()
                && province_at(region, finder, center_m(region, ux, uy)) != province
            {
                continue;
            }
            let next_cost = cost + (site.step_cost((ux, uy), dist, slope) + bridge);
            if best_cost.get(&ni).is_none_or(|&prev| next_cost < prev) {
                best_cost.insert(ni, next_cost);
                queue.push(next_cost, cell_u32(ni));
            }
        }
    }

    if claimed.len() < MIN_FOOTPRINT_CELLS {
        return (None, claimed);
    }
    let footprint = UrbanFootprint {
        area_km2: claimed.len() as f64 * cell_area_km2,
        cell_count: claimed.len(),
        rings_m: trace_footprint_rings(region, &claimed),
    };
    (Some(footprint), claimed)
}

impl Site<'_> {
    fn is_wetted(&self, x: usize, y: usize) -> bool {
        self.banks.is_some_and(|b| b.is_wetted(x, y))
    }

    /// The land cell one step away, or the one across a wetted river there, and the cost of the
    /// bridge to it.
    fn neighbor(&self, at: (usize, usize), by: (isize, isize)) -> Option<((usize, usize), f32)> {
        let (x, y) = self.fine.offset(at, by)?;
        let (to, bridge) = if self.is_wetted(x, y) {
            (self.across_river((x, y), by)?, INTERIOR_RIVER_BRIDGE_COST)
        } else {
            ((x, y), 0.0)
        };
        (self.fine.cover(to.0, to.1) == Cover::Land).then_some((to, bridge))
    }

    /// First dry cell beyond a wetted river channel in one direction.
    fn across_river(
        &self,
        from: (usize, usize),
        (dx, dy): (isize, isize),
    ) -> Option<(usize, usize)> {
        (1..=MAX_BRIDGE_CELLS)
            .map_while(|s| self.fine.offset(from, (dx * s, dy * s)))
            .find(|&(x, y)| !self.is_wetted(x, y))
    }

    fn step_cost(&self, (x, y): (usize, usize), dist: f32, slope: f32) -> f32 {
        let bridge = if self.fine.discharge_m3ps(x, y) >= FOOTPRINT_CHANNEL_M3PS {
            INTERIOR_RIVER_BRIDGE_COST
        } else {
            0.0
        };
        let waterfront = if self.is_waterfront(x, y) { -0.25 } else { 0.0 };
        let road_mult = match self.roads.map_or(0, |r| r.tier_at(x, y)) {
            3 => FOOTPRINT_MAIN_ROAD_MULT,
            2 => FOOTPRINT_REGIONAL_ROAD_MULT,
            1 => FOOTPRINT_MINOR_ROAD_MULT,
            _ => 1.0,
        };
        (dist * road_mult * (1.0 + 8.0 * slope + waterfront)).max(0.18) + bridge
    }

    fn is_waterfront(&self, x: usize, y: usize) -> bool {
        let on_river = |x, y| self.fine.discharge_m3ps(x, y) >= WATERFRONT_M3PS;
        on_river(x, y)
            || self.banks.is_some_and(|b| b.borders_wetted(x, y))
            || self
                .fine
                .neighbors4(x, y)
                .any(|(nx, ny)| self.fine.cover(nx, ny).is_water() || on_river(nx, ny))
    }
}

/// Footprints of the towns and villages that are large enough to have one.
pub(super) fn settlement_footprints(
    region: &Region,
    finder: &ProvinceFinder,
    banks: &WettedChannelMask,
    world_routes: &[ProjectedWorldRoute],
    regional_routes: &[RegionalRoute],
    settlements: &[RegionalSettlement],
) -> Vec<(u32, UrbanFootprint)> {
    let projection = region.projection();
    let roads = RoadMask::from_routes(region, world_routes, regional_routes);
    settlements
        .par_iter()
        .filter_map(|s| {
            let (e, n) = projection.lat_lon_to_map(s.lat_deg, s.lon_deg);
            let (footprint, _) = grow_urban_footprint(
                region,
                cell_clamped(region, e, n),
                s.population,
                s.province,
                finder,
                Some(&roads),
                Some(banks),
            );
            Some((s.id, footprint?))
        })
        .collect()
}

/// Traces smoothed outer boundary polygon ring(s) around a set of fine regional grid cells.
fn trace_footprint_rings(region: &Region, cells: &[(usize, usize)]) -> Vec<Vec<[f32; 2]>> {
    let (half_w, half_h) = half_m(region);
    let to_m = |(vx, vy): (usize, usize)| {
        (
            -half_w + vx as f64 * region.cell_m,
            half_h - vy as f64 * region.cell_m,
        )
    };
    boundary_loops(cells)
        .iter()
        .filter_map(|ring| {
            // Drop collinear grid steps before smoothing so straight edges stay compact.
            let n = ring.len();
            let corners: Vec<(f64, f64)> = (0..n)
                .filter(|&i| {
                    let (prev, curr, next) = (ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]);
                    !((prev.0 == curr.0 && curr.0 == next.0)
                        || (prev.1 == curr.1 && curr.1 == next.1))
                })
                .map(|i| to_m(ring[i]))
                .collect();
            (corners.len() >= 3).then(|| round_corners(&corners))
        })
        .collect()
}

/// Closed loops of cell corners around a set of cells, always in the same order.
fn boundary_loops(cells: &[(usize, usize)]) -> Vec<Vec<(usize, usize)>> {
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
    let mut rings = Vec::new();
    while let Some((&start, _)) = edges.first_key_value() {
        let mut ring = Vec::new();
        let mut cur = start;
        loop {
            ring.push(cur);
            let Some(ends) = edges.get_mut(&cur) else {
                break;
            };
            let next = ends.pop();
            if ends.is_empty() {
                edges.remove(&cur);
            }
            match next {
                Some(next) if next != start => cur = next,
                _ => break,
            }
        }
        if ring.len() >= 3 {
            rings.push(ring);
        }
    }
    rings
}

/// One gentle closed Chaikin pass, which gives organic urban outlines.
fn round_corners(corners: &[(f64, f64)]) -> Vec<[f32; 2]> {
    let m = corners.len();
    let mut smoothed = Vec::with_capacity(m * 2);
    for i in 0..m {
        let (a, b) = (corners[i], corners[(i + 1) % m]);
        smoothed.push([
            to_f32(0.75 * a.0 + 0.25 * b.0),
            to_f32(0.75 * a.1 + 0.25 * b.1),
        ]);
        smoothed.push([
            to_f32(0.25 * a.0 + 0.75 * b.0),
            to_f32(0.25 * a.1 + 0.75 * b.1),
        ]);
    }
    smoothed
}
