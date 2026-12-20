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

use std::fs::{self, File};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use image::{GrayImage, ImageBuffer, ImageFormat, Luma, Rgb, RgbImage};
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::classification::{Biome, ClimateZone, KoppenClass};
use crate::climate::{DAYS_PER_MONTH, MONTHS_PER_YEAR, SimClimate};
use crate::climate_25d::SEAWATER_FREEZING_C;
use crate::edit_products::EditProducts;
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::hydrology::{HydrologyConfig, LakeKind};
use crate::params::PlanetParams;
use crate::project::{CropPixels, GeoCropBounds};
use crate::solar::{daily_insolation_geom, solar_declination_rad};
use crate::world_state::LayerId;

const SOLAR_CONST_MJ_M2_MIN: f64 = 0.0820;
const LATENT_HEAT_MJ_M2_MM: f64 = 2.45;
const MONTH_SLUGS: [&str; MONTHS_PER_YEAR] = [
    "01_jan", "02_feb", "03_mar", "04_apr", "05_may", "06_jun", "07_jul", "08_aug", "09_sep",
    "10_oct", "11_nov", "12_dec",
];
const MONTH_NUMS: [&str; MONTHS_PER_YEAR] = [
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
    /// Optional completed climate outputs.
    pub climate: Option<&'a SimClimate>,
    /// Optional completed edit-grid classification and hydrology products.
    pub edit_products: Option<&'a EditProducts>,
}

#[derive(Debug, Serialize)]
struct HeightmapSidecar<'a> {
    schema_version: u32,
    world_name: &'a str,
    engine_id: &'a str,
    engine_version: &'a str,
    encoding: &'static str,
    width: usize,
    height: usize,
    min_elevation_m: f32,
    max_elevation_m: f32,
    sea_level_offset_m: f32,
    crop_bounds: GeoCropBounds,
    coordinate_convention: CoordinateConvention,
}

#[derive(Debug, Serialize)]
struct CoordinateConvention {
    layout: &'static str,
    y_axis: &'static str,
    x_axis: &'static str,
    land_threshold: &'static str,
}

impl CoordinateConvention {
    const fn standard() -> Self {
        Self {
            layout: "row_major (y * width + x)",
            y_axis: "y = 0 is North (+90 deg) -> y = height - 1 is South (-90 deg)",
            x_axis: "x = 0 is West (-180 deg) -> x = width - 1 is East (+180 deg), periodic modulo width",
            land_threshold: "effective_elevation_m >= 0.0 is land; < 0.0 is ocean",
        }
    }
}

#[derive(Debug, Serialize)]
struct LookupEntry {
    id: u8,
    code: String,
    rgb: [u8; 3],
}

#[derive(Debug, Serialize)]
struct BundleFileEntry {
    path: String,
    layer: String,
    dtype: &'static str,
    units: &'static str,
    width: usize,
    height: usize,
    min: f32,
    max: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    month: Option<usize>,
}

#[derive(Debug, Serialize)]
struct BundleLookupTables {
    biomes: Vec<LookupEntry>,
    koppen: Vec<LookupEntry>,
    zones: Vec<LookupEntry>,
    water_mask: Vec<LookupEntry>,
    d8_flow_dir: Vec<D8Entry>,
}

#[derive(Debug, Serialize)]
struct D8Entry {
    id: u8,
    direction: &'static str,
    dx: isize,
    dy: isize,
}

#[derive(Debug, Serialize)]
struct GameBundleManifest<'a> {
    schema_version: u32,
    world_name: &'a str,
    engine_id: &'a str,
    engine_version: &'a str,
    edit_width: usize,
    edit_height: usize,
    sim_width: usize,
    sim_height: usize,
    crop_bounds: GeoCropBounds,
    coordinate_convention: CoordinateConvention,
    params: PlanetParams,
    encoding: BundleEncoding,
    monthly_resolution: BundleResolution,
    files: Vec<BundleFileEntry>,
    lookup_tables: BundleLookupTables,
}

#[derive(Debug, Serialize)]
struct MasksManifest<'a> {
    schema_version: u32,
    world_name: &'a str,
    engine_id: &'a str,
    engine_version: &'a str,
    width: usize,
    height: usize,
    crop_bounds: GeoCropBounds,
    files: Vec<String>,
    lookup_tables: BundleLookupTables,
}

/// Abstract output target writing either to a directory on disk or a ZIP stream.
enum OutputSink {
    Directory {
        root: PathBuf,
        written: Vec<String>,
        total_bytes: u64,
    },
    ZipFile {
        writer: ZipWriter<File>,
        written: Vec<String>,
        total_bytes: u64,
    },
    ZipMemory {
        writer: ZipWriter<Cursor<Vec<u8>>>,
        written: Vec<String>,
        total_bytes: u64,
    },
}

impl OutputSink {
    fn new_dir(root: &Path) -> Result<Self, EngineError> {
        fs::create_dir_all(root).map_err(|err| EngineError::ExportFailed {
            detail: format!("failed to create directory `{}`: {err}", root.display()),
        })?;
        Ok(Self::Directory {
            root: root.to_path_buf(),
            written: Vec::new(),
            total_bytes: 0,
        })
    }

    fn new_zip_file(path: &Path) -> Result<Self, EngineError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|err| EngineError::ExportFailed {
                detail: format!("failed to create directory `{}`: {err}", parent.display()),
            })?;
        }
        let file = File::create(path).map_err(|err| EngineError::ExportFailed {
            detail: format!("failed to create `{}`: {err}", path.display()),
        })?;
        Ok(Self::ZipFile {
            writer: ZipWriter::new(file),
            written: Vec::new(),
            total_bytes: 0,
        })
    }

    fn new_zip_memory() -> Self {
        Self::ZipMemory {
            writer: ZipWriter::new(Cursor::new(Vec::new())),
            written: Vec::new(),
            total_bytes: 0,
        }
    }

    fn write_entry(
        &mut self,
        rel_path: &str,
        bytes: &[u8],
        precompressed: bool,
    ) -> Result<(), EngineError> {
        match self {
            Self::Directory {
                root,
                written,
                total_bytes,
            } => {
                let full = root.join(rel_path);
                if let Some(parent) = full.parent() {
                    fs::create_dir_all(parent).map_err(|err| EngineError::ExportFailed {
                        detail: format!(
                            "failed to create subdirectory `{}`: {err}",
                            parent.display()
                        ),
                    })?;
                }
                fs::write(&full, bytes).map_err(|err| EngineError::ExportFailed {
                    detail: format!("failed to write `{}`: {err}", full.display()),
                })?;
                written.push(rel_path.to_string());
                *total_bytes += bytes.len() as u64;
                Ok(())
            }
            Self::ZipFile {
                writer,
                written,
                total_bytes,
            } => {
                let opts = SimpleFileOptions::default().compression_method(if precompressed {
                    CompressionMethod::Stored
                } else {
                    CompressionMethod::Deflated
                });
                writer
                    .start_file(rel_path, opts)
                    .map_err(|err| EngineError::ExportFailed {
                        detail: format!("zip start `{rel_path}` failed: {err}"),
                    })?;
                writer
                    .write_all(bytes)
                    .map_err(|err| EngineError::ExportFailed {
                        detail: format!("zip write `{rel_path}` failed: {err}"),
                    })?;
                written.push(rel_path.to_string());
                *total_bytes += bytes.len() as u64;
                Ok(())
            }
            Self::ZipMemory {
                writer,
                written,
                total_bytes,
            } => {
                let opts = SimpleFileOptions::default().compression_method(if precompressed {
                    CompressionMethod::Stored
                } else {
                    CompressionMethod::Deflated
                });
                writer
                    .start_file(rel_path, opts)
                    .map_err(|err| EngineError::ExportFailed {
                        detail: format!("zip start `{rel_path}` failed: {err}"),
                    })?;
                writer
                    .write_all(bytes)
                    .map_err(|err| EngineError::ExportFailed {
                        detail: format!("zip write `{rel_path}` failed: {err}"),
                    })?;
                written.push(rel_path.to_string());
                *total_bytes += bytes.len() as u64;
                Ok(())
            }
        }
    }

    fn finish_to_report(
        self,
        format: ExportFormat,
        output_path: &Path,
    ) -> Result<ExportReport, EngineError> {
        match self {
            Self::Directory {
                written,
                total_bytes,
                ..
            } => Ok(ExportReport {
                format,
                output_path: output_path.display().to_string(),
                files_written: written,
                total_bytes,
            }),
            Self::ZipFile {
                writer,
                written,
                total_bytes,
            } => {
                writer.finish().map_err(|err| EngineError::ExportFailed {
                    detail: format!("zip finish failed: {err}"),
                })?;
                let zip_len = fs::metadata(output_path).map_or(total_bytes, |m| m.len());
                Ok(ExportReport {
                    format,
                    output_path: output_path.display().to_string(),
                    files_written: written,
                    total_bytes: zip_len,
                })
            }
            Self::ZipMemory { .. } => Err(EngineError::ExportFailed {
                detail: "internal error: memory sink finalized as disk report".to_string(),
            }),
        }
    }

    fn finish_to_bytes(self) -> Result<Vec<u8>, EngineError> {
        match self {
            Self::ZipMemory { writer, .. } => {
                let cursor = writer.finish().map_err(|err| EngineError::ExportFailed {
                    detail: format!("zip finish failed: {err}"),
                })?;
                Ok(cursor.into_inner())
            }
            Self::Directory { .. } | Self::ZipFile { .. } => Err(EngineError::ExportFailed {
                detail: "internal error: disk sink finalized as memory bytes".to_string(),
            }),
        }
    }
}

