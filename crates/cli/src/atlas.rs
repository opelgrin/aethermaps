//! 2x3 visual atlas PNG composer and side-by-side diff heatmap renderer.

pub(crate) mod realms;
pub(crate) mod regional;
pub(crate) mod tectonics;

use std::path::Path;

use aether_engine::{D8_OFFSETS, Grid, KoppenClass, LakeKind};
use anyhow::{Context, Result};
use image::{Rgba, RgbaImage};

use crate::WorldRun;
use crate::fixtures::{LandmarkRef, OceanSstContrast};
use crate::font::{draw_text, draw_text_centered, draw_text_right};
use crate::palette::{
    apply_shade, biome_color, diff_heat_color, elevation_color, koppen_color, precip_annual_color,
    sst_color, temperature_color,
};
use crate::report::{KoppenAgreementReport, WorldReport};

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
const LAND_MASK_COLOR: Rgba<u8> = Rgba([44, 50, 62, 255]);
const VECTOR_COLOR: Rgba<u8> = Rgba([244, 248, 255, 255]);
const SST_PAIR_DOT: Rgba<u8> = Rgba([255, 255, 255, 255]);
const SST_PAIR_RING: Rgba<u8> = Rgba([12, 16, 24, 255]);
const RIVER_COLOR: Rgba<u8> = Rgba([44, 152, 236, 255]);
const FRESHWATER_LAKE_COLOR: [u8; 3] = [44, 134, 218];
const ENDORHEIC_LAKE_COLOR: [u8; 3] = [56, 186, 178];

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

/// Elevation range shown by the colorbar.
const ELEV_MIN_M: f32 = -6_000.0;
const ELEV_MAX_M: f32 = 6_000.0;

/// SST colorbar bounds in Celsius.
const SST_MIN_C: f32 = -2.0;
const SST_MAX_C: f32 = 32.0;

/// Surface air temperature colorbar bounds in Celsius.
const TEMP_MIN_C: f32 = -45.0;
const TEMP_MAX_C: f32 = 42.0;

/// Annual precipitation colorbar maximum in mm/yr.
const PRECIP_ANNUAL_MAX_MM: f32 = 3_600.0;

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
    pub koppen_class_count: usize,
    pub landmarks: &'a [LandmarkRef],
    pub sst_contrasts: &'a [OceanSstContrast],
    pub koppen_score: Option<&'a KoppenAgreementReport>,
}

/// Image pixel comparison metrics returned by `render_diff_png`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ImageDiffMetrics {
    pub mean_abs_rgb_diff: f64,
    pub max_abs_rgb_diff: u8,
    pub changed_pixel_fraction: f64,
}

/// Annual Smith-Barstad precipitation panel shared by Earth and fantasy atlases.
fn draw_precip_panel(
    img: &mut RgbaImage,
    run: &WorldRun,
    col: u32,
    row: u32,
    n: u32,
) -> (u32, u32) {
    let (edit_w, edit_h) = (run.edit.width(), run.edit.height());
    let title = format!("{n}. ANNUAL PRECIPITATION ({edit_w}X{edit_h} SMITH-BARSTAD)");
    let (ox, oy) = open_panel(img, col, row, &title);
    render_scalar_on_land_map(
        img,
        (ox, oy),
        &run.hydro.annual_precip_mm,
        &run.edit,
        precip_annual_color,
        0.88,
    );
    draw_precip_annual_colorbar(img, ox, oy + MAP_H + 6, MAP_W);
    (ox, oy)
}

/// Hillshaded biomes + rivers & lakes panel shared by Earth and fantasy atlases.
fn draw_biome_panel(
    img: &mut RgbaImage,
    run: &WorldRun,
    report: &WorldReport,
    col: u32,
    row: u32,
    n: u32,
) {
    let (edit_w, edit_h) = (run.edit.width(), run.edit.height());
    let title = format!("{n}. BIOMES + RIVERS & LAKES ({edit_w}X{edit_h})");
    let (ox, oy) = open_panel(img, col, row, &title);
    render_shaded_biome_with_lakes(
        img,
        ox,
        oy,
        &run.edit_classes.biome,
        &run.hydro.lake_mask,
        &run.edit,
    );
    draw_river_network(img, ox, oy, run);
    draw_caption(
        img,
        ox,
        oy,
        &format!(
            "{}/14 BIOMES | LAKES: {} FRESH, {} ENDORHEIC | MAX Q: {:.0} M3/S",
            report.biome_class_count,
            report.freshwater_lake_count,
            report.endorheic_lake_count,
            report.max_discharge_m3ps
        ),
    );
}

