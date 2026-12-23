//! Deterministic spherical terrain sculpting brushes and tile-diff Undo/Redo stack.
//!
//! All 6 brushes (`Raise`, `Lower`, `SetAltitude`, `Flatten`, `Smooth`, `MountainRidge`) use
//! true spherical great-circle distances in physical units (`km`), wrap seamlessly across the
//! `±180°` antimeridian, and emit exact dirty-rect patches for incremental WebGL2 `texSubImage2D`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::erosion::{ErosionBrushMode, ErosionBrushParams, apply_erosion_brush};
use crate::error::EngineError;
use crate::grid::{
    EARTH_RADIUS_M, Grid, extend_f32_slice_le_bytes, lat_deg_for_row, lon_deg_for_col, to_f32,
    wrap_lon_deg,
};
use crate::noise::SphericalNoise;

/// Earth radius in kilometers for brush radius math.
const EARTH_RADIUS_KM: f64 = EARTH_RADIUS_M * 1.0e-3;
/// Minimum allowed sculpted elevation (`m`).
pub const MIN_SCULPT_ELEVATION_M: f32 = -9_500.0;
/// Maximum allowed sculpted elevation (`m`).
pub const MAX_SCULPT_ELEVATION_M: f32 = 9_000.0;
/// Minimum allowed effective target elevation (`m`, accommodates `sea_level_offset_m` up to `+500 m`).
const MIN_TARGET_ELEVATION_M: f32 = MIN_SCULPT_ELEVATION_M - 500.0;
/// Maximum allowed effective target elevation (`m`, accommodates `sea_level_offset_m` down to `-500 m`).
const MAX_TARGET_ELEVATION_M: f32 = MAX_SCULPT_ELEVATION_M + 500.0;
/// Cell threshold above which brush row evaluation fans out across `rayon` threads.
const PARALLEL_BRUSH_CELL_THRESHOLD: usize = 16_384;
/// Minimum allowed brush radius (`km`).
pub const MIN_BRUSH_RADIUS_KM: f32 = 5.0;
/// Maximum allowed brush radius (`km`).
pub const MAX_BRUSH_RADIUS_KM: f32 = 4_000.0;
/// Elevation delta per full-strength stamp (`m`) for `Raise` / `Lower`.
const RAISE_LOWER_STEP_M: f32 = 420.0;
/// Peak ridge elevation delta per full-strength stamp (`m`) for `MountainRidge`.
const RIDGE_STEP_M: f32 = 580.0;
/// Tile side length for copy-on-write Undo/Redo snapshots.
const UNDO_TILE_SIZE: usize = 64;
/// Maximum number of Undo/Redo stroke entries retained (`>= 50` per roadmap).
pub const MAX_UNDO_STEPS: usize = 64;

/// Terrain sculpting brush modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushKind {
    /// Raise elevation smoothly inside the brush radius.
    Raise,
    /// Lower elevation smoothly inside the brush radius.
    Lower,
    /// Blend elevation toward an explicit target altitude.
    SetAltitude,
    /// Flatten/plateau terrain toward the brush center or anchor altitude.
    Flatten,
    /// Smooth local terrain relief using a symmetric local neighborhood average.
    Smooth,
    /// Stamp deterministic ridged multifractal mountain chains.
    MountainRidge,
    /// Localized hydraulic droplet and/or thermal talus erosion.
    Erode,
}

/// Radial falloff curve from brush center (`r = 0`) to edge (`r = 1`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushFalloff {
    /// Smooth cubic-squared bell curve `(1 - r²)²`.
    #[default]
    Smooth,
    /// Linear cone `1 - r`.
    Linear,
    /// Sharp peak `(1 - r)^2.5`.
    Sharp,
}

impl BrushFalloff {
    /// Evaluates normalized falloff weight in `[0.0, 1.0]` for normalized radius `r` in `[0.0, 1.0]`.
    #[inline]
    #[must_use]
    pub fn weight(self, r: f32) -> f32 {
        let clamped = r.clamp(0.0, 1.0);
        match self {
            Self::Smooth => {
                let u = 1.0 - clamped * clamped;
                u * u
            }
            Self::Linear => 1.0 - clamped,
            Self::Sharp => (1.0 - clamped).powf(2.5),
        }
    }
}

/// Optional coastline lock for sculpting brushes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushLock {
    /// Edit both land and ocean freely.
    #[default]
    None,
    /// Only modify land cells (`effective_elevation_m >= 0`).
    LandOnly,
    /// Only modify ocean cells (`effective_elevation_m < 0`).
    OceanOnly,
}

/// Single terrain sculpting brush stroke submitted from the UI canvas.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BrushStroke {
    /// Sculpting brush operation.
    pub kind: BrushKind,
    /// Brush center latitude (`deg`, `[-90, 90]`).
    pub lat_deg: f64,
    /// Brush center longitude (`deg`, `[-180, 180]`).
    pub lon_deg: f64,
    /// Brush radius on the planetary surface (`km`).
    pub radius_km: f32,
    /// Normalized brush strength (`0.0..=1.0`).
    pub strength: f32,
    /// Radial falloff profile.
    #[serde(default)]
    pub falloff: BrushFalloff,
    /// Optional target altitude (`m`, effective elevation) for `SetAltitude` or `Flatten` anchor.
    pub target_elevation_m: Option<f32>,
    /// Optional land/ocean lock.
    #[serde(default)]
    pub lock: BrushLock,
    /// Optional logical drag stroke ID; stamps sharing an ID coalesce into one Undo/Redo step.
    #[serde(default)]
    pub stroke_id: Option<u64>,
    /// Optional noise seed for `MountainRidge` or `Erode` (deterministic default if omitted).
    #[serde(default)]
    pub seed: Option<u64>,
    /// Optional sub-mode for `Erode` (`combined`, `hydraulic`, or `thermal`).
    #[serde(default)]
    pub erosion_mode: ErosionBrushMode,
}

