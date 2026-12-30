//! Contact sheets for tectonic layouts: coastlines, provinces, plates, poles, and resolutions.

use std::path::Path;

use aether_engine::palette::{
    LAYOUT_COAST_BLEND, PLATE_COLORS, PLATE_SEA_BLEND, PLATE_SEA_RGB, boundary_color, ocean_tint,
    province_color,
};
use aether_engine::tectonics::{BoundaryKind, LayoutMaps, Province, TectonicWorld, lat_lon_deg};
use aether_engine::{EARTH_RADIUS_M, Grid, wrap_lon_deg};
use anyhow::{Context, Result, anyhow, ensure};
use image::{Rgba, RgbaImage};

use super::{
    BG_COLOR, GUTTER, HEADER_H, MAP_H, MAP_W, MARGIN, PANEL_H, PANEL_W, TEXT_MUTED, TEXT_PRIMARY,
    blend, central_gradient, draw_caption, elevation_color, fill_rect, is_edge, opaque, open_panel,
    overlay_coast_graticule, render_map,
};
use crate::font::draw_text;
use crate::palette::apply_shade;

const COLUMNS: u32 = 3;

/// What a contact sheet shows in each panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SheetKind {
    /// Land and sea from crust thickness alone.
    Coasts,
    /// Geological provinces.
    Provinces,
    /// Plates with their boundaries.
    Plates,
}

/// One world on a contact sheet.
pub(crate) struct SheetPanel<T> {
    pub content: T,
    pub title: String,
    pub caption: String,
}

/// Layout of one world.
#[derive(Clone, Copy)]
pub(crate) struct LayoutView<'a> {
    pub world: &'a TectonicWorld,
    pub maps: &'a LayoutMaps,
}

const POLES_SUBTITLE: &str = "LEFT = NORTH POLE | RIGHT = SOUTH POLE | OUT TO 50 DEG";

fn new_sheet_cols(columns: u32, rows: u32, title: &str, subtitle: &str) -> RgbaImage {
    let cols = columns.max(1);
    let width = MARGIN * 2 + PANEL_W * cols + GUTTER * (cols - 1);
    let height = MARGIN * 2 + HEADER_H + PANEL_H * rows + GUTTER * (rows - 1);
    let mut img = RgbaImage::from_pixel(width, height, BG_COLOR);
    draw_text(&mut img, MARGIN, MARGIN, title, 2, TEXT_PRIMARY);
    draw_text(&mut img, MARGIN, MARGIN + 24, subtitle, 1, TEXT_MUTED);
    img
}

fn new_sheet(rows: u32, title: &str, subtitle: &str) -> RgbaImage {
    new_sheet_cols(COLUMNS, rows, title, subtitle)
}

fn save(img: &RgbaImage, out: &Path) -> Result<()> {
    img.save(out)
        .with_context(|| format!("failed to write {}", out.display()))
}

fn grid_slot(i: usize) -> (u32, u32) {
    let i = u32::try_from(i).unwrap_or(0);
    (i % COLUMNS, i / COLUMNS)
}

/// Lays out `panels` in rows. `draw` receives the image, the map's corner, and the panel's content.
fn draw_panels<T>(
    title: &str,
    subtitle: &str,
    panels: &[SheetPanel<T>],
    mut draw: impl FnMut(&mut RgbaImage, u32, u32, &T),
) -> RgbaImage {
    let rows = grid_slot(panels.len().saturating_sub(1)).1 + 1;
    let mut img = new_sheet(rows, title, subtitle);
    for (i, panel) in panels.iter().enumerate() {
        let (col, row) = grid_slot(i);
        let (ox, oy) = open_panel(&mut img, col, row, &panel.title);
        draw(&mut img, ox, oy, &panel.content);
        draw_caption(&mut img, ox, oy, &panel.caption);
    }
    img
}

