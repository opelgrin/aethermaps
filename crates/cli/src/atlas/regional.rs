//! Regional maps next to the part of the world they were made from.

use std::path::Path;

use aether_engine::palette::{MARSH_RGB, PAN_RGB};
use aether_engine::realms::{
    HAMLET_MAX_POPULATION, RegionalPoliticalMap, RouteLevel, RouteWay, SettlementTier,
};
use aether_engine::regional::{Cover, Projection, Region, faintest_river_m3ps, river_half_width_m};
use aether_engine::{Grid, HydrologyMaps, KoppenClass};
use anyhow::Result;
use image::{Rgba, RgbaImage};

use super::tectonics::{light, shade};
use super::{
    BG_COLOR, ENDORHEIC_LAKE_COLOR, FRESHWATER_LAKE_COLOR, GUTTER, HEADER_H, MARGIN, RIVER_COLOR,
    TEXT_MUTED, TEXT_PRIMARY, blend, opaque, save,
};
use crate::font::draw_text;
use crate::palette::{apply_shade, biome_color};

/// Longest side of each map in the sheet (`px`).
const SHEET_PX: usize = 1_000;
/// Discharge (`m³/s`) of the smallest rivers drawn in world cells.
const FAINTEST_WORLD_RIVER_M3PS: f32 = 100.0;

/// What land shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layer {
    Elevation,
    Biome,
}

/// World data drawn beside a region.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WorldMaps<'a> {
    pub(crate) elevation_m: &'a Grid<f32>,
    pub(crate) hydrology: &'a HydrologyMaps,
    pub(crate) biome: &'a Grid<u8>,
    pub(crate) koppen: &'a Grid<u8>,
}

/// Draws a region beside its part of the world, in the same projection.
pub(crate) fn render_region_sheet(
    title: &str,
    subtitle: &str,
    (region, layer): (&Region, Layer),
    world: WorldMaps<'_>,
    out: &Path,
) -> Result<()> {
    let (w, h) = (region.elevation_m.width(), region.elevation_m.height());
    let block = w.max(h).div_ceil(SHEET_PX);
    let detail = render_region(region, layer, block)?;
    let overview = render_world_part(region, layer, world, block);
    let (map_w, map_h) = detail.dimensions();
    let top = MARGIN + HEADER_H;
    let mut img = RgbaImage::from_pixel(
        2 * MARGIN + 2 * map_w + GUTTER,
        top + map_h + MARGIN,
        BG_COLOR,
    );
    draw_text(&mut img, MARGIN, MARGIN, title, 2, TEXT_PRIMARY);
    draw_text(&mut img, MARGIN, MARGIN + 24, subtitle, 1, TEXT_MUTED);
    image::imageops::replace(&mut img, &overview, i64::from(MARGIN), i64::from(top));
    let right = MARGIN + map_w + GUTTER;
    image::imageops::replace(&mut img, &detail, i64::from(right), i64::from(top));
    save(&img, out)
}

/// Writes the map at one pixel per cell.
pub(crate) fn render_region_full(region: &Region, layer: Layer, out: &Path) -> Result<()> {
    save(&render_region(region, layer, 1)?, out)
}

/// Shaded color of land or sea at a cell, from its height (`m`) and the slopes east and south.
fn ground_color(
    region: &Region,
    layer: Layer,
    cover: Cover,
    (x, y): (usize, usize),
    (elev_m, right, down): (f32, f64, f64),
) -> Rgba<u8> {
    let elev_m = if cover == Cover::Sea {
        elev_m.min(-1.0)
    } else {
        elev_m.max(0.0)
    };
    if layer == Layer::Biome && cover != Cover::Sea {
        apply_shade(
            biome_color(*region.biome.get(x, y)),
            light(elev_m, right, down),
        )
    } else {
        shade(elev_m, right, down)
    }
}