impl BrushStroke {
    /// Validates finite inputs and physical parameter bounds.
    pub fn validate(&self) -> Result<(), EngineError> {
        if !self.lat_deg.is_finite() || !self.lon_deg.is_finite() {
            return Err(EngineError::NonFiniteValue {
                context: "BrushStroke coordinates",
            });
        }
        if !self.radius_km.is_finite()
            || self.radius_km < MIN_BRUSH_RADIUS_KM
            || self.radius_km > MAX_BRUSH_RADIUS_KM
        {
            return Err(EngineError::InvalidParameter {
                name: "radius_km",
                value: self.radius_km,
                min: MIN_BRUSH_RADIUS_KM,
                max: MAX_BRUSH_RADIUS_KM,
            });
        }
        if !self.strength.is_finite() || self.strength < 0.0 || self.strength > 1.0 {
            return Err(EngineError::InvalidParameter {
                name: "strength",
                value: self.strength,
                min: 0.0,
                max: 1.0,
            });
        }
        if let Some(target) = self.target_elevation_m
            && (!target.is_finite()
                || target < MIN_TARGET_ELEVATION_M
                || target > MAX_TARGET_ELEVATION_M)
        {
            return Err(EngineError::InvalidParameter {
                name: "target_elevation_m",
                value: target,
                min: MIN_TARGET_ELEVATION_M,
                max: MAX_TARGET_ELEVATION_M,
            });
        }
        Ok(())
    }
}

/// Rectangular edit-grid region modified by a brush stroke or Undo/Redo operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirtyRect {
    /// Left column index (`0..edit_width`).
    pub x: usize,
    /// Top row index (`0..edit_height`).
    pub y: usize,
    /// Width of the dirty region in cells.
    pub width: usize,
    /// Height of the dirty region in cells.
    pub height: usize,
    /// Updated terrain revision counter.
    pub terrain_revision: u64,
}

/// Incremental dirty-rect update including raw little-endian `f32` effective elevations for
/// immediate GPU `texSubImage2D` upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirtyPatch {
    /// Modified rectangle metadata and new terrain revision.
    pub rect: DirtyRect,
    /// Row-major little-endian `f32` effective elevations covering `rect` (`width * height * 4` bytes).
    pub elevation_bytes: Vec<u8>,
    /// Whether Undo is available after this operation.
    pub can_undo: bool,
    /// Whether Redo is available after this operation.
    pub can_redo: bool,
}

impl DirtyPatch {
    /// Fixed little-endian binary header size (`28` bytes, 4-byte aligned for zero-copy `Float32Array`).
    pub const WIRE_HEADER_BYTES: usize = 28;

    /// Packs metadata + raw little-endian `f32` elevation bytes into one contiguous binary frame:
    /// `[x:u32, y:u32, width:u32, height:u32, revision:u64, flags:u32, f32_pixels...]`.
    #[must_use]
    pub fn to_wire_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::WIRE_HEADER_BYTES + self.elevation_bytes.len());
        #[expect(
            clippy::cast_possible_truncation,
            reason = "grid dimensions fit comfortably in u32"
        )]
        {
            out.extend_from_slice(&(self.rect.x as u32).to_le_bytes());
            out.extend_from_slice(&(self.rect.y as u32).to_le_bytes());
            out.extend_from_slice(&(self.rect.width as u32).to_le_bytes());
            out.extend_from_slice(&(self.rect.height as u32).to_le_bytes());
        }
        out.extend_from_slice(&self.rect.terrain_revision.to_le_bytes());
        let flags: u32 = u32::from(self.can_undo) | (u32::from(self.can_redo) << 1);
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&self.elevation_bytes);
        out
    }
}

#[derive(Debug, Clone)]
struct TileDiff {
    tile_w: usize,
    tile_h: usize,
    before: Vec<f32>,
    after: Vec<f32>,
}

#[derive(Debug, Clone)]
struct UndoEntry {
    stroke_id: Option<u64>,
    tiles: BTreeMap<(usize, usize), TileDiff>,
}

/// Memory-efficient `64×64` tile-diff Undo/Redo stack retaining up to [`MAX_UNDO_STEPS`] strokes.
#[derive(Debug, Default)]
pub struct TileUndoStack {
    undo: VecDeque<UndoEntry>,
    redo: Vec<UndoEntry>,
}

impl TileUndoStack {
    /// Clears all recorded history (called when replacing the active world).
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// Returns `true` if at least one stroke can be undone.
    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Returns `true` if at least one undone stroke can be redone.
    #[must_use]
    pub const fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Number of strokes currently on the Undo stack.
    #[must_use]
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    /// Number of strokes currently on the Redo stack.
    #[must_use]
    pub const fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    /// Records the pre-edit state of every tile in `tiles` before a brush mutation.
    fn capture_before(
        &mut self,
        grid: &Grid<f32>,
        tiles: &[(usize, usize)],
        stroke_id: Option<u64>,
    ) {
        let coalesce = stroke_id.is_some()
            && self
                .undo
                .back()
                .is_some_and(|entry| entry.stroke_id == stroke_id);

        if !coalesce {
            self.redo.clear();
            if self.undo.len() >= MAX_UNDO_STEPS {
                self.undo.pop_front();
            }
            self.undo.push_back(UndoEntry {
                stroke_id,
                tiles: BTreeMap::new(),
            });
        }

        if let Some(entry) = self.undo.back_mut() {
            for &(tx, ty) in tiles {
                entry.tiles.entry((tx, ty)).or_insert_with(|| {
                    let (tile_w, tile_h, data) = read_tile(grid, tx, ty);
                    TileDiff {
                        tile_w,
                        tile_h,
                        before: data.clone(),
                        after: data,
                    }
                });
            }
        }
    }