/// Runs an export request and writes outputs directly to `req.destination_path`.
pub fn export_to_path(
    src: &ExportSource<'_>,
    req: &ExportRequest,
) -> Result<ExportReport, EngineError> {
    if req.destination_path.trim().is_empty() {
        return Err(EngineError::ExportFailed {
            detail: "destination_path must be non-empty".to_string(),
        });
    }
    let dest = PathBuf::from(&req.destination_path);
    let wants_zip = req.as_zip
        || dest
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));

    match req.format {
        ExportFormat::PngRender if !req.include_monthly_sequence => {
            let png = render_single_png(src, req, req.month)?;
            write_single_file(&dest, &png)?;
            let name = dest
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("render.png")
                .to_string();
            Ok(ExportReport {
                format: req.format,
                output_path: dest.display().to_string(),
                files_written: vec![name],
                total_bytes: png.len() as u64,
            })
        }
        ExportFormat::PngRender => {
            let mut sink = if wants_zip {
                OutputSink::new_zip_file(&dest)?
            } else {
                OutputSink::new_dir(&dest)?
            };
            write_monthly_png_sequence(src, req, &mut sink)?;
            sink.finish_to_report(req.format, &dest)
        }
        ExportFormat::Heightmap16Bit => {
            if wants_zip {
                let mut sink = OutputSink::new_zip_file(&dest)?;
                write_heightmap_16bit(src, req, &mut sink, "heightmap.png", "heightmap.json")?;
                sink.finish_to_report(req.format, &dest)
            } else if dest
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
            {
                let (png, sidecar_json) = encode_heightmap_16bit_pair(src, req)?;
                let sidecar_path = dest.with_extension("json");
                write_single_file(&dest, &png)?;
                write_single_file(&sidecar_path, &sidecar_json)?;
                let png_name = dest
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("heightmap.png")
                    .to_string();
                let json_name = sidecar_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("heightmap.json")
                    .to_string();
                Ok(ExportReport {
                    format: req.format,
                    output_path: dest.display().to_string(),
                    files_written: vec![png_name, json_name],
                    total_bytes: (png.len() + sidecar_json.len()) as u64,
                })
            } else {
                let mut sink = OutputSink::new_dir(&dest)?;
                write_heightmap_16bit(src, req, &mut sink, "heightmap.png", "heightmap.json")?;
                sink.finish_to_report(req.format, &dest)
            }
        }
        ExportFormat::CategoricalMasks => {
            let mut sink = if wants_zip {
                OutputSink::new_zip_file(&dest)?
            } else {
                OutputSink::new_dir(&dest)?
            };
            write_categorical_masks(src, req, &mut sink)?;
            sink.finish_to_report(req.format, &dest)
        }
        ExportFormat::GameDataBundle => {
            let mut sink = if wants_zip {
                OutputSink::new_zip_file(&dest)?
            } else {
                OutputSink::new_dir(&dest)?
            };
            write_game_data_bundle(src, req, &mut sink)?;
            sink.finish_to_report(req.format, &dest)
        }
    }
}

/// Runs an export request in memory, returning a single PNG or `.zip` payload ready for browser
/// download.
pub fn export_to_bytes(
    src: &ExportSource<'_>,
    req: &ExportRequest,
) -> Result<ExportBytesResult, EngineError> {
    let slug = sanitize_filename(src.name);
    match req.format {
        ExportFormat::PngRender if !req.include_monthly_sequence => {
            let layer = resolve_render_layer(src, req);
            let png = render_single_png(src, req, req.month)?;
            let suffix = req.month.map_or_else(
                || "annual".to_string(),
                |m| MONTH_SLUGS.get(m).copied().unwrap_or("month").to_string(),
            );
            Ok(ExportBytesResult {
                filename: format!("{slug}_{}_{suffix}.png", layer.as_str()),
                content_type: "image/png",
                bytes: png,
            })
        }
        ExportFormat::PngRender => {
            let layer = resolve_render_layer(src, req);
            let mut sink = OutputSink::new_zip_memory();
            write_monthly_png_sequence(src, req, &mut sink)?;
            Ok(ExportBytesResult {
                filename: format!("{slug}_{}_12mo.zip", layer.as_str()),
                content_type: "application/zip",
                bytes: sink.finish_to_bytes()?,
            })
        }
        ExportFormat::Heightmap16Bit => {
            let mut sink = OutputSink::new_zip_memory();
            write_heightmap_16bit(src, req, &mut sink, "heightmap.png", "heightmap.json")?;
            Ok(ExportBytesResult {
                filename: format!("{slug}_heightmap_16bit.zip"),
                content_type: "application/zip",
                bytes: sink.finish_to_bytes()?,
            })
        }
        ExportFormat::CategoricalMasks => {
            let mut sink = OutputSink::new_zip_memory();
            write_categorical_masks(src, req, &mut sink)?;
            Ok(ExportBytesResult {
                filename: format!("{slug}_masks.zip"),
                content_type: "application/zip",
                bytes: sink.finish_to_bytes()?,
            })
        }
        ExportFormat::GameDataBundle => {
            let mut sink = OutputSink::new_zip_memory();
            write_game_data_bundle(src, req, &mut sink)?;
            Ok(ExportBytesResult {
                filename: format!("{slug}_game_bundle.zip"),
                content_type: "application/zip",
                bytes: sink.finish_to_bytes()?,
            })
        }
    }
}

fn write_single_file(path: &Path, bytes: &[u8]) -> Result<(), EngineError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| EngineError::ExportFailed {
            detail: format!("failed to create directory `{}`: {err}", parent.display()),
        })?;
    }
    fs::write(path, bytes).map_err(|err| EngineError::ExportFailed {
        detail: format!("failed to write `{}`: {err}", path.display()),
    })
}

fn resolve_render_layer(src: &ExportSource<'_>, req: &ExportRequest) -> LayerId {
    req.layer.unwrap_or_else(|| {
        if src.edit_products.is_some() {
            LayerId::Biome
        } else {
            LayerId::Elevation
        }
    })
}

