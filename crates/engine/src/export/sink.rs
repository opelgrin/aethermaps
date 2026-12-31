//! Output sinks (directory, ZIP file, ZIP memory), crop extractors, and PNG encoders.

use std::borrow::Cow;
use std::fs::{self, File};
use std::io::{BufWriter, Cursor, Seek, Write};
use std::path::{Path, PathBuf};

use image::{GrayImage, ImageBuffer, ImageFormat, Luma, RgbImage};
use rayon::prelude::*;
use serde::Serialize;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::classification::KoppenClass;
use crate::error::EngineError;
use crate::grid::{BilinearStencil, BilinearX, Grid};
use crate::hydrology::LakeKind;
use crate::project::CropPixels;

use super::{BundleResolution, ExportFormat, ExportReport};

const ZIP_FILE_BUF_BYTES: usize = 256 * 1024;

/// Abstract output target writing either to a directory on disk or a ZIP stream.
pub(super) enum OutputSink {
    Directory {
        root: PathBuf,
        written: Vec<String>,
        total_bytes: u64,
    },
    ZipFile {
        writer: ZipWriter<BufWriter<File>>,
        written: Vec<String>,
        total_bytes: u64,
    },
    ZipMemory {
        writer: ZipWriter<Cursor<Vec<u8>>>,
        written: Vec<String>,
        total_bytes: u64,
    },
}

