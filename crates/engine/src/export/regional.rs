//! Regional-map exports (`PngRender`, `Heightmap16Bit`, `CategoricalMasks`, `GameDataBundle`).
//!
//! Reuses the shared sinks, raster encoders, legend strip, and lookup tables from world exports
//! while describing the region's flat equal-area projection, center, and cell size.

use std::borrow::Cow;
use std::path::Path;

use rayon::prelude::*;
use serde::Serialize;

use crate::classification::KoppenClass;
use crate::climate::{CLIMATE_ENGINE_25D_ID, CLIMATE_ENGINE_25D_VERSION, check_month};
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::palette::{
    CLOSED_LAKE_RGB, LAKE_RGB, MARSH_RGB, MASK_LAND_RGB, MASK_SEA_RGB, PAN_RGB, biome_color,
    blend_rgb, discharge_color, elevation_color, koppen_color, precip_annual_color,
    precip_monthly_color, scale_rgb, temperature_color,
};
use crate::regional::{Cover, Region, faintest_river_m3ps};
use crate::world_state::{LayerId, RegionMap};

use super::bundle::{
    BundleFileEntry, BundleLookupTables, BundleWriter, LookupEntry, build_lookup_tables,
};
use super::png_render::{class_rgb, finish_png};
use super::sink::{
    OutputSink, encode_f32_as_png16, encode_u8_as_png8, river_intensity, slice_min_max, to_json,
};
use super::{
    BundleEncoding, ExportBytesResult, ExportContent, ExportFormat, ExportMonthlyLayer,
    ExportOverlayConfig, ExportReport, ExportRequest, MONTH_NUMS, MONTH_SLUGS, sanitize_filename,
    write_download, write_to_bytes, write_to_path,
};

const PROJECTION_ID: &str = "lambert_azimuthal_equal_area";

/// Spatial metadata describing a flat regional map in exported JSON sidecars and manifests.
#[derive(Debug, Clone, Serialize)]
struct RegionSpatialMeta<'a> {
    region_id: &'a str,
    region_name: &'a str,
    projection: &'static str,
    center_lat_deg: f64,
    center_lon_deg: f64,
    width_km: f64,
    height_km: f64,
    cell_m: f64,
    width: usize,
    height: usize,
    coordinate_convention: RegionCoordinateConvention,
}

#[derive(Debug, Clone, Copy, Serialize)]
struct RegionCoordinateConvention {
    layout: &'static str,
    y_axis: &'static str,
    x_axis: &'static str,
    wrapping: &'static str,
    land_threshold: &'static str,
}

impl RegionCoordinateConvention {
    const fn planar() -> Self {
        Self {
            layout: "row_major (y * width + x)",
            y_axis: "y = 0 is North (top edge) -> y = height - 1 is South (bottom edge)",
            x_axis: "x = 0 is West (left edge) -> x = width - 1 is East (right edge)",
            wrapping: "none (flat equal-area map with open edges)",
            land_threshold: "cover != sea (elevation_m >= 0.0 on land)",
        }
    }
}

impl<'a> RegionSpatialMeta<'a> {
    fn from_map(map: &'a RegionMap) -> Self {
        let meta = map.meta();
        Self {
            region_id: &meta.id,
            region_name: &meta.spec.name,
            projection: PROJECTION_ID,
            center_lat_deg: meta.spec.frame.center_lat_deg,
            center_lon_deg: meta.spec.frame.center_lon_deg,
            width_km: meta.spec.frame.width_km,
            height_km: meta.spec.frame.height_km,
            cell_m: meta.cell_m,
            width: meta.width,
            height: meta.height,
            coordinate_convention: RegionCoordinateConvention::planar(),
        }
    }
}

#[derive(Debug, Serialize)]
struct RegionHeightmapSidecar<'a> {
    schema_version: u32,
    engine_id: &'static str,
    engine_version: &'static str,
    encoding: &'static str,
    #[serde(flatten)]
    spatial: RegionSpatialMeta<'a>,
    min_elevation_m: f32,
    max_elevation_m: f32,
}

