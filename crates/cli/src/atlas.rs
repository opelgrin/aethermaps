//! 2x3 visual atlas PNG composer and side-by-side diff heatmap renderer.

use std::path::Path;

use aether_engine::Grid;
use anyhow::{Context, Result};
use image::{Rgba, RgbaImage};

use crate::fixtures::LandmarkRef;
use crate::font::{draw_text, draw_text_centered, draw_text_right, line_height};
use crate::palette::{
    apply_shade, bathymetry_land_color, diff_heat_color, elevation_color, koppen_color,
    slope_relief_color, zone_color,
};
use crate::report::WorldReport;

const BG_COLOR: Rgba<u8> = Rgba([16, 20, 28, 255]);
const PANEL_BG: Rgba<u8> = Rgba([24, 30, 42, 255]);
const BORDER_COLOR: Rgba<u8> = Rgba([58, 70, 92, 255]);
const TEXT_PRIMARY: Rgba<u8> = Rgba([234, 240, 248, 255]);
const TEXT_MUTED: Rgba<u8> = Rgba([154, 168, 188, 255]);
const TEXT_ACCENT: Rgba<u8> = Rgba([118, 204, 242, 255]);
const COAST_COLOR: Rgba<u8> = Rgba([18, 22, 28, 255]);
const GRATICULE_COLOR: Rgba<u8> = Rgba([210, 224, 240, 255]);
const LANDMARK_RING: Rgba<u8> = Rgba([16, 18, 24, 255]);
const LANDMARK_DOT: Rgba<u8> = Rgba([255, 240, 82, 255]);

const MAP_BG: Rgba<u8> = Rgba([18, 23, 32, 255]);

const MAP_W: u32 = 512;
const MAP_H: u32 = 256;
const PANEL_PAD_X: u32 = 12;
const PANEL_HEADER_H: u32 = 26;
const PANEL_FOOTER_H: u32 = 34;
const PANEL_W: u32 = MAP_W + PANEL_PAD_X * 2;
const PANEL_H: u32 = PANEL_HEADER_H + MAP_H + PANEL_FOOTER_H;
const MARGIN: u32 = 18;
const GUTTER: u32 = 14;
const HEADER_H: u32 = 54;

/// Elevation range shown by the colorbar and the hypsometric histogram.
const ELEV_MIN_M: f32 = -6_000.0;
const ELEV_MAX_M: f32 = 6_000.0;

/// Banner text plus the world's validation stats shown in the atlas.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AtlasSummary<'a> {
    pub title: &'a str,
    pub subtitle: &'a str,
    pub report: &'a WorldReport,
}

/// Optional Earth-only reference overlays for the Earth atlas.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EarthOverlayRefs<'a> {
    pub koppen: &'a Grid<u8>,
    pub zone: &'a Grid<u8>,
    pub koppen_class_count: usize,
    pub zone_count: usize,
    pub landmarks: &'a [LandmarkRef],
}

/// Image pixel comparison metrics returned by `render_diff_png`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ImageDiffMetrics {
    pub mean_abs_rgb_diff: f64,
    pub max_abs_rgb_diff: u8,
    pub changed_pixel_fraction: f64,
}

/// How `render_elevation_map` colors elevation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ElevationStyle {
    /// Hypsometric tint with NW hillshade on land.
    Hillshaded,
    /// Flat shelf/abyss bathymetry tint with a plain land mask.
    Bathymetry,
}

