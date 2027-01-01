//! `.aether` project archive persistence and viewport bookmarks.
//!
//! A `.aether` project file is a standard ZIP archive containing:
//! - `manifest.json`: schema version, `engine_id` / `engine_version`, grid dimensions,
//!   [`PlanetParams`], and saved [`ViewportBookmark`]s.
//! - `elevation.f32.zst`: Zstandard-compressed row-major little-endian `f32` sculpted elevation
//!   heightfield (`m`, `y = 0` North `+90°`, `x = 0` West `-180°`).
//! - `plates.json`, only for worlds with plates: their [`PlateLayout`] and whether the terrain
//!   was changed since it was built from them. Versions that do not know this entry skip it.
//! - `regions/index.json` and
//!   `regions/<id>/{snapshot.json,snapshot.bin.zst,rivers.bin.zst,elevation.f32.zst,cover.u8.zst}`,
//!   only for worlds with saved regional maps. Versions that do not know these entries skip them.
//! - `realms/index.json` and `realms/lines.bin.zst`, only for worlds with a political map.
//!   Versions that do not know these entries skip them. The population grid is excluded and
//!   recomputed when shown.
//!
//! Climate and hydrology outputs are intentionally excluded so project files stay compact
//! (`~0.5–4 MB`) and deterministically recompute on load.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Cursor, Read, Seek, Write};
use std::path::Path;
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::climate::SimConfig;
use crate::elevation::WorldElevation;
use crate::error::EngineError;
use crate::grid::{Grid, extend_f32_slice_le_bytes};
use crate::params::PlanetParams;
use crate::realms::{
    RealmsIndex, RegionalRealmsIndex, SavedRealms, SavedRegionRealms, world_realms_projection_hash,
};
use crate::regional::{RegionSnapshot, RegionTerrain, SnapshotHeader};
use crate::tectonics::{PlateLayout, WorldPlates};
use crate::world_state::{RegionMeta, SavedRegion};

/// Current `.aether` project manifest schema version.
pub const AETHER_PROJECT_SCHEMA_VERSION: u32 = 1;

const MANIFEST_ENTRY: &str = "manifest.json";
const ELEVATION_ENTRY: &str = "elevation.f32.zst";
const PLATES_ENTRY: &str = "plates.json";
const REGIONS_INDEX_ENTRY: &str = "regions/index.json";
const REALMS_INDEX_ENTRY: &str = "realms/index.json";
const REALMS_LINES_ENTRY: &str = "realms/lines.bin.zst";
const ZSTD_LEVEL: i32 = 3;
/// Maximum allowed decompressed size of each JSON entry (`4 MiB`) to prevent ZIP bombs.
const MAX_JSON_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum allowed decompressed size of `realms/index.json` (`16 MiB`).
const MAX_REALMS_JSON_BYTES: u64 = 16 * 1024 * 1024;
/// Most memory (`16 MiB`) set aside for an entry before any of it is read. A damaged file may claim
/// a far larger size than it holds.
const MAX_RESERVED_BYTES: usize = 16 * 1024 * 1024;
/// Maximum supported edit-grid width in `.aether` archives (`8192×4096`).
const MAX_PROJECT_EDIT_WIDTH: usize = 8_192;
/// Maximum supported edit-grid height in `.aether` archives.
const MAX_PROJECT_EDIT_HEIGHT: usize = 4_096;

/// Geographic bounding box (`deg`) used for regional viewport crops and exports.
///
/// Supports seamless antimeridian wrapping when `lon_min_deg > lon_max_deg`
/// (e.g. `lon_min_deg = 160.0, lon_max_deg = -150.0` spans `50°` across `±180°`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GeoCropBounds {
    /// Southern latitude bound (`deg`, `[-90, 90]`, strictly `< lat_max_deg`).
    pub lat_min_deg: f64,
    /// Northern latitude bound (`deg`, `[-90, 90]`, strictly `> lat_min_deg`).
    pub lat_max_deg: f64,
    /// Western longitude bound (`deg`, `[-180, 180]`).
    pub lon_min_deg: f64,
    /// Eastern longitude bound (`deg`, `[-180, 180]`).
    pub lon_max_deg: f64,
}

/// Resolved pixel crop rectangle on a `(grid_w, grid_h)` equirectangular raster.
///
/// Horizontal coordinates wrap modulo `grid_w` when `x0 + width > grid_w`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CropPixels {
    /// Starting west column (`0..grid_w`).
    pub x0: usize,
    /// Starting north row (`0..grid_h`).
    pub y0: usize,
    /// Crop width in columns (`1..=grid_w`).
    pub width: usize,
    /// Crop height in rows (`1..=grid_h`).
    pub height: usize,
}

impl GeoCropBounds {
    /// Full-globe geographic bounds (`[-90°, 90°] × [-180°, 180°]`).
    #[must_use]
    pub const fn full_globe() -> Self {
        Self {
            lat_min_deg: -90.0,
            lat_max_deg: 90.0,
            lon_min_deg: -180.0,
            lon_max_deg: 180.0,
        }
    }

