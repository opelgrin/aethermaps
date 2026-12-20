//! High-resolution visual PNG renderer (`ExportFormat::PngRender`) with parallel row shading,
//! cartographic overlays (hillshade, coastlines, lakes, rivers), and legend bar.

use image::{Rgb, RgbImage};
use rayon::prelude::*;

use crate::climate::MONTHS_PER_YEAR;
use crate::error::EngineError;
use crate::grid::Grid;
use crate::palette::{
    biome_color, blend_rgb, discharge_color, elevation_color, koppen_color, ocean_tint,
    precip_annual_color, precip_monthly_color, runoff_color, scale_rgb, soil_moisture_color,
    sst_color, temperature_color, zone_color,
};
use crate::world_state::LayerId;

use super::sink::{OutputSink, encode_rgb_png};
use super::{ExportRequest, ExportSource, MONTH_SLUGS, resolve_crop, resolve_render_layer};

pub(super) fn write_monthly_png_sequence(
    src: &ExportSource<'_>,
    req: &ExportRequest,
    sink: &mut OutputSink,
) -> Result<(), EngineError> {
    if src.climate.is_none() {
        return Err(EngineError::SimulationRequired);
    }
    let layer = resolve_render_layer(src, req);
    for (m, slug) in MONTH_SLUGS.iter().enumerate() {
        let png = render_single_png(src, req, Some(m))?;
        sink.write_entry(&format!("{}_{slug}.png", layer.as_str()), &png, true)?;
    }
    Ok(())
}