fn resolve_crop(
    req: &ExportRequest,
    grid_w: usize,
    grid_h: usize,
) -> Result<(GeoCropBounds, CropPixels), EngineError> {
    let bounds = req.crop.unwrap_or_else(GeoCropBounds::full_globe);
    let px = bounds.to_pixels(grid_w, grid_h)?;
    Ok((bounds, px))
}

fn write_monthly_png_sequence(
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

fn render_single_png(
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
    let elev = src.effective_edit;
    let (ew, eh) = (elev.width(), elev.height());
    let (_, crop) = resolve_crop(req, ew, eh)?;

    // Prepare optional downscaled scalar grid for Temperature / Precipitation.
    let temp_grid = if layer == LayerId::Temperature {
        let climate = src.climate.ok_or(EngineError::SimulationRequired)?;
        Some(if let Some(m) = month {
            climate.temperature.downscale_month_c(m, elev)?
        } else {
            let mut accum = vec![0.0_f64; ew * eh];
            for m in 0..MONTHS_PER_YEAR {
                let g = climate.temperature.downscale_month_c(m, elev)?;
                for (dst, &v) in accum.iter_mut().zip(g.as_slice()) {
                    *dst += f64::from(v);
                }
            }
            let mean: Vec<f32> = accum
                .into_iter()
                .map(|s| to_f32(s / MONTHS_PER_YEAR as f64))
                .collect();
            Grid::from_vec(ew, eh, mean)?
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
            None => None, // use edit_products.hydrology.annual_precip_mm directly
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
    #[expect(
        clippy::cast_possible_truncation,
        reason = "rendered image dimensions fit in u32"
    )]
    let mut img = RgbImage::new(crop.width as u32, (crop.height + legend_h) as u32);

    let products = src.edit_products;
    let max_discharge = products
        .map_or(1.0_f32, |p| p.hydrology.stats.max_discharge_m3ps)
        .max(1.0);

    for dy in 0..crop.height {
        let y = crop.y0 + dy;
        let lat_deg = elev.lat_deg(y);
        for dx in 0..crop.width {
            let x = (crop.x0 + dx) % ew;
            let e = *elev.get(x, y);
            let is_land = e >= 0.0;

            let mut rgb = match layer {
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
                    let p = if let Some(pg) = precip_grid.as_ref() {
                        *pg.get(x, y)
                    } else {
                        products.map_or(0.0, |pr| *pr.hydrology.annual_precip_mm.get(x, y))
                    };
                    let max_p = if month.is_some() { 350.0 } else { 3200.0 };
                    precip_color(p, max_p)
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
                        let r = products.map_or(0.0, |p| *p.hydrology.annual_runoff_mm.get(x, y));
                        precip_color(r, 1800.0)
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
                _ => elevation_color(e),
            };

            // Directional hillshade on land.
            if req.overlays.hillshade && is_land {
                let shade = compute_hillshade(elev, x, y);
                rgb = scale_rgb(rgb, shade);
            }

            // Emergent lakes overlay.
            if req.overlays.lakes
                && let Some(p) = products
            {
                match *p.hydrology.lake_mask.get(x, y) {
                    1 => rgb = [42, 138, 212],
                    2 => rgb = [54, 174, 178],
                    _ => {}
                }
            }

            // River discharge overlay.
            if req.overlays.rivers
                && is_land
                && let Some(p) = products
            {
                let q = *p.hydrology.discharge_m3ps.get(x, y);
                if q >= 600.0 {
                    let frac = ((q.ln() - 600.0_f32.ln())
                        / (max_discharge.ln() - 600.0_f32.ln() + 1e-4))
                        .clamp(0.25, 1.0);
                    rgb = blend_rgb(rgb, [56, 189, 248], 0.45 + 0.5 * frac);
                }
            }

            // Crisp coastline contour on land cells bordering ocean.
            if req.overlays.coastlines && is_land && touches_ocean(elev, x, y) {
                rgb = blend_rgb(rgb, [14, 22, 34], 0.65);
            }

            #[expect(
                clippy::cast_possible_truncation,
                reason = "crop coordinates fit in u32"
            )]
            img.put_pixel(dx as u32, dy as u32, Rgb(rgb));
        }
    }

    // Optional legend strip at the bottom of the rendered map.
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

    // Draw a centered color ramp bar across the middle 60% of the legend strip.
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
            LayerId::Temperature => temperature_color(-40.0 + t * 80.0),
            LayerId::Precipitation => precip_color(
                t * if month.is_some() { 350.0 } else { 3200.0 },
                if month.is_some() { 350.0 } else { 3200.0 },
            ),
            LayerId::SoilMoisture => soil_moisture_color(t),
            LayerId::Runoff => precip_color(t * 1800.0, 1800.0),
            LayerId::Discharge => discharge_color(10.0_f32.powf(t * 5.0)),
            LayerId::Sst => sst_color(-2.0 + t * 34.0),
            _ => elevation_color(-6000.0 + t * 12500.0),
        };
        for y in bar_y0..bar_y1 {
            #[expect(clippy::cast_possible_truncation, reason = "pixel coords fit in u32")]
            img.put_pixel((bar_x0 + dx) as u32, y as u32, Rgb(rgb));
        }
    }
}

fn encode_heightmap_16bit_pair(
    src: &ExportSource<'_>,
    req: &ExportRequest,
) -> Result<(Vec<u8>, Vec<u8>), EngineError> {
    let elev = src.effective_edit;
    let (ew, eh) = (elev.width(), elev.height());
    let (bounds, crop) = resolve_crop(req, ew, eh)?;

    let (cropped, min_m, max_m) = extract_cropped_f32(elev, crop);
    let png = encode_f32_as_png16(&cropped, crop.width, crop.height, min_m, max_m)?;

    let sidecar = HeightmapSidecar {
        schema_version: 1,
        world_name: src.name,
        engine_id: src.engine_id,
        engine_version: src.engine_version,
        encoding: "uint16_linear_meters",
        width: crop.width,
        height: crop.height,
        min_elevation_m: min_m,
        max_elevation_m: max_m,
        sea_level_offset_m: src.params.sea_level_offset_m,
        crop_bounds: bounds,
        coordinate_convention: CoordinateConvention::standard(),
    };
    let sidecar_json =
        serde_json::to_vec_pretty(&sidecar).map_err(|err| EngineError::ExportFailed {
            detail: format!("failed to serialize heightmap sidecar JSON: {err}"),
        })?;
    Ok((png, sidecar_json))
}

fn write_heightmap_16bit(
    src: &ExportSource<'_>,
    req: &ExportRequest,
    sink: &mut OutputSink,
    png_name: &str,
    json_name: &str,
) -> Result<(), EngineError> {
    let (png, sidecar_json) = encode_heightmap_16bit_pair(src, req)?;
    sink.write_entry(png_name, &png, true)?;
    sink.write_entry(json_name, &sidecar_json, false)?;
    Ok(())
}

