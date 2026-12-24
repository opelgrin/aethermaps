//! Contact sheets for tectonic layouts: coastlines, provinces, plates, poles, and resolutions.

use std::path::Path;

use aether_engine::palette::{ocean_tint, province_color};
use aether_engine::tectonics::{LayoutMaps, Province, TectonicWorld};
use aether_engine::{EARTH_RADIUS_M, Grid};
use anyhow::{Context, Result, anyhow};
use image::{Rgba, RgbaImage};

use super::{
    BG_COLOR, GUTTER, HEADER_H, MAP_H, MAP_W, MARGIN, PANEL_H, PANEL_W, TEXT_MUTED, TEXT_PRIMARY,
    blend, draw_caption, elevation_color, fill_rect, is_edge, opaque, open_panel,
    overlay_coast_graticule, render_map,
};
use crate::font::draw_text;
use crate::palette::apply_shade;

const COLUMNS: u32 = 3;
const RIDGE_COLOR: Rgba<u8> = Rgba([255, 214, 92, 255]);
const TRENCH_COLOR: Rgba<u8> = Rgba([255, 76, 76, 255]);
const TRANSFORM_COLOR: Rgba<u8> = Rgba([226, 232, 240, 255]);
/// Speed (`cm/yr`) below which a boundary is drawn as neither opening nor closing.
const QUIET_CM_YR: f64 = 1.0;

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
pub(crate) struct SheetPanel<'a> {
    pub world: &'a TectonicWorld,
    pub maps: &'a LayoutMaps,
    pub title: String,
    pub caption: String,
}

fn new_sheet(rows: u32, title: &str, subtitle: &str) -> RgbaImage {
    let width = MARGIN * 2 + PANEL_W * COLUMNS + GUTTER * (COLUMNS - 1);
    let height = MARGIN * 2 + HEADER_H + PANEL_H * rows + GUTTER * (rows - 1);
    let mut img = RgbaImage::from_pixel(width, height, BG_COLOR);
    draw_text(&mut img, MARGIN, MARGIN, title, 2, TEXT_PRIMARY);
    draw_text(&mut img, MARGIN, MARGIN + 24, subtitle, 1, TEXT_MUTED);
    img
}

fn save(img: &RgbaImage, out: &Path) -> Result<()> {
    img.save(out)
        .with_context(|| format!("failed to write {}", out.display()))
}

fn grid_slot(i: usize) -> (u32, u32) {
    let i = u32::try_from(i).unwrap_or(0);
    (i % COLUMNS, i / COLUMNS)
}

/// Renders up to a dozen worlds side by side.
pub(crate) fn render_sheet(
    kind: SheetKind,
    title: &str,
    panels: &[SheetPanel<'_>],
    out: &Path,
) -> Result<()> {
    let rows = grid_slot(panels.len().saturating_sub(1)).1 + 1;
    let mut img = new_sheet(rows, title, "");
    match kind {
        SheetKind::Coasts => {}
        SheetKind::Provinces => draw_province_legend(&mut img),
        SheetKind::Plates => draw_text(
            &mut img,
            MARGIN,
            MARGIN + 24,
            "YELLOW = SPREADING | RED = CLOSING | WHITE = SLIDING OR SLOW",
            1,
            TEXT_MUTED,
        ),
    }
    for (i, panel) in panels.iter().enumerate() {
        let (col, row) = grid_slot(i);
        let (ox, oy) = open_panel(&mut img, col, row, &panel.title);
        draw_layout_map(&mut img, ox, oy, kind, panel);
        draw_caption(&mut img, ox, oy, &panel.caption);
    }
    save(&img, out)
}

fn draw_province_legend(img: &mut RgbaImage) {
    let mut x = MARGIN;
    for province in Province::ALL {
        fill_rect(
            img,
            x,
            MARGIN + 23,
            9,
            9,
            opaque(province_color(province as u8)),
        );
        draw_text(
            img,
            x + 13,
            MARGIN + 24,
            province.display_name(),
            1,
            TEXT_MUTED,
        );
        x += 13 + crate::font::text_width(province.display_name(), 1) + 14;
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
            let land = if elev >= 0.0 { 0.0 } else { 0.55 };
            blend(hue, Rgba([14, 24, 44, 255]), land)
        }
    }
}