pub(super) fn render_single_png(
    src: &ExportSource<'_>,
    req: &ExportRequest,
    month: Option<usize>,
) -> Result<Vec<u8>, EngineError> {
    if let Some(m) = month
        && m >= MONTHS_PER_YEAR
    {
        return Err(EngineError::InvalidParameter {
            name: "month",
            value: m as f32,
            min: 0.0,
            max: 11.0,
        });
    }

    let layer = resolve_render_layer(src, req);
    if matches!(
        layer,
        LayerId::Pressure
            | LayerId::WindU
            | LayerId::WindV
            | LayerId::OceanCurrentU
            | LayerId::OceanCurrentV
            | LayerId::LakeMask
    ) {
        return Err(EngineError::ExportFailed {
            detail: format!(
                "layer `{}` is not supported for visual PNG render; choose a thematic raster or export a Game Data Bundle",
                layer.as_str()
            ),
        });
    }

    let elev = src.effective_edit;
    let (ew, eh) = (elev.width(), elev.height());
    let (_, crop) = resolve_crop(req, ew, eh)?;

    let temp_grid = if layer == LayerId::Temperature {
        let climate = src.climate.ok_or(EngineError::SimulationRequired)?;
        Some(if let Some(m) = month {
            climate.temperature.downscale_month_c(m, elev)?
        } else {
            climate.temperature.downscale_annual_mean_c(elev)?
        })
    } else {
        None
    };

    let precip_grid = if layer == LayerId::Precipitation {
        match month {
            Some(m) => {
                let climate = src.climate.ok_or(EngineError::SimulationRequired)?;
                Some(climate.moisture.downscale_precip_month_mm(m, elev)?)
            }
            None => None,
        }
    } else {
        None
    };

    let sst_grid = if layer == LayerId::Sst {
        let climate = src.climate.ok_or(EngineError::SimulationRequired)?;
        Some(match month {
            Some(m) => climate.ocean.sst_monthly_c[m].clone(),
            None => climate.ocean.annual_mean_sst_c(),
        })
    } else {
        None
    };

    if !matches!(layer, LayerId::Elevation | LayerId::Sst) && src.edit_products.is_none() {
        return Err(EngineError::SimulationRequired);
    }

    let legend_h = if req.overlays.include_legend { 24 } else { 0 };
    let total_h = crop.height + legend_h;
    let row_bytes = crop.width * 3;
    let mut raw = vec![0_u8; total_h * row_bytes];

    let products = src.edit_products;
    let max_discharge = products
        .map_or(1.0_f32, |p| p.hydrology.stats.max_discharge_m3ps)
        .max(1.0);
    let min_q_ln = 600.0_f32.ln();
    let q_ln_span = (max_discharge.ln() - min_q_ln + 1e-4).max(1e-4);
    let overlays = req.overlays;

    raw[..crop.height * row_bytes]
        .par_chunks_exact_mut(row_bytes)
        .enumerate()
        .for_each(|(dy, row_buf)| {
            let y = crop.y0 + dy;
            let lat_deg = elev.lat_deg(y);
            for dx in 0..crop.width {
                let x = (crop.x0 + dx) % ew;
                let e = *elev.get(x, y);
                let is_land = e >= 0.0;

                let mut rgb = match layer {
                    LayerId::Elevation => elevation_color(e),
                    LayerId::Biome => {
                        let id = products.map_or(0, |p| *p.classification.biome.get(x, y));
                        if id == 0 {
                            ocean_tint(e)
                        } else {
                            biome_color(id)
                        }
                    }
                    LayerId::Koppen => {
                        let id = products.map_or(0, |p| *p.classification.koppen.get(x, y));
                        if id == 0 {
                            ocean_tint(e)
                        } else {
                            koppen_color(id)
                        }
                    }
                    LayerId::Zone => {
                        let id = products.map_or(0, |p| *p.classification.zone.get(x, y));
                        if id == 0 {
                            ocean_tint(e)
                        } else {
                            zone_color(id)
                        }
                    }
                    LayerId::Temperature => {
                        let t = temp_grid.as_ref().map_or(0.0, |g| *g.get(x, y));
                        temperature_color(t)
                    }
                    LayerId::Precipitation => {
                        if let Some(pg) = precip_grid.as_ref() {
                            precip_monthly_color(*pg.get(x, y))
                        } else {
                            let p =
                                products.map_or(0.0, |pr| *pr.hydrology.annual_precip_mm.get(x, y));
                            precip_annual_color(p)
                        }
                    }
                    LayerId::SoilMoisture => {
                        if is_land {
                            let sm =
                                products.map_or(0.0, |p| *p.hydrology.mean_soil_moisture.get(x, y));
                            soil_moisture_color(sm)
                        } else {
                            ocean_tint(e)
                        }
                    }
                    LayerId::Runoff => {
                        if is_land {
                            let r =
                                products.map_or(0.0, |p| *p.hydrology.annual_runoff_mm.get(x, y));
                            runoff_color(r)
                        } else {
                            ocean_tint(e)
                        }
                    }
                    LayerId::Discharge => {
                        if is_land {
                            let q = products.map_or(0.0, |p| *p.hydrology.discharge_m3ps.get(x, y));
                            discharge_color(q)
                        } else {
                            ocean_tint(e)
                        }
                    }
                    LayerId::Sst => {
                        if is_land {
                            [52, 58, 66]
                        } else {
                            let lon_deg = elev.lon_deg(x);
                            let sst = sst_grid
                                .as_ref()
                                .map_or(15.0, |g| g.sample_bilinear(lat_deg, lon_deg));
                            sst_color(sst)
                        }
                    }
                    LayerId::Pressure
                    | LayerId::WindU
                    | LayerId::WindV
                    | LayerId::OceanCurrentU
                    | LayerId::OceanCurrentV
                    | LayerId::LakeMask => unreachable!("rejected before render loop"),
                };

                if overlays.hillshade && is_land {
                    let shade = compute_hillshade(elev, x, y);
                    rgb = scale_rgb(rgb, shade);
                }

                if overlays.lakes
                    && let Some(p) = products
                {
                    match *p.hydrology.lake_mask.get(x, y) {
                        1 => rgb = [42, 138, 212],
                        2 => rgb = [54, 174, 178],
                        _ => {}
                    }
                }

                if overlays.rivers
                    && is_land
                    && let Some(p) = products
                {
                    let q = *p.hydrology.discharge_m3ps.get(x, y);
                    if q >= 600.0 {
                        let frac = ((q.ln() - min_q_ln) / q_ln_span).clamp(0.25, 1.0);
                        rgb = blend_rgb(rgb, [56, 189, 248], 0.45 + 0.5 * frac);
                    }
                }

                if overlays.coastlines && is_land && touches_ocean(elev, x, y) {
                    rgb = blend_rgb(rgb, [14, 22, 34], 0.65);
                }

                let off = dx * 3;
                row_buf[off] = rgb[0];
                row_buf[off + 1] = rgb[1];
                row_buf[off + 2] = rgb[2];
            }
        });

    #[expect(
        clippy::cast_possible_truncation,
        reason = "rendered image dimensions fit in u32"
    )]
    let mut img = RgbImage::from_raw(crop.width as u32, total_h as u32, raw).ok_or_else(|| {
        EngineError::ExportFailed {
            detail: "failed to construct rendered RGB image buffer".to_string(),
        }
    })?;

    if legend_h > 0 {
        draw_legend_strip(&mut img, crop.width, crop.height, legend_h, layer, month);
    }

    encode_rgb_png(&img)
}