#[derive(Debug, Serialize)]
struct RegionMasksManifest<'a> {
    schema_version: u32,
    engine_id: &'static str,
    engine_version: &'static str,
    #[serde(flatten)]
    spatial: RegionSpatialMeta<'a>,
    files: Vec<String>,
    lookup_tables: BundleLookupTables,
    cover_table: Vec<LookupEntry>,
}

#[derive(Debug, Serialize)]
struct RegionBundleManifest<'a> {
    schema_version: u32,
    engine_id: &'static str,
    engine_version: &'static str,
    #[serde(flatten)]
    spatial: RegionSpatialMeta<'a>,
    encoding: BundleEncoding,
    files: Vec<BundleFileEntry>,
    lookup_tables: BundleLookupTables,
    cover_table: Vec<LookupEntry>,
}

#[derive(Debug, Serialize)]
struct RegionRiversJson<'a> {
    schema_version: u32,
    #[serde(flatten)]
    spatial: RegionSpatialMeta<'a>,
    point_format: &'static str,
    rivers: Vec<&'a [[f32; 3]]>,
}

impl RegionMap {
    /// Exports this region to `req.destination_path` (file, folder, or `.zip` archive).
    pub fn export_file(&self, req: &ExportRequest) -> Result<ExportReport, EngineError> {
        write_to_path(self, req)
    }

    /// Exports this region into memory (single PNG or `.zip`).
    pub fn export_to_bytes(&self, req: &ExportRequest) -> Result<ExportBytesResult, EngineError> {
        write_to_bytes(self, req)
    }

    /// Streams this region's export download (single PNG or `.zip`) directly to `dest_path`.
    pub fn export_download_to_file(
        &self,
        req: &ExportRequest,
        dest_path: &Path,
    ) -> Result<(String, &'static str), EngineError> {
        write_download(self, req, dest_path)
    }
}

impl ExportContent for RegionMap {
    fn download_metadata(&self, req: &ExportRequest) -> (String, &'static str) {
        region_download_metadata(self, req)
    }

    fn sequence_layer(&self, req: &ExportRequest) -> Result<LayerId, EngineError> {
        resolve_region_layer(req)
    }

    fn render_png(
        &self,
        req: &ExportRequest,
        month: Option<usize>,
    ) -> Result<Vec<u8>, EngineError> {
        render_region_png(self.raw_region(), req, month)
    }

    fn heightmap_pair(&self, _req: &ExportRequest) -> Result<(Vec<u8>, Vec<u8>), EngineError> {
        encode_region_heightmap_pair(self)
    }

    fn write_masks(&self, _req: &ExportRequest, sink: &mut OutputSink) -> Result<(), EngineError> {
        write_region_masks(self, sink)
    }

    fn write_bundle(&self, req: &ExportRequest, sink: &mut OutputSink) -> Result<(), EngineError> {
        write_region_bundle(self, req, sink)
    }
}

fn resolve_region_layer(req: &ExportRequest) -> Result<LayerId, EngineError> {
    let layer = req.layer.unwrap_or(LayerId::Biome);
    if !RegionMap::LAYERS.contains(&layer) {
        return Err(EngineError::UnknownLayer {
            name: format!("{} of a region", layer.as_str()),
        });
    }
    Ok(layer)
}

fn region_download_metadata(map: &RegionMap, req: &ExportRequest) -> (String, &'static str) {
    let slug = sanitize_filename(&map.meta().spec.name);
    match req.format {
        ExportFormat::PngRender if !req.include_monthly_sequence => {
            let layer = req.layer.unwrap_or(LayerId::Biome);
            let month_part = req
                .month
                .and_then(|m| MONTH_SLUGS.get(m))
                .map_or_else(String::new, |s| format!("_{s}"));
            (
                format!("{slug}_{}{month_part}.png", layer.as_str()),
                "image/png",
            )
        }
        ExportFormat::PngRender => (format!("{slug}_monthly_pngs.zip"), "application/zip"),
        ExportFormat::Heightmap16Bit => (format!("{slug}_heightmap16.zip"), "application/zip"),
        ExportFormat::CategoricalMasks => (format!("{slug}_masks.zip"), "application/zip"),
        ExportFormat::GameDataBundle => (format!("{slug}_bundle.zip"), "application/zip"),
    }
}