fn draw_earth_atlas_panels(
    img: &mut RgbaImage,
    run: &WorldRun,
    report: &WorldReport,
    refs: EarthOverlayRefs<'_>,
) {
    // Panel (2, 0): Annual Precipitation (Smith-Barstad Downscaled) + Landmarks
    let (ox, oy) = draw_precip_panel(img, run, 2, 0, 3);
    draw_landmarks(img, ox, oy, refs.landmarks);

    // Panel (0, 1): Modeled Ecological Biomes + Rivers & Lakes (High-Res Hillshaded)
    draw_biome_panel(img, run, report, 0, 1, 4);

    // Panel (1, 1): Modeled Köppen-Geiger (Sim Grid) + Landmarks
    let mod_k_title = format!(
        "5. MODELED KOPPEN-GEIGER ({}X{})",
        run.sim_classes.koppen.width(),
        run.sim_classes.koppen.height()
    );
    let (ox, oy) = open_panel(img, 1, 1, &mod_k_title);
    render_categorical_map(img, ox, oy, &run.sim_classes.koppen, koppen_color);
    draw_landmarks(img, ox, oy, refs.landmarks);
    let score_caption = if let Some(score) = refs.koppen_score {
        format!(
            "VS REF: TOLERANT {:.1}% | ZONE {:.1}% | EXACT {:.1}% ({} CLASSES)",
            score.tolerant_koppen_area_pct,
            score.exact_zone_area_pct,
            score.exact_koppen_area_pct,
            report.koppen_class_count
        )
    } else {
        format!(
            "{}/30 LAND CLASSES (NON-180X90 SIM GRID; REF SCORE COMPUTED AT 180X90)",
            report.koppen_class_count
        )
    };
    draw_caption(img, ox, oy, &score_caption);

    // Panel (2, 1): Earth Reference Köppen-Geiger (180x90) + Landmarks
    let ref_title = format!(
        "6. REF KOPPEN-GEIGER ({}X{}) + {} LANDMARKS",
        refs.koppen.width(),
        refs.koppen.height(),
        refs.landmarks.len()
    );
    let (ox, oy) = open_panel(img, 2, 1, &ref_title);
    render_categorical_map(img, ox, oy, refs.koppen, koppen_color);
    draw_landmarks(img, ox, oy, refs.landmarks);
    draw_caption(
        img,
        ox,
        oy,
        &format!(
            "{} REF LAND CLASSES + OCEAN (YELLOW DOTS = MACRO LANDMARKS)",
            refs.koppen_class_count
        ),
    );
}

fn draw_fantasy_atlas_panels(
    img: &mut RgbaImage,
    run: &WorldRun,
    report: &WorldReport,
) -> Result<()> {
    let temp_jul_edit = run
        .climate
        .temperature
        .downscale_month_c(6, run.climate_elev_m())?;
    let jul_title = format!(
        "3. JULY SURFACE TEMP ({}X{} DOWNSCALED)",
        run.edit.width(),
        run.edit.height()
    );
    let (ox, oy) = open_panel(img, 2, 0, &jul_title);
    render_scalar_on_land_map(
        img,
        (ox, oy),
        &temp_jul_edit,
        &run.edit,
        temperature_color,
        0.85,
    );
    draw_temperature_colorbar(img, ox, oy + MAP_H + 6, MAP_W);

    draw_precip_panel(img, run, 0, 1, 4);

    let koppen_title = format!(
        "5. MODELED KOPPEN-GEIGER ({}X{})",
        run.edit.width(),
        run.edit.height()
    );
    let (ox, oy) = open_panel(img, 1, 1, &koppen_title);
    render_categorical_map(img, ox, oy, &run.edit_classes.koppen, koppen_color);
    draw_caption(
        img,
        ox,
        oy,
        &format!(
            "{}/30 KOPPEN-GEIGER LAND CLASSES (PEEL/BECK RULES ON DOWNSCALED T & P)",
            report.koppen_class_count
        ),
    );

    draw_biome_panel(img, run, report, 2, 1, 6);
    Ok(())
}