    /// Validates that bounds are finite and non-empty.
    pub fn validate(&self) -> Result<(), EngineError> {
        if !self.lat_min_deg.is_finite()
            || !self.lat_max_deg.is_finite()
            || !self.lon_min_deg.is_finite()
            || !self.lon_max_deg.is_finite()
        {
            return Err(EngineError::NonFiniteValue {
                context: "GeoCropBounds",
            });
        }
        if self.lat_min_deg < -90.0
            || self.lat_max_deg > 90.0
            || self.lat_min_deg >= self.lat_max_deg
        {
            return Err(EngineError::ExportFailed {
                detail: format!(
                    "invalid crop latitude bounds [{}, {}] (expected -90 <= min < max <= 90)",
                    self.lat_min_deg, self.lat_max_deg
                ),
            });
        }
        if self.lon_min_deg < -180.0
            || self.lon_min_deg > 180.0
            || self.lon_max_deg < -180.0
            || self.lon_max_deg > 180.0
        {
            return Err(EngineError::ExportFailed {
                detail: format!(
                    "invalid crop longitude bounds [{}, {}] (expected within [-180, 180])",
                    self.lon_min_deg, self.lon_max_deg
                ),
            });
        }
        if (self.lon_max_deg - self.lon_min_deg).abs() <= 1e-6 {
            return Err(EngineError::ExportFailed {
                detail: format!(
                    "degenerate crop longitude bounds [{}, {}] (min and max must differ)",
                    self.lon_min_deg, self.lon_max_deg
                ),
            });
        }
        let span = self.lon_span_deg();
        if span <= 1e-6 || span > 360.0 + 1e-6 {
            return Err(EngineError::ExportFailed {
                detail: format!("invalid crop longitude span ({span} deg)"),
            });
        }
        Ok(())
    }

    /// Eastward angular span in degrees in `(0, 360]` (`0.0` if degenerate `min == max`).
    #[must_use]
    pub fn lon_span_deg(&self) -> f64 {
        let raw = self.lon_max_deg - self.lon_min_deg;
        if raw.abs() <= 1e-9 {
            0.0
        } else if raw > 0.0 {
            raw
        } else {
            raw + 360.0
        }
    }

    /// Maps these geographic bounds to integer pixel crop coordinates on a `(grid_w, grid_h)` grid.
    pub fn to_pixels(&self, grid_w: usize, grid_h: usize) -> Result<CropPixels, EngineError> {
        self.validate()?;
        if grid_w == 0 || grid_h == 0 {
            return Err(EngineError::InvalidDimensions {
                width: grid_w,
                height: grid_h,
            });
        }

        // y = 0 is North (+90°), y = grid_h - 1 is South (-90°).
        let y_top_f = ((90.0 - self.lat_max_deg) * grid_h as f64) / 180.0;
        let y_bot_f = ((90.0 - self.lat_min_deg) * grid_h as f64) / 180.0;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped non-negative pixel row index within grid_h"
        )]
        let y0 = ((y_top_f + 1e-9).floor().clamp(0.0, (grid_h - 1) as f64)) as usize;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped positive pixel row end within grid_h"
        )]
        let y1 = ((y_bot_f - 1e-9)
            .ceil()
            .clamp((y0 + 1) as f64, grid_h as f64)) as usize;
        let height = (y1 - y0).max(1);

        let lon_span = self.lon_span_deg();
        let (x0, width) = if lon_span >= 359.999 {
            (0, grid_w)
        } else {
            let x0_f = ((self.lon_min_deg + 180.0).rem_euclid(360.0) / 360.0) * grid_w as f64;
            let w_f = (lon_span / 360.0) * grid_w as f64;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped non-negative column index within grid_w"
            )]
            let x0_u = (x0_f.floor().clamp(0.0, (grid_w - 1) as f64)) as usize % grid_w;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped positive column width within grid_w"
            )]
            let w_u = (w_f.round().clamp(1.0, grid_w as f64)) as usize;
            (x0_u, w_u)
        };

        Ok(CropPixels {
            x0,
            y0,
            width,
            height,
        })
    }
}

/// Saved camera bookmark & optional regional crop stored in `.aether` projects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewportBookmark {
    /// Stable client-generated identifier.
    pub id: String,
    /// User-facing bookmark label (e.g. `"Northern Cordillera"`).
    pub name: String,
    /// 2D camera center latitude (`deg`, `[-90, 90]`).
    pub center_lat_deg: f64,
    /// 2D camera center longitude (`deg`, `[-180, 180)`).
    pub center_lon_deg: f64,
    /// 2D zoom magnification (`>= 0.85`).
    pub zoom: f64,
    /// Optional geographic crop bounds for regional exports.
    pub crop_bounds: Option<GeoCropBounds>,
}

impl ViewportBookmark {
    /// Validates bookmark coordinates and optional crop bounds.
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err(EngineError::InvalidProject {
                detail: "bookmark id and name must be non-empty".to_string(),
            });
        }
        if !self.center_lat_deg.is_finite()
            || !self.center_lon_deg.is_finite()
            || !self.zoom.is_finite()
            || self.zoom <= 0.0
        {
            return Err(EngineError::InvalidProject {
                detail: format!("invalid bookmark camera state in `{}`", self.name),
            });
        }
        if let Some(crop) = &self.crop_bounds {
            crop.validate()?;
        }
        Ok(())
    }
}

/// JSON metadata written to `manifest.json` inside `.aether` archives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectManifest {
    /// Format schema version (`1`).
    pub schema_version: u32,
    /// Human-readable world name.
    pub name: String,
    /// Climate solver identifier (e.g. `"aether-2.5d"`).
    pub engine_id: String,
    /// Climate solver semantic version.
    pub engine_version: String,
    /// Edit heightfield width in cells.
    pub edit_width: usize,
    /// Edit heightfield height in cells.
    pub edit_height: usize,
    /// Preferred climate simulation grid width in cells.
    pub sim_width: usize,
    /// Preferred climate simulation grid height in cells.
    pub sim_height: usize,
    /// Planetary climate parameters.
    pub params: PlanetParams,
    /// Saved viewport bookmarks / regional crops.
    #[serde(default)]
    pub bookmarks: Vec<ViewportBookmark>,
}

