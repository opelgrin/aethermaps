//! Regional maps next to the part of the world they were made from.

use std::path::Path;

use aether_engine::regional::{Cover, Region};
use aether_engine::{Grid, HydrologyMaps};
use anyhow::{Context, Result};
use image::RgbaImage;

use super::tectonics::{light, shade};
use super::{
    BG_COLOR, ENDORHEIC_LAKE_COLOR, FRESHWATER_LAKE_COLOR, GUTTER, HEADER_H, MARGIN, RIVER_COLOR,
    TEXT_MUTED, TEXT_PRIMARY, blend, opaque,
};
use crate::font::draw_text;
use crate::palette::{apply_shade, biome_color};

/// Pale salt and clay.
const PAN_COLOR: [u8; 3] = [226, 218, 200];
/// Reeds and open water, drawn as short dashes.
const MARSH_COLOR: [u8; 3] = [64, 132, 150];
/// Longest side of each map in the sheet (`px`).
const SHEET_PX: usize = 1_000;
/// Discharge (`m³/s`) of the smallest rivers drawn on pixels of 1 km. Rivers need a catchment many
/// pixels wide to be told apart, so the limit grows with the area of a pixel.
const FAINTEST_RIVER_M3PS: f32 = 6.0;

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

fn save(img: &RgbaImage, out: &Path) -> Result<()> {
    img.save(out)
        .with_context(|| format!("failed to write {}", out.display()))
}

fn faintest_river_m3ps(region: &Region, block: usize) -> f32 {
    #[expect(clippy::cast_possible_truncation, reason = "a few km")]
    let pixel_km = (region.cell_m * 1.0e-3 * block as f64) as f32;
    FAINTEST_RIVER_M3PS * pixel_km.powf(1.5)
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
        let cover = *region.cover.get(middle.0, middle.1);
        let color = if cover == Cover::Lake as u8 {
            opaque(FRESHWATER_LAKE_COLOR)
        } else if cover == Cover::ClosedLake as u8 {
            opaque(ENDORHEIC_LAKE_COLOR)
        } else if cover == Cover::Pan as u8 {
            opaque(PAN_COLOR)
        } else if cover == Cover::Marsh as u8 && marsh_mark(x, y) {
            opaque(MARSH_COLOR)
        } else {
            // Slopes steepen as cells shrink, so finer maps need less exaggeration.
            let soften = (step_m / 20_000.0).powf(0.45);
            let elev_m = *elevation.get(x, y);
            let elev_m = if cover == Cover::Sea as u8 {
                elev_m.min(-1.0)
            } else {
                elev_m.max(0.0)
            };
            let (right, down) = (right * soften, down * soften);
            if layer == Layer::Biome && cover != Cover::Sea as u8 {
                let biome = *region.biome.get(middle.0, middle.1);
                apply_shade(biome_color(biome), light(elev_m, right, down))
            } else {
                shade(elev_m, right, down)
            }
        };
        img.put_pixel(px(x), px(y), color);
    }
    let faintest = faintest_river_m3ps(region, block);
    for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
        let strongest = cells(x, y)
            .filter(|&(x, y)| Cover::has_rivers(*region.cover.get(x, y)))
            .map(|(x, y)| *region.discharge_m3ps.get(x, y))
            .fold(0.0, f32::max);
        if strongest >= faintest {
            draw_river_pixel(&mut img, x, y, strongest / faintest);
        }
    }
    Ok(img)
}

/// Whether a pixel of marsh belongs to a dash: three pixels long, in every other row, offset by row.
const fn marsh_mark(x: usize, y: usize) -> bool {
    y.is_multiple_of(3) && (x + 3 * (y / 3)) % 6 < 3
}

/// Rivers get wider with their discharge, relative to the faintest one shown.
fn draw_river_pixel(img: &mut RgbaImage, x: usize, y: usize, relative: f32) {
    let strength = relative.log10().clamp(0.0, 3.0);
    let reach = i32::from(strength > 2.0);
    for (dx, dy) in (-reach..=reach).flat_map(|dy| (-reach..=reach).map(move |dx| (dx, dy))) {
        let (nx, ny) = (px(x).checked_add_signed(dx), px(y).checked_add_signed(dy));
        let Some((nx, ny)) = nx
            .zip(ny)
            .filter(|&(nx, ny)| nx < img.width() && ny < img.height())
        else {
            continue;
        };
        let under = *img.get_pixel(nx, ny);
        img.put_pixel(nx, ny, blend(under, RIVER_COLOR, 0.45 + 0.18 * strength));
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
        if lake == 0 && discharge >= FAINTEST_WORLD_RIVER_M3PS {
            let strength = (discharge / FAINTEST_WORLD_RIVER_M3PS)
                .log10()
                .clamp(0.0, 3.0);
            color = blend(color, RIVER_COLOR, 0.25 + 0.2 * strength);
        }
        img.put_pixel(px(x), px(y), color);
    }
    img
}

fn px(cells: usize) -> u32 {
    u32::try_from(cells).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    #[test]
    fn wide_rivers_stay_inside_the_picture() {
        let mut img = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 0, 255]));
        draw_river_pixel(&mut img, 0, 0, 1.0e6);
        draw_river_pixel(&mut img, 3, 3, 1.0e6);
        assert_ne!(img.get_pixel(1, 1), &Rgba([0, 0, 0, 255]));
    }
}