/// Shaded relief with rivers and lakes, one pixel per `block x block` cells.
fn render_region(region: &Region, layer: Layer, block: usize) -> Result<RgbaImage> {
    let (w, h) = (
        region.elevation_m.width() / block,
        region.elevation_m.height() / block,
    );
    let cells = move |x: usize, y: usize| {
        (0..block * block).map(move |k| (x * block + k % block, y * block + k / block))
    };
    let elevation = Grid::from_par_fn(w, h, |x, y| {
        let sum: f32 = cells(x, y)
            .map(|(x, y)| *region.elevation_m.get(x, y))
            .sum();
        sum / (block * block) as f32
    })?;
    let step_m = region.cell_m * block as f64;
    let mut img = RgbaImage::new(px(w), px(h));
    for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
        let at = |x: usize, y: usize| f64::from(*elevation.get(x.min(w - 1), y.min(h - 1)));
        let right = (at(x + 1, y) - at(x.saturating_sub(1), y)) / (2.0 * step_m);
        let down = (at(x, y + 1) - at(x, y.saturating_sub(1))) / (2.0 * step_m);
        let middle = (x * block + block / 2, y * block + block / 2);
        let cover = region.cover_at(middle.0, middle.1);
        let color = match cover {
            Cover::Lake => opaque(FRESHWATER_LAKE_COLOR),
            Cover::ClosedLake => opaque(ENDORHEIC_LAKE_COLOR),
            Cover::Pan => opaque(PAN_RGB),
            Cover::Marsh if marsh_mark(x, y) => opaque(MARSH_RGB),
            Cover::Land | Cover::Sea | Cover::Marsh => {
                // Slopes steepen as cells shrink, so finer maps need less exaggeration.
                let soften = (step_m / 20_000.0).powf(0.45);
                let slopes = (*elevation.get(x, y), right * soften, down * soften);
                ground_color(region, layer, cover, middle, slopes)
            }
        };
        img.put_pixel(px(x), px(y), color);
    }
    #[expect(clippy::cast_possible_truncation, reason = "far below f32::MAX")]
    let faintest = faintest_river_m3ps(step_m) as f32;
    for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
        let strongest = cells(x, y)
            .filter(|&(x, y)| {
                region.cover_at(x, y).has_rivers()
                    && !KoppenClass::is_frozen_all_year(*region.koppen.get(x, y))
            })
            .map(|(x, y)| *region.discharge_m3ps.get(x, y))
            .fold(0.0, f32::max);
        if strongest >= faintest {
            let half_px = f64::from(river_half_width_m(strongest)) / step_m;
            draw_river_pixel(&mut img, x, y, strongest / faintest, half_px);
        }
    }
    Ok(img)
}

/// Whether a pixel of marsh belongs to a dash: three pixels long, in every other row, offset by row.
const fn marsh_mark(x: usize, y: usize) -> bool {
    y.is_multiple_of(3) && (x + 3 * (y / 3)) % 6 < 3
}

/// Rivers grow at their physical `8 √Q m` width once resolved, staying at least a thin stroke.
fn draw_river_pixel(img: &mut RgbaImage, x: usize, y: usize, relative: f32, half_px: f64) {
    let strength = relative.log10().clamp(0.0, 3.0);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "clamped positive pixel radius fits comfortably in i32"
    )]
    let reach = half_px
        .ceil()
        .max(if strength > 2.0 { 1.0 } else { 0.0 })
        .min(12.0) as i32;
    let alpha = (0.45 + 0.18 * strength).min(0.95);
    for (dx, dy) in (-reach..=reach).flat_map(|dy| (-reach..=reach).map(move |dx| (dx, dy))) {
        let dist = f64::from(dx).hypot(f64::from(dy));
        if reach > 1 && dist > half_px.max(1.0) {
            continue;
        }
        let (nx, ny) = (px(x).checked_add_signed(dx), px(y).checked_add_signed(dy));
        let Some((nx, ny)) = nx
            .zip(ny)
            .filter(|&(nx, ny)| nx < img.width() && ny < img.height())
        else {
            continue;
        };
        let under = *img.get_pixel(nx, ny);
        img.put_pixel(nx, ny, blend(under, RIVER_COLOR, alpha));
    }
}