fn write_categorical_masks(
    src: &ExportSource<'_>,
    req: &ExportRequest,
    sink: &mut OutputSink,
) -> Result<(), EngineError> {
    let products = src.edit_products.ok_or(EngineError::SimulationRequired)?;
    let elev = src.effective_edit;
    let (ew, eh) = (elev.width(), elev.height());
    let (bounds, crop) = resolve_crop(req, ew, eh)?;

    let biome_raw = extract_cropped_u8(&products.classification.biome, crop);
    let koppen_raw = extract_cropped_u8(&products.classification.koppen, crop);
    let water_raw = build_water_mask_cropped(elev, &products.hydrology.lake_mask, crop);
    let river_raw = build_river_mask_cropped(&products.hydrology.discharge_m3ps, crop, 600.0);

    sink.write_entry(
        "biome_mask.png",
        &encode_u8_as_png8(&biome_raw, crop.width, crop.height)?,
        true,
    )?;
    sink.write_entry(
        "koppen_mask.png",
        &encode_u8_as_png8(&koppen_raw, crop.width, crop.height)?,
        true,
    )?;
    sink.write_entry(
        "land_sea_lake_mask.png",
        &encode_u8_as_png8(&water_raw, crop.width, crop.height)?,
        true,
    )?;
    sink.write_entry(
        "river_network_mask.png",
        &encode_u8_as_png8(&river_raw, crop.width, crop.height)?,
        true,
    )?;

    let manifest = MasksManifest {
        schema_version: 1,
        world_name: src.name,
        engine_id: src.engine_id,
        engine_version: src.engine_version,
        width: crop.width,
        height: crop.height,
        crop_bounds: bounds,
        files: vec![
            "biome_mask.png".to_string(),
            "koppen_mask.png".to_string(),
            "land_sea_lake_mask.png".to_string(),
            "river_network_mask.png".to_string(),
        ],
        lookup_tables: build_lookup_tables(),
    };
    let manifest_bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|err| EngineError::ExportFailed {
            detail: format!("failed to serialize masks manifest: {err}"),
        })?;
    sink.write_entry("masks_manifest.json", &manifest_bytes, false)?;
    Ok(())
}