    /// Records the post-edit state of every tile in `tiles` after a brush mutation in-place.
    fn capture_after(&mut self, grid: &Grid<f32>, tiles: &[(usize, usize)]) {
        if let Some(entry) = self.undo.back_mut() {
            for &(tx, ty) in tiles {
                if let Some(diff) = entry.tiles.get_mut(&(tx, ty)) {
                    read_tile_into(grid, tx, ty, &mut diff.after);
                }
            }
        }
    }

    /// Records a single Undo step covering every `64×64` tile whose contents changed between
    /// `before` and `after` (leaving untouched tiles—such as ocean—unallocated).
    ///
    /// Returns `true` if at least one tile changed and was pushed onto the Undo stack.
    pub fn record_grid_diff(&mut self, before: &Grid<f32>, after: &Grid<f32>) -> bool {
        debug_assert_eq!(before.width(), after.width());
        debug_assert_eq!(before.height(), after.height());
        let tiles_x = before.width().div_ceil(UNDO_TILE_SIZE);
        let tiles_y = before.height().div_ceil(UNDO_TILE_SIZE);
        let mut tiles = BTreeMap::new();

        for ty in 0..tiles_y {
            for tx in 0..tiles_x {
                let (tile_w, tile_h, before_data) = read_tile(before, tx, ty);
                let (_, _, after_data) = read_tile(after, tx, ty);
                if before_data != after_data {
                    tiles.insert(
                        (tx, ty),
                        TileDiff {
                            tile_w,
                            tile_h,
                            before: before_data,
                            after: after_data,
                        },
                    );
                }
            }
        }

        if tiles.is_empty() {
            return false;
        }
        self.redo.clear();
        if self.undo.len() >= MAX_UNDO_STEPS {
            self.undo.pop_front();
        }
        self.undo.push_back(UndoEntry {
            stroke_id: None,
            tiles,
        });
        true
    }

    /// Undoes the most recent stroke, returning the modified `(x, y, width, height)` bounding box.
    pub fn undo(&mut self, grid: &mut Grid<f32>) -> Option<(usize, usize, usize, usize)> {
        let entry = self.undo.pop_back()?;
        let rect = apply_entry_tiles(grid, &entry, false);
        self.redo.push(entry);
        rect
    }

    /// Reapplies the most recently undone stroke, returning the modified bounding box.
    pub fn redo(&mut self, grid: &mut Grid<f32>) -> Option<(usize, usize, usize, usize)> {
        let entry = self.redo.pop()?;
        let rect = apply_entry_tiles(grid, &entry, true);
        if self.undo.len() >= MAX_UNDO_STEPS {
            self.undo.pop_front();
        }
        self.undo.push_back(entry);
        rect
    }
}