fn cover_lookup_table() -> Vec<LookupEntry> {
    Cover::ALL
        .into_iter()
        .map(|c| {
            let rgb = match c {
                Cover::Land => MASK_LAND_RGB,
                Cover::Sea => MASK_SEA_RGB,
                Cover::Lake => LAKE_RGB,
                Cover::ClosedLake => CLOSED_LAKE_RGB,
                Cover::Pan => PAN_RGB,
                Cover::Marsh => MARSH_RGB,
            };
            LookupEntry {
                id: c.id(),
                code: c.as_str().to_string(),
                rgb,
            }
        })
        .collect()
}

fn encode_region_heightmap_pair(map: &RegionMap) -> Result<(Vec<u8>, Vec<u8>), EngineError> {
    let region = map.raw_region();
    let (w, h) = (region.elevation_m.width(), region.elevation_m.height());
    let data = region.elevation_m.as_slice();
    let (min_m, max_m) = slice_min_max(data);
    let png = encode_f32_as_png16(data, w, h, min_m, max_m)?;
    let sidecar = RegionHeightmapSidecar {
        schema_version: 1,
        engine_id: CLIMATE_ENGINE_25D_ID,
        engine_version: CLIMATE_ENGINE_25D_VERSION,
        encoding: "uint16_linear_meters",
        spatial: RegionSpatialMeta::from_map(map),
        min_elevation_m: min_m,
        max_elevation_m: max_m,
    };
    let json = to_json(&sidecar, "regional heightmap sidecar")?;
    Ok((png, json))
}

/// Whether a cell shows a river of at least `faintest_m3ps`. As for [`Region::rivers`], land that
/// stays frozen all year has none.
fn shows_river(region: &Region, x: usize, y: usize, faintest_m3ps: f32) -> bool {
    *region.discharge_m3ps.get(x, y) >= faintest_m3ps
        && region.cover_at(x, y).has_rivers()
        && !KoppenClass::is_frozen_all_year(*region.koppen.get(x, y))
}

fn region_river_mask(region: &Region) -> Vec<u8> {
    let threshold = to_f32(faintest_river_m3ps(region.cell_m));
    let min_ln = threshold.max(1e-3).ln();
    let w = region.discharge_m3ps.width();
    region
        .discharge_m3ps
        .as_slice()
        .par_iter()
        .enumerate()
        .map(|(i, &q)| {
            if shows_river(region, i % w, i / w, threshold) {
                river_intensity(q, min_ln)
            } else {
                0
            }
        })
        .collect()
}

fn write_region_masks(map: &RegionMap, sink: &mut OutputSink) -> Result<(), EngineError> {
    let region = map.raw_region();
    let (w, h) = (region.elevation_m.width(), region.elevation_m.height());
    let river_mask = region_river_mask(region);
    let masks: [(&str, &[u8]); 4] = [
        ("biome_mask.png", region.biome.as_slice()),
        ("koppen_mask.png", region.koppen.as_slice()),
        ("cover_mask.png", region.cover.as_slice()),
        ("river_network_mask.png", &river_mask),
    ];
    let mut files = Vec::with_capacity(masks.len() + 1);
    for (name, data) in masks {
        let png = encode_u8_as_png8(data, w, h)?;
        sink.write_entry(name, &png, true)?;
        files.push(name.to_string());
    }
    files.push("masks_manifest.json".to_string());
    let manifest = RegionMasksManifest {
        schema_version: 1,
        engine_id: CLIMATE_ENGINE_25D_ID,
        engine_version: CLIMATE_ENGINE_25D_VERSION,
        spatial: RegionSpatialMeta::from_map(map),
        files,
        lookup_tables: build_lookup_tables(),
        cover_table: cover_lookup_table(),
    };
    sink.write_entry(
        "masks_manifest.json",
        &to_json(&manifest, "regional masks manifest")?,
        false,
    )
}