/// World cells under the frame, with main rivers and lakes.
fn render_world_part(
    region: &Region,
    layer: Layer,
    world: WorldMaps<'_>,
    block: usize,
) -> RgbaImage {
    let (w, h) = (
        region.elevation_m.width() / block,
        region.elevation_m.height() / block,
    );
    let mut img = RgbaImage::new(px(w), px(h));
    for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
        let (lat, lon) = region.lat_lon_deg(x * block, y * block);
        let (sx, sy) = world.elevation_m.nearest_cell(lat, lon);
        let lake = *world.hydrology.lake_mask.get(sx, sy);
        let mut color = match lake {
            0 if layer == Layer::Biome && *world.elevation_m.get(sx, sy) >= 0.0 => {
                opaque(biome_color(*world.biome.get(sx, sy)))
            }
            0 => super::tectonics::shaded_relief(world.elevation_m, sx, sy),
            1 => opaque(FRESHWATER_LAKE_COLOR),
            _ => opaque(ENDORHEIC_LAKE_COLOR),
        };
        let discharge = *world.hydrology.discharge_m3ps.get(sx, sy);
        let frozen = KoppenClass::is_frozen_all_year(*world.koppen.get(sx, sy));
        if lake == 0 && discharge >= FAINTEST_WORLD_RIVER_M3PS && !frozen {
            let strength = (discharge / FAINTEST_WORLD_RIVER_M3PS)
                .log10()
                .clamp(0.0, 3.0);
            color = blend(color, RIVER_COLOR, 0.25 + 0.2 * strength);
        }
        img.put_pixel(px(x), px(y), color);
    }
    img
}

/// Draws a regional map overlaid with snapped borders, routes, urban footprints, cities, towns,
/// and villages/hamlets for visual inspection (`aether-cli region-preview --realms`).
pub(crate) fn render_region_realms_png(
    title: &str,
    subtitle: &str,
    region: &Region,
    political: &RegionalPoliticalMap,
    out: &Path,
) -> Result<()> {
    let (w, h) = (region.elevation_m.width(), region.elevation_m.height());
    let block = w.max(h).div_ceil(SHEET_PX);
    let mut detail = render_region(region, Layer::Elevation, block)?;
    let (map_w, map_h) = detail.dimensions();
    let half_w = 0.5 * w as f64 * region.cell_m;
    let half_h = 0.5 * h as f64 * region.cell_m;
    let to_px = |east_m: f64, north_m: f64| -> (i32, i32) {
        let fx = (east_m + half_w) / (region.cell_m * block as f64);
        let fy = (half_h - north_m) / (region.cell_m * block as f64);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "pixel coordinates fit in i32"
        )]
        (fx.round() as i32, fy.round() as i32)
    };
    let proj = Projection::new(region.frame.center_lat_deg, region.frame.center_lon_deg);

    for b in &political.projected.borders {
        draw_polyline_px(&mut detail, &b.line_m, to_px, [30, 26, 22], 2);
    }
    for r in &political.routes {
        let pts_m: Vec<[f32; 2]> = r
            .line
            .iter()
            .map(|&[lat, lon]| {
                let (e, n) = proj.lat_lon_to_map(f64::from(lat), f64::from(lon));
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "regional map metre offsets fit within f32 precision for PNG rendering"
                )]
                [e as f32, n as f32]
            })
            .collect();
        let (col, thick) = match (r.way, r.level) {
            (RouteWay::Road, RouteLevel::Minor) => ([130, 96, 56], 1),
            (RouteWay::Road, RouteLevel::Main) => ([196, 74, 22], 3),
            (RouteWay::Road, RouteLevel::Common) => ([164, 92, 34], 2),
            (RouteWay::Boat, _) => ([44, 118, 178], 1),
        };
        draw_polyline_px(&mut detail, &pts_m, to_px, col, thick);
    }
    for r in &political.projected.routes {
        let (col, thick) = match (r.way, r.level) {
            (RouteWay::Road, RouteLevel::Main) => ([196, 74, 22], 3),
            (RouteWay::Road, _) => ([164, 92, 34], 2),
            (RouteWay::Boat, _) => ([38, 112, 178], 2),
        };
        draw_polyline_px(&mut detail, &r.line_m, to_px, col, thick);
    }
    for city in &political.projected.cities {
        if let Some(fp) = &city.footprint {
            for ring in &fp.rings_m {
                draw_polyline_px(&mut detail, ring, to_px, [186, 74, 18], 2);
            }
        }
        let (cx, cy) = to_px(city.east_m, city.north_m);
        draw_dot(&mut detail, cx, cy, 6, [120, 34, 14], [252, 240, 210]);
    }
    for (_, fp) in &political.settlement_footprints {
        for ring in &fp.rings_m {
            draw_polyline_px(&mut detail, ring, to_px, [196, 112, 32], 1);
        }
    }
    for s in &political.settlements {
        let (e, n) = proj.lat_lon_to_map(s.lat_deg, s.lon_deg);
        let (sx, sy) = to_px(e, n);
        match s.tier {
            SettlementTier::Town => {
                draw_dot(&mut detail, sx, sy, 4, [188, 92, 20], [255, 248, 228]);
            }
            SettlementTier::Village if s.population >= HAMLET_MAX_POPULATION => {
                draw_dot(&mut detail, sx, sy, 3, [68, 56, 44], [248, 242, 230]);
            }
            SettlementTier::Village => {
                draw_dot(&mut detail, sx, sy, 2, [96, 84, 72], [248, 242, 230]);
            }
        }
    }

    let top = MARGIN + HEADER_H;
    let mut img = RgbaImage::from_pixel(2 * MARGIN + map_w, top + map_h + MARGIN, BG_COLOR);
    draw_text(&mut img, MARGIN, MARGIN, title, 2, TEXT_PRIMARY);
    draw_text(&mut img, MARGIN, MARGIN + 24, subtitle, 1, TEXT_MUTED);
    image::imageops::replace(&mut img, &detail, i64::from(MARGIN), i64::from(top));
    save(&img, out)
}

