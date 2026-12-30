//! Creator & Game-Dev Export Pack shared by the UI export modal (`src-tauri` / `serve-dev`)
//! and headless `aether-cli export`.
//!
//! Supports full-globe or regional-crop exports (including antimeridian-wrapping crops) across
//! four formats:
//! - [`ExportFormat::PngRender`]: high-resolution visual PNG renders with optional hillshade,
//!   coastlines, lakes, rivers, legend bar, and optional 12-month seasonal sequences.
//! - [`ExportFormat::Heightmap16Bit`]: lossless 16-bit grayscale PNG heightmap + sidecar
//!   `heightmap.json` documenting exact meter bounds and sea-level offset.
//! - [`ExportFormat::CategoricalMasks`]: raw-ID categorical PNG masks (Biome, Köppen-Geiger,
//!   Land/Sea/Lake, River network) + `masks_manifest.json` lookup tables.
//! - [`ExportFormat::GameDataBundle`]: self-describing folder or `.zip` with `manifest.json`,
//!   static edit-grid layers, optional `rivers.json`, and user-selectable streamed 12-month
//!   (`01`–`12`) layers in raw row-major `f32`/`u8` binaries or normalized 16-bit PNGs at
//!   selectable edit-grid or sim-grid resolution.

mod bundle;
mod png_render;
mod regional;
mod sink;

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::climate::{MONTHS_PER_YEAR, SimClimate};
use crate::edit_products::EditProducts;
use crate::error::EngineError;
use crate::grid::Grid;
use crate::params::PlanetParams;
use crate::project::{CropPixels, GeoCropBounds};
use crate::world_state::LayerId;

use bundle::{encode_heightmap_16bit_pair, write_categorical_masks, write_game_data_bundle};
use png_render::render_single_png;
use sink::{OutputSink, write_single_file};

pub(super) const MONTH_SLUGS: [&str; MONTHS_PER_YEAR] = [
    "01_jan", "02_feb", "03_mar", "04_apr", "05_may", "06_jun", "07_jul", "08_aug", "09_sep",
    "10_oct", "11_nov", "12_dec",
];
pub(super) const MONTH_NUMS: [&str; MONTHS_PER_YEAR] = [
    "01", "02", "03", "04", "05", "06", "07", "08", "09", "10", "11", "12",
];

/// Export format selection shared across the UI export modal and `aether-cli export`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    /// Visual colorized PNG render (single image or 12-month sequence).
    PngRender,
    /// 16-bit grayscale heightmap PNG + sidecar `heightmap.json`.
    Heightmap16Bit,
    /// Categorical PNG masks (Biome, Köppen-Geiger, Land/Sea/Lake, River network) + JSON tables.
    CategoricalMasks,
    /// Self-describing static + optional 12-month Game Data Bundle (directory or `.zip`).
    GameDataBundle,
}

/// Binary or image storage encoding for continuous rasters in [`ExportFormat::GameDataBundle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BundleEncoding {
    /// Raw row-major little-endian `f32` (`.f32.bin`) and `u8` (`.u8.bin`) binaries.
    #[default]
    RawBinary,
    /// Normalized 16-bit grayscale PNGs for continuous layers (with exact `min`/`max` in
    /// `manifest.json`) and 8-bit grayscale PNGs for categorical masks.
    Png16Bit,
}

/// Resolution domain for monthly layers in [`ExportFormat::GameDataBundle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BundleResolution {
    /// Full edit-grid resolution (e.g. `1024×512`).
    #[default]
    EditGrid,
    /// Native simulation-grid resolution (e.g. `180×90`).
    SimGrid,
}

/// User-selectable 12-month (`01`–`12`) layers for [`ExportFormat::GameDataBundle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportMonthlyLayer {
    /// Monthly surface temperature (`°C`).
    Temperature,
    /// Monthly precipitation (`mm/month`).
    Precipitation,
    /// Monthly normalized soil moisture (`0..=1`).
    SoilMoisture,
    /// Monthly local surface runoff (`mm/month`).
    Runoff,
    /// Monthly eastward wind (`m/s`).
    WindU,
    /// Monthly northward wind (`m/s`).
    WindV,
    /// Monthly sea surface temperature (`°C`).
    Sst,
    /// Monthly sea-ice binary mask (`0 = open/land, 1 = sea ice`).
    SeaIceMask,
    /// Annual/seasonal eastward ocean surface current (`m/s`).
    OceanCurrentU,
    /// Annual/seasonal northward ocean surface current (`m/s`).
    OceanCurrentV,
}