/// Renders up to a dozen worlds side by side.
pub(crate) fn render_sheet(
    kind: SheetKind,
    title: &str,
    panels: &[SheetPanel<LayoutView<'_>>],
    out: &Path,
) -> Result<()> {
    let mut img = draw_panels(title, "", panels, |img, ox, oy, &view| {
        draw_layout_map(img, ox, oy, kind, view);
    });
    match kind {
        SheetKind::Coasts => {}
        SheetKind::Provinces => draw_legend(
            &mut img,
            Province::ALL.map(|p| (p.display_name(), province_color(p as u8))),
        ),
        SheetKind::Plates => draw_legend(
            &mut img,
            BoundaryKind::ALL.map(|kind| (kind.display_name(), boundary_color(kind as u8))),
        ),
    }
    save(&img, out)
}

fn draw_legend<const N: usize>(img: &mut RgbaImage, entries: [(&str, [u8; 3]); N]) {
    let mut x = MARGIN;
    for (name, color) in entries {
        fill_rect(img, x, MARGIN + 23, 9, 9, opaque(color));
        draw_text(img, x + 13, MARGIN + 24, name, 1, TEXT_MUTED);
        x += 13 + crate::font::text_width(name, 1) + 14;
    }
}

fn cell_color(kind: SheetKind, maps: &LayoutMaps, sx: usize, sy: usize) -> Rgba<u8> {
    let elev = *maps.base_elevation_m.get(sx, sy);
    match kind {
        SheetKind::Coasts => opaque(elevation_color(elev)),
        SheetKind::Provinces if elev < 0.0 => opaque(ocean_tint(elev)),
        SheetKind::Provinces => opaque(province_color(*maps.province.get(sx, sy))),
        SheetKind::Plates => {
            let hue = plate_color(*maps.plate.get(sx, sy));
            let water = if elev >= 0.0 { 0.0 } else { PLATE_SEA_BLEND };
            blend(hue, opaque(PLATE_SEA_RGB), water)
        }
    }
}

fn plate_color(plate: u8) -> Rgba<u8> {
    opaque(PLATE_COLORS[usize::from(plate) % PLATE_COLORS.len()])
}

fn draw_layout_map(img: &mut RgbaImage, ox: u32, oy: u32, kind: SheetKind, view: LayoutView<'_>) {
    let maps = view.maps;
    let elev = &maps.base_elevation_m;
    render_map(
        img,
        ox,
        oy,
        (elev.width(), elev.height()),
        |px, py, sx, sy| {
            overlay_coast_graticule(
                cell_color(kind, maps, sx, sy),
                is_edge(elev, sx, sy, |e| e >= 0.0),
                LAYOUT_COAST_BLEND,
                (px, py),
                (0.2, 0.1),
            )
        },
    );
    if kind != SheetKind::Coasts {
        draw_boundaries(
            img,
            ox,
            oy,
            view.world,
            if kind == SheetKind::Plates { 1.0 } else { 0.45 },
        );
    }
}

fn draw_boundaries(img: &mut RgbaImage, ox: u32, oy: u32, world: &TectonicWorld, alpha: f32) {
    let globe = world.globe_rotation();
    let (w, h) = (f64::from(MAP_W), f64::from(MAP_H));
    for s in world.boundaries() {
        let color = opaque(boundary_color(s.kind() as u8));
        for t in [0.0, 0.33, 0.67, 1.0] {
            let [a, b] = s.ends;
            let p = globe.apply([0, 1, 2].map(|k| a[k] * (1.0 - t) + b[k] * t));
            let (lat, lon) = lat_lon_deg(p);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped/wrapped coordinates fit in MAP_W/MAP_H"
            )]
            let (x, y) = (
                (((wrap_lon_deg(lon) + 180.0) / 360.0 * w - 0.5).round() as i64)
                    .rem_euclid(i64::from(MAP_W)) as u32,
                (((90.0 - lat) / 180.0 * h - 0.5).round() as i64).clamp(0, i64::from(MAP_H) - 1)
                    as u32,
            );
            let old = *img.get_pixel(ox + x, oy + y);
            img.put_pixel(ox + x, oy + y, blend(old, color, alpha));
        }
    }
}