fn write_f32_layer(
    writer: &mut BundleWriter<'_>,
    stem: &str,
    layer: &str,
    units: &'static str,
    month: Option<usize>,
    grid: &Grid<f32>,
) -> Result<(), EngineError> {
    let data = grid.as_slice();
    let (min_v, max_v) = slice_min_max(data);
    let size = (grid.width(), grid.height());
    writer.write_f32(stem, layer, units, size, month, (data, min_v, max_v))
}

fn write_bundle_monthly(
    writer: &mut BundleWriter<'_>,
    region: &Region,
    monthly_layers: &[ExportMonthlyLayer],
) -> Result<(), EngineError> {
    type MonthRaster = fn(&Region, usize) -> Result<Grid<f32>, EngineError>;
    for &monthly in monthly_layers {
        let (layer, units, raster): (_, _, MonthRaster) = match monthly {
            ExportMonthlyLayer::Temperature => ("temperature", "degC", Region::month_temp_c),
            ExportMonthlyLayer::Precipitation => {
                ("precipitation", "mm/month", Region::month_precip_mm)
            }
            // Only the world has the others.
            _ => continue,
        };
        for (month, num) in MONTH_NUMS.iter().enumerate() {
            let stem = format!("monthly/{num}/{layer}");
            let grid = raster(region, month)?;
            write_f32_layer(writer, &stem, layer, units, Some(month), &grid)?;
        }
    }
    Ok(())
}

fn write_region_bundle(
    map: &RegionMap,
    req: &ExportRequest,
    sink: &mut OutputSink,
) -> Result<(), EngineError> {
    let region = map.raw_region();
    let size = (region.elevation_m.width(), region.elevation_m.height());
    let mut writer = BundleWriter::new(sink, req.bundle_encoding);

    for (stem, layer, units, grid) in [
        ("static/elevation", "elevation", "m", &region.elevation_m),
        (
            "static/discharge",
            "discharge",
            "m3/s",
            &region.discharge_m3ps,
        ),
        (
            "static/annual_temp",
            "annual_temperature",
            "degC",
            &region.annual_temp_c,
        ),
        (
            "static/annual_precip",
            "annual_precipitation",
            "mm/yr",
            &region.annual_precip_mm,
        ),
    ] {
        write_f32_layer(&mut writer, stem, layer, units, None, grid)?;
    }
    for (stem, layer, units, grid) in [
        ("static/cover", "cover", "cover_id", &region.cover),
        ("static/biome", "biome", "biome_id", &region.biome),
        ("static/koppen", "koppen", "koppen_id", &region.koppen),
    ] {
        writer.write_u8(stem, layer, units, size, None, grid.as_slice())?;
    }
    write_bundle_monthly(&mut writer, region, &req.monthly_layers)?;

    let files = writer.into_files();
    if req.include_rivers_json {
        let rivers = RegionRiversJson {
            schema_version: 1,
            spatial: RegionSpatialMeta::from_map(map),
            point_format: "[east_m, north_m, discharge_m3ps]",
            rivers: region.rivers.iter().map(|r| r.points.as_slice()).collect(),
        };
        sink.write_entry(
            "rivers.json",
            &to_json(&rivers, "regional rivers.json")?,
            false,
        )?;
    }

    let manifest = RegionBundleManifest {
        schema_version: 1,
        engine_id: CLIMATE_ENGINE_25D_ID,
        engine_version: CLIMATE_ENGINE_25D_VERSION,
        spatial: RegionSpatialMeta::from_map(map),
        encoding: req.bundle_encoding,
        files,
        lookup_tables: build_lookup_tables(),
        cover_table: cover_lookup_table(),
    };
    sink.write_entry(
        "manifest.json",
        &to_json(&manifest, "regional bundle manifest")?,
        false,
    )
}

struct RegionRenderCtx<'a> {
    region: &'a Region,
    layer: LayerId,
    month: Option<usize>,
    /// Temperature or rain of `month` or the year, if `layer` shows it.
    climate: Option<Cow<'a, Grid<f32>>>,
    overlays: ExportOverlayConfig,
    river_threshold: f32,
}