/// Renders a 2x3 multi-panel Phase 0 visual atlas and saves it to `out_path`.
pub(crate) fn render_world_atlas(
    edit_elev: &Grid<f32>,
    sim_elev: &Grid<f32>,
    summary: &AtlasSummary<'_>,
    earth_refs: Option<EarthOverlayRefs<'_>>,
    out_path: &Path,
) -> Result<()> {
    let canvas_w = MARGIN * 2 + PANEL_W * 3 + GUTTER * 2;
    let canvas_h = MARGIN * 2 + HEADER_H + PANEL_H * 2 + GUTTER;
    let mut img = RgbaImage::from_pixel(canvas_w, canvas_h, BG_COLOR);
    let report = summary.report;

    // Top banner
    draw_text(&mut img, MARGIN, MARGIN, summary.title, 2, TEXT_PRIMARY);
    draw_text(
        &mut img,
        MARGIN,
        MARGIN + 24,
        summary.subtitle,
        1,
        TEXT_MUTED,
    );

    let stats_line = format!(
        "LAND: {:.1}% (SIM {:.1}%) | ELEV: {:.0}M .. {:.0}M | MEAN: {:.0}M",
        report.land_fraction * 100.0,
        report.sim_land_fraction * 100.0,
        report.min_elevation_m,
        report.max_elevation_m,
        report.mean_elevation_m
    );
    draw_text_right(
        &mut img,
        canvas_w - MARGIN,
        MARGIN + 6,
        &stats_line,
        1,
        TEXT_ACCENT,
    );

    // Panel (0, 0): Full-resolution elevation + hillshade
    let edit_title = format!(
        "1. ELEVATION + HILLSHADE ({}X{})",
        edit_elev.width(),
        edit_elev.height()
    );
    let (ox, oy) = open_panel(&mut img, 0, 0, &edit_title);
    render_elevation_map(&mut img, ox, oy, edit_elev, ElevationStyle::Hillshaded);
    draw_elevation_colorbar(&mut img, ox, oy + MAP_H + 6, MAP_W);

    // Panel (1, 0): Downsampled sim-grid elevation
    let sim_title = format!(
        "2. SIM-GRID ELEVATION ({}X{})",
        sim_elev.width(),
        sim_elev.height()
    );
    let (ox, oy) = open_panel(&mut img, 1, 0, &sim_title);
    render_elevation_map(&mut img, ox, oy, sim_elev, ElevationStyle::Hillshaded);
    draw_elevation_colorbar(&mut img, ox, oy + MAP_H + 6, MAP_W);

    // Panel (2, 0) & Panel (0, 1): Earth refs or Fantasy diagnostics
    if let Some(refs) = earth_refs {
        let title = format!(
            "3. REF KOPPEN-GEIGER ({}X{}) + {} LANDMARKS",
            refs.koppen.width(),
            refs.koppen.height(),
            refs.landmarks.len()
        );
        let (ox, oy) = open_panel(&mut img, 2, 0, &title);
        render_categorical_map(&mut img, ox, oy, refs.koppen, koppen_color);
        draw_landmarks(&mut img, ox, oy, refs.landmarks);
        draw_caption(
            &mut img,
            ox,
            oy,
            &format!(
                "{} LAND CLASSES + OCEAN (YELLOW DOTS = MACRO LANDMARKS)",
                refs.koppen_class_count
            ),
        );

        let title = format!(
            "4. REF SIMPLIFIED ZONES ({}X{})",
            refs.zone.width(),
            refs.zone.height()
        );
        let (ox, oy) = open_panel(&mut img, 0, 1, &title);
        render_categorical_map(&mut img, ox, oy, refs.zone, zone_color);
        draw_caption(
            &mut img,
            ox,
            oy,
            &format!(
                "{} CLIMATE ZONES + OCEAN (TOLERANT KOPPEN TARGET >= 70%)",
                refs.zone_count
            ),
        );
    } else {
        let (ox, oy) = open_panel(&mut img, 2, 0, "3. OROGRAPHIC SLOPE / BARRIER RELIEF");
        render_slope_map(&mut img, ox, oy, edit_elev);
        draw_caption(
            &mut img,
            ox,
            oy,
            "HIGHLIGHTED RIDGES = OROGRAPHIC RAIN-SHADOW BARRIERS",
        );

        let (ox, oy) = open_panel(&mut img, 0, 1, "4. BATHYMETRY SHELVES + LAND MASK");
        render_elevation_map(&mut img, ox, oy, edit_elev, ElevationStyle::Bathymetry);
        draw_caption(
            &mut img,
            ox,
            oy,
            "SEA LEVEL = 0M | SHELF (-200M) TO ABYSS (-5500M)",
        );
    }

    // Panel (1, 1): Hypsometric elevation distribution histogram
    let (ox, oy) = open_panel(&mut img, 1, 1, "5. HYPSOMETRIC ELEVATION DISTRIBUTION");
    render_hypsometric_histogram(&mut img, ox, oy, edit_elev, report);

    // Panel (2, 1): Phase 1 climate slots status card
    let (ox, oy) = open_panel(&mut img, 2, 1, "6. PHASE 1 CLIMATE SLOTS [PENDING]");
    render_phase1_placeholder(&mut img, ox, oy, edit_elev, sim_elev, report);

    img.save(out_path)
        .with_context(|| format!("failed to write atlas {}", out_path.display()))?;
    Ok(())
}

