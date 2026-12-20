//! `.aether` project archive persistence and viewport bookmarks.
//!
//! A `.aether` project file is a standard ZIP archive containing:
//! - `manifest.json`: schema version, `engine_id` / `engine_version`, grid dimensions,
//!   [`PlanetParams`], and saved [`ViewportBookmark`]s.
//! - `elevation.f32.zst`: Zstandard-compressed row-major little-endian `f32` sculpted elevation
//!   heightfield (`m`, `y = 0` North `+90°`, `x = 0` West `-180°`).
//!
//! Climate and hydrology outputs are intentionally excluded so project files stay compact
//! (`~0.5–4 MB`) and deterministically recompute on load.

use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::climate::SimConfig;
use crate::elevation::WorldElevation;
use crate::error::EngineError;
use crate::grid::Grid;
use crate::params::PlanetParams;

/// Current `.aether` project manifest schema version.
pub const AETHER_PROJECT_SCHEMA_VERSION: u32 = 1;

const MANIFEST_ENTRY: &str = "manifest.json";
const ELEVATION_ENTRY: &str = "elevation.f32.zst";
const ZSTD_LEVEL: i32 = 3;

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
        let span = self.lon_span_deg();
        if span <= 1e-6 || span > 360.0 + 1e-6 {
            return Err(EngineError::ExportFailed {
                detail: format!("invalid crop longitude span ({span} deg)"),
            });
        }
        Ok(())
    }

    /// Eastward angular span in degrees in `(0, 360]`.
    #[must_use]
    pub fn lon_span_deg(&self) -> f64 {
        let raw = self.lon_max_deg - self.lon_min_deg;
        if raw > 0.0 { raw } else { raw + 360.0 }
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

/// Serializes `manifest` and `elevation` into a `.aether` ZIP archive in memory.
pub fn encode_project_archive(
    manifest: &ProjectManifest,
    elevation: &WorldElevation,
) -> Result<Vec<u8>, EngineError> {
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

    let manifest_json =
        serde_json::to_vec_pretty(manifest).map_err(|err| EngineError::InvalidProject {
            detail: format!("failed to serialize project manifest: {err}"),
        })?;

    let mut raw_f32 = Vec::with_capacity(grid.len() * 4);
    for &v in grid.as_slice() {
        raw_f32.extend_from_slice(&v.to_le_bytes());
    }
    let compressed_elev =
        zstd::bulk::compress(&raw_f32, ZSTD_LEVEL).map_err(|err| EngineError::InvalidProject {
            detail: format!("failed to zstd-compress elevation grid: {err}"),
        })?;

    let cursor = Cursor::new(Vec::with_capacity(
        manifest_json.len() + compressed_elev.len() + 512,
    ));
    let mut writer = ZipWriter::new(cursor);

    let json_opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    writer
        .start_file(MANIFEST_ENTRY, json_opts)
        .map_err(|err| EngineError::InvalidProject {
            detail: format!("zip start manifest failed: {err}"),
        })?;
    writer
        .write_all(&manifest_json)
        .map_err(|err| EngineError::InvalidProject {
            detail: format!("zip write manifest failed: {err}"),
        })?;

    // Store already zstd-compressed payload without double-deflating.
    let bin_opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    writer
        .start_file(ELEVATION_ENTRY, bin_opts)
        .map_err(|err| EngineError::InvalidProject {
            detail: format!("zip start elevation failed: {err}"),
        })?;
    writer
        .write_all(&compressed_elev)
        .map_err(|err| EngineError::InvalidProject {
            detail: format!("zip write elevation failed: {err}"),
        })?;

    let finished = writer.finish().map_err(|err| EngineError::InvalidProject {
        detail: format!("zip finish failed: {err}"),
    })?;
    Ok(finished.into_inner())
}

/// Decodes and validates a `.aether` ZIP archive into its [`ProjectManifest`] and [`WorldElevation`].
pub fn decode_project_archive(
    bytes: &[u8],
) -> Result<(ProjectManifest, WorldElevation), EngineError> {
    let cursor = Cursor::new(bytes);
    let mut archive = ZipArchive::new(cursor).map_err(|err| EngineError::InvalidProject {
        detail: format!("not a valid .aether zip archive: {err}"),
    })?;

    let manifest_bytes = {
        let mut entry =
            archive
                .by_name(MANIFEST_ENTRY)
                .map_err(|err| EngineError::InvalidProject {
                    detail: format!("missing `{MANIFEST_ENTRY}` in .aether archive: {err}"),
                })?;
        let mut buf = Vec::new();
        entry
            .read_to_end(&mut buf)
            .map_err(|err| EngineError::InvalidProject {
                detail: format!("failed reading `{MANIFEST_ENTRY}`: {err}"),
            })?;
        buf
    };

    let manifest: ProjectManifest =
        serde_json::from_slice(&manifest_bytes).map_err(|err| EngineError::InvalidProject {
            detail: format!("invalid `{MANIFEST_ENTRY}` JSON: {err}"),
        })?;

    if manifest.schema_version != AETHER_PROJECT_SCHEMA_VERSION {
        return Err(EngineError::InvalidProject {
            detail: format!(
                "unsupported .aether schema_version {} (expected {AETHER_PROJECT_SCHEMA_VERSION})",
                manifest.schema_version
            ),
        });
    }
    if manifest.edit_width == 0 || manifest.edit_height == 0 {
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

    let compressed_elev = {
        let mut entry =
            archive
                .by_name(ELEVATION_ENTRY)
                .map_err(|err| EngineError::InvalidProject {
                    detail: format!("missing `{ELEVATION_ENTRY}` in .aether archive: {err}"),
                })?;
        let mut buf = Vec::new();
        entry
            .read_to_end(&mut buf)
            .map_err(|err| EngineError::InvalidProject {
                detail: format!("failed reading `{ELEVATION_ENTRY}`: {err}"),
            })?;
        buf
    };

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

    let raw_bytes = zstd::stream::decode_all(Cursor::new(compressed_elev)).map_err(|err| {
        EngineError::InvalidProject {
            detail: format!("failed to decompress `{ELEVATION_ENTRY}`: {err}"),
        }
    })?;

    if raw_bytes.len() != expected_bytes {
        return Err(EngineError::BufferLengthMismatch {
            expected: expected_bytes,
            actual: raw_bytes.len(),
        });
    }

    let mut data = Vec::with_capacity(expected_cells);
    for &chunk in raw_bytes.as_chunks::<4>().0 {
        data.push(f32::from_le_bytes(chunk));
    }

    let grid = Grid::from_vec(manifest.edit_width, manifest.edit_height, data)?;
    let elevation = WorldElevation::new(grid)?;
    Ok((manifest, elevation))
}

/// Writes a `.aether` archive to `path`, creating parent directories as needed.
pub fn save_project_file(
    path: &Path,
    manifest: &ProjectManifest,
    elevation: &WorldElevation,
) -> Result<usize, EngineError> {
    let bytes = encode_project_archive(manifest, elevation)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| EngineError::InvalidProject {
            detail: format!("failed to create directory `{}`: {err}", parent.display()),
        })?;
    }
    fs::write(path, &bytes).map_err(|err| EngineError::InvalidProject {
        detail: format!("failed to write `{}`: {err}", path.display()),
    })?;
    Ok(bytes.len())
}

/// Reads and decodes a `.aether` archive from `path`.
pub fn load_project_file(path: &Path) -> Result<(ProjectManifest, WorldElevation), EngineError> {
    let bytes = fs::read(path).map_err(|err| EngineError::InvalidProject {
        detail: format!("failed to read `{}`: {err}", path.display()),
    })?;
    decode_project_archive(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::climate::{CLIMATE_ENGINE_25D_ID, CLIMATE_ENGINE_25D_VERSION};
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

        let bytes = encode_project_archive(&manifest, &elev).expect("encode .aether");
        // Zstd should compress smoothly varying f32 terrain noticeably smaller than raw 32 KB.
        assert!(bytes.len() < 128 * 64 * 4);

        let (decoded_manifest, decoded_elev) =
            decode_project_archive(&bytes).expect("decode .aether");
        assert_eq!(decoded_manifest, manifest);
        assert_eq!(
            decoded_elev.sculpted_grid().as_slice(),
            elev.sculpted_grid().as_slice()
        );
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
}