fn shade_region_cell(ctx: &RegionRenderCtx<'_>, x: usize, y: usize) -> [u8; 3] {
    let region = ctx.region;
    let elev = *region.elevation_m.get(x, y);
    let cover = region.cover_at(x, y);
    let climate = || ctx.climate.as_deref().map_or(0.0, |grid| *grid.get(x, y));
    let mut rgb = match ctx.layer {
        LayerId::Biome => class_rgb(*region.biome.get(x, y), elev, biome_color),
        LayerId::Koppen => class_rgb(*region.koppen.get(x, y), elev, koppen_color),
        LayerId::Temperature => temperature_color(climate()),
        LayerId::Precipitation if ctx.month.is_some() => precip_monthly_color(climate()),
        LayerId::Precipitation => precip_annual_color(climate()),
        LayerId::Discharge => discharge_color(*region.discharge_m3ps.get(x, y)),
        _ => elevation_color(elev),
    };
    if ctx.overlays.hillshade && cover != Cover::Sea {
        rgb = scale_rgb(
            rgb,
            planar_hillshade(&region.elevation_m, region.cell_m, x, y),
        );
    }
    if ctx.overlays.lakes && matches!(cover, Cover::Lake | Cover::ClosedLake) {
        let lake_rgb = if cover == Cover::ClosedLake {
            CLOSED_LAKE_RGB
        } else {
            LAKE_RGB
        };
        rgb = blend_rgb(rgb, lake_rgb, 0.72);
    }
    if ctx.overlays.rivers && shows_river(region, x, y, ctx.river_threshold) {
        rgb = blend_rgb(rgb, [38, 126, 198], 0.8);
    }
    if ctx.overlays.coastlines && cover != Cover::Sea && is_coast_cell(region, x, y) {
        rgb = blend_rgb(rgb, [24, 34, 48], 0.65);
    }
    rgb
}

fn render_region_png(
    region: &Region,
    req: &ExportRequest,
    month: Option<usize>,
) -> Result<Vec<u8>, EngineError> {
    let layer = resolve_region_layer(req)?;
    if let Some(m) = month {
        check_month(m)?;
    }
    let climate = match layer {
        LayerId::Temperature => Some(region.temp_c(month)?),
        LayerId::Precipitation => Some(region.precip_mm(month)?),
        _ => None,
    };

    let (w, h) = (region.elevation_m.width(), region.elevation_m.height());
    let legend_h = if req.overlays.include_legend { 28 } else { 0 };
    let ctx = RegionRenderCtx {
        region,
        layer,
        month,
        climate,
        overlays: req.overlays,
        river_threshold: to_f32(faintest_river_m3ps(region.cell_m)),
    };
    let mut raw = vec![0_u8; w * (h + legend_h) * 3];
    raw[..w * h * 3]
        .par_chunks_exact_mut(w * 3)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..w {
                let rgb = shade_region_cell(&ctx, x, y);
                row[x * 3..x * 3 + 3].copy_from_slice(&rgb);
            }
        });

    finish_png(raw, (w, h), legend_h, layer, month)
}

fn planar_hillshade(elev: &Grid<f32>, cell_m: f64, x: usize, y: usize) -> f32 {
    let (w, h) = (elev.width(), elev.height());
    let xm = x.saturating_sub(1);
    let xp = (x + 1).min(w - 1);
    let ym = y.saturating_sub(1);
    let yp = (y + 1).min(h - 1);
    let span_x = to_f32((xp - xm).max(1) as f64 * cell_m);
    let span_y = to_f32((yp - ym).max(1) as f64 * cell_m);
    let dz_dx = (*elev.get(xp, y) - *elev.get(xm, y)) / span_x;
    let dz_dy = (*elev.get(x, yp) - *elev.get(x, ym)) / span_y;
    let nx = -dz_dx * 2.5;
    let ny = -dz_dy * 2.5;
    let nz = 1.0_f32;
    let inv_len = (nx * nx + ny * ny + nz * nz).sqrt().recip();
    // Sun from north-west at ~45 deg elevation.
    let dot = (-0.5 * nx - 0.5 * ny + 0.707_106_77 * nz) * inv_len;
    (0.68 + 0.44 * dot).clamp(0.45, 1.18)
}