/// Everything stored in a `.aether` archive.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectArchive {
    /// Settings and metadata.
    pub manifest: ProjectManifest,
    /// Terrain.
    pub elevation: WorldElevation,
    /// Plates the terrain was built from, if any.
    pub plates: Option<WorldPlates>,
    /// Saved regional maps with their snapshots and working-grid terrain.
    pub regions: Vec<SavedRegion>,
    /// Saved political map (cities, routes, provinces, realms, borders, settings, and user edits).
    pub realms: Option<SavedRealms>,
}

/// Contents of `plates.json`; `L` is an owned or borrowed [`PlateLayout`].
#[derive(Serialize, Deserialize)]
struct PlatesEntry<L> {
    layout: L,
    sculpted: bool,
}

/// Streams `manifest`, `elevation`, optional `plates`, optional `regions`, and optional `realms`
/// into any `Write + Seek` ZIP target without buffering duplicate full-grid copies in RAM.
fn write_project_archive_to<W: Write + Seek>(
    target: W,
    manifest: &ProjectManifest,
    elevation: &WorldElevation,
    plates: Option<&WorldPlates>,
    regions: &[SavedRegion],
    realms: Option<&SavedRealms>,
) -> Result<W, EngineError> {
    manifest.params.validate()?;
    SimConfig::new(manifest.sim_width, manifest.sim_height).validate()?;
    for bm in &manifest.bookmarks {
        bm.validate()?;
    }

    let grid = elevation.sculpted_grid();
    if grid.width() != manifest.edit_width || grid.height() != manifest.edit_height {
        return Err(EngineError::GridDimensionMismatch {
            context: "encode_project_archive",
            expected_width: manifest.edit_width,
            expected_height: manifest.edit_height,
            actual_width: grid.width(),
            actual_height: grid.height(),
        });
    }

    let mut writer = ZipWriter::new(target);
    write_json_entry(&mut writer, MANIFEST_ENTRY, manifest)?;
    if let Some(plates) = plates {
        let entry = PlatesEntry {
            layout: plates.layout.as_ref(),
            sculpted: plates.sculpted,
        };
        write_json_entry(&mut writer, PLATES_ENTRY, &entry)?;
    }

    write_zstd_f32_entry(&mut writer, ELEVATION_ENTRY, grid.as_slice())?;
    if !regions.is_empty() {
        write_regions(&mut writer, regions)?;
    }
    if let Some(realms) = realms {
        let (index, lines) = realms.encode_archive();
        write_json_entry(&mut writer, REALMS_INDEX_ENTRY, &index)?;
        write_zstd_bytes_entry(&mut writer, REALMS_LINES_ENTRY, &lines)?;
    }

    writer.finish().map_err(|err| EngineError::InvalidProject {
        detail: format!("zip finish failed: {err}"),
    })
}

/// Decodes and validates a `.aether` ZIP archive from any `Read + Seek` source with strict
/// decompression bounds to prevent ZIP / zstd bombs.
fn read_project_archive_from<R: Read + Seek>(source: R) -> Result<ProjectArchive, EngineError> {
    let mut archive = ZipArchive::new(source).map_err(|err| EngineError::InvalidProject {
        detail: format!("not a valid .aether zip archive: {err}"),
    })?;

    let manifest = read_and_validate_manifest(&mut archive)?;
    let expected_cells = manifest
        .edit_width
        .checked_mul(manifest.edit_height)
        .ok_or(EngineError::InvalidDimensions {
            width: manifest.edit_width,
            height: manifest.edit_height,
        })?;
    let expected_bytes = expected_cells
        .checked_mul(4)
        .ok_or(EngineError::InvalidDimensions {
            width: manifest.edit_width,
            height: manifest.edit_height,
        })?;

    let data = read_zstd_f32_entry(
        &mut archive,
        ELEVATION_ENTRY,
        expected_cells,
        expected_bytes,
    )?;
    let grid = Grid::from_vec(manifest.edit_width, manifest.edit_height, data)?;
    let elevation = WorldElevation::new(grid)?;
    let plates = read_plates(&mut archive)?;
    let realms = read_realms(&mut archive)?;
    let world_hash = realms.as_ref().map(world_realms_projection_hash);
    let regions = read_regions(&mut archive, world_hash.as_deref())?;
    Ok(ProjectArchive {
        manifest,
        elevation,
        plates,
        regions,
        realms,
    })
}

fn validate_region_id(id: &str) -> Result<(), EngineError> {
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(EngineError::InvalidProject {
            detail: format!("invalid saved region id `{id}`"),
        });
    }
    Ok(())
}

fn write_regions<W: Write + Seek>(
    writer: &mut ZipWriter<W>,
    regions: &[SavedRegion],
) -> Result<(), EngineError> {
    let mut seen = HashSet::with_capacity(regions.len());
    let mut metas = Vec::with_capacity(regions.len());
    for region in regions {
        validate_region_id(region.id())?;
        if !seen.insert(region.id()) {
            return Err(EngineError::InvalidProject {
                detail: format!("duplicate saved region id `{}`", region.id()),
            });
        }
        metas.push(region.meta());
    }
    write_json_entry(writer, REGIONS_INDEX_ENTRY, &metas)?;
    for region in regions {
        let prefix = format!("regions/{}", region.id());
        let rivers = region.snapshot().encode_rivers();
        let header = region.snapshot().encode_header(rivers.len());
        write_json_entry(writer, &format!("{prefix}/snapshot.json"), &header)?;
        let rasters = region.snapshot().encode_rasters();
        write_zstd_bytes_entry(writer, &format!("{prefix}/snapshot.bin.zst"), &rasters)?;
        write_zstd_bytes_entry(writer, &format!("{prefix}/rivers.bin.zst"), &rivers)?;
        write_zstd_f32_entry(
            writer,
            &format!("{prefix}/elevation.f32.zst"),
            &region.terrain().elevation_m,
        )?;
        write_zstd_bytes_entry(
            writer,
            &format!("{prefix}/cover.u8.zst"),
            &region.terrain().cover,
        )?;
        if let Some(realms) = region.realms() {
            let (index, lines) = realms.to_archive();
            write_json_entry(writer, &format!("{prefix}/realms.json"), &index)?;
            write_zstd_bytes_entry(writer, &format!("{prefix}/realms_lines.bin.zst"), &lines)?;
        }
    }
    Ok(())
}