/// Renders both poles of each world from above, where a latitude-longitude map hides defects.
pub(crate) fn render_pole_sheet(
    title: &str,
    panels: &[SheetPanel<LayoutView<'_>>],
    out: &Path,
) -> Result<()> {
    let views = std::thread::scope(|scope| {
        let workers: Vec<_> = panels
            .iter()
            .map(|panel| scope.spawn(|| pole_views(panel.content.world)))
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().map_err(|_| anyhow!("pole rendering panicked")))
            .collect::<Result<Vec<_>>>()
    })?;
    let mut views = views.iter();
    let img = draw_panels(title, POLES_SUBTITLE, panels, |img, ox, oy, _| {
        draw_pixels(img, ox, oy, views.next().map_or(&[], Vec::as_slice));
    });
    save(&img, out)
}

/// Radius of the polar views, as a share of the globe's radius (`sin 40°`).
const POLE_REACH: f64 = 0.642_787_609_686_539_3;

/// Position and color.
type Pixel = (u32, u32, Rgba<u8>);

fn draw_pixels(img: &mut RgbaImage, ox: u32, oy: u32, pixels: &[Pixel]) {
    for &(x, y, color) in pixels {
        img.put_pixel(ox + x, oy + y, color);
    }
}

/// Orthographic views of both poles.
fn pole_views(world: &TectonicWorld) -> Vec<Pixel> {
    let min_wavelength_rad = 4.0 * POLE_REACH / f64::from(MAP_H);
    pole_pixels(|at| {
        let crust = world.sample(at(0.0, 0.0), min_wavelength_rad);
        #[expect(clippy::cast_possible_truncation, reason = "elevation fits in f32")]
        let elev = world.elevation_m(&crust) as f32;
        opaque(if elev >= 0.0 {
            province_color(crust.province as u8)
        } else {
            ocean_tint(elev)
        })
    })
}

/// Colors each pixel of the polar views. `color` receives a function that gives the point on
/// the globe at an offset in pixels.
fn pole_pixels(color: impl Fn(&dyn Fn(f64, f64) -> [f64; 3]) -> Rgba<u8>) -> Vec<Pixel> {
    let half = f64::from(MAP_H / 2);
    let mut pixels = Vec::new();
    for (side, sign) in [(0, 1.0), (1, -1.0)] {
        for (px, py) in (0..MAP_H).flat_map(|py| (0..MAP_H).map(move |px| (px, py))) {
            let at = |dx: f64, dy: f64| {
                let x = (f64::from(px) + 0.5 + dx - half) / half * POLE_REACH;
                let y = (half - f64::from(py) - 0.5 - dy) / half * POLE_REACH;
                [x * sign, y, sign * (1.0 - x * x - y * y).max(0.0).sqrt()]
            };
            let [x, y, _] = at(0.0, 0.0);
            if x.hypot(y) <= POLE_REACH {
                pixels.push((side * MAP_H + px, py, color(&at)));
            }
        }
    }
    pixels
}

/// Renders finished terrain at both poles from above.
pub(crate) fn render_relief_pole_sheet(
    title: &str,
    panels: &[SheetPanel<&Grid<f32>>],
    out: &Path,
) -> Result<()> {
    let pixel_m = 2.0 * POLE_REACH / f64::from(MAP_H) * EARTH_RADIUS_M;
    let img = draw_panels(title, POLES_SUBTITLE, panels, |img, ox, oy, elevation_m| {
        let height = |p: [f64; 3]| {
            let (lat, lon) = lat_lon_deg(p);
            elevation_m.sample_bilinear(lat, lon)
        };
        let view = pole_pixels(|at| {
            let slope = |a: [f64; 3], b: [f64; 3]| f64::from(height(b) - height(a)) / pixel_m;
            shade(
                height(at(0.0, 0.0)),
                slope(at(-0.5, 0.0), at(0.5, 0.0)),
                slope(at(0.0, -0.5), at(0.0, 0.5)),
            )
        });
        draw_pixels(img, ox, oy, &view);
    });
    save(&img, out)
}

