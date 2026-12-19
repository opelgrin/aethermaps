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

/// Summary stats displayed in the atlas banner and summary panel.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AtlasSummary<'a> {
    pub title: &'a str,
    pub subtitle: &'a str,
    pub min_m: f32,
    pub max_m: f32,
    pub mean_m: f64,
    pub land_fraction: f64,
    pub sim_land_fraction: f64,
}

/// Optional Earth-only reference overlays for the Earth atlas.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EarthOverlayRefs<'a> {
    pub koppen: &'a Grid<u8>,
    pub zone: &'a Grid<u8>,
    pub landmarks: &'a [LandmarkRef],
}

/// Image pixel comparison metrics returned by `render_diff_png`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ImageDiffMetrics {
    pub mean_abs_rgb_diff: f64,
    pub max_abs_rgb_diff: u8,
    pub changed_pixel_fraction: f64,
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

    // Top banner
    draw_text(
        &mut img,
        i32::try_from(MARGIN).unwrap_or(0),
        i32::try_from(MARGIN).unwrap_or(0),
        summary.title,
        2,
        TEXT_PRIMARY,
    );
    draw_text(
        &mut img,
        i32::try_from(MARGIN).unwrap_or(0),
        i32::try_from(MARGIN + 24).unwrap_or(0),
        summary.subtitle,
        1,
        TEXT_MUTED,
    );

    let stats_line = format!(
        "LAND: {:.1}% (SIM {:.1}%) | ELEV: {:.0}M .. {:.0}M | MEAN: {:.0}M",
        summary.land_fraction * 100.0,
        summary.sim_land_fraction * 100.0,
        summary.min_m,
        summary.max_m,
        summary.mean_m
    );
    draw_text_right(
        &mut img,
        i32::try_from(canvas_w - MARGIN).unwrap_or(0),
        i32::try_from(MARGIN + 6).unwrap_or(0),
        &stats_line,
        1,
        TEXT_ACCENT,
    );

    let panel_origin = |col: u32, row: u32| -> (u32, u32) {
        let px = MARGIN + col * (PANEL_W + GUTTER);
        let py = MARGIN + HEADER_H + row * (PANEL_H + GUTTER);
        (px, py)
    };

    // Panel (0, 0): Full-resolution elevation + hillshade
    let (p0x, p0y) = panel_origin(0, 0);
    let edit_title = format!(
        "1. ELEVATION + HILLSHADE ({}X{})",
        edit_elev.width(),
        edit_elev.height()
    );
    draw_panel_frame(&mut img, p0x, p0y, &edit_title);
    render_elevation_map(
        &mut img,
        p0x + PANEL_PAD_X,
        p0y + PANEL_HEADER_H,
        edit_elev,
        true,
        false,
    );
    draw_elevation_colorbar(
        &mut img,
        p0x + PANEL_PAD_X,
        p0y + PANEL_HEADER_H + MAP_H + 6,
        MAP_W,
    );

    // Panel (1, 0): Downsampled sim-grid elevation
    let (p1x, p1y) = panel_origin(1, 0);
    let sim_title = format!(
        "2. SIM-GRID ELEVATION ({}X{})",
        sim_elev.width(),
        sim_elev.height()
    );
    draw_panel_frame(&mut img, p1x, p1y, &sim_title);
    render_elevation_map(
        &mut img,
        p1x + PANEL_PAD_X,
        p1y + PANEL_HEADER_H,
        sim_elev,
        true,
        false,
    );
    draw_elevation_colorbar(
        &mut img,
        p1x + PANEL_PAD_X,
        p1y + PANEL_HEADER_H + MAP_H + 6,
        MAP_W,
    );

    // Panel (2, 0) & Panel (0, 1): Earth refs or Fantasy diagnostics
    let (p2x, p2y) = panel_origin(2, 0);
    let (p3x, p3y) = panel_origin(0, 1);
    if let Some(refs) = earth_refs {
        draw_panel_frame(
            &mut img,
            p2x,
            p2y,
            &format!(
                "3. REF KOPPEN-GEIGER ({}X{}) + 15 LANDMARKS",
                refs.koppen.width(),
                refs.koppen.height()
            ),
        );
        render_categorical_map(
            &mut img,
            p2x + PANEL_PAD_X,
            p2y + PANEL_HEADER_H,
            refs.koppen,
            koppen_color,
        );
        draw_landmarks(
            &mut img,
            p2x + PANEL_PAD_X,
            p2y + PANEL_HEADER_H,
            refs.landmarks,
        );
        draw_text(
            &mut img,
            i32::try_from(p2x + PANEL_PAD_X).unwrap_or(0),
            i32::try_from(p2y + PANEL_HEADER_H + MAP_H + 10).unwrap_or(0),
            "30 LAND CLASSES + OCEAN (YELLOW DOTS = MACRO LANDMARKS)",
            1,
            TEXT_MUTED,
        );

        draw_panel_frame(
            &mut img,
            p3x,
            p3y,
            &format!(
                "4. REF SIMPLIFIED ZONES ({}X{})",
                refs.zone.width(),
                refs.zone.height()
            ),
        );
        render_categorical_map(
            &mut img,
            p3x + PANEL_PAD_X,
            p3y + PANEL_HEADER_H,
            refs.zone,
            zone_color,
        );
        draw_text(
            &mut img,
            i32::try_from(p3x + PANEL_PAD_X).unwrap_or(0),
            i32::try_from(p3y + PANEL_HEADER_H + MAP_H + 10).unwrap_or(0),
            "14 CLIMATE ZONES + OCEAN (TOLERANT KOPPEN TARGET >= 70%)",
            1,
            TEXT_MUTED,
        );
    } else {
        draw_panel_frame(&mut img, p2x, p2y, "3. OROGRAPHIC SLOPE / BARRIER RELIEF");
        render_slope_map(&mut img, p2x + PANEL_PAD_X, p2y + PANEL_HEADER_H, edit_elev);
        draw_text(
            &mut img,
            i32::try_from(p2x + PANEL_PAD_X).unwrap_or(0),
            i32::try_from(p2y + PANEL_HEADER_H + MAP_H + 10).unwrap_or(0),
            "HIGHLIGHTED RIDGES = OROGRAPHIC RAIN-SHADOW BARRIERS",
            1,
            TEXT_MUTED,
        );

        draw_panel_frame(&mut img, p3x, p3y, "4. BATHYMETRY SHELVES + LAND MASK");
        render_elevation_map(
            &mut img,
            p3x + PANEL_PAD_X,
            p3y + PANEL_HEADER_H,
            edit_elev,
            false,
            true,
        );
        draw_text(
            &mut img,
            i32::try_from(p3x + PANEL_PAD_X).unwrap_or(0),
            i32::try_from(p3y + PANEL_HEADER_H + MAP_H + 10).unwrap_or(0),
            "SEA LEVEL = 0M | SHELF (-200M) TO ABYSS (-5500M)",
            1,
            TEXT_MUTED,
        );
    }

    // Panel (1, 1): Hypsometric elevation distribution histogram
    let (p4x, p4y) = panel_origin(1, 1);
    draw_panel_frame(&mut img, p4x, p4y, "5. HYPSOMETRIC ELEVATION DISTRIBUTION");
    render_hypsometric_histogram(
        &mut img,
        p4x + PANEL_PAD_X,
        p4y + PANEL_HEADER_H,
        edit_elev,
        summary,
    );

    // Panel (2, 1): Phase 1 climate slots status card
    let (p5x, p5y) = panel_origin(2, 1);
    draw_panel_frame(&mut img, p5x, p5y, "6. PHASE 1 CLIMATE SLOTS [PENDING]");
    render_phase1_placeholder(
        &mut img,
        p5x + PANEL_PAD_X,
        p5y + PANEL_HEADER_H,
        edit_elev,
        sim_elev,
        summary,
    );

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
            let pa = img_a.get_pixel(x, y);
            let pb = img_b.get_pixel(x, y);
            let dr = pa[0].abs_diff(pb[0]);
            let dg = pa[1].abs_diff(pb[1]);
            let db = pa[2].abs_diff(pb[2]);
            let dmax = dr.max(dg).max(db);
            if dmax > 0 {
                changed += 1;
            }
            if dmax > max_diff {
                max_diff = dmax;
            }
            diff_sum += (f64::from(dr) + f64::from(dg) + f64::from(db)) / 3.0;
        }
    }

    let mean_abs_rgb_diff = if total_pixels > 0.0 {
        diff_sum / total_pixels
    } else {
        0.0
    };
    let changed_pixel_fraction = if total_pixels > 0.0 {
        (changed as f64) / total_pixels
    } else {
        0.0
    };

    // Draw titles
    draw_text(
        &mut out,
        i32::try_from(pad).unwrap_or(0),
        12,
        "BASELINE (A)",
        1,
        TEXT_PRIMARY,
    );
    draw_text(
        &mut out,
        i32::try_from(pad * 2 + tile_w).unwrap_or(0),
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
        i32::try_from(pad * 3 + tile_w * 2).unwrap_or(0),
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

            let dr = f32::from(pa[0].abs_diff(pb[0]));
            let dg = f32::from(pa[1].abs_diff(pb[1]));
            let db = f32::from(pa[2].abs_diff(pb[2]));
            let mag = ((dr + dg + db) / (3.0 * 255.0) * 4.0).clamp(0.0, 1.0);
            let c = diff_heat_color(mag);
            out.put_pixel(
                pad * 3 + tile_w * 2 + tx,
                header_h + ty,
                Rgba([c[0], c[1], c[2], 255]),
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

fn draw_panel_frame(img: &mut RgbaImage, x: u32, y: u32, title: &str) {
    fill_rect(img, x, y, PANEL_W, PANEL_H, PANEL_BG);
    stroke_rect(img, x, y, PANEL_W, PANEL_H, BORDER_COLOR);
    draw_text(
        img,
        i32::try_from(x + PANEL_PAD_X).unwrap_or(0),
        i32::try_from(y + 9).unwrap_or(0),
        title,
        1,
        TEXT_PRIMARY,
    );
}

fn render_elevation_map(
    img: &mut RgbaImage,
    ox: u32,
    oy: u32,
    grid: &Grid<f32>,
    hillshade: bool,
    bathymetry_mode: bool,
) {
    let gw = grid.width();
    let gh = grid.height();

    for py in 0..MAP_H {
        let sy = ((py as usize) * gh) / (MAP_H as usize);
        let lat_deg = grid.lat_deg(sy);
        let dx_m = grid.dx_m(sy).max(1_000.0);
        let dy_m = grid.dy_m().max(1_000.0);

        for px in 0..MAP_W {
            let sx = ((px as usize) * gw) / (MAP_W as usize);
            let elev = *grid.get(sx, sy);

            let base_rgb = if bathymetry_mode {
                bathymetry_land_color(elev)
            } else {
                elevation_color(elev)
            };

            let shade = if hillshade && elev >= 0.0 {
                #[expect(clippy::cast_possible_wrap, reason = "grid index fits in isize")]
                let sxi = sx as isize;
                #[expect(clippy::cast_possible_wrap, reason = "grid index fits in isize")]
                let syi = sy as isize;
                let e_w = f64::from(*grid.get_wrapped(sxi - 1, syi));
                let e_e = f64::from(*grid.get_wrapped(sxi + 1, syi));
                let e_n = f64::from(*grid.get_wrapped(sxi, syi - 1));
                let e_s = f64::from(*grid.get_wrapped(sxi, syi + 1));

                // Vertical exaggeration scaled physically by horizontal spacing (in meters)
                let dz_dx = (e_e - e_w) / (2.0 * dx_m) * 42.0;
                let dz_dy = (e_s - e_n) / (2.0 * dy_m) * 42.0;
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
                s
            } else {
                1.0
            };

            let mut pixel = apply_shade(base_rgb, shade);

            // Crisp coastline contour on sign transition
            let is_land = elev >= 0.0;
            let east_x = (sx + 1) % gw;
            let south_y = (sy + 1).min(gh - 1);
            let east_land = *grid.get(east_x, sy) >= 0.0;
            let south_land = *grid.get(sx, south_y) >= 0.0;
            if is_land != east_land || is_land != south_land {
                pixel = blend(pixel, COAST_COLOR, 0.72);
            }

            // Subtle 30-degree graticule gridlines
            let _ = lat_deg;
            if is_graticule_pixel(px, py) {
                let alpha = if py == MAP_H / 2 || px == MAP_W / 2 {
                    0.32
                } else {
                    0.16
                };
                pixel = blend(pixel, GRATICULE_COLOR, alpha);
            }

            img.put_pixel(ox + px, oy + py, pixel);
        }
    }

    draw_graticule_labels(img, ox, oy);
    stroke_rect(img, ox, oy, MAP_W, MAP_H, BORDER_COLOR);
}

fn render_slope_map(img: &mut RgbaImage, ox: u32, oy: u32, grid: &Grid<f32>) {
    let gw = grid.width();
    let gh = grid.height();

    for py in 0..MAP_H {
        let sy = ((py as usize) * gh) / (MAP_H as usize);
        let dx_m = grid.dx_m(sy).max(1_000.0);
        let dy_m = grid.dy_m().max(1_000.0);

        for px in 0..MAP_W {
            let sx = ((px as usize) * gw) / (MAP_W as usize);
            let elev = *grid.get(sx, sy);
            let is_land = elev >= 0.0;

            #[expect(clippy::cast_possible_wrap, reason = "grid index fits in isize")]
            let sxi = sx as isize;
            #[expect(clippy::cast_possible_wrap, reason = "grid index fits in isize")]
            let syi = sy as isize;
            let e_w = f64::from(*grid.get_wrapped(sxi - 1, syi));
            let e_e = f64::from(*grid.get_wrapped(sxi + 1, syi));
            let e_n = f64::from(*grid.get_wrapped(sxi, syi - 1));
            let e_s = f64::from(*grid.get_wrapped(sxi, syi + 1));

            let gx = (e_e - e_w) / (2.0 * dx_m);
            let gy = (e_s - e_n) / (2.0 * dy_m);
            let slope = gx.hypot(gy);
            // Combine slope + altitude barrier strength so high mountain chains shine clearly
            let barrier =
                (slope * 110.0 + f64::from(elev.max(0.0)) / 6_500.0 * 0.55).clamp(0.0, 1.0);
            #[expect(clippy::cast_possible_truncation, reason = "normalized to 0..1")]
            let rgb = slope_relief_color(barrier as f32, is_land);
            let mut pixel = Rgba([rgb[0], rgb[1], rgb[2], 255]);

            if is_graticule_pixel(px, py) {
                pixel = blend(pixel, GRATICULE_COLOR, 0.16);
            }
            img.put_pixel(ox + px, oy + py, pixel);
        }
    }

    draw_graticule_labels(img, ox, oy);
    stroke_rect(img, ox, oy, MAP_W, MAP_H, BORDER_COLOR);
}

fn render_categorical_map<F>(img: &mut RgbaImage, ox: u32, oy: u32, grid: &Grid<u8>, palette_fn: F)
where
    F: Fn(u8) -> [u8; 3],
{
    let gw = grid.width();
    let gh = grid.height();

    for py in 0..MAP_H {
        let sy = ((py as usize) * gh) / (MAP_H as usize);
        for px in 0..MAP_W {
            let sx = ((px as usize) * gw) / (MAP_W as usize);
            let id = *grid.get(sx, sy);
            let rgb = palette_fn(id);
            let mut pixel = Rgba([rgb[0], rgb[1], rgb[2], 255]);

            let east_id = *grid.get((sx + 1) % gw, sy);
            let south_id = *grid.get(sx, (sy + 1).min(gh - 1));
            if (id == 0) != (east_id == 0) || (id == 0) != (south_id == 0) {
                pixel = blend(pixel, COAST_COLOR, 0.65);
            }
            if is_graticule_pixel(px, py) {
                pixel = blend(pixel, GRATICULE_COLOR, 0.18);
            }
            img.put_pixel(ox + px, oy + py, pixel);
        }
    }

    draw_graticule_labels(img, ox, oy);
    stroke_rect(img, ox, oy, MAP_W, MAP_H, BORDER_COLOR);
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
        let cx = (fx.round() as u32).min(MAP_W - 1);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to map pixel bounds"
        )]
        let cy = (fy.round() as u32).min(MAP_H - 1);

        for dy in -3_i32..=3 {
            for dx in -3_i32..=3 {
                let d2 = dx * dx + dy * dy;
                if d2 > 9 {
                    continue;
                }
                let px = i32::try_from(cx).unwrap_or(0) + dx;
                let py = i32::try_from(cy).unwrap_or(0) + dy;
                if px >= 0
                    && py >= 0
                    && px < i32::try_from(MAP_W).unwrap_or(0)
                    && py < i32::try_from(MAP_H).unwrap_or(0)
                {
                    let col = if d2 <= 3 { LANDMARK_DOT } else { LANDMARK_RING };
                    #[expect(clippy::cast_sign_loss, reason = "px and py checked >= 0")]
                    img.put_pixel(ox + px as u32, oy + py as u32, col);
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
    summary: &AtlasSummary<'_>,
) {
    const BINS: usize = 48;
    const BINS_U32: u32 = 48;
    const MIN_H: f32 = -6_000.0;
    const MAX_H: f32 = 6_000.0;

    fill_rect(img, ox, oy, MAP_W, MAP_H, Rgba([18, 23, 32, 255]));
    stroke_rect(img, ox, oy, MAP_W, MAP_H, BORDER_COLOR);

    let mut weights = [0.0_f64; BINS];
    for (y, row) in grid.rows().enumerate() {
        let area = grid.cell_area_m2(y);
        for &v in row {
            let t = ((v - MIN_H) / (MAX_H - MIN_H)).clamp(0.0, 0.999_99);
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
    let bar_w = (plot_w / BINS_U32).max(2);

    for (i, &w) in weights.iter().enumerate() {
        let frac = (w / max_w).clamp(0.0, 1.0);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "frac in 0..=1 scaled by plot_h"
        )]
        let bh = (frac * f64::from(plot_h)).round() as u32;
        let elev_mid = MIN_H + ((i as f32) + 0.5) / (BINS as f32) * (MAX_H - MIN_H);
        let c = elevation_color(elev_mid);
        let bx = plot_x + u32::try_from(i).unwrap_or(0) * bar_w;
        if bh > 0 {
            fill_rect(
                img,
                bx,
                plot_y + plot_h - bh,
                bar_w.saturating_sub(1).max(1),
                bh,
                Rgba([c[0], c[1], c[2], 255]),
            );
        }
    }

    // Sea-level 0m vertical reference line (midpoint of [-6000, +6000])
    let zero_x = plot_x + (BINS_U32 / 2) * bar_w;
    fill_rect(img, zero_x, plot_y, 2, plot_h, TEXT_ACCENT);

    let axis_y = i32::try_from(plot_y + plot_h + 6).unwrap_or(0);
    draw_text(
        img,
        i32::try_from(plot_x).unwrap_or(0),
        axis_y,
        "-6000M",
        1,
        TEXT_MUTED,
    );
    draw_text_centered(
        img,
        i32::try_from(zero_x).unwrap_or(0),
        axis_y,
        "0M (SEA)",
        1,
        TEXT_ACCENT,
    );
    draw_text_right(
        img,
        i32::try_from(plot_x + BINS_U32 * bar_w).unwrap_or(0),
        axis_y,
        "+6000M",
        1,
        TEXT_MUTED,
    );

    let footer = format!(
        "AREA-WEIGHTED MEAN: {:.0}M | LAND: {:.1}% | OCEAN: {:.1}%",
        summary.mean_m,
        summary.land_fraction * 100.0,
        (1.0 - summary.land_fraction) * 100.0
    );
    draw_text(
        img,
        i32::try_from(ox).unwrap_or(0),
        i32::try_from(oy + MAP_H + 10).unwrap_or(0),
        &footer,
        1,
        TEXT_MUTED,
    );
}

fn render_phase1_placeholder(
    img: &mut RgbaImage,
    ox: u32,
    oy: u32,
    edit_elev: &Grid<f32>,
    sim_elev: &Grid<f32>,
    summary: &AtlasSummary<'_>,
) {
    fill_rect(img, ox, oy, MAP_W, MAP_H, Rgba([18, 23, 32, 255]));
    stroke_rect(img, ox, oy, MAP_W, MAP_H, BORDER_COLOR);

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

    let x = i32::try_from(ox + 18).unwrap_or(0);
    let mut y = i32::try_from(oy + 22).unwrap_or(0);
    for (text, color) in lines {
        draw_text(img, x, y, text, 1, color);
        y += i32::try_from(line_height(1) + 10).unwrap_or(17);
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
        edit_elev.is_all_finite() && sim_elev.is_all_finite(),
        summary.min_m,
        summary.max_m
    );
    draw_text(img, x, y + 10, &meta1, 1, TEXT_PRIMARY);
    draw_text(img, x, y + 28, &meta2, 1, TEXT_ACCENT);

    draw_text(
        img,
        i32::try_from(ox).unwrap_or(0),
        i32::try_from(oy + MAP_H + 10).unwrap_or(0),
        "SEE REPORT.JSON FOR TIMINGS AND LANDMARK CHECKS",
        1,
        TEXT_MUTED,
    );
}

fn draw_elevation_colorbar(img: &mut RgbaImage, ox: u32, oy: u32, width: u32) {
    let bar_h = 10_u32;
    for px in 0..width {
        let t = px as f32 / (width.saturating_sub(1).max(1) as f32);
        let elev = -6_000.0 + t * 12_000.0;
        let c = elevation_color(elev);
        for py in 0..bar_h {
            img.put_pixel(ox + px, oy + py, Rgba([c[0], c[1], c[2], 255]));
        }
    }
    stroke_rect(img, ox, oy, width, bar_h, BORDER_COLOR);

    let ly = i32::try_from(oy + bar_h + 4).unwrap_or(0);
    draw_text(
        img,
        i32::try_from(ox).unwrap_or(0),
        ly,
        "-6000M",
        1,
        TEXT_MUTED,
    );
    draw_text_centered(
        img,
        i32::try_from(ox + width / 4).unwrap_or(0),
        ly,
        "-3000M",
        1,
        TEXT_MUTED,
    );
    draw_text_centered(
        img,
        i32::try_from(ox + width / 2).unwrap_or(0),
        ly,
        "0M",
        1,
        TEXT_ACCENT,
    );
    draw_text_centered(
        img,
        i32::try_from(ox + (width * 3) / 4).unwrap_or(0),
        ly,
        "+3000M",
        1,
        TEXT_MUTED,
    );
    draw_text_right(
        img,
        i32::try_from(ox + width).unwrap_or(0),
        ly,
        "+6000M",
        1,
        TEXT_MUTED,
    );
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
        draw_text(
            img,
            i32::try_from(ox + 3).unwrap_or(0),
            i32::try_from(py.saturating_sub(8)).unwrap_or(0),
            label,
            1,
            TEXT_PRIMARY,
        );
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