/// Renders a 2x3 multi-panel Stage 1.5 visual atlas and saves it to `out_path`.
pub(crate) fn render_world_atlas(
    run: &WorldRun,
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
        "LAND: {:.1}% | TEMP: {:.1}C | PRECIP: {:.0} MM/YR | BIOMES: {}/14",
        report.land_fraction * 100.0,
        report.temp_mean_c,
        report.global_mean_precip_mm_yr,
        report.biome_class_count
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
        run.edit.width(),
        run.edit.height()
    );
    let (ox, oy) = open_panel(&mut img, 0, 0, &edit_title);
    render_elevation_map(&mut img, ox, oy, &run.edit);
    draw_elevation_colorbar(&mut img, ox, oy + MAP_H + 6, MAP_W);

    // Panel (1, 0): Annual Mean SST + Surface Ocean Currents
    let annual_sst = run.climate.ocean.annual_mean_sst_c();
    let (ox, oy) = open_panel(&mut img, 1, 0, "2. ANNUAL MEAN SST + OCEAN CURRENTS");
    render_sst_map(&mut img, ox, oy, &annual_sst, &run.climate.ocean_mask);
    draw_vector_field(
        &mut img,
        (ox, oy),
        (
            &run.climate.ocean.current_u_mps,
            &run.climate.ocean.current_v_mps,
        ),
        Some(&run.climate.ocean_mask),
        (0.015, 0.35),
        VECTOR_COLOR,
    );
    if let Some(refs) = earth_refs {
        draw_sst_contrast_points(&mut img, ox, oy, refs.sst_contrasts);
    }
    draw_sst_colorbar(&mut img, ox, oy + MAP_H + 6, MAP_W);

    if let Some(refs) = earth_refs {
        draw_earth_atlas_panels(&mut img, run, report, refs);
    } else {
        draw_fantasy_atlas_panels(&mut img, run, report)?;
    }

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

fn draw_erosion_overview_panel(img: &mut RgbaImage, col: u32, title: &str, run: &WorldRun) {
    let (elev, hydro) = (&run.edit, &run.hydro);
    let (ox, oy) = open_panel(img, col, 0, title);
    render_elevation_map(img, ox, oy, elev);
    draw_river_network(img, ox, oy, run);
    draw_caption(
        img,
        ox,
        oy,
        &format!(
            "LAKES: {} FRESH / {} ENDORHEIC | MAX Q: {:.0} M3/S",
            hydro.stats.freshwater_lake_count,
            hydro.stats.endorheic_lake_count,
            hydro.stats.max_discharge_m3ps
        ),
    );
}

fn draw_erosion_delta_panel(img: &mut RgbaImage, before_elev: &Grid<f32>, after_elev: &Grid<f32>) {
    let (ox, oy) = open_panel(img, 0, 1, "3. ELEVATION DELTA (RED = CUT, BLUE = DEPOSIT)");
    let (gw, gh) = (before_elev.width(), before_elev.height());
    let mut max_abs_delta = 1.0_f32;
    for (&b, &a) in before_elev.as_slice().iter().zip(after_elev.as_slice()) {
        max_abs_delta = max_abs_delta.max((a - b).abs());
    }
    let scale = max_abs_delta.clamp(50.0, 1_200.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "channel values are clamped in 0..=255"
    )]
    let chan = |v: f32| v.clamp(0.0, 255.0) as u8;
    render_map(img, ox, oy, (gw, gh), |px, py, sx, sy| {
        let b = *before_elev.get(sx, sy);
        let a = *after_elev.get(sx, sy);
        let pixel = if b < 0.0 && a < 0.0 {
            Rgba([22, 30, 44, 255])
        } else {
            let d = ((a - b) / scale).clamp(-1.0, 1.0);
            if d < 0.0 {
                let t = (-d).powf(0.65);
                Rgba([
                    chan(40.0 + 215.0 * t),
                    chan(46.0 + 30.0 * (1.0 - t)),
                    chan(54.0 * (1.0 - t)),
                    255,
                ])
            } else {
                let t = d.powf(0.65);
                Rgba([
                    chan(40.0 * (1.0 - t)),
                    chan(46.0 + 145.0 * t),
                    chan(54.0 + 201.0 * t),
                    255,
                ])
            }
        };
        overlay_coast_graticule(
            pixel,
            is_edge(after_elev, sx, sy, |e| e >= 0.0),
            0.70,
            (px, py),
            (0.20, 0.10),
        )
    });
    draw_caption(
        img,
        ox,
        oy,
        &format!("PEAK ABS DELTA: {max_abs_delta:.0} M (COLOR SCALE +/-{scale:.0} M)"),
    );
}