fn write_zip_entry<W: Write + Seek>(
    writer: &mut ZipWriter<W>,
    written: &mut Vec<String>,
    total_bytes: &mut u64,
    rel_path: &str,
    bytes: &[u8],
    precompressed: bool,
) -> Result<(), EngineError> {
    let opts = if precompressed {
        SimpleFileOptions::default().compression_method(CompressionMethod::Stored)
    } else {
        // Fast Deflate (level 1) preserves standard ZIP compression for JSON, categorical masks,
        // and ocean regions while avoiding multi-second hash-chain stalls on 33 MB f32 rasters.
        SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .compression_level(Some(1))
    };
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

impl OutputSink {
    pub(super) fn new_dir(root: &Path) -> Result<Self, EngineError> {
        fs::create_dir_all(root).map_err(|err| EngineError::ExportFailed {
            detail: format!("failed to create directory `{}`: {err}", root.display()),
        })?;
        Ok(Self::Directory {
            root: root.to_path_buf(),
            written: Vec::new(),
            total_bytes: 0,
        })
    }

    pub(super) fn new_zip_file(path: &Path) -> Result<Self, EngineError> {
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
            writer: ZipWriter::new(BufWriter::with_capacity(ZIP_FILE_BUF_BYTES, file)),
            written: Vec::new(),
            total_bytes: 0,
        })
    }

    pub(super) fn new_zip_memory() -> Self {
        Self::ZipMemory {
            writer: ZipWriter::new(Cursor::new(Vec::new())),
            written: Vec::new(),
            total_bytes: 0,
        }
    }

    pub(super) fn write_entry(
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
            } => write_zip_entry(writer, written, total_bytes, rel_path, bytes, precompressed),
            Self::ZipMemory {
                writer,
                written,
                total_bytes,
            } => write_zip_entry(writer, written, total_bytes, rel_path, bytes, precompressed),
        }
    }

    pub(super) fn finish_to_report(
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
                let mut buffered = writer.finish().map_err(|err| EngineError::ExportFailed {
                    detail: format!("zip finish failed: {err}"),
                })?;
                buffered.flush().map_err(|err| EngineError::ExportFailed {
                    detail: format!("zip flush failed: {err}"),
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

    pub(super) fn finish_to_bytes(self) -> Result<Vec<u8>, EngineError> {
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

/// Encodes a manifest or sidecar; `what` names it in errors.
pub(super) fn to_json(value: &impl Serialize, what: &str) -> Result<Vec<u8>, EngineError> {
    serde_json::to_vec_pretty(value).map_err(|err| EngineError::ExportFailed {
        detail: format!("failed to serialize {what}: {err}"),
    })
}

pub(super) fn write_single_file(path: &Path, bytes: &[u8]) -> Result<(), EngineError> {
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

#[inline]
const fn is_full_globe(grid_w: usize, grid_h: usize, crop: CropPixels) -> bool {
    crop.x0 == 0 && crop.y0 == 0 && crop.width == grid_w && crop.height == grid_h
}

pub(super) fn sample_sim_field_to_target<'a>(
    sim_grid: &'a Grid<f32>,
    target_grid: &Grid<f32>,
    crop: CropPixels,
    resolution: BundleResolution,
) -> (Cow<'a, [f32]>, f32, f32) {
    match resolution {
        BundleResolution::SimGrid => extract_cropped_f32(sim_grid, crop),
        BundleResolution::EditGrid => {
            let tw = target_grid.width();
            let sim_xs: Vec<BilinearX> = (0..crop.width)
                .map(|dx| {
                    let x = (crop.x0 + dx) % tw;
                    sim_grid.bilinear_x(target_grid.lon_deg(x))
                })
                .collect();
            let mut out = vec![0.0_f32; crop.width * crop.height];
            out.par_chunks_exact_mut(crop.width)
                .enumerate()
                .for_each(|(dy, row)| {
                    let y = crop.y0 + dy;
                    let by = sim_grid.bilinear_y(target_grid.lat_deg(y));
                    for (dst, &bx) in row.iter_mut().zip(&sim_xs) {
                        *dst = sim_grid.sample_stencil(BilinearStencil { x: bx, y: by });
                    }
                });
            let (min_v, max_v) = slice_min_max(&out);
            (Cow::Owned(out), min_v, max_v)
        }
    }
}

pub(super) fn extract_cropped_f32(
    grid: &Grid<f32>,
    crop: CropPixels,
) -> (Cow<'_, [f32]>, f32, f32) {
    let (gw, gh) = (grid.width(), grid.height());
    if is_full_globe(gw, gh, crop) {
        let slice = grid.as_slice();
        let (min_v, max_v) = slice_min_max(slice);
        return (Cow::Borrowed(slice), min_v, max_v);
    }

    let mut out = vec![0.0_f32; crop.width * crop.height];
    let src = grid.as_slice();
    let contiguous_row = crop.x0 + crop.width <= gw;
    out.par_chunks_exact_mut(crop.width)
        .enumerate()
        .for_each(|(dy, dst_row)| {
            let src_row = &src[(crop.y0 + dy) * gw..(crop.y0 + dy + 1) * gw];
            if contiguous_row {
                dst_row.copy_from_slice(&src_row[crop.x0..crop.x0 + crop.width]);
            } else {
                let first = gw - crop.x0;
                dst_row[..first].copy_from_slice(&src_row[crop.x0..]);
                dst_row[first..].copy_from_slice(&src_row[..crop.width - first]);
            }
        });
    let (min_v, max_v) = slice_min_max(&out);
    (Cow::Owned(out), min_v, max_v)
}

pub(super) fn extract_cropped_u8(grid: &Grid<u8>, crop: CropPixels) -> Cow<'_, [u8]> {
    let (gw, gh) = (grid.width(), grid.height());
    if is_full_globe(gw, gh, crop) {
        return Cow::Borrowed(grid.as_slice());
    }

    let mut out = vec![0_u8; crop.width * crop.height];
    let src = grid.as_slice();
    let contiguous_row = crop.x0 + crop.width <= gw;
    out.par_chunks_exact_mut(crop.width)
        .enumerate()
        .for_each(|(dy, dst_row)| {
            let src_row = &src[(crop.y0 + dy) * gw..(crop.y0 + dy + 1) * gw];
            if contiguous_row {
                dst_row.copy_from_slice(&src_row[crop.x0..crop.x0 + crop.width]);
            } else {
                let first = gw - crop.x0;
                dst_row[..first].copy_from_slice(&src_row[crop.x0..]);
                dst_row[first..].copy_from_slice(&src_row[..crop.width - first]);
            }
        });
    Cow::Owned(out)
}

pub(super) fn build_water_mask_cropped(
    elev: &Grid<f32>,
    lake_mask: &Grid<u8>,
    crop: CropPixels,
) -> Vec<u8> {
    let gw = elev.width();
    let elev_slice = elev.as_slice();
    let lake_slice = lake_mask.as_slice();
    let mut out = vec![0_u8; crop.width * crop.height];
    out.par_chunks_exact_mut(crop.width)
        .enumerate()
        .for_each(|(dy, dst_row)| {
            let row_off = (crop.y0 + dy) * gw;
            for (dx, dst) in dst_row.iter_mut().enumerate() {
                let x = (crop.x0 + dx) % gw;
                let idx = row_off + x;
                *dst = if elev_slice[idx] < 0.0 {
                    0 // Ocean
                } else {
                    match LakeKind::from_id(lake_slice[idx]).unwrap_or(LakeKind::None) {
                        LakeKind::None => 1,       // Land
                        LakeKind::Freshwater => 2, // Freshwater lake
                        LakeKind::Endorheic => 3,  // Endorheic lake
                    }
                };
            }
        });
    out
}

/// Intensity of a river in masks (`64..=255`), by the logarithm of its discharge over that of the
/// smallest river, `min_ln`.
pub(super) fn river_intensity(discharge_m3ps: f32, min_ln: f32) -> u8 {
    let norm = ((discharge_m3ps.ln() - min_ln) / 8.0).clamp(0.0, 1.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped u8 intensity in 64..=255"
    )]
    let intensity = (64.0 + norm * 191.0).round() as u8;
    intensity
}

/// Intensity by discharge, `0` where no river is shown.
pub(super) fn build_river_mask_cropped(
    discharge: &Grid<f32>,
    koppen: &Grid<u8>,
    crop: CropPixels,
    min_discharge_m3ps: f32,
) -> Vec<u8> {
    let gw = discharge.width();
    let q_slice = discharge.as_slice();
    let koppen_slice = koppen.as_slice();
    let min_ln = min_discharge_m3ps.ln();
    let mut out = vec![0_u8; crop.width * crop.height];
    out.par_chunks_exact_mut(crop.width)
        .enumerate()
        .for_each(|(dy, dst_row)| {
            let row_off = (crop.y0 + dy) * gw;
            for (dx, dst) in dst_row.iter_mut().enumerate() {
                let x = (crop.x0 + dx) % gw;
                let q = q_slice[row_off + x];
                let frozen = KoppenClass::is_frozen_all_year(koppen_slice[row_off + x]);
                *dst = if frozen || q < min_discharge_m3ps {
                    0
                } else {
                    river_intensity(q, min_ln)
                };
            }
        });
    out
}

pub(super) fn encode_f32_as_png16(
    data: &[f32],
    width: usize,
    height: usize,
    min_v: f32,
    max_v: f32,
) -> Result<Vec<u8>, EngineError> {
    let span = f64::from(max_v - min_v);
    let min_f64 = f64::from(min_v);
    let pixels: Vec<u16> = data
        .par_iter()
        .map(|&v| {
            let norm = if span > 1e-9 {
                ((f64::from(v) - min_f64) / span).clamp(0.0, 1.0)
            } else {
                0.0
            };
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped 16-bit normalized pixel value in 0..=65535"
            )]
            let q = (norm * f64::from(u16::MAX)).round() as u16;
            q
        })
        .collect();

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

pub(super) fn encode_u8_as_png8(
    data: &[u8],
    width: usize,
    height: usize,
) -> Result<Vec<u8>, EngineError> {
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

pub(super) fn encode_rgb_png(img: &RgbImage) -> Result<Vec<u8>, EngineError> {
    let mut cursor = Cursor::new(Vec::new());
    img.write_to(&mut cursor, ImageFormat::Png)
        .map_err(|err| EngineError::ExportFailed {
            detail: format!("failed to encode RGB PNG: {err}"),
        })?;
    Ok(cursor.into_inner())
}

pub(super) fn slice_min_max(data: &[f32]) -> (f32, f32) {
    let (min_v, max_v) = if data.len() >= 65_536 {
        data.par_chunks(65_536)
            .map(|chunk| {
                let mut lo = f32::INFINITY;
                let mut hi = f32::NEG_INFINITY;
                for &v in chunk {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
                (lo, hi)
            })
            .reduce(
                || (f32::INFINITY, f32::NEG_INFINITY),
                |(lo_a, hi_a), (lo_b, hi_b)| (lo_a.min(lo_b), hi_a.max(hi_b)),
            )
    } else {
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for &v in data {
            lo = lo.min(v);
            hi = hi.max(v);
        }
        (lo, hi)
    };
    if min_v.is_finite() {
        (min_v, max_v)
    } else {
        (0.0, 0.0)
    }
}

pub(super) fn slice_min_max_u8(data: &[u8]) -> (u8, u8) {
    if data.is_empty() {
        return (0, 0);
    }
    if data.len() >= 65_536 {
        data.par_chunks(65_536)
            .map(|chunk| {
                let mut lo = u8::MAX;
                let mut hi = u8::MIN;
                for &v in chunk {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
                (lo, hi)
            })
            .reduce(
                || (u8::MAX, u8::MIN),
                |(lo_a, hi_a), (lo_b, hi_b)| (lo_a.min(lo_b), hi_a.max(hi_b)),
            )
    } else {
        let mut lo = u8::MAX;
        let mut hi = u8::MIN;
        for &v in data {
            lo = lo.min(v);
            hi = hi.max(v);
        }
        (lo, hi)
    }
}