/// Applies `stroke` directly to `sculpted_m`, recording undo tiles in `history` and returning
/// the modified `(x, y, width, height)` bounding rectangle.
pub fn apply_brush_to_grid(
    sculpted_m: &mut Grid<f32>,
    sea_level_offset_m: f32,
    stroke: BrushStroke,
    history: &mut TileUndoStack,
) -> Result<(usize, usize, usize, usize), EngineError> {
    stroke.validate()?;

    let w = sculpted_m.width();
    let h = sculpted_m.height();
    let lat_c = stroke.lat_deg.clamp(-90.0, 90.0);
    let lon_c = wrap_lon_deg(stroke.lon_deg);
    let radius_km = f64::from(stroke.radius_km);
    let ang_radius_rad = (radius_km / EARTH_RADIUS_KM).min(std::f64::consts::PI);
    let ang_radius_deg = ang_radius_rad.to_degrees();

    let dlat_cell = 180.0 / h as f64;
    let dlon_cell = 360.0 / w as f64;

    // Latitude row bounds (y=0 is +90°N, y=h-1 is -90°S)
    let lat_max = (lat_c + ang_radius_deg + dlat_cell).min(90.0);
    let lat_min = (lat_c - ang_radius_deg - dlat_cell).max(-90.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "row indices are bounded within 0..h"
    )]
    let y_min = (((90.0 - lat_max) / dlat_cell).floor().max(0.0) as usize).min(h - 1);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "row indices are bounded within 0..h"
    )]
    let y_max = (((90.0 - lat_min) / dlat_cell).ceil().max(0.0) as usize).min(h - 1);

    // Longitude half-span widens near the poles; cap at full global wrap if touching a pole.
    let max_abs_lat = lat_max.abs().max(lat_min.abs());
    let cos_pole = max_abs_lat.to_radians().cos();
    let full_wrap = cos_pole < 0.08 || (ang_radius_deg / cos_pole) >= 175.0;

    let (rect_x, rect_w, col_list): (usize, usize, Vec<usize>) = if full_wrap {
        (0, w, (0..w).collect())
    } else {
        let half_lon_deg = (ang_radius_deg / cos_pole) + dlon_cell;
        let center_fx = (lon_c + 180.0) / dlon_cell;
        let half_cells = (half_lon_deg / dlon_cell).ceil();
        #[expect(
            clippy::cast_possible_truncation,
            reason = "grid column offsets fit in isize"
        )]
        let ix0 = (center_fx - half_cells).floor() as isize;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "grid column offsets fit in isize"
        )]
        let ix1 = (center_fx + half_cells).ceil() as isize;

        let span = usize::try_from(ix1 - ix0 + 1).unwrap_or(w).min(w);
        if span >= w || ix0 < 0 || ix1 >= w.cast_signed() {
            // Straddles ±180° antimeridian: mark full row band dirty so one texSubImage2D covers both edges.
            let mut cols = Vec::with_capacity(span);
            for dx in 0..span {
                cols.push(sculpted_m.wrap_x(ix0 + dx.cast_signed()));
            }
            (0, w, cols)
        } else {
            let x0 = usize::try_from(ix0).unwrap_or(0);
            let cols: Vec<usize> = (x0..(x0 + span)).collect();
            (x0, span, cols)
        }
    };

    let dirty_rect = (rect_x, y_min, rect_w, y_max - y_min + 1);
    let touched_tiles = tiles_overlapping_band(y_min, y_max, &col_list);
    history.capture_before(sculpted_m, &touched_tiles, stroke.stroke_id);

    if stroke.kind == BrushKind::Erode {
        let base_seed = stroke
            .seed
            .unwrap_or(0xE0DE_5EED)
            .wrapping_add(stroke.stroke_id.unwrap_or(0).wrapping_mul(0x9E37_79B9));
        apply_erosion_brush(
            sculpted_m,
            sea_level_offset_m,
            y_min,
            y_max,
            &col_list,
            ErosionBrushParams {
                lat_deg: lat_c,
                lon_deg: lon_c,
                radius_km: stroke.radius_km,
                strength: stroke.strength,
                falloff: stroke.falloff,
                lock: stroke.lock,
                mode: stroke.erosion_mode,
                seed: base_seed,
            },
        );
        history.capture_after(sculpted_m, &touched_tiles);
        return Ok(dirty_rect);
    }

    // Reference elevation for Flatten (explicit anchor or center cell)
    let flatten_target_sculpted = if let Some(target_eff) = stroke.target_elevation_m {
        target_eff + sea_level_offset_m
    } else {
        let (cx, cy) = sculpted_m.nearest_cell(lat_c, lon_c);
        *sculpted_m.get(cx, cy)
    };

    // Snapshot of the vertical band for order-independent Smooth brush
    let smooth_snapshot: Option<Vec<f32>> = if stroke.kind == BrushKind::Smooth {
        let snap_y0 = y_min.saturating_sub(1);
        let snap_y1 = (y_max + 1).min(h - 1);
        let mut buf = Vec::with_capacity((snap_y1 - snap_y0 + 1) * w);
        for y in snap_y0..=snap_y1 {
            buf.extend_from_slice(&sculpted_m.as_slice()[y * w..(y + 1) * w]);
        }
        Some(buf)
    } else {
        None
    };
    let snap_y0 = y_min.saturating_sub(1);

    let ridge_noise = (stroke.kind == BrushKind::MountainRidge)
        .then(|| SphericalNoise::new(stroke.seed.unwrap_or(0xA37E_5C01)));

    let lat_c_rad = lat_c.to_radians();
    let lon_c_rad = lon_c.to_radians();
    let sin_lat_c = lat_c_rad.sin();
    let cos_lat_c = lat_c_rad.cos();

    let eval_row = |y: usize, row: &mut [f32]| {
        let lat = lat_deg_for_row(y, h);
        let lat_rad = lat.to_radians();
        let sin_lat = lat_rad.sin();
        let cos_lat = lat_rad.cos();

        for &x in &col_list {
            let lon = lon_deg_for_col(x, w);
            let dlon_rad = lon.to_radians() - lon_c_rad;
            let cos_angle =
                (sin_lat_c * sin_lat + cos_lat_c * cos_lat * dlon_rad.cos()).clamp(-1.0, 1.0);
            let dist_km = EARTH_RADIUS_KM * cos_angle.acos();
            if dist_km > radius_km {
                continue;
            }

            let r_norm = to_f32(dist_km / radius_km);
            let weight = stroke.falloff.weight(r_norm);
            if weight <= 1.0e-5 {
                continue;
            }

            let current_sculpted = row[x];
            let current_eff = current_sculpted - sea_level_offset_m;
            match stroke.lock {
                BrushLock::LandOnly if current_eff < 0.0 => continue,
                BrushLock::OceanOnly if current_eff >= 0.0 => continue,
                BrushLock::None | BrushLock::LandOnly | BrushLock::OceanOnly => {}
            }

            let updated = match stroke.kind {
                BrushKind::Raise => {
                    current_sculpted + stroke.strength * RAISE_LOWER_STEP_M * weight
                }
                BrushKind::Lower => {
                    current_sculpted - stroke.strength * RAISE_LOWER_STEP_M * weight
                }
                BrushKind::SetAltitude => {
                    let target_sculpted =
                        stroke.target_elevation_m.unwrap_or(500.0) + sea_level_offset_m;
                    let blend = (stroke.strength * weight).clamp(0.0, 1.0);
                    current_sculpted + (target_sculpted - current_sculpted) * blend
                }
                BrushKind::Flatten => {
                    let blend = (stroke.strength * weight).clamp(0.0, 1.0);
                    current_sculpted + (flatten_target_sculpted - current_sculpted) * blend
                }
                BrushKind::Smooth => {
                    let avg = if let Some(ref snap) = smooth_snapshot {
                        sample_gaussian_3x3(snap, w, h, snap_y0, x, y)
                    } else {
                        current_sculpted
                    };
                    let blend = (stroke.strength * weight).clamp(0.0, 1.0);
                    current_sculpted + (avg - current_sculpted) * blend
                }
                BrushKind::MountainRidge => {
                    let noise_val = ridge_noise.as_ref().map_or(0.5, |n| {
                        let xyz = SphericalNoise::unit_sphere(lat_rad, lon.to_radians());
                        let ridge = n.ridged_sphere(xyz, 7.5, 4, 2.15, 0.52);
                        let detail = n.fbm_sphere(xyz, 16.0, 3, 2.0, 0.5) * 0.5 + 0.5;
                        to_f32((0.75 * ridge + 0.25 * detail).clamp(0.0, 1.0))
                    });
                    current_sculpted
                        + stroke.strength * RIDGE_STEP_M * weight * (0.25 + 1.15 * noise_val)
                }
                BrushKind::Erode => current_sculpted,
            };

            row[x] = updated.clamp(MIN_SCULPT_ELEVATION_M, MAX_SCULPT_ELEVATION_M);
        }
    };

    let row_count = y_max - y_min + 1;
    let band_slice = &mut sculpted_m.as_mut_slice()[y_min * w..(y_max + 1) * w];
    if row_count.saturating_mul(col_list.len()) >= PARALLEL_BRUSH_CELL_THRESHOLD {
        band_slice
            .par_chunks_exact_mut(w)
            .enumerate()
            .for_each(|(dy, row)| eval_row(y_min + dy, row));
    } else {
        for (dy, row) in band_slice.chunks_exact_mut(w).enumerate() {
            eval_row(y_min + dy, row);
        }
    }

    history.capture_after(sculpted_m, &touched_tiles);
    Ok(dirty_rect)
}