fn draw_erosion_zoom_panel(img: &mut RgbaImage, before_elev: &Grid<f32>, after_elev: &Grid<f32>) {
    let (ox, oy) = open_panel(
        img,
        1,
        1,
        "4. NATIVE 1:1 ZOOM (LEFT = BEFORE | RIGHT = AFTER)",
    );
    let (gw, gh) = (before_elev.width(), before_elev.height());
    // Locate the peak cell on `before_elev` so the zoom always frames an interesting mountain range.
    let mut peak_x = gw / 2;
    let mut peak_y = gh / 2;
    let mut peak_h = f32::NEG_INFINITY;
    for sy in (gh / 8)..(gh - gh / 8) {
        for sx in 0..gw {
            let v = *before_elev.get(sx, sy);
            if v > peak_h {
                peak_h = v;
                peak_x = sx;
                peak_y = sy;
            }
        }
    }
    let half_w = (MAP_W / 2) as usize;
    let crop_h = (MAP_H as usize).min(gh);
    let y0 = peak_y
        .saturating_sub(crop_h / 2)
        .min(gh.saturating_sub(crop_h));
    let x0 = (peak_x + gw - (half_w / 2) % gw) % gw;

    let dx_rows_m: Vec<f64> = (0..gh).map(|y| before_elev.dx_m(y).max(1_000.0)).collect();
    let dy_m = before_elev.dy_m().max(1_000.0);

    let shade_cell = |grid: &Grid<f32>, sx: usize, sy: usize| -> Rgba<u8> {
        let elev = *grid.get(sx, sy);
        if elev < 0.0 {
            return opaque(elevation_color(elev));
        }
        let (gx, gy) = central_gradient(grid, sx, sy, dx_rows_m[sy], dy_m);
        let nx = -gx * 52.0;
        let ny = -gy * 52.0;
        let nz = 1.0;
        let inv_len = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt();
        let dot = (nx * (-0.55) + ny * (-0.55) + nz * 0.63) * inv_len;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "hillshade factor is in 0.48..1.44"
        )]
        let s = (0.48 + 0.96 * dot.max(0.0)) as f32;
        let mut p = apply_shade(elevation_color(elev), s);
        if is_edge(grid, sx, sy, |e| e >= 0.0) {
            p = blend(p, COAST_COLOR, 0.72);
        }
        p
    };

    for py in 0..MAP_H {
        let sy = (y0 + ((py as usize) * crop_h) / (MAP_H as usize)).min(gh - 1);
        for px in 0..MAP_W {
            let local_x = (px as usize) % half_w;
            let sx = (x0 + local_x) % gw;
            let pixel = if (px as usize) < half_w {
                shade_cell(before_elev, sx, sy)
            } else {
                shade_cell(after_elev, sx, sy)
            };
            img.put_pixel(ox + px, oy + py, pixel);
        }
    }
    for py in 0..MAP_H {
        img.put_pixel(ox + MAP_W / 2, oy + py, Rgba([255, 224, 120, 255]));
    }
    stroke_rect(img, ox, oy, MAP_W, MAP_H, BORDER_COLOR);
    draw_caption(
        img,
        ox,
        oy,
        &format!(
            "CENTERED ON PEAK ({peak_h:.0} M) AT ({peak_x}, {peak_y}) | NATIVE {gw}X{gh} CELLS"
        ),
    );
}