fn plate_color(plate: u8) -> Rgba<u8> {
    const COLORS: [[u8; 3]; 18] = [
        [214, 120, 92],
        [108, 168, 214],
        [150, 190, 96],
        [206, 170, 84],
        [156, 122, 200],
        [92, 186, 166],
        [214, 134, 178],
        [170, 150, 124],
        [82, 120, 190],
        [78, 150, 110],
        [150, 92, 110],
        [120, 130, 74],
        [70, 150, 180],
        [180, 104, 60],
        [120, 96, 160],
        [96, 110, 130],
        [186, 186, 130],
        [140, 70, 80],
    ];
    opaque(COLORS[usize::from(plate) % COLORS.len()])
}

fn draw_layout_map(img: &mut RgbaImage, ox: u32, oy: u32, kind: SheetKind, panel: &SheetPanel<'_>) {
    let maps = panel.maps;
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
                0.6,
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
            panel.world,
            if kind == SheetKind::Plates { 1.0 } else { 0.45 },
        );
    }
}

fn draw_boundaries(img: &mut RgbaImage, ox: u32, oy: u32, world: &TectonicWorld, alpha: f32) {
    let globe = world.globe_rotation();
    let frame = Grid::new(MAP_W as usize, MAP_H as usize, 0_u8);
    let Ok(frame) = frame else { return };
    for s in world.boundaries() {
        let color = if s.convergence_cm_yr > QUIET_CM_YR {
            TRENCH_COLOR
        } else if s.convergence_cm_yr < -QUIET_CM_YR {
            RIDGE_COLOR
        } else {
            TRANSFORM_COLOR
        };
        for t in [0.0, 0.33, 0.67, 1.0] {
            let [a, b] = s.ends;
            let p = globe.apply([0, 1, 2].map(|k| a[k] * (1.0 - t) + b[k] * t));
            let lat = p[2].atan2(p[0].hypot(p[1])).to_degrees();
            let (x, y) = frame.nearest_cell(lat, p[1].atan2(p[0]).to_degrees());
            let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else {
                continue;
            };
            let old = *img.get_pixel(ox + x, oy + y);
            img.put_pixel(ox + x, oy + y, blend(old, color, alpha));
        }
    }
}

/// Renders both poles of each world from above, where a latitude-longitude map hides defects.
pub(crate) fn render_pole_sheet(title: &str, panels: &[SheetPanel<'_>], out: &Path) -> Result<()> {
    let rows = grid_slot(panels.len().saturating_sub(1)).1 + 1;
    let mut img = new_sheet(
        rows,
        title,
        "LEFT = NORTH POLE | RIGHT = SOUTH POLE | OUT TO 50 DEG",
    );
    let views = std::thread::scope(|scope| {
        let workers: Vec<_> = panels
            .iter()
            .map(|panel| scope.spawn(|| pole_views(panel.world)))
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().map_err(|_| anyhow!("pole rendering panicked")))
            .collect::<Result<Vec<_>>>()
    })?;
    for (i, (panel, view)) in panels.iter().zip(&views).enumerate() {
        let (col, row) = grid_slot(i);
        let (ox, oy) = open_panel(&mut img, col, row, &panel.title);
        for &(x, y, color) in view {
            img.put_pixel(ox + x, oy + y, color);
        }
        draw_caption(&mut img, ox, oy, &panel.caption);
    }
    save(&img, out)
}

/// Radius of the polar views, as a share of the globe's radius (`sin 40°`).
const POLE_REACH: f64 = 0.642_787_609_686_539_3;