/// Encodes effective elevation (`sculpted - sea_level_offset_m`) inside `rect` directly into
/// `out` as row-major little-endian `f32` bytes (fast-pathing zero sea-level offset via bulk copy).
pub(crate) fn extend_effective_rect_f32_bytes(
    out: &mut Vec<u8>,
    sculpted_m: &Grid<f32>,
    sea_level_offset_m: f32,
    rect: DirtyRect,
) {
    let w = sculpted_m.width();
    let slice = sculpted_m.as_slice();
    out.reserve(rect.width * rect.height * size_of::<f32>());
    if sea_level_offset_m == 0.0 {
        for dy in 0..rect.height {
            let row = (rect.y + dy) * w + rect.x;
            extend_f32_slice_le_bytes(out, &slice[row..row + rect.width]);
        }
    } else {
        for dy in 0..rect.height {
            let row = (rect.y + dy) * w + rect.x;
            for &raw in &slice[row..row + rect.width] {
                out.extend_from_slice(&(raw - sea_level_offset_m).to_le_bytes());
            }
        }
    }
}

/// Encodes effective elevation (`sculpted - sea_level_offset_m`) inside `rect` into row-major
/// little-endian `f32` bytes for fast incremental WebGL2 `texSubImage2D`.
#[must_use]
pub fn encode_effective_rect_f32(
    sculpted_m: &Grid<f32>,
    sea_level_offset_m: f32,
    rect: DirtyRect,
) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(rect.width * rect.height * size_of::<f32>());
    extend_effective_rect_f32_bytes(&mut bytes, sculpted_m, sea_level_offset_m, rect);
    bytes
}

/// Packs a [`DirtyPatch`] header + effective elevation bytes directly into one contiguous wire
/// frame without allocating an intermediate `elevation_bytes` buffer.
#[must_use]
pub(crate) fn encode_dirty_patch_wire_bytes(
    sculpted_m: &Grid<f32>,
    sea_level_offset_m: f32,
    rect: DirtyRect,
    can_undo: bool,
    can_redo: bool,
) -> Vec<u8> {
    let payload_bytes = rect.width * rect.height * size_of::<f32>();
    let mut out = Vec::with_capacity(DirtyPatch::WIRE_HEADER_BYTES + payload_bytes);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "grid dimensions fit comfortably in u32"
    )]
    {
        out.extend_from_slice(&(rect.x as u32).to_le_bytes());
        out.extend_from_slice(&(rect.y as u32).to_le_bytes());
        out.extend_from_slice(&(rect.width as u32).to_le_bytes());
        out.extend_from_slice(&(rect.height as u32).to_le_bytes());
    }
    out.extend_from_slice(&rect.terrain_revision.to_le_bytes());
    let flags: u32 = u32::from(can_undo) | (u32::from(can_redo) << 1);
    out.extend_from_slice(&flags.to_le_bytes());
    extend_effective_rect_f32_bytes(&mut out, sculpted_m, sea_level_offset_m, rect);
    out
}

fn sample_gaussian_3x3(
    snap: &[f32],
    w: usize,
    h: usize,
    snap_y0: usize,
    x: usize,
    y: usize,
) -> f32 {
    const KERNEL: [(isize, isize, f32); 9] = [
        (-1, -1, 1.0),
        (0, -1, 2.0),
        (1, -1, 1.0),
        (-1, 0, 2.0),
        (0, 0, 4.0),
        (1, 0, 2.0),
        (-1, 1, 1.0),
        (0, 1, 2.0),
        (1, 1, 1.0),
    ];
    let mut sum = 0.0_f32;
    let mut w_sum = 0.0_f32;
    for (dx, dy, kw) in KERNEL {
        let ny = (y.cast_signed() + dy)
            .clamp(0, h.cast_signed() - 1)
            .cast_unsigned();
        let nx = (x.cast_signed() + dx)
            .rem_euclid(w.cast_signed())
            .cast_unsigned();
        let local_row = ny - snap_y0;
        sum += snap[local_row * w + nx] * kw;
        w_sum += kw;
    }
    sum / w_sum
}

fn tiles_overlapping_band(y_min: usize, y_max: usize, cols: &[usize]) -> Vec<(usize, usize)> {
    if cols.is_empty() || y_min > y_max {
        return Vec::new();
    }
    let tx_set: BTreeSet<usize> = cols.iter().map(|&x| x / UNDO_TILE_SIZE).collect();
    let ty0 = y_min / UNDO_TILE_SIZE;
    let ty1 = y_max / UNDO_TILE_SIZE;
    let mut out = Vec::with_capacity(tx_set.len() * (ty1 - ty0 + 1));
    for ty in ty0..=ty1 {
        for &tx in &tx_set {
            out.push((tx, ty));
        }
    }
    out
}