/// Renders a 2x2 visual before/after comparison plate for hydraulic & thermal erosion:
/// 1. Before elevation + Stage 5 rivers
/// 2. After erosion + re-simulated Stage 5 rivers
/// 3. Elevation delta heatmap (red = incised valleys, blue = deposited fans / uplift)
/// 4. 1:1 native-resolution zoomed mountain crop (left = before, right = after)
pub(crate) fn render_erosion_comparison_png(
    title: &str,
    subtitle: &str,
    before: &WorldRun,
    after: &WorldRun,
    out_path: &Path,
) -> Result<()> {
    let canvas_w = MARGIN * 2 + PANEL_W * 2 + GUTTER;
    let canvas_h = MARGIN * 2 + HEADER_H + PANEL_H * 2 + GUTTER;
    let mut img = RgbaImage::from_pixel(canvas_w, canvas_h, BG_COLOR);

    draw_text(&mut img, MARGIN, MARGIN, title, 2, TEXT_PRIMARY);
    draw_text(&mut img, MARGIN, MARGIN + 24, subtitle, 1, TEXT_MUTED);

    draw_erosion_overview_panel(
        &mut img,
        0,
        "1. BEFORE EROSION (HILLSHADE + RIVERS)",
        before,
    );
    draw_erosion_overview_panel(&mut img, 1, "2. AFTER EROSION (HILLSHADE + RIVERS)", after);
    draw_erosion_delta_panel(&mut img, &before.edit, &after.edit);
    draw_erosion_zoom_panel(&mut img, &before.edit, &after.edit);

    img.save(out_path)
        .with_context(|| format!("failed to write erosion comparison {}", out_path.display()))?;
    Ok(())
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

/// Whether `(sx, sy)` sits on a class boundary of `is_inside` against its east or south neighbour.
fn is_edge<T: Copy>(grid: &Grid<T>, sx: usize, sy: usize, is_inside: impl Fn(T) -> bool) -> bool {
    let c = is_inside(*grid.get(sx, sy));
    let (east, south) = east_south(grid, sx, sy);
    c != is_inside(east) || c != is_inside(south)
}

/// Darkens coastline pixels by `coast_alpha` and blends the 30° graticule on top, using
/// `grat_alpha.0` on the equator / prime meridian and `grat_alpha.1` elsewhere.
fn overlay_coast_graticule(
    mut pixel: Rgba<u8>,
    is_coast: bool,
    coast_alpha: f32,
    (px, py): (u32, u32),
    (major_alpha, minor_alpha): (f32, f32),
) -> Rgba<u8> {
    if is_coast {
        pixel = blend(pixel, COAST_COLOR, coast_alpha);
    }
    if is_graticule_pixel(px, py) {
        let alpha = if py == MAP_H / 2 || px == MAP_W / 2 {
            major_alpha
        } else {
            minor_alpha
        };
        pixel = blend(pixel, GRATICULE_COLOR, alpha);
    }
    pixel
}

fn render_elevation_map(img: &mut RgbaImage, ox: u32, oy: u32, grid: &Grid<f32>) {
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

            let (base_rgb, shade) = if is_land {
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
            } else {
                (elevation_color(elev), 1.0)
            };

            // Crisp coastline contour on sign transition + subtle 30-degree graticule.
            overlay_coast_graticule(
                apply_shade(base_rgb, shade),
                is_edge(grid, sx, sy, |e| e >= 0.0),
                0.72,
                (px, py),
                (0.32, 0.16),
            )
        },
    );
}

fn render_sst_map(img: &mut RgbaImage, ox: u32, oy: u32, sst_c: &Grid<f32>, ocean_mask: &Grid<u8>) {
    render_map(
        img,
        ox,
        oy,
        (sst_c.width(), sst_c.height()),
        |px, py, sx, sy| {
            let is_ocean = *ocean_mask.get(sx, sy) != 0;
            let pixel = if is_ocean {
                opaque(sst_color(*sst_c.get(sx, sy)))
            } else {
                LAND_MASK_COLOR
            };
            overlay_coast_graticule(
                pixel,
                is_edge(ocean_mask, sx, sy, |m| m != 0),
                0.78,
                (px, py),
                (0.26, 0.14),
            )
        },
    );
}

/// Renders a continuous edit-grid field through `color_fn` with the `edit_elev` coastline.
fn render_scalar_on_land_map(
    img: &mut RgbaImage,
    (ox, oy): (u32, u32),
    field: &Grid<f32>,
    edit_elev: &Grid<f32>,
    color_fn: impl Fn(f32) -> [u8; 3],
    coast_alpha: f32,
) {
    render_map(
        img,
        ox,
        oy,
        (field.width(), field.height()),
        |px, py, sx, sy| {
            overlay_coast_graticule(
                opaque(color_fn(*field.get(sx, sy))),
                is_edge(edit_elev, sx, sy, |e| e >= 0.0),
                coast_alpha,
                (px, py),
                (0.16, 0.16),
            )
        },
    );
}

