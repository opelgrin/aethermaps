//! Where world cities stand on the detailed terrain of a region.

use crate::realms::regional::ProjectedWorldCity;
use crate::realms::regional::banks::WettedChannelMask;
use crate::realms::regional::clip::PointM;
use crate::realms::regional::fine::{FineGrid, cell_clamped, center_m, half_m, province_at};
use crate::realms::regional::surface::{CLIFF_SLOPE, RegionalSurface};
use crate::realms::{City, ProvinceFinder, SiteKind};
use crate::regional::{Cover, Region, river_half_width_m};

/// Minimum discharge (`m³/s`) of a river that draws a city to its banks or a confluence.
const CITY_RIVER_M3PS: f32 = 50.0;
/// Minimum discharge (`m³/s`) of a river that a port city can stand on.
const PORT_RIVER_M3PS: f32 = 150.0;
/// Rivers around a cell from which it is a confluence.
const CONFLUENCE_RIVERS: usize = 3;

/// A world city on a regional map.
pub(in crate::realms::regional) struct CityAnchor<'w> {
    pub(in crate::realms::regional) city: &'w City,
    /// Fine cell that the city was snapped to.
    pub(in crate::realms::regional) fine: (usize, usize),
    /// Travel cell around it.
    pub(in crate::realms::regional) cell: usize,
}

/// Snaps world cities inside the visible frame to detailed regional terrain cells.
pub(super) fn snap_world_cities<'w>(
    region: &Region,
    surface: &RegionalSurface,
    world_cities: &'w [City],
    finder: &ProvinceFinder,
) -> (Vec<CityAnchor<'w>>, Vec<ProjectedWorldCity>) {
    let half = half_m(region);
    world_cities
        .iter()
        .filter_map(|city| {
            let at = region.bent_lat_lon_to_map(city.lat_deg, city.lon_deg);
            if at.0.abs() > half.0 || at.1.abs() > half.1 {
                return None;
            }
            let fine = snap_world_city(region, &surface.banks, city, at, finder);
            let (east_m, north_m) = center_m(region, fine.0, fine.1);
            let (lat_deg, lon_deg) = region.projection().map_to_lat_lon(east_m, north_m);
            let anchor = CityAnchor {
                city,
                fine,
                cell: surface.coarse_cell(fine.0, fine.1),
            };
            let projected = ProjectedWorldCity {
                city_id: city.id,
                snapped_lat_deg: lat_deg,
                snapped_lon_deg: lon_deg,
                east_m,
                north_m,
                province: city.province,
                footprint: None,
            };
            Some((anchor, projected))
        })
        .unzip()
}

/// Snaps a world city to the best matching fine regional cell within ~0.8 world cells inside its
/// own province. Uses only globe-anchored terrain, rivers, and borders for overlap agreement.
pub(in crate::realms::regional) fn snap_world_city(
    region: &Region,
    banks: &WettedChannelMask,
    city: &City,
    at: PointM,
    finder: &ProvinceFinder,
) -> (usize, usize) {
    let fine = FineGrid::new(region);
    let (cx, cy) = cell_clamped(region, at.0, at.1);
    let search_m = (0.75 * region.world_cell_m()).min(60_000.0);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "clamped search radius in 2..=120 cells"
    )]
    let radius = ((search_m / region.cell_m).round().clamp(2.0, 120.0)) as isize;
    // Stride fine search on very fine grids so snapping stays < 0.5 ms per city, and separately
    // probe `region.rivers` points within `search_m` so thin rivers are never skipped over.
    let step = (radius / 24).max(1);

    let mut best: Option<(f64, usize, usize)> = None;
    let mut best_any: Option<(f64, usize, usize)> = None;
    let mut eval_candidate = |fx: usize, fy: usize, at_confluence: bool| {
        let dist_m = ((fx.cast_signed() - cx.cast_signed()) as f64)
            .hypot((fy.cast_signed() - cy.cast_signed()) as f64)
            * region.cell_m;
        if dist_m > search_m {
            return;
        }
        // `Cover::Marsh` can shift under regional `variation` noise, so allow it with a small
        // penalty instead of hard-rejecting and throwing a world city tens of km away.
        let marsh_penalty = match fine.cover(fx, fy) {
            Cover::Land => 0.0,
            Cover::Marsh => 0.45,
            _ => return,
        };
        if banks.is_wetted(fx, fy) || fine.slope(fx, fy) >= CLIFF_SLOPE {
            return;
        }
        let norm_dist = dist_m / search_m.max(1.0);
        let score =
            snap_site_score(&fine, banks, city, (fx, fy), at_confluence, norm_dist) - marsh_penalty;
        if best.is_none_or(|(b, _, _)| score > b)
            && province_at(region, finder, center_m(region, fx, fy)) == Some(city.province)
        {
            best = Some((score, fx, fy));
        }
        if best_any.is_none_or(|(b, _, _)| score > b) {
            best_any = Some((score, fx, fy));
        }
    };

    let clamped = |from: usize, by: isize, count: usize| {
        (from.cast_signed() + by)
            .clamp(0, count.cast_signed() - 1)
            .cast_unsigned()
    };
    let steps = || (0..=2 * radius / step).map(|i| i * step - radius);
    for dy in steps() {
        for dx in steps() {
            let (fx, fy) = (clamped(cx, dx, fine.width), clamped(cy, dy, fine.height));
            eval_candidate(fx, fy, false);
        }
    }
    if step > 1 || city.is_port {
        probe_river_banks(region, banks, at, search_m, &mut eval_candidate);
    }

    best.or(best_any).map_or((cx, cy), |(_, fx, fy)| (fx, fy))
}