fn read_regions<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    world_realms_hash: Option<&str>,
) -> Result<Vec<SavedRegion>, EngineError> {
    if archive.index_for_name(REGIONS_INDEX_ENTRY).is_none() {
        return Ok(Vec::new());
    }
    let metas: Vec<RegionMeta> = read_json_entry(archive, REGIONS_INDEX_ENTRY)?;
    let mut seen = HashSet::with_capacity(metas.len());
    let mut regions = Vec::with_capacity(metas.len());
    for meta in metas {
        validate_region_id(&meta.id)?;
        if !seen.insert(meta.id.clone()) {
            return Err(EngineError::InvalidProject {
                detail: format!("duplicate saved region id `{}`", meta.id),
            });
        }
        let prefix = format!("regions/{}", meta.id);
        let header: SnapshotHeader = read_json_entry(archive, &format!("{prefix}/snapshot.json"))?;
        header.check_world((MAX_PROJECT_EDIT_WIDTH, MAX_PROJECT_EDIT_HEIGHT))?;
        let raster_bytes = header.expected_raster_bytes()?;
        let work_cells = header.expected_working_cells()?;
        let work_elev_bytes =
            work_cells
                .checked_mul(4)
                .ok_or_else(|| EngineError::InvalidProject {
                    detail: format!("region `{}` elevation size overflow", meta.id),
                })?;
        let rasters =
            read_zstd_bytes_entry(archive, &format!("{prefix}/snapshot.bin.zst"), raster_bytes)?;
        let rivers = header
            .expected_river_bytes()?
            .map(|bytes| read_zstd_bytes_entry(archive, &format!("{prefix}/rivers.bin.zst"), bytes))
            .transpose()?;
        let snapshot = RegionSnapshot::from_archive(header, &rasters, rivers.as_deref())?;
        let elevation_m = read_zstd_f32_entry(
            archive,
            &format!("{prefix}/elevation.f32.zst"),
            work_cells,
            work_elev_bytes,
        )?;
        let cover = read_zstd_bytes_entry(archive, &format!("{prefix}/cover.u8.zst"), work_cells)?;
        let regional_realms = read_region_realms(archive, &prefix, world_realms_hash)?;
        regions.push(SavedRegion::from_archive(
            meta,
            snapshot,
            RegionTerrain { elevation_m, cover },
            regional_realms,
        )?);
    }
    Ok(regions)
}

/// Reads the saved settlements of a region; `None` for regions without any and older files.
fn read_region_realms<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    prefix: &str,
    world_realms_hash: Option<&str>,
) -> Result<Option<SavedRegionRealms>, EngineError> {
    let index_entry = format!("{prefix}/realms.json");
    if archive.index_for_name(&index_entry).is_none() {
        return Ok(None);
    }
    let index: RegionalRealmsIndex = read_json_entry(archive, &index_entry)?;
    index.validate_header()?;
    let lines_entry = format!("{prefix}/realms_lines.bin.zst");
    let lines = read_zstd_bytes_entry(archive, &lines_entry, index.line_bytes)?;
    SavedRegionRealms::from_archive(index, &lines, world_realms_hash).map(Some)
}

/// Reads the plates of a world built from them; `None` for other worlds and older files.
fn read_plates<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<Option<WorldPlates>, EngineError> {
    if archive.index_for_name(PLATES_ENTRY).is_none() {
        return Ok(None);
    }
    let entry: PlatesEntry<PlateLayout> = read_json_entry(archive, PLATES_ENTRY)?;
    entry
        .layout
        .validate()
        .map_err(|err| EngineError::InvalidProject {
            detail: format!("invalid `{PLATES_ENTRY}`: {err}"),
        })?;
    Ok(Some(WorldPlates {
        layout: Arc::new(entry.layout),
        sculpted: entry.sculpted,
    }))
}

fn write_json_entry<W: Write + Seek>(
    writer: &mut ZipWriter<W>,
    name: &str,
    value: &impl Serialize,
) -> Result<(), EngineError> {
    let failed = |what: &str, err: &dyn std::fmt::Display| EngineError::InvalidProject {
        detail: format!("failed to {what} `{name}`: {err}"),
    };
    let json = serde_json::to_vec_pretty(value).map_err(|err| failed("serialize", &err))?;
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    writer
        .start_file(name, options)
        .map_err(|err| failed("start", &err))?;
    writer.write_all(&json).map_err(|err| failed("write", &err))
}

/// Reads the saved political map; `None` for worlds without one and older files.
fn read_realms<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<Option<SavedRealms>, EngineError> {
    if archive.index_for_name(REALMS_INDEX_ENTRY).is_none() {
        return Ok(None);
    }
    let index: RealmsIndex =
        read_json_entry_with_limit(archive, REALMS_INDEX_ENTRY, MAX_REALMS_JSON_BYTES)?;
    index.validate_header()?;
    let lines = read_zstd_bytes_entry(archive, REALMS_LINES_ENTRY, index.line_bytes)?;
    SavedRealms::from_archive(index, &lines).map(Some)
}