/// Compares two atlas PNGs and renders a side-by-side `A | B | 4x DIFF` comparison PNG.
pub(crate) fn render_diff_png(
    path_a: &Path,
    path_b: &Path,
    out_path: &Path,
) -> Result<ImageDiffMetrics> {
    let img_a = image::open(path_a)
        .with_context(|| format!("failed to open {}", path_a.display()))?
        .into_rgba8();
    let img_b = image::open(path_b)
        .with_context(|| format!("failed to open {}", path_b.display()))?
        .into_rgba8();

    let w = img_a.width().min(img_b.width());
    let h = img_a.height().min(img_b.height());
    let total_pixels = f64::from(w) * f64::from(h);

    // Downscale each tile by 2x so the 3-up side-by-side composite stays compact and readable.
    let tile_w = (w / 2).max(1);
    let tile_h = (h / 2).max(1);
    let pad = 12_u32;
    let header_h = 36_u32;
    let out_w = pad * 4 + tile_w * 3;
    let out_h = header_h + tile_h + pad * 2;
    let mut out = RgbaImage::from_pixel(out_w, out_h, BG_COLOR);

    let mut diff_sum = 0.0_f64;
    let mut max_diff = 0_u8;
    let mut changed = 0_u64;

    for y in 0..h {
        for x in 0..w {
            let [dr, dg, db] = rgb_abs_diff(*img_a.get_pixel(x, y), *img_b.get_pixel(x, y));
            let dmax = dr.max(dg).max(db);
            if dmax > 0 {
                changed += 1;
            }
            max_diff = max_diff.max(dmax);
            diff_sum += (f64::from(dr) + f64::from(dg) + f64::from(db)) / 3.0;
        }
    }

    let per_pixel = |v: f64| {
        if total_pixels > 0.0 {
            v / total_pixels
        } else {
            0.0
        }
    };
    let mean_abs_rgb_diff = per_pixel(diff_sum);
    let changed_pixel_fraction = per_pixel(changed as f64);

    // Draw titles
    draw_text(&mut out, pad, 12, "BASELINE (A)", 1, TEXT_PRIMARY);
    draw_text(
        &mut out,
        pad * 2 + tile_w,
        12,
        "CURRENT (B)",
        1,
        TEXT_PRIMARY,
    );
    let diff_title = format!(
        "ABS DIFF 4X (MEAN={mean_abs_rgb_diff:.2}, CHANGED={:.2}%)",
        changed_pixel_fraction * 100.0
    );
    draw_text(
        &mut out,
        pad * 3 + tile_w * 2,
        12,
        &diff_title,
        1,
        TEXT_ACCENT,
    );

    // Fill 3-up tiles
    for ty in 0..tile_h {
        let sy = ((ty * 2) + 1).min(h - 1);
        for tx in 0..tile_w {
            let sx = ((tx * 2) + 1).min(w - 1);
            let pa = *img_a.get_pixel(sx, sy);
            let pb = *img_b.get_pixel(sx, sy);

            out.put_pixel(pad + tx, header_h + ty, pa);
            out.put_pixel(pad * 2 + tile_w + tx, header_h + ty, pb);

            let [dr, dg, db] = rgb_abs_diff(pa, pb).map(f32::from);
            let mag = ((dr + dg + db) / (3.0 * 255.0) * 4.0).clamp(0.0, 1.0);
            out.put_pixel(
                pad * 3 + tile_w * 2 + tx,
                header_h + ty,
                opaque(diff_heat_color(mag)),
            );
        }
    }

    out.save(out_path)
        .with_context(|| format!("failed to save diff image {}", out_path.display()))?;

    Ok(ImageDiffMetrics {
        mean_abs_rgb_diff,
        max_abs_rgb_diff: max_diff,
        changed_pixel_fraction,
    })
}

/// Draws the frame and title of grid panel `(col, row)` and returns its map origin.
fn open_panel(img: &mut RgbaImage, col: u32, row: u32, title: &str) -> (u32, u32) {
    let x = MARGIN + col * (PANEL_W + GUTTER);
    let y = MARGIN + HEADER_H + row * (PANEL_H + GUTTER);
    fill_rect(img, x, y, PANEL_W, PANEL_H, PANEL_BG);
    stroke_rect(img, x, y, PANEL_W, PANEL_H, BORDER_COLOR);
    draw_text(img, x + PANEL_PAD_X, y + 9, title, 1, TEXT_PRIMARY);
    (x + PANEL_PAD_X, y + PANEL_HEADER_H)
}