fn read_tile(grid: &Grid<f32>, tx: usize, ty: usize) -> (usize, usize, Vec<f32>) {
    let x0 = tx * UNDO_TILE_SIZE;
    let y0 = ty * UNDO_TILE_SIZE;
    let tile_w = UNDO_TILE_SIZE.min(grid.width().saturating_sub(x0));
    let tile_h = UNDO_TILE_SIZE.min(grid.height().saturating_sub(y0));
    let mut data = Vec::with_capacity(tile_w * tile_h);
    read_tile_into(grid, tx, ty, &mut data);
    (tile_w, tile_h, data)
}

fn read_tile_into(grid: &Grid<f32>, tx: usize, ty: usize, out: &mut Vec<f32>) {
    let x0 = tx * UNDO_TILE_SIZE;
    let y0 = ty * UNDO_TILE_SIZE;
    let tile_w = UNDO_TILE_SIZE.min(grid.width().saturating_sub(x0));
    let tile_h = UNDO_TILE_SIZE.min(grid.height().saturating_sub(y0));
    out.clear();
    out.reserve(tile_w * tile_h);
    let w = grid.width();
    let slice = grid.as_slice();
    for dy in 0..tile_h {
        let row = (y0 + dy) * w + x0;
        out.extend_from_slice(&slice[row..row + tile_w]);
    }
}