fn read_json_entry<T: DeserializeOwned, R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
) -> Result<T, EngineError> {
    read_json_entry_with_limit(archive, name, MAX_JSON_BYTES)
}

fn read_json_entry_with_limit<T: DeserializeOwned, R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    max_bytes: u64,
) -> Result<T, EngineError> {
    let entry = archive
        .by_name(name)
        .map_err(|err| EngineError::InvalidProject {
            detail: format!("missing `{name}` in .aether archive: {err}"),
        })?;
    let mut bytes = Vec::new();
    entry
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| EngineError::InvalidProject {
            detail: format!("failed reading `{name}`: {err}"),
        })?;
    if bytes.len() as u64 > max_bytes {
        return Err(EngineError::InvalidProject {
            detail: format!("`{name}` exceeds {max_bytes} byte safety limit"),
        });
    }
    serde_json::from_slice(&bytes).map_err(|err| EngineError::InvalidProject {
        detail: format!("invalid `{name}` JSON: {err}"),
    })
}

fn read_and_validate_manifest<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<ProjectManifest, EngineError> {
    let manifest: ProjectManifest = read_json_entry(archive, MANIFEST_ENTRY)?;
    if manifest.schema_version != AETHER_PROJECT_SCHEMA_VERSION {
        return Err(EngineError::InvalidProject {
            detail: format!(
                "unsupported .aether schema_version {} (expected {AETHER_PROJECT_SCHEMA_VERSION})",
                manifest.schema_version
            ),
        });
    }
    if manifest.edit_width == 0
        || manifest.edit_height == 0
        || manifest.edit_width > MAX_PROJECT_EDIT_WIDTH
        || manifest.edit_height > MAX_PROJECT_EDIT_HEIGHT
    {
        return Err(EngineError::InvalidDimensions {
            width: manifest.edit_width,
            height: manifest.edit_height,
        });
    }
    manifest.params.validate()?;
    SimConfig::new(manifest.sim_width, manifest.sim_height).validate()?;
    for bm in &manifest.bookmarks {
        bm.validate()?;
    }
    Ok(manifest)
}

/// Adds a zstd-compressed entry whose content `write` streams.
fn write_zstd_entry<W: Write + Seek>(
    writer: &mut ZipWriter<W>,
    name: &str,
    write: impl FnOnce(&mut dyn Write) -> std::io::Result<()>,
) -> Result<(), EngineError> {
    let bin_opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    writer
        .start_file(name, bin_opts)
        .map_err(|err| EngineError::InvalidProject {
            detail: format!("zip start `{name}` failed: {err}"),
        })?;
    let mut encoder = zstd::stream::Encoder::new(writer, ZSTD_LEVEL).map_err(|err| {
        EngineError::InvalidProject {
            detail: format!("failed to initialize zstd encoder for `{name}`: {err}"),
        }
    })?;
    write(&mut encoder).map_err(|err| EngineError::InvalidProject {
        detail: format!("zstd write `{name}` failed: {err}"),
    })?;
    encoder
        .finish()
        .map_err(|err| EngineError::InvalidProject {
            detail: format!("zstd finish `{name}` failed: {err}"),
        })?;
    Ok(())
}

fn write_zstd_bytes_entry<W: Write + Seek>(
    writer: &mut ZipWriter<W>,
    name: &str,
    bytes: &[u8],
) -> Result<(), EngineError> {
    write_zstd_entry(writer, name, |out| out.write_all(bytes))
}

fn write_zstd_f32_entry<W: Write + Seek>(
    writer: &mut ZipWriter<W>,
    name: &str,
    values: &[f32],
) -> Result<(), EngineError> {
    write_zstd_entry(writer, name, |out| {
        let mut chunk_buf = Vec::with_capacity(64 * 1024);
        for chunk in values.chunks(16 * 1024) {
            chunk_buf.clear();
            extend_f32_slice_le_bytes(&mut chunk_buf, chunk);
            out.write_all(&chunk_buf)?;
        }
        Ok(())
    })
}

/// Decompresses an entry up to one byte past its expected size, which is enough to tell that it is
/// too long without reading a ZIP bomb.
fn open_zstd_entry<'a, R: Read + Seek>(
    archive: &'a mut ZipArchive<R>,
    name: &str,
    expected_bytes: usize,
) -> Result<impl Read + 'a, EngineError> {
    let entry = archive
        .by_name(name)
        .map_err(|err| EngineError::InvalidProject {
            detail: format!("missing `{name}` in .aether archive: {err}"),
        })?;
    let decoder = zstd::stream::Decoder::new(entry).map_err(|err| EngineError::InvalidProject {
        detail: format!("failed to open zstd stream for `{name}`: {err}"),
    })?;
    Ok(decoder.take(expected_bytes as u64 + 1))
}

fn oversized_entry(name: &str, expected_bytes: usize) -> EngineError {
    EngineError::InvalidProject {
        detail: format!("`{name}` decompressed payload exceeds expected {expected_bytes} bytes"),
    }
}

fn read_zstd_bytes_entry<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    expected_bytes: usize,
) -> Result<Vec<u8>, EngineError> {
    let mut out = Vec::with_capacity(expected_bytes.min(MAX_RESERVED_BYTES));
    open_zstd_entry(archive, name, expected_bytes)?
        .read_to_end(&mut out)
        .map_err(|err| EngineError::InvalidProject {
            detail: format!("failed to decompress `{name}`: {err}"),
        })?;
    if out.len() > expected_bytes {
        return Err(oversized_entry(name, expected_bytes));
    }
    if out.len() != expected_bytes {
        return Err(EngineError::BufferLengthMismatch {
            expected: expected_bytes,
            actual: out.len(),
        });
    }
    Ok(out)
}