fn draw_polyline_px(
    img: &mut RgbaImage,
    pts: &[[f32; 2]],
    to_px: impl Fn(f64, f64) -> (i32, i32),
    rgb: [u8; 3],
    thickness: i32,
) {
    for pair in pts.windows(2) {
        let (x0, y0) = to_px(f64::from(pair[0][0]), f64::from(pair[0][1]));
        let (x1, y1) = to_px(f64::from(pair[1][0]), f64::from(pair[1][1]));
        let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
        for s in 0..=steps {
            let x = x0 + (x1 - x0) * s / steps;
            let y = y0 + (y1 - y0) * s / steps;
            let r = thickness / 2;
            for dy in -r..=r {
                for dx in -r..=r {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx >= 0
                        && ny >= 0
                        && nx.cast_unsigned() < img.width()
                        && ny.cast_unsigned() < img.height()
                    {
                        let (ux, uy) = (nx.cast_unsigned(), ny.cast_unsigned());
                        let under = *img.get_pixel(ux, uy);
                        img.put_pixel(ux, uy, blend(under, opaque(rgb), 0.85));
                    }
                }
            }
        }
    }
}

fn draw_dot(img: &mut RgbaImage, cx: i32, cy: i32, radius: i32, fill: [u8; 3], rim: [u8; 3]) {
    let r2 = radius * radius;
    let inner2 = (radius - 1).max(0).pow(2);
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let d2 = dx * dx + dy * dy;
            if d2 > r2 {
                continue;
            }
            let (nx, ny) = (cx + dx, cy + dy);
            if nx >= 0
                && ny >= 0
                && nx.cast_unsigned() < img.width()
                && ny.cast_unsigned() < img.height()
            {
                let rgb = if d2 <= inner2 { fill } else { rim };
                img.put_pixel(nx.cast_unsigned(), ny.cast_unsigned(), opaque(rgb));
            }
        }
    }
}

fn px(cells: usize) -> u32 {
    u32::try_from(cells).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_rivers_stay_inside_the_picture() {
        let mut img = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 0, 255]));
        draw_river_pixel(&mut img, 0, 0, 1.0e6, 2.0);
        draw_river_pixel(&mut img, 3, 3, 1.0e6, 2.0);
        assert_ne!(img.get_pixel(1, 1), &Rgba([0, 0, 0, 255]));
    }
}