fn write_game_data_bundle(
    src: &ExportSource<'_>,
    req: &ExportRequest,
    sink: &mut OutputSink,
) -> Result<(), EngineError> {
    let climate = src.climate.ok_or(EngineError::SimulationRequired)?;
    let products = src.edit_products.ok_or(EngineError::SimulationRequired)?;
    let elev = src.effective_edit;
    let (ew, eh) = (elev.width(), elev.height());
    let (sw, sh) = (
        climate.sim_elevation_m.width(),
        climate.sim_elevation_m.height(),
    );

    let (bounds, edit_crop) = resolve_crop(req, ew, eh)?;
    let sim_crop = bounds.to_pixels(sw, sh)?;

    let mut files: Vec<BundleFileEntry> = Vec::new();

    // 1. Static edit-grid layers
    {
        let (elev_data, min_m, max_m) = extract_cropped_f32(elev, edit_crop);
        write_f32_bundle_layer(
            sink,
            &mut files,
            "static/elevation",
            "elevation",
            "m",
            &elev_data,
            edit_crop.width,
            edit_crop.height,
            min_m,
            max_m,
            None,
            req.bundle_encoding,
        )?;
    }

    let water_mask = build_water_mask_cropped(elev, &products.hydrology.lake_mask, edit_crop);
    write_u8_bundle_layer(
        sink,
        &mut files,
        "static/land_ocean_lake_mask",
        "land_ocean_lake_mask",
        "id",
        &water_mask,
        edit_crop.width,
        edit_crop.height,
        None,
        req.bundle_encoding,
    )?;

    let biome = extract_cropped_u8(&products.classification.biome, edit_crop);
    write_u8_bundle_layer(
        sink,
        &mut files,
        "static/biome",
        "biome",
        "id",
        &biome,
        edit_crop.width,
        edit_crop.height,
        None,
        req.bundle_encoding,
    )?;

    let koppen = extract_cropped_u8(&products.classification.koppen, edit_crop);
    write_u8_bundle_layer(
        sink,
        &mut files,
        "static/koppen",
        "koppen",
        "id",
        &koppen,
        edit_crop.width,
        edit_crop.height,
        None,
        req.bundle_encoding,
    )?;

    let zone = extract_cropped_u8(&products.classification.zone, edit_crop);
    write_u8_bundle_layer(
        sink,
        &mut files,
        "static/zone",
        "zone",
        "id",
        &zone,
        edit_crop.width,
        edit_crop.height,
        None,
        req.bundle_encoding,
    )?;

    {
        let (q_data, q_min, q_max) =
            extract_cropped_f32(&products.hydrology.discharge_m3ps, edit_crop);
        write_f32_bundle_layer(
            sink,
            &mut files,
            "static/discharge",
            "discharge",
            "m3/s",
            &q_data,
            edit_crop.width,
            edit_crop.height,
            q_min,
            q_max,
            None,
            req.bundle_encoding,
        )?;
    }

    let flow_dir = extract_cropped_u8(&products.hydrology.flow_dir, edit_crop);
    write_u8_bundle_layer(
        sink,
        &mut files,
        "static/flow_dir",
        "flow_dir",
        "d8_id",
        &flow_dir,
        edit_crop.width,
        edit_crop.height,
        None,
        req.bundle_encoding,
    )?;

    if req.include_rivers_json {
        let network = products.hydrology.extract_river_polylines(600.0);
        let rivers_bytes =
            serde_json::to_vec_pretty(&network).map_err(|err| EngineError::ExportFailed {
                detail: format!("failed to serialize rivers.json: {err}"),
            })?;
        sink.write_entry("static/rivers.json", &rivers_bytes, false)?;
    }

    // 2. User-selectable 12-month layers streamed month-by-month to disk to bound peak RAM.
    if !req.monthly_layers.is_empty() {
        let wants = |layer: ExportMonthlyLayer| req.monthly_layers.contains(&layer);
        let needs_soil_or_runoff =
            wants(ExportMonthlyLayer::SoilMoisture) || wants(ExportMonthlyLayer::Runoff);

        let target_grid: &Grid<f32> = match req.bundle_resolution {
            BundleResolution::EditGrid => elev,
            BundleResolution::SimGrid => &climate.sim_elevation_m,
        };
        let target_crop = match req.bundle_resolution {
            BundleResolution::EditGrid => edit_crop,
            BundleResolution::SimGrid => sim_crop,
        };

        // If monthly soil moisture or runoff is requested, spin up the 1-cell Oudin bucket
        // state for 1 year before streaming year 2 month-by-month into output files.
        let mut soil_storage = if needs_soil_or_runoff {
            Some(spinup_soil_bucket(
                climate,
                target_grid,
                src.params,
                &HydrologyConfig::default(),
            )?)
        } else {
            None
        };

        let hydro_cfg = HydrologyConfig::default();

        for (m, num) in MONTH_NUMS.iter().enumerate() {
            let need_temp = wants(ExportMonthlyLayer::Temperature) || needs_soil_or_runoff;
            let need_precip = wants(ExportMonthlyLayer::Precipitation) || needs_soil_or_runoff;

            let month_temp_grid = if need_temp {
                Some(match req.bundle_resolution {
                    BundleResolution::EditGrid => climate.temperature.downscale_month_c(m, elev)?,
                    BundleResolution::SimGrid => {
                        climate.temperature.surface_temp_monthly_c[m].clone()
                    }
                })
            } else {
                None
            };

            let month_precip_grid = if need_precip {
                Some(match req.bundle_resolution {
                    BundleResolution::EditGrid => {
                        climate.moisture.downscale_precip_month_mm(m, elev)?
                    }
                    BundleResolution::SimGrid => {
                        climate.moisture.precip_synoptic_monthly_mm[m].clone()
                    }
                })
            } else {
                None
            };

            if wants(ExportMonthlyLayer::Temperature)
                && let Some(tg) = month_temp_grid.as_ref()
            {
                let (data, min_v, max_v) = extract_cropped_f32(tg, target_crop);
                write_f32_bundle_layer(
                    sink,
                    &mut files,
                    &format!("monthly/{num}/temperature"),
                    "temperature",
                    "degC",
                    &data,
                    target_crop.width,
                    target_crop.height,
                    min_v,
                    max_v,
                    Some(m),
                    req.bundle_encoding,
                )?;
            }

            if wants(ExportMonthlyLayer::Precipitation)
                && let Some(pg) = month_precip_grid.as_ref()
            {
                let (data, min_v, max_v) = extract_cropped_f32(pg, target_crop);
                write_f32_bundle_layer(
                    sink,
                    &mut files,
                    &format!("monthly/{num}/precipitation"),
                    "precipitation",
                    "mm/month",
                    &data,
                    target_crop.width,
                    target_crop.height,
                    min_v,
                    max_v,
                    Some(m),
                    req.bundle_encoding,
                )?;
            }

            if let (Some(storage), Some(tg), Some(pg)) = (
                soil_storage.as_mut(),
                month_temp_grid.as_ref(),
                month_precip_grid.as_ref(),
            ) {
                let (sm_grid, runoff_grid) = step_soil_bucket_month(
                    storage,
                    target_grid,
                    tg,
                    pg,
                    m,
                    src.params,
                    &hydro_cfg,
                )?;
                if wants(ExportMonthlyLayer::SoilMoisture) {
                    let (data, min_v, max_v) = extract_cropped_f32(&sm_grid, target_crop);
                    write_f32_bundle_layer(
                        sink,
                        &mut files,
                        &format!("monthly/{num}/soil_moisture"),
                        "soil_moisture",
                        "0..1",
                        &data,
                        target_crop.width,
                        target_crop.height,
                        min_v,
                        max_v,
                        Some(m),
                        req.bundle_encoding,
                    )?;
                }
                if wants(ExportMonthlyLayer::Runoff) {
                    let (data, min_v, max_v) = extract_cropped_f32(&runoff_grid, target_crop);
                    write_f32_bundle_layer(
                        sink,
                        &mut files,
                        &format!("monthly/{num}/runoff"),
                        "runoff",
                        "mm/month",
                        &data,
                        target_crop.width,
                        target_crop.height,
                        min_v,
                        max_v,
                        Some(m),
                        req.bundle_encoding,
                    )?;
                }
            }

            if wants(ExportMonthlyLayer::WindU) {
                let (data, min_v, max_v) = sample_sim_field_to_target(
                    &climate.atmosphere.wind_u_monthly_mps[m],
                    target_grid,
                    target_crop,
                    req.bundle_resolution,
                );
                write_f32_bundle_layer(
                    sink,
                    &mut files,
                    &format!("monthly/{num}/wind_u"),
                    "wind_u",
                    "m/s",
                    &data,
                    target_crop.width,
                    target_crop.height,
                    min_v,
                    max_v,
                    Some(m),
                    req.bundle_encoding,
                )?;
            }

            if wants(ExportMonthlyLayer::WindV) {
                let (data, min_v, max_v) = sample_sim_field_to_target(
                    &climate.atmosphere.wind_v_monthly_mps[m],
                    target_grid,
                    target_crop,
                    req.bundle_resolution,
                );
                write_f32_bundle_layer(
                    sink,
                    &mut files,
                    &format!("monthly/{num}/wind_v"),
                    "wind_v",
                    "m/s",
                    &data,
                    target_crop.width,
                    target_crop.height,
                    min_v,
                    max_v,
                    Some(m),
                    req.bundle_encoding,
                )?;
            }

            if wants(ExportMonthlyLayer::Sst) || wants(ExportMonthlyLayer::SeaIceMask) {
                let (sst_data, min_v, max_v) = sample_sim_field_to_target(
                    &climate.ocean.sst_monthly_c[m],
                    target_grid,
                    target_crop,
                    req.bundle_resolution,
                );
                if wants(ExportMonthlyLayer::Sst) {
                    write_f32_bundle_layer(
                        sink,
                        &mut files,
                        &format!("monthly/{num}/sst"),
                        "sst",
                        "degC",
                        &sst_data,
                        target_crop.width,
                        target_crop.height,
                        min_v,
                        max_v,
                        Some(m),
                        req.bundle_encoding,
                    )?;
                }
                if wants(ExportMonthlyLayer::SeaIceMask) {
                    let (elev_data, _, _) = extract_cropped_f32(target_grid, target_crop);
                    let ice: Vec<u8> = sst_data
                        .iter()
                        .zip(elev_data.iter())
                        .map(|(&sst, &e)| u8::from(e < 0.0 && sst <= SEAWATER_FREEZING_C))
                        .collect();
                    write_u8_bundle_layer(
                        sink,
                        &mut files,
                        &format!("monthly/{num}/sea_ice_mask"),
                        "sea_ice_mask",
                        "bool_u8",
                        &ice,
                        target_crop.width,
                        target_crop.height,
                        Some(m),
                        req.bundle_encoding,
                    )?;
                }
            }

            if wants(ExportMonthlyLayer::OceanCurrentU) {
                let (data, min_v, max_v) = sample_sim_field_to_target(
                    &climate.ocean.current_u_mps,
                    target_grid,
                    target_crop,
                    req.bundle_resolution,
                );
                write_f32_bundle_layer(
                    sink,
                    &mut files,
                    &format!("monthly/{num}/ocean_current_u"),
                    "ocean_current_u",
                    "m/s",
                    &data,
                    target_crop.width,
                    target_crop.height,
                    min_v,
                    max_v,
                    Some(m),
                    req.bundle_encoding,
                )?;
            }

            if wants(ExportMonthlyLayer::OceanCurrentV) {
                let (data, min_v, max_v) = sample_sim_field_to_target(
                    &climate.ocean.current_v_mps,
                    target_grid,
                    target_crop,
                    req.bundle_resolution,
                );
                write_f32_bundle_layer(
                    sink,
                    &mut files,
                    &format!("monthly/{num}/ocean_current_v"),
                    "ocean_current_v",
                    "m/s",
                    &data,
                    target_crop.width,
                    target_crop.height,
                    min_v,
                    max_v,
                    Some(m),
                    req.bundle_encoding,
                )?;
            }
        }
    }

    let manifest = GameBundleManifest {
        schema_version: 1,
        world_name: src.name,
        engine_id: src.engine_id,
        engine_version: src.engine_version,
        edit_width: edit_crop.width,
        edit_height: edit_crop.height,
        sim_width: sim_crop.width,
        sim_height: sim_crop.height,
        crop_bounds: bounds,
        coordinate_convention: CoordinateConvention::standard(),
        params: src.params,
        encoding: req.bundle_encoding,
        monthly_resolution: req.bundle_resolution,
        files,
        lookup_tables: build_lookup_tables(),
    };
    let manifest_bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|err| EngineError::ExportFailed {
            detail: format!("failed to serialize game bundle manifest.json: {err}"),
        })?;
    sink.write_entry("manifest.json", &manifest_bytes, false)?;
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "explicit metadata fields needed for manifest entry registration"
)]
fn write_f32_bundle_layer(
    sink: &mut OutputSink,
    files: &mut Vec<BundleFileEntry>,
    stem: &str,
    layer: &str,
    units: &'static str,
    data: &[f32],
    width: usize,
    height: usize,
    min: f32,
    max: f32,
    month: Option<usize>,
    encoding: BundleEncoding,
) -> Result<(), EngineError> {
    match encoding {
        BundleEncoding::RawBinary => {
            let path = format!("{stem}.f32.bin");
            let mut bytes = Vec::with_capacity(data.len() * 4);
            for &v in data {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            sink.write_entry(&path, &bytes, false)?;
            files.push(BundleFileEntry {
                path,
                layer: layer.to_string(),
                dtype: "f32_le",
                units,
                width,
                height,
                min,
                max,
                month,
            });
        }
        BundleEncoding::Png16Bit => {
            let path = format!("{stem}.png");
            let png = encode_f32_as_png16(data, width, height, min, max)?;
            sink.write_entry(&path, &png, true)?;
            files.push(BundleFileEntry {
                path,
                layer: layer.to_string(),
                dtype: "u16_png_normalized",
                units,
                width,
                height,
                min,
                max,
                month,
            });
        }
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "explicit metadata fields needed for manifest entry registration"
)]
fn write_u8_bundle_layer(
    sink: &mut OutputSink,
    files: &mut Vec<BundleFileEntry>,
    stem: &str,
    layer: &str,
    units: &'static str,
    data: &[u8],
    width: usize,
    height: usize,
    month: Option<usize>,
    encoding: BundleEncoding,
) -> Result<(), EngineError> {
    let min = f32::from(data.iter().copied().min().unwrap_or(0));
    let max = f32::from(data.iter().copied().max().unwrap_or(0));
    match encoding {
        BundleEncoding::RawBinary => {
            let path = format!("{stem}.u8.bin");
            sink.write_entry(&path, data, false)?;
            files.push(BundleFileEntry {
                path,
                layer: layer.to_string(),
                dtype: "u8",
                units,
                width,
                height,
                min,
                max,
                month,
            });
        }
        BundleEncoding::Png16Bit => {
            let path = format!("{stem}.png");
            let png = encode_u8_as_png8(data, width, height)?;
            sink.write_entry(&path, &png, true)?;
            files.push(BundleFileEntry {
                path,
                layer: layer.to_string(),
                dtype: "u8_png_id",
                units,
                width,
                height,
                min,
                max,
                month,
            });
        }
    }
    Ok(())
}

fn spinup_soil_bucket(
    climate: &SimClimate,
    target_elev: &Grid<f32>,
    params: PlanetParams,
    cfg: &HydrologyConfig,
) -> Result<Vec<f32>, EngineError> {
    let mut storage = vec![to_f32(cfg.soil_capacity_mm * 0.5); target_elev.len()];
    let is_sim = target_elev.width() == climate.sim_elevation_m.width()
        && target_elev.height() == climate.sim_elevation_m.height();

    for m in 0..MONTHS_PER_YEAR {
        let tg = if is_sim {
            climate.temperature.surface_temp_monthly_c[m].clone()
        } else {
            climate.temperature.downscale_month_c(m, target_elev)?
        };
        let pg = if is_sim {
            climate.moisture.precip_synoptic_monthly_mm[m].clone()
        } else {
            climate.moisture.downscale_precip_month_mm(m, target_elev)?
        };
        let _ = step_soil_bucket_month(&mut storage, target_elev, &tg, &pg, m, params, cfg)?;
    }
    Ok(storage)
}

fn step_soil_bucket_month(
    storage_mm: &mut [f32],
    elev: &Grid<f32>,
    temp_c: &Grid<f32>,
    precip_mm: &Grid<f32>,
    month: usize,
    params: PlanetParams,
    cfg: &HydrologyConfig,
) -> Result<(Grid<f32>, Grid<f32>), EngineError> {
    let (w, h) = (elev.width(), elev.height());
    let mut sm_out = vec![0.0_f32; w * h];
    let mut runoff_out = vec![0.0_f32; w * h];

    let decl = solar_declination_rad(month, params.axial_tilt_deg, 0.0);
    let cap = cfg.soil_capacity_mm.max(1.0);
    let storm_frac = cfg.direct_stormflow_fraction.clamp(0.0, 1.0);

    for y in 0..h {
        let lat_rad = elev.lat_deg(y).to_radians();
        let geom = daily_insolation_geom(lat_rad, decl);
        let r_e_mj_m2_day = (1440.0 / std::f64::consts::PI) * SOLAR_CONST_MJ_M2_MIN * geom;
        let pet_scale = (r_e_mj_m2_day / LATENT_HEAT_MJ_M2_MM) * DAYS_PER_MONTH;

        for x in 0..w {
            let idx = y * w + x;
            let e = elev.as_slice()[idx];
            if e < 0.0 {
                storage_mm[idx] = 0.0;
                sm_out[idx] = 0.0;
                runoff_out[idx] = 0.0;
                continue;
            }
            let t = f64::from(temp_c.as_slice()[idx]);
            let p = f64::from(precip_mm.as_slice()[idx]).max(0.0);
            let pet = if t + 5.0 > 0.0 {
                (pet_scale * ((t + 5.0) / 100.0)).max(0.0)
            } else {
                0.0
            };

            let s_prev = f64::from(storage_mm[idx]).clamp(0.0, cap);
            let (s_next, runoff) = if p >= pet {
                let surplus = p - pet;
                let direct = surplus * storm_frac;
                let infil = surplus - direct;
                let new_s = s_prev + infil;
                if new_s > cap {
                    (cap, direct + (new_s - cap))
                } else {
                    (new_s, direct)
                }
            } else {
                let deficit = pet - p;
                let et_soil = deficit * (s_prev / cap);
                ((s_prev - et_soil).max(0.0), 0.0)
            };

            storage_mm[idx] = to_f32(s_next);
            sm_out[idx] = to_f32((s_next / cap).clamp(0.0, 1.0));
            runoff_out[idx] = to_f32(runoff.max(0.0));
        }
    }

    Ok((
        Grid::from_vec(w, h, sm_out)?,
        Grid::from_vec(w, h, runoff_out)?,
    ))
}

fn sample_sim_field_to_target(
    sim_grid: &Grid<f32>,
    target_grid: &Grid<f32>,
    crop: CropPixels,
    resolution: BundleResolution,
) -> (Vec<f32>, f32, f32) {
    match resolution {
        BundleResolution::SimGrid => extract_cropped_f32(sim_grid, crop),
        BundleResolution::EditGrid => {
            let tw = target_grid.width();
            let mut out = Vec::with_capacity(crop.width * crop.height);
            let mut min_v = f32::INFINITY;
            let mut max_v = f32::NEG_INFINITY;
            for dy in 0..crop.height {
                let y = crop.y0 + dy;
                let lat = target_grid.lat_deg(y);
                for dx in 0..crop.width {
                    let x = (crop.x0 + dx) % tw;
                    let lon = target_grid.lon_deg(x);
                    let v = sim_grid.sample_bilinear(lat, lon);
                    min_v = min_v.min(v);
                    max_v = max_v.max(v);
                    out.push(v);
                }
            }
            if !min_v.is_finite() {
                min_v = 0.0;
                max_v = 0.0;
            }
            (out, min_v, max_v)
        }
    }
}

fn extract_cropped_f32(grid: &Grid<f32>, crop: CropPixels) -> (Vec<f32>, f32, f32) {
    let gw = grid.width();
    let mut out = Vec::with_capacity(crop.width * crop.height);
    let mut min_v = f32::INFINITY;
    let mut max_v = f32::NEG_INFINITY;
    for dy in 0..crop.height {
        let y = crop.y0 + dy;
        for dx in 0..crop.width {
            let x = (crop.x0 + dx) % gw;
            let v = *grid.get(x, y);
            min_v = min_v.min(v);
            max_v = max_v.max(v);
            out.push(v);
        }
    }
    if !min_v.is_finite() {
        min_v = 0.0;
        max_v = 0.0;
    }
    (out, min_v, max_v)
}

fn extract_cropped_u8(grid: &Grid<u8>, crop: CropPixels) -> Vec<u8> {
    let gw = grid.width();
    let mut out = Vec::with_capacity(crop.width * crop.height);
    for dy in 0..crop.height {
        let y = crop.y0 + dy;
        for dx in 0..crop.width {
            let x = (crop.x0 + dx) % gw;
            out.push(*grid.get(x, y));
        }
    }
    out
}

fn build_water_mask_cropped(elev: &Grid<f32>, lake_mask: &Grid<u8>, crop: CropPixels) -> Vec<u8> {
    let gw = elev.width();
    let mut out = Vec::with_capacity(crop.width * crop.height);
    for dy in 0..crop.height {
        let y = crop.y0 + dy;
        for dx in 0..crop.width {
            let x = (crop.x0 + dx) % gw;
            let e = *elev.get(x, y);
            let id = if e < 0.0 {
                0 // Ocean
            } else {
                match LakeKind::from_id(*lake_mask.get(x, y)).unwrap_or(LakeKind::None) {
                    LakeKind::None => 1,       // Land
                    LakeKind::Freshwater => 2, // Freshwater lake
                    LakeKind::Endorheic => 3,  // Endorheic lake
                }
            };
            out.push(id);
        }
    }
    out
}

fn build_river_mask_cropped(
    discharge: &Grid<f32>,
    crop: CropPixels,
    min_discharge_m3ps: f32,
) -> Vec<u8> {
    let gw = discharge.width();
    let mut out = Vec::with_capacity(crop.width * crop.height);
    for dy in 0..crop.height {
        let y = crop.y0 + dy;
        for dx in 0..crop.width {
            let x = (crop.x0 + dx) % gw;
            let q = *discharge.get(x, y);
            let val = if q < min_discharge_m3ps {
                0
            } else {
                let norm = ((q.ln() - min_discharge_m3ps.ln()) / 8.0).clamp(0.0, 1.0);
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "clamped u8 intensity in 64..=255"
                )]
                let scaled = (64.0 + norm * 191.0).round() as u8;
                scaled
            };
            out.push(val);
        }
    }
    out
}