fn apply_entry_tiles(
    grid: &mut Grid<f32>,
    entry: &UndoEntry,
    use_after: bool,
) -> Option<(usize, usize, usize, usize)> {
    if entry.tiles.is_empty() {
        return None;
    }
    let w = grid.width();
    let slice = grid.as_mut_slice();
    let mut min_x = usize::MAX;
    let mut min_y = usize::MAX;
    let mut max_x = 0_usize;
    let mut max_y = 0_usize;

    for (&(tx, ty), diff) in &entry.tiles {
        let x0 = tx * UNDO_TILE_SIZE;
        let y0 = ty * UNDO_TILE_SIZE;
        let src = if use_after { &diff.after } else { &diff.before };
        for dy in 0..diff.tile_h {
            let dst_off = (y0 + dy) * w + x0;
            let src_off = dy * diff.tile_w;
            slice[dst_off..dst_off + diff.tile_w]
                .copy_from_slice(&src[src_off..src_off + diff.tile_w]);
        }
        min_x = min_x.min(x0);
        min_y = min_y.min(y0);
        max_x = max_x.max(x0 + diff.tile_w - 1);
        max_y = max_y.max(y0 + diff.tile_h - 1);
    }

    Some((min_x, min_y, max_x - min_x + 1, max_y - min_y + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_grid(w: usize, h: usize, val: f32) -> Grid<f32> {
        Grid::new(w, h, val).expect("grid constructs")
    }

    #[test]
    fn raise_lower_set_flatten_smooth_and_ridge_behave_physically() {
        let mut g = flat_grid(128, 64, 0.0);
        let mut hist = TileUndoStack::default();

        // 1. Raise at equator/prime meridian
        apply_brush_to_grid(
            &mut g,
            0.0,
            BrushStroke {
                kind: BrushKind::Raise,
                lat_deg: 0.0,
                lon_deg: 0.0,
                radius_km: 800.0,
                strength: 1.0,
                falloff: BrushFalloff::Smooth,
                target_elevation_m: None,
                lock: BrushLock::None,
                stroke_id: Some(1),
                seed: None,
                erosion_mode: ErosionBrushMode::Combined,
            },
            &mut hist,
        )
        .expect("raise succeeds");
        let (cx, cy) = g.nearest_cell(0.0, 0.0);
        let raised = *g.get(cx, cy);
        assert!(raised > 350.0, "expected raise > 350 m, got {raised}");

        // 2. Lower back down
        apply_brush_to_grid(
            &mut g,
            0.0,
            BrushStroke {
                kind: BrushKind::Lower,
                lat_deg: 0.0,
                lon_deg: 0.0,
                radius_km: 800.0,
                strength: 0.5,
                falloff: BrushFalloff::Smooth,
                target_elevation_m: None,
                lock: BrushLock::None,
                stroke_id: Some(2),
                seed: None,
                erosion_mode: ErosionBrushMode::Combined,
            },
            &mut hist,
        )
        .expect("lower succeeds");
        assert!(*g.get(cx, cy) < raised);

        // 3. SetAltitude at exact cell center hits target cleanly
        let (clat, clon) = (g.lat_deg(cy), g.lon_deg(cx));
        apply_brush_to_grid(
            &mut g,
            0.0,
            BrushStroke {
                kind: BrushKind::SetAltitude,
                lat_deg: clat,
                lon_deg: clon,
                radius_km: 800.0,
                strength: 1.0,
                falloff: BrushFalloff::Linear,
                target_elevation_m: Some(2_000.0),
                lock: BrushLock::None,
                stroke_id: Some(3),
                seed: None,
                erosion_mode: ErosionBrushMode::Combined,
            },
            &mut hist,
        )
        .expect("set_altitude succeeds");
        assert!((*g.get(cx, cy) - 2_000.0).abs() < 1.0);

        // 4. Smooth reduces a sharp peak
        *g.get_mut(cx, cy) = 5_000.0;
        apply_brush_to_grid(
            &mut g,
            0.0,
            BrushStroke {
                kind: BrushKind::Smooth,
                lat_deg: 0.0,
                lon_deg: 0.0,
                radius_km: 600.0,
                strength: 1.0,
                falloff: BrushFalloff::Smooth,
                target_elevation_m: None,
                lock: BrushLock::None,
                stroke_id: Some(4),
                seed: None,
                erosion_mode: ErosionBrushMode::Combined,
            },
            &mut hist,
        )
        .expect("smooth succeeds");
        assert!(*g.get(cx, cy) < 4_500.0);

        // 5. MountainRidge raises positive relief deterministically
        let before_ridge = *g.get(cx, cy);
        apply_brush_to_grid(
            &mut g,
            0.0,
            BrushStroke {
                kind: BrushKind::MountainRidge,
                lat_deg: 0.0,
                lon_deg: 0.0,
                radius_km: 700.0,
                strength: 0.8,
                falloff: BrushFalloff::Smooth,
                target_elevation_m: None,
                lock: BrushLock::None,
                stroke_id: Some(5),
                seed: Some(42),
                erosion_mode: ErosionBrushMode::Combined,
            },
            &mut hist,
        )
        .expect("ridge succeeds");
        assert!(*g.get(cx, cy) > before_ridge);
        assert!(g.is_all_finite());
    }

    #[test]
    fn land_and_ocean_locks_protect_opposite_cells() {
        let mut g = flat_grid(64, 32, -500.0);
        // Make east half land
        for y in 0..32 {
            for x in 32..64 {
                *g.get_mut(x, y) = 200.0;
            }
        }
        let mut hist = TileUndoStack::default();

        apply_brush_to_grid(
            &mut g,
            0.0,
            BrushStroke {
                kind: BrushKind::Raise,
                lat_deg: 0.0,
                lon_deg: 0.0,
                radius_km: 1_500.0,
                strength: 1.0,
                falloff: BrushFalloff::Smooth,
                target_elevation_m: None,
                lock: BrushLock::LandOnly,
                stroke_id: Some(10),
                seed: None,
                erosion_mode: ErosionBrushMode::Combined,
            },
            &mut hist,
        )
        .expect("land-only raise succeeds");

        // Ocean cells on west side must remain untouched (-500.0)
        for y in 0..32 {
            for x in 0..32 {
                assert!((*g.get(x, y) + 500.0).abs() < 1e-6);
            }
        }
        // Land cell near prime meridian must have risen
        assert!(*g.get(32, 16) > 250.0);
    }

    #[test]
    fn antimeridian_brush_wraps_seamlessly_and_undo_supports_over_50_steps() {
        let mut g = flat_grid(128, 64, 0.0);
        let original = g.clone();
        let mut hist = TileUndoStack::default();

        // Stamp right on the ±180° seam
        let rect = apply_brush_to_grid(
            &mut g,
            0.0,
            BrushStroke {
                kind: BrushKind::Raise,
                lat_deg: 0.0,
                lon_deg: 180.0,
                radius_km: 900.0,
                strength: 1.0,
                falloff: BrushFalloff::Smooth,
                target_elevation_m: None,
                lock: BrushLock::None,
                stroke_id: Some(1),
                seed: None,
                erosion_mode: ErosionBrushMode::Combined,
            },
            &mut hist,
        )
        .expect("antimeridian raise succeeds");
        assert_eq!(rect.0, 0);
        assert_eq!(rect.2, 128);
        assert!(*g.get(0, 32) > 300.0);
        assert!(*g.get(127, 32) > 300.0);
        assert!((*g.get(0, 32) - *g.get(127, 32)).abs() < 1.0);

        // Coalesce second stamp on same stroke_id
        apply_brush_to_grid(
            &mut g,
            0.0,
            BrushStroke {
                kind: BrushKind::Raise,
                lat_deg: 0.0,
                lon_deg: 180.0,
                radius_km: 900.0,
                strength: 0.5,
                falloff: BrushFalloff::Smooth,
                target_elevation_m: None,
                lock: BrushLock::None,
                stroke_id: Some(1),
                seed: None,
                erosion_mode: ErosionBrushMode::Combined,
            },
            &mut hist,
        )
        .expect("coalesced stamp succeeds");
        assert_eq!(hist.undo_depth(), 1);

        let after_first = g.clone();
        assert!(hist.undo(&mut g).is_some());
        assert_eq!(g, original);
        assert!(hist.redo(&mut g).is_some());
        assert_eq!(g, after_first);

        // Push 55 more distinct strokes and verify >= 50 undo depth
        for id in 2_u64..=56 {
            apply_brush_to_grid(
                &mut g,
                0.0,
                BrushStroke {
                    kind: BrushKind::Raise,
                    lat_deg: 0.0,
                    lon_deg: 0.0,
                    radius_km: 300.0,
                    strength: 0.1,
                    falloff: BrushFalloff::Smooth,
                    target_elevation_m: None,
                    lock: BrushLock::None,
                    stroke_id: Some(id),
                    seed: None,
                    erosion_mode: ErosionBrushMode::Combined,
                },
                &mut hist,
            )
            .expect("stroke succeeds");
        }
        assert!(hist.undo_depth() >= 50);
    }

    #[test]
    fn flatten_accepts_effective_target_with_nonzero_sea_level_offset() {
        let mut g = flat_grid(64, 32, -9_400.0);
        let mut hist = TileUndoStack::default();

        // With sea_level_offset_m = +400 m, effective elevation is -9,800 m.
        apply_brush_to_grid(
            &mut g,
            400.0,
            BrushStroke {
                kind: BrushKind::Flatten,
                lat_deg: 0.0,
                lon_deg: 0.0,
                radius_km: 600.0,
                strength: 1.0,
                falloff: BrushFalloff::Smooth,
                target_elevation_m: Some(-9_800.0),
                lock: BrushLock::None,
                stroke_id: Some(1),
                seed: None,
                erosion_mode: ErosionBrushMode::Combined,
            },
            &mut hist,
        )
        .expect("effective target within sea-level offset margin should be accepted");
        assert!(g.is_all_finite());
    }

    #[test]
    fn antimeridian_undo_snapshots_only_edge_tiles() {
        let mut g = flat_grid(512, 256, 0.0);
        let mut hist = TileUndoStack::default();

        apply_brush_to_grid(
            &mut g,
            0.0,
            BrushStroke {
                kind: BrushKind::Raise,
                lat_deg: 0.0,
                lon_deg: 180.0,
                radius_km: 300.0,
                strength: 1.0,
                falloff: BrushFalloff::Smooth,
                target_elevation_m: None,
                lock: BrushLock::None,
                stroke_id: Some(99),
                seed: None,
                erosion_mode: ErosionBrushMode::Combined,
            },
            &mut hist,
        )
        .expect("antimeridian stroke succeeds");

        let entry = hist.undo.back().expect("undo entry recorded");
        // Width 512 = 8 tiles wide; a small antimeridian stroke should only touch tiles at tx=0 and tx=7.
        assert!(
            entry.tiles.keys().all(|&(tx, _)| tx == 0 || tx == 7),
            "expected only west/east edge tiles, got {:?}",
            entry.tiles.keys().collect::<Vec<_>>()
        );
    }

    #[test]
    fn erode_brush_is_deterministic_respects_lock_and_undoes_cleanly() {
        let mut g = flat_grid(128, 64, -500.0);
        // Build a steep ridge island centered at lon=0, lat=0.
        for y in 18..46 {
            for x in 48..80 {
                let r = ((x as f32 - 64.0).abs()).hypot((y as f32 - 32.0).abs());
                if r < 14.0 {
                    *g.get_mut(x, y) = 200.0 + (14.0 - r) * 280.0;
                }
            }
        }
        let original = g.clone();
        let mut g_dup = g.clone();
        let mut hist = TileUndoStack::default();
        let mut hist_dup = TileUndoStack::default();

        for mode in [
            ErosionBrushMode::Combined,
            ErosionBrushMode::Hydraulic,
            ErosionBrushMode::Thermal,
        ] {
            let stroke = BrushStroke {
                kind: BrushKind::Erode,
                lat_deg: 0.0,
                lon_deg: 0.0,
                radius_km: 1_400.0,
                strength: 0.85,
                falloff: BrushFalloff::Smooth,
                target_elevation_m: None,
                lock: BrushLock::LandOnly,
                stroke_id: Some(77),
                seed: Some(1234),
                erosion_mode: mode,
            };
            apply_brush_to_grid(&mut g, 0.0, stroke, &mut hist).expect("erode brush");
            apply_brush_to_grid(&mut g_dup, 0.0, stroke, &mut hist_dup).expect("erode dup");
            assert!(g.is_all_finite());
            assert_eq!(
                g.as_slice(),
                g_dup.as_slice(),
                "mode {mode:?} deterministic"
            );
        }
        assert_ne!(g.as_slice(), original.as_slice());

        // Ocean cells strictly preserved under LandOnly lock.
        for (&before, &after) in original.as_slice().iter().zip(g.as_slice()) {
            if before < 0.0 {
                assert_eq!(before, after);
            }
        }

        // Coalesced stroke undoes cleanly in one step.
        assert_eq!(hist.undo_depth(), 1);
        assert!(hist.undo(&mut g).is_some());
        assert_eq!(g, original);
    }

    #[test]
    fn record_grid_diff_stores_only_modified_tiles_and_roundtrips() {
        let before = flat_grid(256, 128, -500.0);
        let mut after = before.clone();
        // Modify only a single cell inside tile (0, 0).
        *after.get_mut(5, 5) = 1_200.0;

        let mut hist = TileUndoStack::default();
        assert!(hist.record_grid_diff(&before, &after));
        assert_eq!(hist.undo_depth(), 1);
        assert_eq!(hist.undo.back().expect("entry").tiles.len(), 1);

        let mut live = after.clone();
        assert!(hist.undo(&mut live).is_some());
        assert_eq!(live, before);
        assert!(hist.redo(&mut live).is_some());
        assert_eq!(live, after);
    }

    #[test]
    fn erode_brush_across_steep_coast_never_flattens_shore_to_zero_m() {
        // Steep coastal landmass next to deep -3,000 m ocean with BrushLock::None.
        let mut g = flat_grid(256, 128, -3_000.0);
        for y in 44..84 {
            for x in 128..168 {
                let inland = (x - 128) as f32;
                *g.get_mut(x, y) = 40.0 + inland * 120.0;
            }
        }
        let before = g.clone();
        let mut hist = TileUndoStack::default();

        for mode in [
            ErosionBrushMode::Combined,
            ErosionBrushMode::Hydraulic,
            ErosionBrushMode::Thermal,
        ] {
            for pass in 0..5_u64 {
                apply_brush_to_grid(
                    &mut g,
                    0.0,
                    BrushStroke {
                        kind: BrushKind::Erode,
                        lat_deg: 0.0,
                        lon_deg: 0.0,
                        radius_km: 1_200.0,
                        strength: 1.0,
                        falloff: BrushFalloff::Smooth,
                        target_elevation_m: None,
                        lock: BrushLock::None,
                        stroke_id: Some(pass + 1),
                        seed: Some(99),
                        erosion_mode: mode,
                    },
                    &mut hist,
                )
                .expect("coastal erode succeeds");
            }
        }

        for (&orig, &now) in before.as_slice().iter().zip(g.as_slice()) {
            if orig >= 5.0 {
                assert!(
                    now >= 2.0,
                    "coastal land cell ({orig} m) flattened into 0 m contour band: {now} m"
                );
            } else {
                assert!(
                    now < 0.0,
                    "ocean cell ({orig} m) pushed above sea level by erosion brush: {now} m"
                );
            }
        }
    }
}