/// Elevation colors of a map cell, lit from the northwest.
pub(super) fn shaded_relief(elev: &Grid<f32>, sx: usize, sy: usize) -> Rgba<u8> {
    let dy_m = elev.dy_m();
    let (right, down) = central_gradient(elev, sx, sy, elev.dx_m(sy).max(0.25 * dy_m), dy_m);
    shade(*elev.get(sx, sy), right, down)
}

/// Elevation color lit from the top left, given the slopes to the right and down.
pub(super) fn shade(elev_m: f32, right: f64, down: f64) -> Rgba<u8> {
    apply_shade(elevation_color(elev_m), light(elev_m, right, down))
}

/// Brightness of ground lit from the top left, given the slopes to the right and down.
pub(super) fn light(elev_m: f32, right: f64, down: f64) -> f32 {
    /// Vertical exaggeration, as a brightness change per unit of slope.
    const EXAGGERATION: f64 = 22.0;
    let strength = if elev_m >= 0.0 {
        EXAGGERATION
    } else {
        0.4 * EXAGGERATION
    };
    #[expect(
        clippy::cast_possible_truncation,
        reason = "light is within 0.55..1.32"
    )]
    let light = (1.0 + (right + down) * 0.7 * strength).clamp(0.55, 1.32) as f32;
    light
}

/// Renders shaded terrain of up to a dozen worlds side by side.
pub(crate) fn render_relief_sheet(
    title: &str,
    panels: &[SheetPanel<&Grid<f32>>],
    out: &Path,
) -> Result<()> {
    let img = draw_panels(title, "", panels, |img, ox, oy, elev| {
        render_map(
            img,
            ox,
            oy,
            (elev.width(), elev.height()),
            |_, _, sx, sy| shaded_relief(elev, sx, sy),
        );
    });
    save(&img, out)
}

/// Renders the same regions of one world at several edit resolutions, magnified to equal size.
pub(crate) fn render_resolution_sheet(
    title: &str,
    levels: &[&Grid<f32>],
    centers: &[(f64, f64)],
    out: &Path,
) -> Result<()> {
    /// Width of the region shown (`deg` of longitude); the height is half of it.
    const SPAN_DEG: f64 = 50.0;
    ensure!(
        !levels.is_empty(),
        "resolution sheet requires at least one level"
    );
    let cols = u32::try_from(levels.len())?;
    let mut img = new_sheet_cols(
        cols,
        u32::try_from(centers.len()).unwrap_or(1).max(1),
        title,
        "EACH ROW SHOWS ONE REGION AT INCREASING RESOLUTION",
    );
    for (row, &(lat0, lon0)) in centers.iter().enumerate() {
        for (col, elev) in levels.iter().enumerate() {
            let label = format!(
                "{}X{} AROUND {lat0:.0} {lon0:.0}",
                elev.width(),
                elev.height()
            );
            let (col, row) = (u32::try_from(col)?, u32::try_from(row)?);
            let (ox, oy) = open_panel(&mut img, col, row, &label);
            for py in 0..MAP_H {
                for px in 0..MAP_W {
                    let u = (f64::from(px) + 0.5) / f64::from(MAP_W) - 0.5;
                    let v = 0.5 - (f64::from(py) + 0.5) / f64::from(MAP_H);
                    let lat = (lat0 + v * SPAN_DEG * 0.5).clamp(-89.9, 89.9);
                    let (sx, sy) = elev.nearest_cell(lat, lon0 + u * SPAN_DEG);
                    let color = shaded_relief(elev, sx, sy);
                    img.put_pixel(ox + px, oy + py, color);
                }
            }
        }
    }
    save(&img, out)
}