fn encode_f32_as_png16(
    data: &[f32],
    width: usize,
    height: usize,
    min_v: f32,
    max_v: f32,
) -> Result<Vec<u8>, EngineError> {
    let span = f64::from(max_v - min_v);
    let mut pixels = Vec::with_capacity(data.len());
    for &v in data {
        let norm = if span > 1e-9 {
            ((f64::from(v) - f64::from(min_v)) / span).clamp(0.0, 1.0)
        } else {
            0.0
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped 16-bit normalized pixel value in 0..=65535"
        )]
        let q = (norm * f64::from(u16::MAX)).round() as u16;
        pixels.push(q);
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "grid dimensions fit in u32"
    )]
    let img: ImageBuffer<Luma<u16>, Vec<u16>> =
        ImageBuffer::from_raw(width as u32, height as u32, pixels).ok_or_else(|| {
            EngineError::ExportFailed {
                detail: "failed to construct 16-bit grayscale image buffer".to_string(),
            }
        })?;
    let mut cursor = Cursor::new(Vec::new());
    img.write_to(&mut cursor, ImageFormat::Png)
        .map_err(|err| EngineError::ExportFailed {
            detail: format!("failed to encode 16-bit PNG: {err}"),
        })?;
    Ok(cursor.into_inner())
}