/// Draws a muted caption line below the map whose origin is `(ox, oy)`.
fn draw_caption(img: &mut RgbaImage, ox: u32, oy: u32, text: &str) {
    draw_text(img, ox, oy + MAP_H + 10, text, 1, TEXT_MUTED);
}

/// Fills an empty bordered map well at `(ox, oy)`.
fn draw_map_well(img: &mut RgbaImage, ox: u32, oy: u32) {
    fill_rect(img, ox, oy, MAP_W, MAP_H, MAP_BG);
    stroke_rect(img, ox, oy, MAP_W, MAP_H, BORDER_COLOR);
}

/// Renders a `gw x gh` grid into the `MAP_W x MAP_H` map at `(ox, oy)` by nearest-neighbour
/// lookup: `pixel(px, py, sx, sy)` colors map pixel `(px, py)` from grid cell `(sx, sy)`.
fn render_map(
    img: &mut RgbaImage,
    ox: u32,
    oy: u32,
    (gw, gh): (usize, usize),
    pixel: impl Fn(u32, u32, usize, usize) -> Rgba<u8>,
) {
    for py in 0..MAP_H {
        let sy = ((py as usize) * gh) / (MAP_H as usize);
        for px in 0..MAP_W {
            let sx = ((px as usize) * gw) / (MAP_W as usize);
            img.put_pixel(ox + px, oy + py, pixel(px, py, sx, sy));
        }
    }
    draw_graticule_labels(img, ox, oy);
    stroke_rect(img, ox, oy, MAP_W, MAP_H, BORDER_COLOR);
}

fn render_elevation_map(
    img: &mut RgbaImage,
    ox: u32,
    oy: u32,
    grid: &Grid<f32>,
    style: ElevationStyle,
) {
    let dx_rows_m: Vec<f64> = (0..grid.height())
        .map(|y| grid.dx_m(y).max(1_000.0))
        .collect();
    let dy_m = grid.dy_m().max(1_000.0);

    render_map(
        img,
        ox,
        oy,
        (grid.width(), grid.height()),
        |px, py, sx, sy| {
            let elev = *grid.get(sx, sy);
            let is_land = elev >= 0.0;

            let (base_rgb, shade) = match style {
                ElevationStyle::Bathymetry => (bathymetry_land_color(elev), 1.0),
                ElevationStyle::Hillshaded if !is_land => (elevation_color(elev), 1.0),
                ElevationStyle::Hillshaded => {
                    let (gx, gy) = central_gradient(grid, sx, sy, dx_rows_m[sy], dy_m);
                    // Vertical exaggeration scaled physically by horizontal spacing (in meters)
                    let dz_dx = gx * 42.0;
                    let dz_dy = gy * 42.0;
                    // NW illumination vector
                    let nx = -dz_dx;
                    let ny = -dz_dy;
                    let nz = 1.0;
                    let inv_len = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt();
                    let dot = (nx * (-0.55) + ny * (-0.55) + nz * 0.63) * inv_len;
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "hillshade factor is in 0.6..1.3"
                    )]
                    let s = (0.52 + 0.92 * dot.max(0.0)) as f32;
                    (elevation_color(elev), s)
                }
            };

            let mut pixel = apply_shade(base_rgb, shade);

            // Crisp coastline contour on sign transition
            let (east, south) = east_south(grid, sx, sy);
            if is_land != (east >= 0.0) || is_land != (south >= 0.0) {
                pixel = blend(pixel, COAST_COLOR, 0.72);
            }

            // Subtle 30-degree graticule gridlines
            if is_graticule_pixel(px, py) {
                let alpha = if py == MAP_H / 2 || px == MAP_W / 2 {
                    0.32
                } else {
                    0.16
                };
                pixel = blend(pixel, GRATICULE_COLOR, alpha);
            }
            pixel
        },
    );
}