/// Visual overlay toggles applied during [`ExportFormat::PngRender`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "explicit independent cartographic overlay toggles matching UI OverlayOptions"
)]
pub struct ExportOverlayConfig {
    /// Composite directional elevation hillshading onto land pixels.
    #[serde(default = "default_true")]
    pub hillshade: bool,
    /// Draw crisp 1-pixel `0 m` land/ocean coastline contours.
    #[serde(default = "default_true")]
    pub coastlines: bool,
    /// Highlight inland freshwater and endorheic lakes.
    #[serde(default = "default_true")]
    pub lakes: bool,
    /// Draw width-scaled rivers above discharge threshold.
    #[serde(default = "default_true")]
    pub rivers: bool,
    /// Append a crisp legend strip at the bottom of the rendered PNG.
    #[serde(default = "default_true")]
    pub include_legend: bool,
}

impl Default for ExportOverlayConfig {
    fn default() -> Self {
        Self {
            hillshade: true,
            coastlines: true,
            lakes: true,
            rivers: true,
            include_legend: true,
        }
    }
}

const fn default_true() -> bool {
    true
}

/// Complete export specification shared by the UI Export Modal and `aether-cli export`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportRequest {
    /// Target export format.
    pub format: ExportFormat,
    /// Destination file or directory path (empty string allowed for in-memory browser download).
    #[serde(default)]
    pub destination_path: String,
    /// Active layer for [`ExportFormat::PngRender`] (defaults to `Biome` when simulated else
    /// `Elevation`).
    #[serde(default)]
    pub layer: Option<LayerId>,
    /// Optional month index (`0..12`) for single-month [`ExportFormat::PngRender`].
    #[serde(default)]
    pub month: Option<usize>,
    /// Emit a 12-month (`01..12`) PNG sequence for [`ExportFormat::PngRender`].
    #[serde(default)]
    pub include_monthly_sequence: bool,
    /// Visual overlays for [`ExportFormat::PngRender`].
    #[serde(default)]
    pub overlays: ExportOverlayConfig,
    /// Optional regional geographic crop (full globe when `None`).
    #[serde(default)]
    pub crop: Option<GeoCropBounds>,
    /// Data encoding for [`ExportFormat::GameDataBundle`].
    #[serde(default)]
    pub bundle_encoding: BundleEncoding,
    /// Grid resolution for monthly layers in [`ExportFormat::GameDataBundle`].
    #[serde(default)]
    pub bundle_resolution: BundleResolution,
    /// Write Game Data Bundle / multi-file exports as a single `.zip` archive instead of a folder.
    #[serde(default)]
    pub as_zip: bool,
    /// Include `rivers.json` vector polylines in [`ExportFormat::GameDataBundle`].
    #[serde(default = "default_true")]
    pub include_rivers_json: bool,
    /// Selected 12-month layers to stream into [`ExportFormat::GameDataBundle`].
    #[serde(default)]
    pub monthly_layers: Vec<ExportMonthlyLayer>,
}

/// Summary returned after writing an export to disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportReport {
    /// Format exported.
    pub format: ExportFormat,
    /// Root output path (file or directory).
    pub output_path: String,
    /// Relative paths of files written inside the output root (or filename for single-file output).
    pub files_written: Vec<String>,
    /// Total bytes written across all files.
    pub total_bytes: u64,
}

/// In-memory export payload returned for browser/HTTP download flows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportBytesResult {
    /// Suggested download filename (e.g. `valoria_biomes.png` or `valoria_bundle.zip`).
    pub filename: String,
    /// MIME type (`"image/png"` or `"application/zip"`).
    pub content_type: &'static str,
    /// Raw file bytes.
    pub bytes: Vec<u8>,
}