fn read_zstd_f32_entry<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    expected_cells: usize,
    expected_bytes: usize,
) -> Result<Vec<f32>, EngineError> {
    let mut limited = open_zstd_entry(archive, name, expected_bytes)?;
    let mut data = Vec::with_capacity(expected_cells);
    let mut buf = vec![0_u8; 64 * 1024];
    let mut leftover = [0_u8; 4];
    let mut leftover_len = 0_usize;
    let mut total_read = 0_usize;

    loop {
        let n = limited
            .read(&mut buf)
            .map_err(|err| EngineError::InvalidProject {
                detail: format!("failed to decompress `{name}`: {err}"),
            })?;
        if n == 0 {
            break;
        }
        total_read += n;
        if total_read > expected_bytes {
            return Err(oversized_entry(name, expected_bytes));
        }

        let mut slice = &buf[..n];
        if leftover_len > 0 {
            let need = 4 - leftover_len;
            if slice.len() < need {
                leftover[leftover_len..leftover_len + slice.len()].copy_from_slice(slice);
                leftover_len += slice.len();
                continue;
            }
            leftover[leftover_len..4].copy_from_slice(&slice[..need]);
            data.push(f32::from_le_bytes(leftover));
            leftover_len = 0;
            slice = &slice[need..];
        }
        let (chunks, rem) = slice.as_chunks::<4>();
        for &chunk in chunks {
            data.push(f32::from_le_bytes(chunk));
        }
        if !rem.is_empty() {
            leftover[..rem.len()].copy_from_slice(rem);
            leftover_len = rem.len();
        }
    }

    if total_read != expected_bytes || leftover_len != 0 {
        return Err(EngineError::BufferLengthMismatch {
            expected: expected_bytes,
            actual: total_read,
        });
    }
    Ok(data)
}

/// Serializes a world into a `.aether` ZIP archive in memory.
pub fn encode_project_archive(
    manifest: &ProjectManifest,
    elevation: &WorldElevation,
    plates: Option<&WorldPlates>,
    regions: &[SavedRegion],
    realms: Option<&SavedRealms>,
) -> Result<Vec<u8>, EngineError> {
    let cursor = write_project_archive_to(
        Cursor::new(Vec::new()),
        manifest,
        elevation,
        plates,
        regions,
        realms,
    )?;
    Ok(cursor.into_inner())
}

/// Decodes and validates a `.aether` ZIP archive into its [`ProjectArchive`].
pub fn decode_project_archive(bytes: &[u8]) -> Result<ProjectArchive, EngineError> {
    read_project_archive_from(Cursor::new(bytes))
}

/// Streams a `.aether` archive directly to `path`, creating parent directories as needed.
pub fn save_project_file(
    path: &Path,
    manifest: &ProjectManifest,
    elevation: &WorldElevation,
    plates: Option<&WorldPlates>,
    regions: &[SavedRegion],
    realms: Option<&SavedRealms>,
) -> Result<usize, EngineError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| EngineError::InvalidProject {
            detail: format!("failed to create directory `{}`: {err}", parent.display()),
        })?;
    }
    let file = File::create(path).map_err(|err| EngineError::InvalidProject {
        detail: format!("failed to create `{}`: {err}", path.display()),
    })?;
    let mut writer = write_project_archive_to(
        BufWriter::new(file),
        manifest,
        elevation,
        plates,
        regions,
        realms,
    )?;
    writer.flush().map_err(|err| EngineError::InvalidProject {
        detail: format!("failed to flush `{}`: {err}", path.display()),
    })?;
    let len = fs::metadata(path).map_or(0, |m| usize::try_from(m.len()).unwrap_or(usize::MAX));
    Ok(len)
}