fn draw_vector_field(
    img: &mut RgbaImage,
    (ox, oy): (u32, u32),
    (u_mps, v_mps): (&Grid<f32>, &Grid<f32>),
    ocean_mask: Option<&Grid<u8>>,
    (min_speed, ref_speed): (f64, f64),
    color: Rgba<u8>,
) {
    const COLS: u32 = 28;
    const ROWS: u32 = 14;
    let gw = u_mps.width();
    let gh = u_mps.height();

    for r in 0..ROWS {
        let py = ((r * 2 + 1) * MAP_H) / (ROWS * 2);
        let sy = ((py as usize) * gh) / (MAP_H as usize);
        for c in 0..COLS {
            let px = ((c * 2 + 1) * MAP_W) / (COLS * 2);
            let sx = ((px as usize) * gw) / (MAP_W as usize);
            if let Some(mask) = ocean_mask
                && *mask.get(sx, sy) == 0
            {
                continue;
            }
            let u = f64::from(*u_mps.get(sx, sy));
            let v = f64::from(*v_mps.get(sx, sy));
            let speed = u.hypot(v);
            if speed < min_speed {
                continue;
            }

            // Screen y increases southward, while `+v` points northward (`-y`).
            let len = (4.5 + 9.5 * (speed / ref_speed).min(1.0)).min(14.0);
            let dx = (u / speed) * len;
            let dy = (-v / speed) * len;

            #[expect(
                clippy::cast_possible_truncation,
                reason = "arrow endpoints fit within panel pixel coordinates"
            )]
            let (x0, y0, x1, y1) = (
                (f64::from(px) - 0.35 * dx).round() as i32,
                (f64::from(py) - 0.35 * dy).round() as i32,
                (f64::from(px) + 0.65 * dx).round() as i32,
                (f64::from(py) + 0.65 * dy).round() as i32,
            );
            draw_panel_line(img, (ox, oy), (x0, y0), (x1, y1), color, 0.88);

            // Arrowhead wings at ±145° from forward direction
            let ux = u / speed;
            let uy = -v / speed;
            let head = 3.2_f64;
            let cos_a = -0.82_f64;
            let sin_a = 0.57_f64;
            for sign in [-1.0_f64, 1.0] {
                let wx = ux * cos_a - sign * uy * sin_a;
                let wy = sign * ux * sin_a + uy * cos_a;
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "arrowhead offsets are small pixel deltas"
                )]
                let (hx, hy) = (
                    (f64::from(x1) + wx * head).round() as i32,
                    (f64::from(y1) + wy * head).round() as i32,
                );
                draw_panel_line(img, (ox, oy), (x1, y1), (hx, hy), color, 0.88);
            }
        }
    }
}

fn draw_panel_line(
    img: &mut RgbaImage,
    (ox, oy): (u32, u32),
    (x0, y0): (i32, i32),
    (x1, y1): (i32, i32),
    color: Rgba<u8>,
    alpha: f32,
) {
    let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
    for step in 0..=steps {
        let t = f64::from(step) / f64::from(steps);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "interpolated pixel coordinates are bounded by panel dimensions"
        )]
        let px = (f64::from(x0) + f64::from(x1 - x0) * t).round() as i32;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "interpolated pixel coordinates are bounded by panel dimensions"
        )]
        let py = (f64::from(y0) + f64::from(y1 - y0) * t).round() as i32;
        if px >= 0 && py >= 0 {
            #[expect(clippy::cast_sign_loss, reason = "checked non-negative above")]
            let (ux, uy) = (px as u32, py as u32);
            if ux < MAP_W && uy < MAP_H {
                let dst = *img.get_pixel(ox + ux, oy + uy);
                img.put_pixel(ox + ux, oy + uy, blend(dst, color, alpha));
            }
        }
    }
}

fn draw_sst_contrast_points(img: &mut RgbaImage, ox: u32, oy: u32, contrasts: &[OceanSstContrast]) {
    for pair in contrasts {
        for pt in [&pair.point_a, &pair.point_b] {
            draw_lat_lon_dot(img, ox, oy, pt.lat, pt.lon, SST_PAIR_DOT, SST_PAIR_RING);
        }
    }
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
            overlay_coast_graticule(
                opaque(palette_fn(*grid.get(sx, sy))),
                is_edge(grid, sx, sy, |id| id == 0),
                0.65,
                (px, py),
                (0.18, 0.18),
            )
        },
    );
}