/// Borrowed immutable view of the active world state needed by the export pipeline.
#[derive(Debug)]
pub struct ExportSource<'a> {
    /// World name.
    pub name: &'a str,
    /// Climate engine ID.
    pub engine_id: &'a str,
    /// Climate engine version.
    pub engine_version: &'a str,
    /// Active planetary parameters.
    pub params: PlanetParams,
    /// Effective elevation on the edit grid (`m`, `sculpted - sea_level_offset_m`).
    pub effective_edit: &'a Grid<f32>,
    /// Elevation `climate` is downscaled over (`m`): [`Self::effective_edit`], with lakes filled to
    /// their water surface when they fed back into the climate.
    pub climate_elev_m: &'a Grid<f32>,
    /// Optional completed climate outputs.
    pub climate: Option<&'a SimClimate>,
    /// Optional completed edit-grid classification and hydrology products.
    pub edit_products: Option<&'a EditProducts>,
    /// Edit-grid climate rasters already downscaled over `climate_elev_m`, reused instead of
    /// downscaling them again. Leave it [`Default`] when there are none.
    pub cached: CachedEditClimate<'a>,
}

/// Borrowed edit-grid climate rasters already downscaled from [`ExportSource::climate`] over
/// [`ExportSource::climate_elev_m`]. Each `None` entry is downscaled on demand instead.
///
/// Every entry must be bit-identical to the on-demand downscale it replaces
/// ([`TemperatureClimate::downscale_month_c`], [`MoistureClimate::downscale_precip_month_mm`],
/// [`TemperatureClimate::downscale_annual_mean_c`]) so exports do not depend on cache state.
///
/// [`TemperatureClimate::downscale_month_c`]: crate::TemperatureClimate::downscale_month_c
/// [`MoistureClimate::downscale_precip_month_mm`]: crate::MoistureClimate::downscale_precip_month_mm
/// [`TemperatureClimate::downscale_annual_mean_c`]: crate::TemperatureClimate::downscale_annual_mean_c
#[derive(Debug, Clone, Copy, Default)]
pub struct CachedEditClimate<'a> {
    /// Monthly downscaled surface temperature (`°C`), indexed by month `0..12`.
    pub temp_monthly_c: [Option<&'a Grid<f32>>; MONTHS_PER_YEAR],
    /// Monthly downscaled precipitation (`mm/month`), indexed by month `0..12`.
    pub precip_monthly_mm: [Option<&'a Grid<f32>>; MONTHS_PER_YEAR],
    /// Annual mean downscaled surface temperature (`°C`).
    pub annual_temp_c: Option<&'a Grid<f32>>,
}

impl ExportSource<'_> {
    fn climate_or_err(&self) -> Result<&SimClimate, EngineError> {
        self.climate.ok_or(EngineError::SimulationRequired)
    }

    /// Edit-grid surface temperature (`°C`) for `month`, borrowed from [`Self::cached`] when
    /// present and downscaled over [`Self::climate_elev_m`] otherwise.
    pub(super) fn edit_temp_month_c(
        &self,
        month: usize,
    ) -> Result<Cow<'_, Grid<f32>>, EngineError> {
        if let Some(grid) = self.cached.temp_monthly_c.get(month).copied().flatten() {
            return Ok(Cow::Borrowed(grid));
        }
        self.climate_or_err()?
            .temperature
            .downscale_month_c(month, self.climate_elev_m)
            .map(Cow::Owned)
    }

    /// Edit-grid precipitation (`mm/month`) for `month`, borrowed from [`Self::cached`] when
    /// present and downscaled over [`Self::climate_elev_m`] otherwise.
    pub(super) fn edit_precip_month_mm(
        &self,
        month: usize,
    ) -> Result<Cow<'_, Grid<f32>>, EngineError> {
        if let Some(grid) = self.cached.precip_monthly_mm.get(month).copied().flatten() {
            return Ok(Cow::Borrowed(grid));
        }
        self.climate_or_err()?
            .moisture
            .downscale_precip_month_mm(month, self.climate_elev_m)
            .map(Cow::Owned)
    }

    /// Edit-grid annual mean surface temperature (`°C`), borrowed from [`Self::cached`] when
    /// present and downscaled over [`Self::climate_elev_m`] otherwise.
    pub(super) fn edit_annual_temp_c(&self) -> Result<Cow<'_, Grid<f32>>, EngineError> {
        if let Some(grid) = self.cached.annual_temp_c {
            return Ok(Cow::Borrowed(grid));
        }
        self.climate_or_err()?
            .temperature
            .downscale_annual_mean_c(self.climate_elev_m)
            .map(Cow::Owned)
    }
}