fn is_coast_cell(region: &Region, x: usize, y: usize) -> bool {
    let (w, h) = (region.cover.width(), region.cover.height());
    let sea_id = Cover::Sea.id();
    let neighbors = [
        (x.saturating_sub(1), y),
        ((x + 1).min(w - 1), y),
        (x, y.saturating_sub(1)),
        (x, (y + 1).min(h - 1)),
    ];
    neighbors
        .into_iter()
        .any(|(nx, ny)| *region.cover.get(nx, ny) == sea_id)
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read};

    use zip::ZipArchive;

    use super::*;
    use crate::climate::SimConfig;
    use crate::params::PlanetParams;
    use crate::regional::{RegionDetail, RegionFrame, RegionSettings};
    use crate::terrain::SyntheticWorldKind;
    use crate::world_state::RegionSpec;
    use crate::{WorldSession, WorldState};

    fn test_session_with_region() -> &'static WorldSession {
        static SESSION: std::sync::OnceLock<WorldSession> = std::sync::OnceLock::new();
        SESSION.get_or_init(|| {
            crate::regional::with_test_working_cells(25_000, || {
                let world =
                    WorldState::new_synthetic(SyntheticWorldKind::Cordillera, 32, 16, Some(7))
                        .expect("world");
                let session = WorldSession::new(world);
                session
                    .run_simulation(
                        PlanetParams::default(),
                        Some(SimConfig::new(36, 18)),
                        |_| {},
                    )
                    .expect("sim");
                let spec = RegionSpec {
                    name: "Westmark".to_string(),
                    frame: RegionFrame {
                        center_lat_deg: 10.0,
                        center_lon_deg: 20.0,
                        width_km: 1_600.0,
                        height_km: 1_200.0,
                    },
                    detail: RegionDetail::Draft,
                    settings: RegionSettings::default(),
                    focus: None,
                };
                session.create_region(spec, |_| {}).expect("region");
                session
            })
        })
    }

    fn base_req(format: ExportFormat) -> ExportRequest {
        ExportRequest {
            format,
            destination_path: String::new(),
            layer: Some(LayerId::Biome),
            month: None,
            include_monthly_sequence: false,
            overlays: ExportOverlayConfig::default(),
            crop: None,
            bundle_encoding: BundleEncoding::RawBinary,
            bundle_resolution: super::super::BundleResolution::EditGrid,
            as_zip: true,
            include_rivers_json: true,
            monthly_layers: vec![
                ExportMonthlyLayer::Temperature,
                ExportMonthlyLayer::Precipitation,
                ExportMonthlyLayer::WindU,
            ],
        }
    }

    fn read_zip_json(zip: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> serde_json::Value {
        let mut s = String::new();
        zip.by_name(name)
            .unwrap_or_else(|_| panic!("missing {name}"))
            .read_to_string(&mut s)
            .expect("read json");
        serde_json::from_str(&s).expect("parse json")
    }

    #[test]
    fn regional_exports_emit_png_heightmap_masks_and_bundle_with_projection_metadata() {
        let session = test_session_with_region();

        // 1. Single PNG render works and rejects world-only layers.
        let png = session
            .with_region(|r| r.export_to_bytes(&base_req(ExportFormat::PngRender)))
            .expect("png");
        assert_eq!(png.content_type, "image/png");
        assert!(png.bytes.starts_with(b"\x89PNG"));

        let mut bad_layer = base_req(ExportFormat::PngRender);
        bad_layer.layer = Some(LayerId::Sst);
        let err = session
            .with_region(|r| r.export_to_bytes(&bad_layer))
            .expect_err("world-only layer rejected");
        assert!(matches!(err, EngineError::UnknownLayer { .. }));

        // 2. 16-bit heightmap zip carries projection metadata.
        let hm = session
            .with_region(|r| r.export_to_bytes(&base_req(ExportFormat::Heightmap16Bit)))
            .expect("heightmap");
        let mut hm_zip = ZipArchive::new(Cursor::new(hm.bytes.as_slice())).expect("zip");
        assert!(hm_zip.by_name("heightmap.png").is_ok());
        let sidecar = read_zip_json(&mut hm_zip, "heightmap.json");
        assert_eq!(sidecar["projection"], PROJECTION_ID);
        assert_eq!(sidecar["region_name"], "Westmark");
        assert!(sidecar["cell_m"].as_f64().unwrap() > 0.0);

        // 3. Categorical masks zip carries cover mask and table.
        let masks = session
            .with_region(|r| r.export_to_bytes(&base_req(ExportFormat::CategoricalMasks)))
            .expect("masks");
        let mut mask_zip = ZipArchive::new(Cursor::new(masks.bytes.as_slice())).expect("zip");
        assert!(mask_zip.by_name("cover_mask.png").is_ok());
        assert!(mask_zip.by_name("river_network_mask.png").is_ok());
        let mm = read_zip_json(&mut mask_zip, "masks_manifest.json");
        assert_eq!(
            mm["cover_table"].as_array().unwrap().len(),
            Cover::ALL.len()
        );

        // 4. Game Data Bundle carries static + monthly temp/precip (no wind) + rivers.json.
        let bundle = session
            .with_region(|r| r.export_to_bytes(&base_req(ExportFormat::GameDataBundle)))
            .expect("bundle");
        let mut b_zip = ZipArchive::new(Cursor::new(bundle.bytes.as_slice())).expect("zip");
        let manifest = read_zip_json(&mut b_zip, "manifest.json");
        assert_eq!(manifest["projection"], PROJECTION_ID);
        assert_eq!(manifest["center_lat_deg"], 10.0);
        assert_eq!(manifest["center_lon_deg"], 20.0);
        assert!(manifest["cell_m"].as_f64().unwrap() > 0.0);
        assert!(b_zip.by_name("static/elevation.f32.bin").is_ok());
        assert!(b_zip.by_name("static/cover.u8.bin").is_ok());
        assert!(b_zip.by_name("monthly/01/temperature.f32.bin").is_ok());
        assert!(b_zip.by_name("monthly/12/precipitation.f32.bin").is_ok());
        assert!(b_zip.index_for_name("monthly/01/wind_u.f32.bin").is_none());
        let rivers = read_zip_json(&mut b_zip, "rivers.json");
        assert_eq!(rivers["projection"], PROJECTION_ID);
    }

    #[test]
    fn exports_show_no_rivers_on_land_frozen_all_year() {
        let session = test_session_with_region();
        let mut region = session
            .with_region(|r| Ok(r.raw_region().clone()))
            .expect("region");
        let threshold = to_f32(faintest_river_m3ps(region.cell_m));
        // Ensure visible rivers exist on land regardless of the compact test grid resolution.
        for (i, q) in region.discharge_m3ps.as_mut_slice().iter_mut().enumerate() {
            if region.cover.as_slice()[i] == Cover::Land.id() && i % 7 == 0 {
                *q = (*q).max(threshold * 4.0);
            }
        }
        let render = |region: &Region, rivers: bool| {
            let mut req = base_req(ExportFormat::PngRender);
            req.layer = Some(LayerId::Elevation);
            req.overlays.rivers = rivers;
            render_region_png(region, &req, None).expect("png")
        };
        assert_ne!(render(&region, true), render(&region, false));

        // Freeze the map down to the middle one of its river cells.
        let before = region_river_mask(&region);
        let rivers: Vec<usize> = (0..before.len()).filter(|&i| before[i] > 0).collect();
        let thaw = rivers[rivers.len() / 2];
        region.koppen.as_mut_slice()[..thaw].fill(KoppenClass::Ef.id());
        let mask = region_river_mask(&region);
        assert!(mask[..thaw].iter().all(|&v| v == 0), "rivers on ice");
        assert_eq!(mask[thaw..], before[thaw..], "rivers stay where it thaws");

        region.koppen.as_mut_slice().fill(KoppenClass::Ef.id());
        assert_eq!(render(&region, true), render(&region, false));
    }
}