/// Orthographic views of both poles as `(x, y, color)` pixels.
fn pole_views(world: &TectonicWorld) -> Vec<(u32, u32, Rgba<u8>)> {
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
fn pole_pixels(
    color: impl Fn(&dyn Fn(f64, f64) -> [f64; 3]) -> Rgba<u8>,
) -> Vec<(u32, u32, Rgba<u8>)> {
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
    panels: &[ReliefPanel<'_>],
    out: &Path,
) -> Result<()> {
    let rows = grid_slot(panels.len().saturating_sub(1)).1 + 1;
    let mut img = new_sheet(
        rows,
        title,
        "LEFT = NORTH POLE | RIGHT = SOUTH POLE | OUT TO 50 DEG",
    );
    let pixel_m = 2.0 * POLE_REACH / f64::from(MAP_H) * EARTH_RADIUS_M;
    for (i, panel) in panels.iter().enumerate() {
        let (col, row) = grid_slot(i);
        let (ox, oy) = open_panel(&mut img, col, row, &panel.title);
        let height = |p: [f64; 3]| {
            let lat = p[2].atan2(p[0].hypot(p[1])).to_degrees();
            panel
                .elevation_m
                .sample_bilinear(lat, p[1].atan2(p[0]).to_degrees())
        };
        let view = pole_pixels(|at| {
            let slope = |a: [f64; 3], b: [f64; 3]| f64::from(height(b) - height(a)) / pixel_m;
            shade(
                height(at(0.0, 0.0)),
                slope(at(-0.5, 0.0), at(0.5, 0.0)),
                slope(at(0.0, -0.5), at(0.0, 0.5)),
            )
        });
        for (x, y, color) in view {
            img.put_pixel(ox + x, oy + y, color);
        }
        draw_caption(&mut img, ox, oy, &panel.caption);
    }
    save(&img, out)
}

/// Elevation colors of a map cell, lit from the northwest.
fn shaded_relief(elev: &Grid<f32>, sx: usize, sy: usize) -> Rgba<u8> {
    let (x, y) = (sx.cast_signed(), sy.cast_signed());
    let at = |dx: isize, dy: isize| f64::from(*elev.get_wrapped(x + dx, y + dy));
    let right = (at(1, 0) - at(-1, 0)) / (2.0 * elev.dx_m(sy).max(0.25 * elev.dy_m()));
    let down = (at(0, 1) - at(0, -1)) / (2.0 * elev.dy_m());
    shade(*elev.get(sx, sy), right, down)
}

/// Elevation color lit from the top left, given the slopes to the right and down.
fn shade(elev_m: f32, right: f64, down: f64) -> Rgba<u8> {
    /// Vertical exaggeration, as a brightness change per unit of slope.
    const EXAGGERATION: f64 = 22.0;
    let strength = if elev_m >= 0.0 {
        EXAGGERATION
    } else {
        0.4 * EXAGGERATION
    };
    #[expect(clippy::cast_possible_truncation, reason = "light is within 0.5..1.4")]
    let light = (1.0 + (right + down) * 0.7 * strength).clamp(0.5, 1.4) as f32;
    apply_shade(elevation_color(elev_m), light)
}

/// Finished terrain of one world on a contact sheet.
pub(crate) struct ReliefPanel<'a> {
    pub elevation_m: &'a Grid<f32>,
    pub title: String,
    pub caption: String,
}

/// Renders shaded terrain of up to a dozen worlds side by side.
pub(crate) fn render_relief_sheet(
    title: &str,
    panels: &[ReliefPanel<'_>],
    out: &Path,
) -> Result<()> {
    let rows = grid_slot(panels.len().saturating_sub(1)).1 + 1;
    let mut img = new_sheet(rows, title, "");
    for (i, panel) in panels.iter().enumerate() {
        let (col, row) = grid_slot(i);
        let (ox, oy) = open_panel(&mut img, col, row, &panel.title);
        let elev = panel.elevation_m;
        render_map(
            &mut img,
            ox,
            oy,
            (elev.width(), elev.height()),
            |_, _, sx, sy| shaded_relief(elev, sx, sy),
        );
        draw_caption(&mut img, ox, oy, &panel.caption);
    }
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
    let mut img = new_sheet(
        u32::try_from(centers.len()).unwrap_or(1),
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