fn render_slope_map(img: &mut RgbaImage, ox: u32, oy: u32, grid: &Grid<f32>) {
    let dx_rows_m: Vec<f64> = (0..grid.height())
        .map(|y| grid.dx_m(y).max(1_000.0))
        .collect();
    let dy_m = grid.dy_m().max(1_000.0);

    render_map(
        img,
        ox,
        oy,
        (grid.width(), grid.height()),
        |px, py, sx, sy| {
            let elev = *grid.get(sx, sy);
            let (gx, gy) = central_gradient(grid, sx, sy, dx_rows_m[sy], dy_m);
            let slope = gx.hypot(gy);
            // Combine slope + altitude barrier strength so high mountain chains shine clearly
            let barrier =
                (slope * 110.0 + f64::from(elev.max(0.0)) / 6_500.0 * 0.55).clamp(0.0, 1.0);
            #[expect(clippy::cast_possible_truncation, reason = "normalized to 0..1")]
            let mut pixel = opaque(slope_relief_color(barrier as f32, elev >= 0.0));
            if is_graticule_pixel(px, py) {
                pixel = blend(pixel, GRATICULE_COLOR, 0.16);
            }
            pixel
        },
    );
}

fn render_categorical_map<F>(img: &mut RgbaImage, ox: u32, oy: u32, grid: &Grid<u8>, palette_fn: F)
where
    F: Fn(u8) -> [u8; 3],
{
    render_map(
        img,
        ox,
        oy,
        (grid.width(), grid.height()),
        |px, py, sx, sy| {
            let id = *grid.get(sx, sy);
            let mut pixel = opaque(palette_fn(id));
            let (east_id, south_id) = east_south(grid, sx, sy);
            if (id == 0) != (east_id == 0) || (id == 0) != (south_id == 0) {
                pixel = blend(pixel, COAST_COLOR, 0.65);
            }
            if is_graticule_pixel(px, py) {
                pixel = blend(pixel, GRATICULE_COLOR, 0.18);
            }
            pixel
        },
    );
}

/// Signed copy of a grid cell index, for `Grid::get_wrapped` neighbour offsets.
const fn signed_cell(sx: usize, sy: usize) -> (isize, isize) {
    #[expect(clippy::cast_possible_wrap, reason = "grid index fits in isize")]
    let cell = (sx as isize, sy as isize);
    cell
}

/// East and south neighbours of `(sx, sy)` (longitude wraps, the south pole row clamps).
fn east_south<T: Copy>(grid: &Grid<T>, sx: usize, sy: usize) -> (T, T) {
    let (x, y) = signed_cell(sx, sy);
    (*grid.get_wrapped(x + 1, y), *grid.get_wrapped(x, y + 1))
}

/// Central-difference elevation gradient `(dz/dx, dz/dy)` in m/m at cell `(sx, sy)`.
fn central_gradient(grid: &Grid<f32>, sx: usize, sy: usize, dx_m: f64, dy_m: f64) -> (f64, f64) {
    let (x, y) = signed_cell(sx, sy);
    let e = |dx: isize, dy: isize| f64::from(*grid.get_wrapped(x + dx, y + dy));
    (
        (e(1, 0) - e(-1, 0)) / (2.0 * dx_m),
        (e(0, 1) - e(0, -1)) / (2.0 * dy_m),
    )
}

fn draw_landmarks(img: &mut RgbaImage, ox: u32, oy: u32, landmarks: &[LandmarkRef]) {
    for lm in landmarks {
        let fx = ((lm.lon + 180.0).rem_euclid(360.0) / 360.0) * f64::from(MAP_W);
        let fy = ((90.0 - lm.lat.clamp(-90.0, 90.0)) / 180.0) * f64::from(MAP_H);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to map pixel bounds"
        )]
        let (cx, cy) = (
            (fx.round() as u32).min(MAP_W - 1),
            (fy.round() as u32).min(MAP_H - 1),
        );

        for dy in -3_i32..=3 {
            for dx in -3_i32..=3 {
                let d2 = dx * dx + dy * dy;
                if d2 > 9 {
                    continue;
                }
                if let (Some(px), Some(py)) = (cx.checked_add_signed(dx), cy.checked_add_signed(dy))
                    && px < MAP_W
                    && py < MAP_H
                {
                    let col = if d2 <= 3 { LANDMARK_DOT } else { LANDMARK_RING };
                    img.put_pixel(ox + px, oy + py, col);
                }
            }
        }
    }
}