/// Sanitizes an arbitrary world name into an ASCII lowercase filename stem.
#[must_use]
pub fn sanitize_filename(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('_');
    if trimmed.is_empty() {
        "aethermaps_world".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Suggested download `(filename, content_type)` for a browser/HTTP download of `req`.
#[must_use]
pub fn download_metadata(src: &ExportSource<'_>, req: &ExportRequest) -> (String, &'static str) {
    let slug = sanitize_filename(src.name);
    match req.format {
        ExportFormat::PngRender if !req.include_monthly_sequence => {
            let layer = resolve_render_layer(src, req);
            let suffix = req.month.map_or_else(
                || "annual".to_string(),
                |m| MONTH_SLUGS.get(m).copied().unwrap_or("month").to_string(),
            );
            (
                format!("{slug}_{}_{suffix}.png", layer.as_str()),
                "image/png",
            )
        }
        ExportFormat::PngRender => {
            let layer = resolve_render_layer(src, req);
            (
                format!("{slug}_{}_12mo.zip", layer.as_str()),
                "application/zip",
            )
        }
        ExportFormat::Heightmap16Bit => (format!("{slug}_heightmap_16bit.zip"), "application/zip"),
        ExportFormat::CategoricalMasks => (format!("{slug}_masks.zip"), "application/zip"),
        ExportFormat::GameDataBundle => (format!("{slug}_game_bundle.zip"), "application/zip"),
    }
}

/// `true` when `req` produces one PNG image rather than a multi-file archive.
const fn is_single_png(req: &ExportRequest) -> bool {
    matches!(req.format, ExportFormat::PngRender) && !req.include_monthly_sequence
}

/// A map that can be exported: the whole world, or one region of it. Delivery to files, folders,
/// archives, and downloads is the same for both.
trait ExportContent {
    /// Suggested download `(filename, content_type)`.
    fn download_metadata(&self, req: &ExportRequest) -> (String, &'static str);
    /// Layer of a 12-month PNG sequence.
    fn sequence_layer(&self, req: &ExportRequest) -> Result<LayerId, EngineError>;
    fn render_png(&self, req: &ExportRequest, month: Option<usize>)
    -> Result<Vec<u8>, EngineError>;
    /// 16-bit PNG and its JSON sidecar.
    fn heightmap_pair(&self, req: &ExportRequest) -> Result<(Vec<u8>, Vec<u8>), EngineError>;
    fn write_masks(&self, req: &ExportRequest, sink: &mut OutputSink) -> Result<(), EngineError>;
    fn write_bundle(&self, req: &ExportRequest, sink: &mut OutputSink) -> Result<(), EngineError>;
}

impl ExportContent for ExportSource<'_> {
    fn download_metadata(&self, req: &ExportRequest) -> (String, &'static str) {
        download_metadata(self, req)
    }

    fn sequence_layer(&self, req: &ExportRequest) -> Result<LayerId, EngineError> {
        self.climate_or_err()?;
        Ok(resolve_render_layer(self, req))
    }

    fn render_png(
        &self,
        req: &ExportRequest,
        month: Option<usize>,
    ) -> Result<Vec<u8>, EngineError> {
        render_single_png(self, req, month)
    }

    fn heightmap_pair(&self, req: &ExportRequest) -> Result<(Vec<u8>, Vec<u8>), EngineError> {
        encode_heightmap_16bit_pair(self, req)
    }

    fn write_masks(&self, req: &ExportRequest, sink: &mut OutputSink) -> Result<(), EngineError> {
        write_categorical_masks(self, req, sink)
    }

    fn write_bundle(&self, req: &ExportRequest, sink: &mut OutputSink) -> Result<(), EngineError> {
        write_game_data_bundle(self, req, sink)
    }
}

/// Writes every multi-file export format into `sink` (single PNG renders are handled by callers).
fn write_to_sink(
    content: &dyn ExportContent,
    req: &ExportRequest,
    sink: &mut OutputSink,
) -> Result<(), EngineError> {
    match req.format {
        ExportFormat::PngRender => {
            let layer = content.sequence_layer(req)?;
            for (month, slug) in MONTH_SLUGS.iter().enumerate() {
                let png = content.render_png(req, Some(month))?;
                sink.write_entry(&format!("{}_{slug}.png", layer.as_str()), &png, true)?;
            }
            Ok(())
        }
        ExportFormat::Heightmap16Bit => {
            let (png, sidecar_json) = content.heightmap_pair(req)?;
            sink.write_entry("heightmap.png", &png, true)?;
            sink.write_entry("heightmap.json", &sidecar_json, false)
        }
        ExportFormat::CategoricalMasks => content.write_masks(req, sink),
        ExportFormat::GameDataBundle => content.write_bundle(req, sink),
    }
}

fn file_name_or(path: &Path, fallback: &str) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(fallback)
        .to_string()
}

/// Case-insensitive file-extension test (`ext` without the leading dot).
#[must_use]
pub fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

/// Runs an export request and writes outputs directly to `req.destination_path`.
pub fn export_to_path(
    src: &ExportSource<'_>,
    req: &ExportRequest,
) -> Result<ExportReport, EngineError> {
    write_to_path(src, req)
}

/// Runs an export request in memory, returning a single PNG or `.zip` payload ready for browser
/// download.
pub fn export_to_bytes(
    src: &ExportSource<'_>,
    req: &ExportRequest,
) -> Result<ExportBytesResult, EngineError> {
    write_to_bytes(src, req)
}

/// Streams a browser/HTTP download artifact (single PNG or `.zip`) directly to `dest_path`
/// without buffering large multi-layer archives in RAM, returning `(filename, content_type)`.
pub fn export_download_to_file(
    src: &ExportSource<'_>,
    req: &ExportRequest,
    dest_path: &Path,
) -> Result<(String, &'static str), EngineError> {
    write_download(src, req, dest_path)
}

/// Writes `content` to `req.destination_path`: a file, folder, or `.zip` archive.
fn write_to_path(
    content: &dyn ExportContent,
    req: &ExportRequest,
) -> Result<ExportReport, EngineError> {
    if req.destination_path.trim().is_empty() {
        return Err(EngineError::ExportFailed {
            detail: "destination_path must be non-empty".to_string(),
        });
    }
    let dest = PathBuf::from(&req.destination_path);
    let wants_zip = req.as_zip || has_extension(&dest, "zip");

    if is_single_png(req) {
        let png = content.render_png(req, req.month)?;
        if wants_zip {
            let (png_name, _) = content.download_metadata(req);
            let mut sink = OutputSink::new_zip_file(&dest)?;
            sink.write_entry(&png_name, &png, true)?;
            return sink.finish_to_report(req.format, &dest);
        }
        write_single_file(&dest, &png)?;
        return Ok(ExportReport {
            format: req.format,
            output_path: dest.display().to_string(),
            files_written: vec![file_name_or(&dest, "render.png")],
            total_bytes: png.len() as u64,
        });
    }

    // A bare `*.png` heightmap destination writes the PNG plus a `*.json` sidecar next to it.
    if matches!(req.format, ExportFormat::Heightmap16Bit)
        && !wants_zip
        && has_extension(&dest, "png")
    {
        let (png, sidecar_json) = content.heightmap_pair(req)?;
        let sidecar_path = dest.with_extension("json");
        write_single_file(&dest, &png)?;
        write_single_file(&sidecar_path, &sidecar_json)?;
        return Ok(ExportReport {
            format: req.format,
            output_path: dest.display().to_string(),
            files_written: vec![
                file_name_or(&dest, "heightmap.png"),
                file_name_or(&sidecar_path, "heightmap.json"),
            ],
            total_bytes: (png.len() + sidecar_json.len()) as u64,
        });
    }

    let mut sink = if wants_zip {
        OutputSink::new_zip_file(&dest)?
    } else {
        OutputSink::new_dir(&dest)?
    };
    write_to_sink(content, req, &mut sink)?;
    sink.finish_to_report(req.format, &dest)
}

/// Collects `content` in memory as a single PNG or `.zip`.
fn write_to_bytes(
    content: &dyn ExportContent,
    req: &ExportRequest,
) -> Result<ExportBytesResult, EngineError> {
    let (filename, content_type) = content.download_metadata(req);
    let bytes = if is_single_png(req) {
        content.render_png(req, req.month)?
    } else {
        let mut sink = OutputSink::new_zip_memory();
        write_to_sink(content, req, &mut sink)?;
        sink.finish_to_bytes()?
    };
    Ok(ExportBytesResult {
        filename,
        content_type,
        bytes,
    })
}

/// Streams `content` as a single PNG or `.zip` to `dest_path`, whatever that is called.
fn write_download(
    content: &dyn ExportContent,
    req: &ExportRequest,
    dest_path: &Path,
) -> Result<(String, &'static str), EngineError> {
    let (filename, content_type) = content.download_metadata(req);
    if is_single_png(req) {
        let png = content.render_png(req, req.month)?;
        write_single_file(dest_path, &png)?;
    } else {
        let mut sink = OutputSink::new_zip_file(dest_path)?;
        write_to_sink(content, req, &mut sink)?;
        sink.finish_to_report(req.format, dest_path)?;
    }
    Ok((filename, content_type))
}

pub(super) fn resolve_render_layer(src: &ExportSource<'_>, req: &ExportRequest) -> LayerId {
    req.layer.unwrap_or_else(|| {
        if src.edit_products.is_some() {
            LayerId::Biome
        } else {
            LayerId::Elevation
        }
    })
}

pub(super) fn resolve_crop(
    req: &ExportRequest,
    grid_w: usize,
    grid_h: usize,
) -> Result<(GeoCropBounds, CropPixels), EngineError> {
    let bounds = req.crop.unwrap_or_else(GeoCropBounds::full_globe);
    let px = bounds.to_pixels(grid_w, grid_h)?;
    Ok((bounds, px))
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read};

    use super::*;
    use crate::climate::{
        CLIMATE_ENGINE_25D_ID, CLIMATE_ENGINE_25D_VERSION, NoopObserver, SimConfig,
    };
    use crate::climate_25d::simulate_climate;
    use crate::edit_products::compute_edit_products;
    use crate::hydrology::{RiverNetwork, RiverPolyline};
    use crate::terrain::{SyntheticWorldKind, generate_synthetic_world};

    fn make_small_simulated_world() -> (Grid<f32>, SimClimate, EditProducts) {
        let elev =
            generate_synthetic_world(SyntheticWorldKind::Cordillera, 128, 64, 42).expect("world");
        let params = PlanetParams::default();
        let sim_cfg = SimConfig::new(72, 36);
        let climate = simulate_climate(&elev, &params, &sim_cfg, &mut NoopObserver).expect("sim");
        let effective = elev.effective_grid(params.sea_level_offset_m);
        let products = compute_edit_products(&climate, &effective, &params).expect("products");
        (effective, climate, products)
    }

    #[test]
    fn heightmap_16bit_export_preserves_meters_and_supports_regional_crop() {
        let (effective, climate, products) = make_small_simulated_world();
        let src = ExportSource {
            name: "Cordillera Test",
            engine_id: CLIMATE_ENGINE_25D_ID,
            engine_version: CLIMATE_ENGINE_25D_VERSION,
            params: PlanetParams::default(),
            effective_edit: &effective,
            climate_elev_m: &effective,
            climate: Some(&climate),
            edit_products: Some(&products),
            cached: CachedEditClimate::default(),
        };
        let req = ExportRequest {
            format: ExportFormat::Heightmap16Bit,
            destination_path: String::new(),
            layer: None,
            month: None,
            include_monthly_sequence: false,
            overlays: ExportOverlayConfig::default(),
            crop: Some(GeoCropBounds {
                lat_min_deg: -30.0,
                lat_max_deg: 30.0,
                lon_min_deg: -90.0,
                lon_max_deg: 0.0,
            }),
            bundle_encoding: BundleEncoding::RawBinary,
            bundle_resolution: BundleResolution::EditGrid,
            as_zip: true,
            include_rivers_json: true,
            monthly_layers: Vec::new(),
        };

        let out = export_to_bytes(&src, &req).expect("heightmap export");
        assert_eq!(out.content_type, "application/zip");

        let mut archive = zip::ZipArchive::new(Cursor::new(out.bytes)).expect("valid zip");
        let sidecar: serde_json::Value = {
            let mut s = String::new();
            archive
                .by_name("heightmap.json")
                .expect("sidecar")
                .read_to_string(&mut s)
                .expect("read sidecar");
            serde_json::from_str(&s).expect("json")
        };
        assert_eq!(sidecar["encoding"], "uint16_linear_meters");
        let w = usize::try_from(sidecar["width"].as_u64().expect("w")).expect("w usize");
        let h = usize::try_from(sidecar["height"].as_u64().expect("h")).expect("h usize");
        assert!(w > 0 && w < 128 && h > 0 && h < 64);

        let mut png_bytes = Vec::new();
        archive
            .by_name("heightmap.png")
            .expect("png")
            .read_to_end(&mut png_bytes)
            .expect("read png");
        let decoded = image::load_from_memory(&png_bytes)
            .expect("decode png")
            .to_luma16();
        assert_eq!(decoded.width() as usize, w);
        assert_eq!(decoded.height() as usize, h);
    }

    #[test]
    fn png_render_and_categorical_masks_export_cleanly_and_reject_unsupported_layers() {
        let (effective, climate, products) = make_small_simulated_world();
        let src = ExportSource {
            name: "Cordillera Visual",
            engine_id: CLIMATE_ENGINE_25D_ID,
            engine_version: CLIMATE_ENGINE_25D_VERSION,
            params: PlanetParams::default(),
            effective_edit: &effective,
            climate_elev_m: &effective,
            climate: Some(&climate),
            edit_products: Some(&products),
            cached: CachedEditClimate::default(),
        };

        let render_req = ExportRequest {
            format: ExportFormat::PngRender,
            destination_path: String::new(),
            layer: Some(LayerId::Biome),
            month: None,
            include_monthly_sequence: false,
            overlays: ExportOverlayConfig::default(),
            crop: None,
            bundle_encoding: BundleEncoding::RawBinary,
            bundle_resolution: BundleResolution::EditGrid,
            as_zip: false,
            include_rivers_json: true,
            monthly_layers: Vec::new(),
        };
        let render = export_to_bytes(&src, &render_req).expect("png render");
        assert_eq!(render.content_type, "image/png");
        let img = image::load_from_memory(&render.bytes).expect("decode render");
        assert_eq!(img.width(), 128);
        assert_eq!(img.height(), 64 + 24);

        // Unsupported vector/pressure layers must fail explicitly instead of rendering elevation.
        let bad_req = ExportRequest {
            layer: Some(LayerId::WindU),
            ..render_req.clone()
        };
        assert!(matches!(
            export_to_bytes(&src, &bad_req),
            Err(EngineError::ExportFailed { .. })
        ));

        let masks_req = ExportRequest {
            format: ExportFormat::CategoricalMasks,
            ..render_req
        };
        let masks = export_to_bytes(&src, &masks_req).expect("masks export");
        let mut archive = zip::ZipArchive::new(Cursor::new(masks.bytes)).expect("zip");
        assert!(archive.by_name("biome_mask.png").is_ok());
        assert!(archive.by_name("koppen_mask.png").is_ok());
        assert!(archive.by_name("land_sea_lake_mask.png").is_ok());
        assert!(archive.by_name("river_network_mask.png").is_ok());
        assert!(archive.by_name("masks_manifest.json").is_ok());
    }

    #[test]
    fn game_data_bundle_streams_static_and_monthly_layers_with_valid_manifest() {
        let (effective, climate, products) = make_small_simulated_world();
        let src = ExportSource {
            name: "Game World",
            engine_id: CLIMATE_ENGINE_25D_ID,
            engine_version: CLIMATE_ENGINE_25D_VERSION,
            params: PlanetParams::default(),
            effective_edit: &effective,
            climate_elev_m: &effective,
            climate: Some(&climate),
            edit_products: Some(&products),
            cached: CachedEditClimate::default(),
        };

        let req = ExportRequest {
            format: ExportFormat::GameDataBundle,
            destination_path: String::new(),
            layer: None,
            month: None,
            include_monthly_sequence: false,
            overlays: ExportOverlayConfig::default(),
            crop: None,
            bundle_encoding: BundleEncoding::RawBinary,
            bundle_resolution: BundleResolution::SimGrid,
            as_zip: true,
            include_rivers_json: true,
            monthly_layers: vec![
                ExportMonthlyLayer::Temperature,
                ExportMonthlyLayer::Precipitation,
                ExportMonthlyLayer::SoilMoisture,
                ExportMonthlyLayer::Runoff,
                ExportMonthlyLayer::WindU,
                ExportMonthlyLayer::SeaIceMask,
                ExportMonthlyLayer::OceanCurrentU,
            ],
        };

        let bundle = export_to_bytes(&src, &req).expect("bundle export");
        let mut archive = zip::ZipArchive::new(Cursor::new(bundle.bytes)).expect("valid zip");

        let manifest: serde_json::Value = {
            let mut s = String::new();
            archive
                .by_name("manifest.json")
                .expect("manifest.json")
                .read_to_string(&mut s)
                .expect("read manifest");
            serde_json::from_str(&s).expect("parse manifest")
        };
        assert_eq!(manifest["schema_version"], 1);
        assert_eq!(manifest["edit_width"], 128);
        assert_eq!(manifest["sim_width"], 72);
        let manifest_files = manifest["files"].as_array().expect("manifest files array");
        assert!(
            manifest_files
                .iter()
                .any(|entry| entry["path"] == "static/rivers.json"),
            "static/rivers.json must be registered in manifest.files"
        );
        assert!(archive.by_name("static/elevation.f32.bin").is_ok());
        assert!(archive.by_name("static/biome.u8.bin").is_ok());
        assert!(archive.by_name("static/flow_dir.u8.bin").is_ok());
        assert!(archive.by_name("static/rivers.json").is_ok());
        assert!(archive.by_name("monthly/01/temperature.f32.bin").is_ok());
        assert!(archive.by_name("monthly/12/soil_moisture.f32.bin").is_ok());
        assert!(archive.by_name("monthly/12/runoff.f32.bin").is_ok());
        assert!(archive.by_name("monthly/07/sea_ice_mask.u8.bin").is_ok());
        assert!(
            archive
                .by_name("monthly/12/ocean_current_u.f32.bin")
                .is_ok()
        );

        let mut elev_bytes = Vec::new();
        archive
            .by_name("static/elevation.f32.bin")
            .expect("elev")
            .read_to_end(&mut elev_bytes)
            .expect("read elev");
        assert_eq!(elev_bytes.len(), 128 * 64 * 4);
    }

    #[test]
    fn river_network_clipping_respects_normal_and_antimeridian_crops() {
        let net = RiverNetwork {
            min_discharge_m3ps: 600.0,
            max_discharge_m3ps: 5_000.0,
            polylines: vec![RiverPolyline {
                vertices: vec![
                    [-175.0, 10.0, 800.0],
                    [-170.0, 12.0, 1_200.0],
                    [0.0, 15.0, 2_000.0],
                    [172.0, 14.0, 2_500.0],
                    [178.0, 14.0, 3_000.0],
                ],
            }],
        };

        // Antimeridian crop [170°E .. -165°W] keeps both ends and drops the prime-meridian vertex.
        let clipped = bundle::clip_river_network_to_crop(
            &net,
            GeoCropBounds {
                lat_min_deg: 0.0,
                lat_max_deg: 20.0,
                lon_min_deg: 170.0,
                lon_max_deg: -165.0,
            },
        );
        assert_eq!(clipped.polylines.len(), 2);
        assert_eq!(clipped.polylines[0].vertices.len(), 2);
        assert_eq!(clipped.polylines[1].vertices.len(), 2);
    }
}