/// Streams and decodes a `.aether` archive directly from `path`.
pub fn load_project_file(path: &Path) -> Result<ProjectArchive, EngineError> {
    let file = File::open(path).map_err(|err| EngineError::InvalidProject {
        detail: format!("failed to open `{}`: {err}", path.display()),
    })?;
    read_project_archive_from(BufReader::new(file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::climate::{CLIMATE_ENGINE_25D_ID, CLIMATE_ENGINE_25D_VERSION};
    use crate::tectonics::TectonicParams;
    use crate::terrain::{SyntheticWorldKind, generate_synthetic_world};

    #[test]
    fn aether_archive_round_trips_elevation_params_and_bookmarks_bit_identically() {
        let elev = generate_synthetic_world(SyntheticWorldKind::Cordillera, 128, 64, 77)
            .expect("synthetic world");
        let manifest = ProjectManifest {
            schema_version: AETHER_PROJECT_SCHEMA_VERSION,
            name: "Valoria".to_string(),
            engine_id: CLIMATE_ENGINE_25D_ID.to_string(),
            engine_version: CLIMATE_ENGINE_25D_VERSION.to_string(),
            edit_width: 128,
            edit_height: 64,
            sim_width: 360,
            sim_height: 180,
            params: PlanetParams {
                global_temp_offset_c: 1.5,
                axial_tilt_deg: 26.0,
                sea_level_offset_m: -40.0,
                moisture_factor: 1.15,
            },
            bookmarks: vec![ViewportBookmark {
                id: "bm-1".to_string(),
                name: "Western Cordillera".to_string(),
                center_lat_deg: 22.5,
                center_lon_deg: -115.0,
                zoom: 3.2,
                crop_bounds: Some(GeoCropBounds {
                    lat_min_deg: -10.0,
                    lat_max_deg: 55.0,
                    lon_min_deg: -150.0,
                    lon_max_deg: -80.0,
                }),
            }],
        };

        let bytes =
            encode_project_archive(&manifest, &elev, None, &[], None).expect("encode .aether");
        // Zstd should compress smoothly varying f32 terrain noticeably smaller than raw 32 KB.
        assert!(bytes.len() < 128 * 64 * 4);

        let zip = ZipArchive::new(Cursor::new(&bytes)).expect("zip");
        assert!(zip.index_for_name(REGIONS_INDEX_ENTRY).is_none());
        assert!(zip.index_for_name(REALMS_INDEX_ENTRY).is_none());

        let decoded = decode_project_archive(&bytes).expect("decode .aether");
        assert_eq!(decoded.manifest, manifest);
        assert_eq!(
            decoded.elevation.sculpted_grid().as_slice(),
            elev.sculpted_grid().as_slice()
        );
        assert_eq!(decoded.plates, None, "this world has no plates");
        assert_eq!(decoded.regions, []);
        assert_eq!(decoded.realms, None);
    }

    fn small_world() -> (ProjectManifest, WorldElevation) {
        let state = crate::WorldState::new_procedural("Plates", 32, 16, 1).expect("world");
        let elevation = generate_synthetic_world(SyntheticWorldKind::Cordillera, 32, 16, 1);
        (
            state.project_manifest(),
            elevation.expect("synthetic world"),
        )
    }

    #[test]
    fn plates_survive_saving_exactly() {
        let (manifest, elevation) = small_world();
        let layout = PlateLayout::generate(&TectonicParams::default()).expect("layout");
        for sculpted in [false, true] {
            let plates = WorldPlates {
                layout: Arc::new(layout.clone()),
                sculpted,
            };
            let bytes = encode_project_archive(&manifest, &elevation, Some(&plates), &[], None);
            let decoded = decode_project_archive(&bytes.expect("encode")).expect("decode");
            assert_eq!(decoded.plates, Some(plates));
        }
    }

    #[test]
    fn unusable_plates_are_reported_as_a_broken_project() {
        let (manifest, elevation) = small_world();
        let mut layout = PlateLayout::generate(&TectonicParams::default()).expect("layout");
        layout.fragments[0].plate = Some(99);
        let plates = WorldPlates::fresh(layout);
        let bytes = encode_project_archive(&manifest, &elevation, Some(&plates), &[], None)
            .expect("encode");
        let err = decode_project_archive(&bytes).expect_err("must reject the layout");
        assert!(matches!(err, EngineError::InvalidProject { .. }), "{err}");
    }

    #[test]
    fn geo_crop_bounds_maps_normal_and_antimeridian_crops_cleanly() {
        let normal = GeoCropBounds {
            lat_min_deg: 0.0,
            lat_max_deg: 45.0,
            lon_min_deg: -90.0,
            lon_max_deg: 0.0,
        };
        let px = normal.to_pixels(360, 180).expect("normal crop");
        assert_eq!(px.x0, 90);
        assert_eq!(px.width, 90);
        assert_eq!(px.y0, 45);
        assert_eq!(px.height, 45);

        // Antimeridian crossing: +160° E to -160° W = 40° wide.
        let crossing = GeoCropBounds {
            lat_min_deg: -20.0,
            lat_max_deg: 20.0,
            lon_min_deg: 160.0,
            lon_max_deg: -160.0,
        };
        let cpx = crossing.to_pixels(360, 180).expect("antimeridian crop");
        assert_eq!(cpx.x0, 340);
        assert_eq!(cpx.width, 40);
        assert_eq!(cpx.y0, 70);
        assert_eq!(cpx.height, 40);
    }

    #[test]
    fn decode_rejects_corrupt_bytes() {
        let err = decode_project_archive(b"not-a-zip").expect_err("must reject invalid zip");
        assert!(matches!(err, EngineError::InvalidProject { .. }));
    }

    #[test]
    fn geo_crop_bounds_rejects_degenerate_equal_longitudes() {
        let bad = GeoCropBounds {
            lat_min_deg: 0.0,
            lat_max_deg: 10.0,
            lon_min_deg: 20.0,
            lon_max_deg: 20.0,
        };
        assert!(bad.validate().is_err());
    }

    #[test]
    fn saved_regions_round_trip_and_preserve_ids_and_reopen_exactness() {
        crate::regional::with_test_working_cells(25_000, || {
            use crate::regional::{RegionDetail, RegionFrame, RegionSettings, reopen_region};
            use crate::world_state::RegionSpec;

            let world =
                crate::WorldState::new_synthetic(SyntheticWorldKind::Cordillera, 32, 16, Some(7))
                    .expect("world");
            let session = crate::WorldSession::new(world);
            let simulate = || {
                session
                    .run_simulation(
                        PlanetParams::default(),
                        Some(SimConfig::new(36, 18)),
                        |_| {},
                    )
                    .expect("sim")
            };
            simulate();

            let spec = |name: &str, lon: f64| RegionSpec {
                name: name.to_string(),
                frame: RegionFrame {
                    center_lat_deg: 10.0,
                    center_lon_deg: lon,
                    width_km: 1_600.0,
                    height_km: 1_200.0,
                },
                detail: RegionDetail::Draft,
                settings: RegionSettings::default(),
                focus: None,
            };
            let meta1 = session
                .create_region(spec("West", 20.0), |_| {})
                .expect("r1");
            let id1 = meta1.region.as_ref().expect("open").id.clone();
            let meta2 = session
                .create_region(spec("East", 140.0), |_| {})
                .expect("r2");
            let id2 = meta2.region.as_ref().expect("open").id.clone();

            // Delete the first region so the saved file only contains region-2; next ID must skip it.
            session.delete_region(&id1).expect("delete r1");
            let before_region = session
                .with_world(|w| {
                    let saved = w.saved_regions().first().expect("saved r2");
                    reopen_region(saved.snapshot(), saved.terrain())
                })
                .expect("reopen before");
            let archive_bytes = session
                .with_world(|w| w.save_project_bytes())
                .expect("save bytes");

            let loaded = crate::WorldSession::new(
                crate::WorldState::new_synthetic(SyntheticWorldKind::Cordillera, 32, 16, Some(1))
                    .expect("fresh"),
            );
            let loaded_meta = loaded
                .replace_world(|w| w.load_project_bytes(&archive_bytes))
                .expect("load bytes");
            assert!(loaded_meta.region.is_none());
            assert_eq!(loaded_meta.regions.len(), 1);
            assert_eq!(loaded_meta.regions[0].id, id2);
            assert_eq!(loaded_meta.regions[0].spec.name, "East");

            let after_region = loaded
                .with_world(|w| {
                    let saved = w.saved_regions().first().expect("loaded r2");
                    assert_eq!(
                        saved.snapshot().as_ref(),
                        session
                            .with_world(|orig| Ok(Arc::clone(orig.saved_regions()[0].snapshot())))
                            .expect("orig snap")
                            .as_ref()
                    );
                    assert_eq!(
                        saved.terrain().as_ref(),
                        session
                            .with_world(|orig| Ok(Arc::clone(orig.saved_regions()[0].terrain())))
                            .expect("orig terrain")
                            .as_ref()
                    );
                    reopen_region(saved.snapshot(), saved.terrain())
                })
                .expect("reopen after");
            assert_eq!(after_region, before_region);

            // Re-simulating the identical loaded world keeps the saved region up to date.
            loaded
                .run_simulation(
                    PlanetParams::default(),
                    Some(SimConfig::new(36, 18)),
                    |_| {},
                )
                .expect("resim");
            let after_sim = loaded.with_world(|w| Ok(w.meta())).expect("meta");
            assert!(!after_sim.regions[0].outdated);

            // Creating a new region after reload must not reuse an existing ID.
            let created = loaded
                .create_region(spec("Third", -20.0), |_| {})
                .expect("r3");
            assert_ne!(created.region.expect("open r3").id, id2);

            // Opening the loaded region works end-to-end.
            let opened = loaded.open_region(&id2).expect("open loaded r2");
            assert_eq!(opened.region.expect("active").id, id2);
        });
    }

    /// Project with one region whose `snapshot.json` went through `change`.
    fn project_with_changed_snapshot(change: impl Fn(&mut serde_json::Value)) -> Vec<u8> {
        static BASE_ARCHIVE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        let bytes = BASE_ARCHIVE.get_or_init(|| {
            crate::regional::with_test_working_cells(25_000, || {
                use crate::regional::{RegionDetail, RegionFrame, RegionSettings};
                use crate::world_state::RegionSpec;

                let world = crate::WorldState::new_synthetic(
                    SyntheticWorldKind::Cordillera,
                    32,
                    16,
                    Some(7),
                )
                .expect("world");
                let session = crate::WorldSession::new(world);
                let sim_config = Some(SimConfig::new(36, 18));
                session
                    .run_simulation(PlanetParams::default(), sim_config, |_| {})
                    .expect("sim");
                let spec = RegionSpec {
                    name: "West".to_string(),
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
                    .with_world(|w| w.save_project_bytes())
                    .expect("save")
            })
        });

        let mut archive = ZipArchive::new(Cursor::new(bytes.as_slice())).expect("zip");
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).expect("entry");
            let name = entry.name().expect("entry name").into_owned();
            let mut content = Vec::new();
            entry.read_to_end(&mut content).expect("read");
            if name.ends_with("/snapshot.json") {
                let mut header = serde_json::from_slice(&content).expect("header");
                change(&mut header);
                content = serde_json::to_vec(&header).expect("json");
            }
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            writer.start_file(name, options).expect("start");
            writer.write_all(&content).expect("write");
        }
        writer.finish().expect("finish").into_inner()
    }

    #[test]
    fn region_sizes_beyond_the_limits_are_reported() {
        let unchanged = decode_project_archive(&project_with_changed_snapshot(|_| {}));
        assert_eq!(unchanged.expect("project").regions.len(), 1);

        // Far more than any memory holds, but not enough to overflow.
        let huge = project_with_changed_snapshot(|header| {
            for side in ["w", "h", "world_w", "world_h"] {
                header["layout"][side] = 200_000_000_u64.into();
            }
        });
        let err = decode_project_archive(&huge).expect_err("must reject the sizes");
        assert!(matches!(err, EngineError::InvalidProject { .. }), "{err}");

        // Within the limits of the world, but more than the file holds.
        let short = project_with_changed_snapshot(|header| {
            header["river_bytes"] = (32 * 16 * 80).into();
        });
        let err = decode_project_archive(&short).expect_err("must notice missing rivers");
        assert!(
            matches!(err, EngineError::BufferLengthMismatch { .. }),
            "{err}"
        );
    }

    #[test]
    fn region_id_rejects_path_traversal() {
        assert!(validate_region_id("region-1").is_ok());
        assert!(validate_region_id("abc_123").is_ok());
        assert!(validate_region_id("").is_err());
        assert!(validate_region_id("../escape").is_err());
        assert!(validate_region_id("a/b").is_err());
    }
}