fn render_hypsometric_histogram(
    img: &mut RgbaImage,
    ox: u32,
    oy: u32,
    grid: &Grid<f32>,
    report: &WorldReport,
) {
    const BINS: u32 = 48;

    draw_map_well(img, ox, oy);

    let mut weights = [0.0_f64; BINS as usize];
    for (y, row) in grid.rows().enumerate() {
        let area = grid.cell_area_m2(y);
        for &v in row {
            let t = ((v - ELEV_MIN_M) / (ELEV_MAX_M - ELEV_MIN_M)).clamp(0.0, 0.999_99);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "t is clamped to 0..1 so bin is in 0..BINS"
            )]
            let bin = (t * BINS as f32) as usize;
            weights[bin] += area;
        }
    }

    let max_w = weights.iter().copied().fold(0.0_f64, f64::max).max(1.0);
    let plot_x = ox + 28;
    let plot_y = oy + 20;
    let plot_w = MAP_W - 48;
    let plot_h = MAP_H - 54;
    let bar_w = (plot_w / BINS).max(2);

    for (i, &w) in (0_u32..).zip(weights.iter()) {
        let frac = (w / max_w).clamp(0.0, 1.0);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "frac in 0..=1 scaled by plot_h"
        )]
        let bh = (frac * f64::from(plot_h)).round() as u32;
        let elev_mid = ELEV_MIN_M + ((i as f32) + 0.5) / (BINS as f32) * (ELEV_MAX_M - ELEV_MIN_M);
        if bh > 0 {
            fill_rect(
                img,
                plot_x + i * bar_w,
                plot_y + plot_h - bh,
                bar_w.saturating_sub(1).max(1),
                bh,
                opaque(elevation_color(elev_mid)),
            );
        }
    }

    // Sea-level 0m vertical reference line (midpoint of the symmetric elevation range)
    let zero_x = plot_x + (BINS / 2) * bar_w;
    fill_rect(img, zero_x, plot_y, 2, plot_h, TEXT_ACCENT);

    let axis_y = plot_y + plot_h + 6;
    draw_text(img, plot_x, axis_y, &elev_label(ELEV_MIN_M), 1, TEXT_MUTED);
    draw_text_centered(img, zero_x, axis_y, "0M (SEA)", 1, TEXT_ACCENT);
    draw_text_right(
        img,
        plot_x + BINS * bar_w,
        axis_y,
        &elev_label(ELEV_MAX_M),
        1,
        TEXT_MUTED,
    );

    let footer = format!(
        "AREA-WEIGHTED MEAN: {:.0}M | LAND: {:.1}% | OCEAN: {:.1}%",
        report.mean_elevation_m,
        report.land_fraction * 100.0,
        (1.0 - report.land_fraction) * 100.0
    );
    draw_caption(img, ox, oy, &footer);
}

fn render_phase1_placeholder(
    img: &mut RgbaImage,
    ox: u32,
    oy: u32,
    edit_elev: &Grid<f32>,
    sim_elev: &Grid<f32>,
    report: &WorldReport,
) {
    draw_map_well(img, ox, oy);

    let lines = [
        ("PHASE 0 FOUNDATION ACTIVE", TEXT_ACCENT),
        ("NEXT STAGES POPULATE THESE ATLAS PLATES:", TEXT_PRIMARY),
        (
            "  STAGE 1: WIND-DRIVEN OCEAN GYRES + MONTHLY SST",
            TEXT_MUTED,
        ),
        ("  STAGE 2: SEASONAL PRESSURE + EKMAN WINDS", TEXT_MUTED),
        ("  STAGE 3: SURFACE TEMPERATURE + LAPSE RATE", TEXT_MUTED),
        ("  STAGE 4: STORM-TRACK MOISTURE + OROGRAPHY", TEXT_MUTED),
        ("  STAGE 5: PRIORITY-FLOOD HYDROLOGY + BIOMES", TEXT_MUTED),
    ];

    let x = ox + 18;
    let mut y = oy + 22;
    for (text, color) in lines {
        draw_text(img, x, y, text, 1, color);
        y += line_height(1) + 10;
    }

    let meta1 = format!(
        "EDIT GRID: {}X{}   SIM GRID: {}X{}",
        edit_elev.width(),
        edit_elev.height(),
        sim_elev.width(),
        sim_elev.height()
    );
    let meta2 = format!(
        "INVARIANTS: ALL FINITE={} | RANGE={:.0}M..{:.0}M",
        report.all_finite, report.min_elevation_m, report.max_elevation_m
    );
    draw_text(img, x, y + 10, &meta1, 1, TEXT_PRIMARY);
    draw_text(img, x, y + 28, &meta2, 1, TEXT_ACCENT);

    draw_caption(
        img,
        ox,
        oy,
        "SEE REPORT.JSON FOR TIMINGS AND LANDMARK CHECKS",
    );
}