fn render_shaded_biome_with_lakes(
    img: &mut RgbaImage,
    ox: u32,
    oy: u32,
    biome_grid: &Grid<u8>,
    lake_mask: &Grid<u8>,
    elev: &Grid<f32>,
) {
    let dy_m = elev.dy_m();
    render_map(
        img,
        ox,
        oy,
        (biome_grid.width(), biome_grid.height()),
        |px, py, sx, sy| {
            let id = *biome_grid.get(sx, sy);
            let lake = *lake_mask.get(sx, sy);
            let pixel = if id == 0 {
                opaque(biome_color(0))
            } else if lake == LakeKind::Freshwater.id() {
                opaque(FRESHWATER_LAKE_COLOR)
            } else if lake == LakeKind::Endorheic.id() {
                opaque(ENDORHEIC_LAKE_COLOR)
            } else {
                let rgb = biome_color(id);
                let dx_m = elev.dx_m(sy).max(1.0);
                let (dz_dx, dz_dy) = central_gradient(elev, sx, sy, dx_m, dy_m);
                let shade = 1.0 + ((-dz_dx * 0.7 - dz_dy * 0.7) * 28.0).clamp(-0.24, 0.24);
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "hillshade factor fits in f32"
                )]
                let shade_f32 = shade as f32;
                apply_shade(rgb, shade_f32)
            };
            overlay_coast_graticule(
                pixel,
                is_edge(biome_grid, sx, sy, |id| id == 0),
                0.65,
                (px, py),
                (0.16, 0.16),
            )
        },
    );
}

/// Overlays D8 rivers scaled smoothly by `log10(discharge_m3ps)` onto a panel, except on land that
/// stays frozen all year.
fn draw_river_network(img: &mut RgbaImage, ox: u32, oy: u32, run: &WorldRun) {
    // Fixed overview threshold matched to WebGL zoom=1 legibility (~1,100–1,500 m³/s) so 512×256
    // diagnostic panels keep major continental rivers visible.
    const MIN_DRAW_Q_M3PS: f32 = 1_200.0;
    let hydrology = &run.hydro;
    let w = hydrology.discharge_m3ps.width();
    let h = hydrology.discharge_m3ps.height();
    let q_s = hydrology.discharge_m3ps.as_slice();
    let dir_s = hydrology.flow_dir.as_slice();
    let lake_s = hydrology.lake_mask.as_slice();
    let koppen_s = run.edit_classes.koppen.as_slice();

    let sx_scale = f64::from(MAP_W) / w as f64;
    let sy_scale = f64::from(MAP_H) / h as f64;

    for y in 0..h {
        let row_off = y * w;
        for x in 0..w {
            let idx = row_off + x;
            let q = q_s[idx];
            let frozen = KoppenClass::is_frozen_all_year(koppen_s[idx]);
            if q < MIN_DRAW_Q_M3PS || lake_s[idx] != 0 || frozen {
                continue;
            }
            let dir = dir_s[idx];
            if dir >= 8 {
                continue;
            }
            let (dx, dy) = D8_OFFSETS[usize::from(dir)];
            let nx_raw = x.cast_signed() + dx;
            let ny_raw = y.cast_signed() + dy;
            if ny_raw < 0 || ny_raw >= h.cast_signed() {
                continue;
            }
            // Skip drawing a long horizontal streak across the antimeridian seam.
            if nx_raw < 0 || nx_raw >= w.cast_signed() {
                continue;
            }

            #[expect(
                clippy::cast_possible_truncation,
                reason = "panel pixel coordinates fit in i32"
            )]
            let (x0, y0, x1, y1) = (
                ((x as f64 + 0.5) * sx_scale).round() as i32,
                ((y as f64 + 0.5) * sy_scale).round() as i32,
                ((nx_raw as f64 + 0.5) * sx_scale).round() as i32,
                ((ny_raw as f64 + 0.5) * sy_scale).round() as i32,
            );

            // Smooth log-discharge alpha (0.35 for ~1,200 m³/s up to 0.95 for >= 100,000 m³/s)
            let log_t = ((q.log10() - 3.0) / 2.2).clamp(0.0, 1.0);
            let alpha = 0.35 + 0.60 * log_t;
            draw_panel_line(img, (ox, oy), (x0, y0), (x1, y1), RIVER_COLOR, alpha);
            // Major continental rivers (>= 25,000 m³/s) get a subtle 2-pixel emphasis.
            if q >= 25_000.0 {
                draw_panel_line(
                    img,
                    (ox, oy),
                    (x0 + 1, y0),
                    (x1 + 1, y1),
                    RIVER_COLOR,
                    alpha * 0.65,
                );
            }
        }
    }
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
        draw_lat_lon_dot(img, ox, oy, lm.lat, lm.lon, LANDMARK_DOT, LANDMARK_RING);
    }
}