fn draw_legend_strip(
    img: &mut RgbImage,
    width: usize,
    y_start: usize,
    legend_h: usize,
    layer: LayerId,
    month: Option<usize>,
) {
    for dy in 0..legend_h {
        let y = y_start + dy;
        for x in 0..width {
            let bg = if dy == 0 { [51, 65, 85] } else { [15, 23, 42] };
            #[expect(clippy::cast_possible_truncation, reason = "pixel coords fit in u32")]
            img.put_pixel(x as u32, y as u32, Rgb(bg));
        }
    }

    let bar_x0 = width / 5;
    let bar_w = (width * 3 / 5).max(16).min(width.saturating_sub(bar_x0));
    let bar_y0 = y_start + 7;
    let bar_y1 = (y_start + legend_h).saturating_sub(7);

    for dx in 0..bar_w {
        let t = dx as f32 / (bar_w.saturating_sub(1).max(1)) as f32;
        let rgb = match layer {
            LayerId::Biome => {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "clamped biome class index in 1..=14"
                )]
                let id = (1.0 + t * 13.0).round().clamp(1.0, 14.0) as u8;
                biome_color(id)
            }
            LayerId::Koppen => {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "clamped koppen class index in 1..=30"
                )]
                let id = (1.0 + t * 29.0).round().clamp(1.0, 30.0) as u8;
                koppen_color(id)
            }
            LayerId::Zone => {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "clamped zone class index in 1..=14"
                )]
                let id = (1.0 + t * 13.0).round().clamp(1.0, 14.0) as u8;
                zone_color(id)
            }
            LayerId::Temperature => temperature_color(-45.0 + t * 87.0),
            LayerId::Precipitation => {
                if month.is_some() {
                    precip_monthly_color(t * 300.0)
                } else {
                    precip_annual_color(t * 3600.0)
                }
            }
            LayerId::SoilMoisture => soil_moisture_color(t),
            LayerId::Runoff => runoff_color(t * 2400.0),
            LayerId::Discharge => discharge_color(10.0_f32.powf(t * 5.2)),
            LayerId::Sst => sst_color(-2.0 + t * 34.0),
            _ => elevation_color(-6000.0 + t * 12500.0),
        };
        for y in bar_y0..bar_y1 {
            #[expect(clippy::cast_possible_truncation, reason = "pixel coords fit in u32")]
            img.put_pixel((bar_x0 + dx) as u32, y as u32, Rgb(rgb));
        }
    }
}

fn compute_hillshade(elev: &Grid<f32>, x: usize, y: usize) -> f32 {
    let (w, h) = (elev.width(), elev.height());
    let xm = (x + w - 1) % w;
    let xp = (x + 1) % w;
    let ym = y.saturating_sub(1);
    let yp = (y + 1).min(h - 1);

    let dz_dx = (*elev.get(xp, y) - *elev.get(xm, y)) / 1200.0;
    let dz_dy = (*elev.get(x, yp) - *elev.get(x, ym)) / 1200.0;

    let nx = -dz_dx;
    let ny = -dz_dy;
    let nz = 1.0_f32;
    let inv_len = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt();

    let dot = (nx * -0.52 + ny * -0.52 + nz * 0.678) * inv_len;
    (0.68 + 0.42 * dot.clamp(0.0, 1.0)).clamp(0.62, 1.12)
}

fn touches_ocean(elev: &Grid<f32>, x: usize, y: usize) -> bool {
    let (w, h) = (elev.width(), elev.height());
    let xm = (x + w - 1) % w;
    let xp = (x + 1) % w;
    let ym = y.saturating_sub(1);
    let yp = (y + 1).min(h - 1);
    *elev.get(xm, y) < 0.0
        || *elev.get(xp, y) < 0.0
        || *elev.get(x, ym) < 0.0
        || *elev.get(x, yp) < 0.0
}