/// Number of cells around a cell that carry a river.
fn rivers_around(fine: &FineGrid<'_>, x: usize, y: usize) -> usize {
    fine.neighbors8(x, y)
        .filter(|&(nx, ny)| {
            fine.cover(nx, ny) == Cover::Land && fine.discharge_m3ps(nx, ny) >= CITY_RIVER_M3PS
        })
        .count()
}

fn probe_river_banks(
    region: &Region,
    banks: &WettedChannelMask,
    (east_m, north_m): PointM,
    search_m: f64,
    eval: &mut impl FnMut(usize, usize, bool),
) {
    let fine = FineGrid::new(region);
    for &[re, rn, q] in region.rivers.iter().flat_map(|r| &r.points) {
        let (re, rn) = (f64::from(re), f64::from(rn));
        if q < CITY_RIVER_M3PS || (re - east_m).hypot(rn - north_m) > search_m {
            continue;
        }
        let (rx, ry) = cell_clamped(region, re, rn);
        let at_confluence = rivers_around(&fine, rx, ry) >= CONFLUENCE_RIVERS;
        if !banks.is_wetted(rx, ry) {
            eval(rx, ry, at_confluence);
            continue;
        }
        // Step outward across the wetted channel onto the nearest dry bank cells, preserving
        // confluence status from the underlying river centerline point.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "bounded positive bank-step limit fits in isize"
        )]
        let max_bank = (f64::from(river_half_width_m(q)) / region.cell_m)
            .ceil()
            .clamp(1.0, 24.0) as isize
            + 1;
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let bank = (1..=max_bank)
                .map_while(|s| fine.offset((rx, ry), (dx * s, dy * s)))
                .find(|&(x, y)| !banks.is_wetted(x, y));
            if let Some((x, y)) = bank {
                eval(x, y, at_confluence);
            }
        }
    }
}

/// How well a fine cell suits a city, by its kind of site, port status, and distance (`0..=1` of
/// the search radius).
fn snap_site_score(
    fine: &FineGrid<'_>,
    banks: &WettedChannelMask,
    city: &City,
    (fx, fy): (usize, usize),
    at_confluence: bool,
    norm_dist: f64,
) -> f64 {
    let q = fine
        .discharge_m3ps(fx, fy)
        .max(banks.adjacent_river_q(fx, fy));
    let mut touches_sea = false;
    let mut touches_lake = false;
    let mut port_river_near = q >= PORT_RIVER_M3PS || banks.borders_navigable(fx, fy);
    for (nx, ny) in fine.neighbors8(fx, fy) {
        match fine.cover(nx, ny) {
            Cover::Sea => touches_sea = true,
            Cover::Lake | Cover::ClosedLake => touches_lake = true,
            Cover::Land => port_river_near |= fine.discharge_m3ps(nx, ny) >= PORT_RIVER_M3PS,
            Cover::Marsh | Cover::Pan => {}
        }
    }
    let bonus_if = |holds: bool, bonus: f64| if holds { bonus } else { 0.0 };
    // Logarithmic discharge scaling distinguishes mainstems from tributaries without growing
    // unboundedly on great rivers and pulling cities tens of kilometres downstream.
    let river_term = (f64::from(q).max(1.0).log10() - 1.5).max(0.0) * 0.25;
    let site_bonus = match city.site {
        SiteKind::RiverMouth if touches_sea || touches_lake => 2.0 + 2.0 * river_term,
        SiteKind::RiverMouth => 0.5 * river_term,
        SiteKind::Confluence => {
            let confluence = at_confluence || rivers_around(fine, fx, fy) >= CONFLUENCE_RIVERS;
            river_term + bonus_if(confluence, 1.5)
        }
        SiteKind::River | SiteKind::HeadOfNavigation => river_term,
        SiteKind::Coast | SiteKind::ShelteredCoast => bonus_if(touches_sea, 2.0),
        SiteKind::LakeShore => bonus_if(touches_lake, 2.0),
        _ => 0.1 * river_term,
    };
    let can_land = touches_sea || touches_lake || port_river_near;
    site_bonus + bonus_if(city.is_port && can_land, 2.5) - 2.5 * norm_dist
}