fn draw_elevation_colorbar(img: &mut RgbaImage, ox: u32, oy: u32, width: u32) {
    let bar_h = 10_u32;
    for px in 0..width {
        let t = px as f32 / (width.saturating_sub(1).max(1) as f32);
        let c = opaque(elevation_color(ELEV_MIN_M + t * (ELEV_MAX_M - ELEV_MIN_M)));
        for py in 0..bar_h {
            img.put_pixel(ox + px, oy + py, c);
        }
    }
    stroke_rect(img, ox, oy, width, bar_h, BORDER_COLOR);

    let ly = oy + bar_h + 4;
    draw_text(img, ox, ly, &elev_label(ELEV_MIN_M), 1, TEXT_MUTED);
    draw_text_centered(
        img,
        ox + width / 4,
        ly,
        &elev_label(ELEV_MIN_M / 2.0),
        1,
        TEXT_MUTED,
    );
    draw_text_centered(img, ox + width / 2, ly, "0M", 1, TEXT_ACCENT);
    draw_text_centered(
        img,
        ox + (width * 3) / 4,
        ly,
        &elev_label(ELEV_MAX_M / 2.0),
        1,
        TEXT_MUTED,
    );
    draw_text_right(img, ox + width, ly, &elev_label(ELEV_MAX_M), 1, TEXT_MUTED);
}

/// Signed elevation axis label such as `-6000M` / `+3000M`.
fn elev_label(elev_m: f32) -> String {
    format!("{elev_m:+.0}M")
}

/// Opaque RGBA pixel from an RGB palette color.
const fn opaque([r, g, b]: [u8; 3]) -> Rgba<u8> {
    Rgba([r, g, b, 255])
}

/// Per-channel absolute RGB difference between two pixels.
fn rgb_abs_diff(a: Rgba<u8>, b: Rgba<u8>) -> [u8; 3] {
    [
        a[0].abs_diff(b[0]),
        a[1].abs_diff(b[1]),
        a[2].abs_diff(b[2]),
    ]
}

fn draw_graticule_labels(img: &mut RgbaImage, ox: u32, oy: u32) {
    for (frac, label) in [
        (1.0 / 6.0, "60N"),
        (2.0 / 6.0, "30N"),
        (3.0 / 6.0, "0"),
        (4.0 / 6.0, "30S"),
        (5.0 / 6.0, "60S"),
    ] {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "frac in 0..1 scaled by MAP_H"
        )]
        let py = oy + (frac * f64::from(MAP_H)).round() as u32;
        draw_text(img, ox + 3, py.saturating_sub(8), label, 1, TEXT_PRIMARY);
    }
}

fn is_graticule_pixel(px: u32, py: u32) -> bool {
    // 30-degree latitude lines (6 bands over 180 deg) & 60-degree longitude lines (6 bands over 360 deg)
    let lat_hit = (1..6).any(|k| (k * MAP_H / 6) == py);
    let lon_hit = (1..6).any(|k| (k * MAP_W / 6) == px);
    lat_hit || lon_hit
}

fn fill_rect(img: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, color: Rgba<u8>) {
    let x_end = (x + w).min(img.width());
    let y_end = (y + h).min(img.height());
    for py in y..y_end {
        for px in x..x_end {
            img.put_pixel(px, py, color);
        }
    }
}

fn stroke_rect(img: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, color: Rgba<u8>) {
    if w == 0 || h == 0 {
        return;
    }
    let x_end = (x + w - 1).min(img.width() - 1);
    let y_end = (y + h - 1).min(img.height() - 1);
    for px in x..=x_end {
        img.put_pixel(px, y, color);
        img.put_pixel(px, y_end, color);
    }
    for py in y..=y_end {
        img.put_pixel(x, py, color);
        img.put_pixel(x_end, py, color);
    }
}

fn blend(dst: Rgba<u8>, src: Rgba<u8>, alpha: f32) -> Rgba<u8> {
    let inv = 1.0 - alpha;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "blended u8 channel is within 0..=255"
    )]
    let mix = |d: u8, s: u8| -> u8 { (f32::from(d) * inv + f32::from(s) * alpha).round() as u8 };
    Rgba([
        mix(dst[0], src[0]),
        mix(dst[1], src[1]),
        mix(dst[2], src[2]),
        255,
    ])
}