fn encode_u8_as_png8(data: &[u8], width: usize, height: usize) -> Result<Vec<u8>, EngineError> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "grid dimensions fit in u32"
    )]
    let img = GrayImage::from_raw(width as u32, height as u32, data.to_vec()).ok_or_else(|| {
        EngineError::ExportFailed {
            detail: "failed to construct 8-bit mask image buffer".to_string(),
        }
    })?;
    let mut cursor = Cursor::new(Vec::new());
    img.write_to(&mut cursor, ImageFormat::Png)
        .map_err(|err| EngineError::ExportFailed {
            detail: format!("failed to encode 8-bit PNG: {err}"),
        })?;
    Ok(cursor.into_inner())
}

fn encode_rgb_png(img: &RgbImage) -> Result<Vec<u8>, EngineError> {
    let mut cursor = Cursor::new(Vec::new());
    img.write_to(&mut cursor, ImageFormat::Png)
        .map_err(|err| EngineError::ExportFailed {
            detail: format!("failed to encode RGB PNG: {err}"),
        })?;
    Ok(cursor.into_inner())
}

fn build_lookup_tables() -> BundleLookupTables {
    let biomes = (0..=Biome::MAX_ID)
        .filter_map(|id| {
            Biome::from_id(id).map(|b| LookupEntry {
                id,
                code: b.code().to_string(),
                rgb: biome_color(id),
            })
        })
        .collect();

    let koppen = (0..=KoppenClass::MAX_ID)
        .filter_map(|id| {
            KoppenClass::from_id(id).map(|k| LookupEntry {
                id,
                code: k.code().to_string(),
                rgb: koppen_color(id),
            })
        })
        .collect();

    let zones = (0..=ClimateZone::MAX_ID)
        .filter_map(|id| {
            ClimateZone::from_id(id).map(|z| LookupEntry {
                id,
                code: z.code().to_string(),
                rgb: zone_color(id),
            })
        })
        .collect();

    let water_mask = vec![
        LookupEntry {
            id: 0,
            code: "OCEAN".to_string(),
            rgb: [18, 52, 102],
        },
        LookupEntry {
            id: 1,
            code: "LAND".to_string(),
            rgb: [120, 166, 92],
        },
        LookupEntry {
            id: 2,
            code: "FRESHWATER_LAKE".to_string(),
            rgb: [42, 138, 212],
        },
        LookupEntry {
            id: 3,
            code: "ENDORHEIC_LAKE".to_string(),
            rgb: [54, 174, 178],
        },
    ];

    let d8_flow_dir = vec![
        D8Entry {
            id: 0,
            direction: "N",
            dx: 0,
            dy: -1,
        },
        D8Entry {
            id: 1,
            direction: "NE",
            dx: 1,
            dy: -1,
        },
        D8Entry {
            id: 2,
            direction: "E",
            dx: 1,
            dy: 0,
        },
        D8Entry {
            id: 3,
            direction: "SE",
            dx: 1,
            dy: 1,
        },
        D8Entry {
            id: 4,
            direction: "S",
            dx: 0,
            dy: 1,
        },
        D8Entry {
            id: 5,
            direction: "SW",
            dx: -1,
            dy: 1,
        },
        D8Entry {
            id: 6,
            direction: "W",
            dx: -1,
            dy: 0,
        },
        D8Entry {
            id: 7,
            direction: "NW",
            dx: -1,
            dy: -1,
        },
        D8Entry {
            id: 255,
            direction: "SINK_OR_OCEAN",
            dx: 0,
            dy: 0,
        },
    ];

    BundleLookupTables {
        biomes,
        koppen,
        zones,
        water_mask,
        d8_flow_dir,
    }
}

fn sanitize_filename(name: &str) -> String {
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

// ---------------------------------------------------------------------------
// Cartographic colorscales & hillshading for visual PNG renders
// ---------------------------------------------------------------------------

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

    // NW light direction normalized: (-0.52, -0.52, 0.678)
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

fn scale_rgb(rgb: [u8; 3], factor: f32) -> [u8; 3] {
    [
        clamp_u8(f32::from(rgb[0]) * factor),
        clamp_u8(f32::from(rgb[1]) * factor),
        clamp_u8(f32::from(rgb[2]) * factor),
    ]
}

fn blend_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        clamp_u8(f32::from(a[0]) * (1.0 - t) + f32::from(b[0]) * t),
        clamp_u8(f32::from(a[1]) * (1.0 - t) + f32::from(b[1]) * t),
        clamp_u8(f32::from(a[2]) * (1.0 - t) + f32::from(b[2]) * t),
    ]
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped byte channel in 0..=255"
)]
const fn clamp_u8(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

fn sample_ramp(stops: &[(f32, [u8; 3])], val: f32) -> [u8; 3] {
    if val <= stops[0].0 {
        return stops[0].1;
    }
    for win in stops.windows(2) {
        let (x0, c0) = win[0];
        let (x1, c1) = win[1];
        if val <= x1 {
            let t = ((val - x0) / (x1 - x0).max(1e-6)).clamp(0.0, 1.0);
            return blend_rgb(c0, c1, t);
        }
    }
    stops[stops.len() - 1].1
}

fn ocean_tint(elev_m: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 4] = [
        (-6000.0, [11, 27, 56]),
        (-3000.0, [17, 46, 86]),
        (-800.0, [28, 76, 122]),
        (0.0, [48, 114, 152]),
    ];
    sample_ramp(&STOPS, elev_m)
}