fn draw_lat_lon_dot(
    img: &mut RgbaImage,
    ox: u32,
    oy: u32,
    lat: f64,
    lon: f64,
    dot_color: Rgba<u8>,
    ring_color: Rgba<u8>,
) {
    let fx = ((lon + 180.0).rem_euclid(360.0) / 360.0) * f64::from(MAP_W);
    let fy = ((90.0 - lat.clamp(-90.0, 90.0)) / 180.0) * f64::from(MAP_H);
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
                let col = if d2 <= 3 { dot_color } else { ring_color };
                img.put_pixel(ox + px, oy + py, col);
            }
        }
    }
}

/// Draws a horizontal colorbar of `width` px whose color at fraction `t in 0..=1` is
/// `color_at(t)`, with five evenly spaced labels (the middle one accented).
fn draw_colorbar(
    img: &mut RgbaImage,
    ox: u32,
    oy: u32,
    width: u32,
    color_at: impl Fn(f32) -> [u8; 3],
    labels: [&str; 5],
) {
    let bar_h = 10_u32;
    for px in 0..width {
        let t = px as f32 / (width.saturating_sub(1).max(1) as f32);
        let c = opaque(color_at(t));
        for py in 0..bar_h {
            img.put_pixel(ox + px, oy + py, c);
        }
    }
    stroke_rect(img, ox, oy, width, bar_h, BORDER_COLOR);

    let ly = oy + bar_h + 4;
    draw_text(img, ox, ly, labels[0], 1, TEXT_MUTED);
    draw_text_centered(img, ox + width / 4, ly, labels[1], 1, TEXT_MUTED);
    draw_text_centered(img, ox + width / 2, ly, labels[2], 1, TEXT_ACCENT);
    draw_text_centered(img, ox + (width * 3) / 4, ly, labels[3], 1, TEXT_MUTED);
    draw_text_right(img, ox + width, ly, labels[4], 1, TEXT_MUTED);
}

fn draw_sst_colorbar(img: &mut RgbaImage, ox: u32, oy: u32, width: u32) {
    draw_colorbar(
        img,
        ox,
        oy,
        width,
        |t| sst_color(SST_MIN_C + t * (SST_MAX_C - SST_MIN_C)),
        ["-2C (ICE)", "6C", "15C", "24C", "32C"],
    );
}

fn draw_temperature_colorbar(img: &mut RgbaImage, ox: u32, oy: u32, width: u32) {
    draw_colorbar(
        img,
        ox,
        oy,
        width,
        |t| temperature_color(TEMP_MIN_C + t * (TEMP_MAX_C - TEMP_MIN_C)),
        ["-45C", "-23C", "0C", "+21C", "+42C"],
    );
}

fn draw_precip_annual_colorbar(img: &mut RgbaImage, ox: u32, oy: u32, width: u32) {
    draw_colorbar(
        img,
        ox,
        oy,
        width,
        |t| precip_annual_color(t * PRECIP_ANNUAL_MAX_MM),
        ["0 (ARID)", "900", "1800 MM/YR", "2700", "3600+"],
    );
}

fn draw_elevation_colorbar(img: &mut RgbaImage, ox: u32, oy: u32, width: u32) {
    let labels = [
        elev_label(ELEV_MIN_M),
        elev_label(ELEV_MIN_M / 2.0),
        "0M".to_string(),
        elev_label(ELEV_MAX_M / 2.0),
        elev_label(ELEV_MAX_M),
    ];
    draw_colorbar(
        img,
        ox,
        oy,
        width,
        |t| elevation_color(ELEV_MIN_M + t * (ELEV_MAX_M - ELEV_MIN_M)),
        labels.each_ref().map(String::as_str),
    );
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

fn save(img: &RgbaImage, out: &Path) -> Result<()> {
    img.save(out)
        .with_context(|| format!("failed to write {}", out.display()))
}