fn elevation_color(elev_m: f32) -> [u8; 3] {
    if elev_m < 0.0 {
        const OCEAN: [(f32, [u8; 3]); 5] = [
            (-6000.0, [10, 26, 58]),
            (-3500.0, [18, 52, 102]),
            (-1500.0, [32, 92, 148]),
            (-250.0, [68, 144, 188]),
            (0.0, [122, 192, 214]),
        ];
        sample_ramp(&OCEAN, elev_m)
    } else {
        const LAND: [(f32, [u8; 3]); 7] = [
            (0.0, [64, 128, 72]),
            (350.0, [120, 166, 92]),
            (1000.0, [196, 188, 118]),
            (2000.0, [178, 134, 86]),
            (3400.0, [138, 96, 72]),
            (4800.0, [168, 164, 166]),
            (6500.0, [246, 248, 252]),
        ];
        sample_ramp(&LAND, elev_m)
    }
}

fn temperature_color(temp_c: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 8] = [
        (-40.0, [28, 36, 120]),
        (-20.0, [44, 92, 192]),
        (-5.0, [74, 164, 218]),
        (5.0, [118, 204, 168]),
        (15.0, [212, 224, 112]),
        (24.0, [246, 166, 68]),
        (32.0, [224, 76, 48]),
        (42.0, [138, 18, 42]),
    ];
    sample_ramp(&STOPS, temp_c)
}

fn precip_color(mm: f32, max_mm: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 6] = [
        (0.0, [214, 190, 144]),
        (0.12, [186, 206, 136]),
        (0.30, [96, 180, 142]),
        (0.55, [48, 138, 182]),
        (0.80, [32, 82, 162]),
        (1.0, [46, 36, 118]),
    ];
    let norm = (mm / max_mm.max(1.0)).clamp(0.0, 1.0);
    sample_ramp(&STOPS, norm)
}

fn soil_moisture_color(sm: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 5] = [
        (0.0, [196, 152, 102]),
        (0.25, [192, 186, 114]),
        (0.5, [106, 174, 116]),
        (0.75, [46, 142, 146]),
        (1.0, [26, 86, 138]),
    ];
    sample_ramp(&STOPS, sm.clamp(0.0, 1.0))
}

fn discharge_color(q: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 4] = [
        (0.0, [42, 72, 104]),
        (0.35, [46, 138, 192]),
        (0.7, [82, 202, 242]),
        (1.0, [224, 248, 255]),
    ];
    if q < 50.0 {
        return [32, 42, 54];
    }
    let norm = ((q.ln() - 50.0_f32.ln()) / 9.0).clamp(0.0, 1.0);
    sample_ramp(&STOPS, norm)
}

fn sst_color(temp_c: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 8] = [
        (-1.75, [34, 44, 118]),
        (3.0, [28, 88, 168]),
        (9.0, [36, 152, 188]),
        (15.0, [74, 192, 146]),
        (20.0, [196, 216, 88]),
        (25.0, [242, 156, 52]),
        (29.0, [218, 66, 42]),
        (32.0, [138, 18, 42]),
    ];
    if temp_c <= SEAWATER_FREEZING_C {
        return [216, 236, 250];
    }
    sample_ramp(&STOPS, temp_c)
}

const fn biome_color(id: u8) -> [u8; 3] {
    match id {
        0 => [18, 52, 102],
        1 => [236, 244, 250],  // Ice Sheet
        2 => [146, 164, 148],  // Tundra
        3 => [58, 106, 88],    // Boreal Forest
        4 => [36, 118, 96],    // Temperate Rainforest
        5 => [76, 148, 78],    // Temperate Deciduous Forest
        6 => [174, 194, 102],  // Temperate Grassland
        7 => [184, 156, 78],   // Mediterranean
        8 => [198, 166, 98],   // Subtropical Scrub
        9 => [196, 184, 82],   // Savanna
        10 => [74, 156, 72],   // Tropical Seasonal Forest
        11 => [24, 116, 58],   // Tropical Rainforest
        12 => [232, 196, 134], // Hot Desert
        13 => [198, 178, 144], // Cold Desert
        14 => [156, 148, 154], // Alpine
        _ => [128, 128, 128],
    }
}

const fn zone_color(id: u8) -> [u8; 3] {
    match id {
        0 => [18, 52, 102],
        1 => [0, 104, 55],
        2 => [49, 163, 84],
        3 => [120, 198, 121],
        4 => [230, 85, 13],
        5 => [253, 174, 107],
        6 => [245, 166, 35],
        7 => [222, 196, 120],
        8 => [212, 200, 62],
        9 => [152, 212, 92],
        10 => [82, 176, 92],
        11 => [72, 156, 178],
        12 => [56, 106, 148],
        13 => [158, 164, 154],
        14 => [226, 236, 246],
        _ => [128, 128, 128],
    }
}

const fn koppen_color(id: u8) -> [u8; 3] {
    match id {
        0 => [18, 52, 102],
        1 => [0, 0, 255],
        2 => [0, 120, 255],
        3 => [70, 170, 250],
        4 => [255, 0, 0],
        5 => [255, 150, 150],
        6 => [245, 165, 0],
        7 => [255, 220, 100],
        8 => [255, 255, 0],
        9 => [200, 200, 0],
        10 => [150, 150, 0],
        11 => [150, 255, 150],
        12 => [100, 200, 100],
        13 => [50, 150, 50],
        14 => [200, 255, 80],
        15 => [100, 255, 80],
        16 => [50, 200, 0],
        17 => [255, 0, 255],
        18 => [200, 0, 200],
        19 => [150, 50, 150],
        20 => [150, 100, 150],
        21 => [170, 175, 255],
        22 => [90, 120, 220],
        23 => [75, 80, 180],
        24 => [50, 0, 135],
        25 => [0, 255, 255],
        26 => [55, 200, 255],
        27 => [0, 125, 125],
        28 => [0, 70, 95],
        29 => [178, 178, 178],
        30 => [102, 102, 102],
        _ => [128, 128, 128],
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;
    use crate::climate::{
        CLIMATE_ENGINE_25D_ID, CLIMATE_ENGINE_25D_VERSION, NoopObserver, SimConfig,
    };
    use crate::climate_25d::simulate_climate;
    use crate::edit_products::compute_edit_products;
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
            climate: Some(&climate),
            edit_products: Some(&products),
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
    fn png_render_and_categorical_masks_export_cleanly() {
        let (effective, climate, products) = make_small_simulated_world();
        let src = ExportSource {
            name: "Cordillera Visual",
            engine_id: CLIMATE_ENGINE_25D_ID,
            engine_version: CLIMATE_ENGINE_25D_VERSION,
            params: PlanetParams::default(),
            effective_edit: &effective,
            climate: Some(&climate),
            edit_products: Some(&products),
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
        assert_eq!(img.height(), 64 + 24); // includes 24px legend strip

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
            climate: Some(&climate),
            edit_products: Some(&products),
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
        assert!(archive.by_name("static/elevation.f32.bin").is_ok());
        assert!(archive.by_name("static/biome.u8.bin").is_ok());
        assert!(archive.by_name("static/flow_dir.u8.bin").is_ok());
        assert!(archive.by_name("static/rivers.json").is_ok());
        assert!(archive.by_name("monthly/01/temperature.f32.bin").is_ok());
        assert!(archive.by_name("monthly/12/soil_moisture.f32.bin").is_ok());
        assert!(archive.by_name("monthly/12/runoff.f32.bin").is_ok());
        assert!(archive.by_name("monthly/07/sea_ice_mask.u8.bin").is_ok());

        // Verify byte length of static elevation matches 128 * 64 * 4.
        let mut elev_bytes = Vec::new();
        archive
            .by_name("static/elevation.f32.bin")
            .expect("elev")
            .read_to_end(&mut elev_bytes)
            .expect("read elev");
        assert_eq!(elev_bytes.len(), 128 * 64 * 4);
    }
}
