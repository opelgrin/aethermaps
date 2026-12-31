//! Copy of the world data that a region is made from.

use serde::{Deserialize, Serialize};

use crate::climate::MONTHS_PER_YEAR;
use crate::error::EngineError;
use crate::grid::{Grid, extend_f32_slice_le_bytes, to_f32};
use crate::hydrology::{HydrologyConfig, HydrologyMaps, LakeKind};

use super::climate::{ClimatePatch, WorldClimate};
use super::frame::{MapGrid, Projection, RegionDetail, RegionFrame, border_cells, dot};
use super::patch::PatchLayout;
use super::trunks::{
    MAX_RIVER_BYTES_PER_WORLD_CELL, MainRiver, MainRivers, decode_rivers, encode_rivers,
};

/// Largest cells of the first level, relative to a world cell.
const COARSEST_CELL: f64 = 0.6;
/// World cells kept around the working area, for smooth sampling and bends.
const PATCH_MARGIN: usize = 5;
/// Points per side at which the working area is measured on the globe.
const OUTLINE_POINTS: usize = 48;
/// Rounds that spread the runoff of the land over nearby sea, so that bent coasts find it.
const SPREAD_ROUNDS: u32 = 3;

/// Largest working grid allowed when decoding a saved regional map (`32M` cells).
pub(crate) const MAX_REGION_WORK_CELLS: usize = 32 * 1024 * 1024;
/// Bytes stored per patch cell in `snapshot.bin.zst`:
/// 5 static `f32`s + 24 monthly `f32`s + `(u8 lake kind, f32 lake level)`.
const SNAPSHOT_BYTES_PER_CELL: usize = 5 * 4 + 2 * MONTHS_PER_YEAR * 4 + 5;

/// Grids that terrain is built on, from the coarsest to that of the finished map.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(super) struct Levels {
    /// Working area on the finest cells.
    pub(super) finest: MapGrid,
    /// Columns and rows of the visible frame.
    pub(super) frame_cells: (usize, usize),
    /// Number of times the coarsest grid is doubled.
    pub(super) doublings: u32,
    /// Columns and rows of hidden land west and north of the frame.
    pub(super) border: (usize, usize),
}

impl Levels {
    fn new(frame: &RegionFrame, detail: RegionDetail, world_cell_m: f64) -> Self {
        let cell_m = frame.cell_m_for(detail, world_cell_m);
        let mut doublings = 0;
        while cell_m * f64::from(2_u32 << doublings) <= COARSEST_CELL * world_cell_m {
            doublings += 1;
        }
        // Even at the coarsest level, the working area is centred on the frame.
        let block = 2_usize << doublings;
        let border = border_cells(world_cell_m, cell_m);
        let frame_cells = frame.cells_for(cell_m);
        let (w, h) = frame_cells;
        let [work_w, work_h] = [w, h].map(|n| (n + 2 * border).next_multiple_of(block));
        Self {
            finest: MapGrid::centered(work_w, work_h, cell_m),
            frame_cells,
            doublings,
            border: ((work_w - w) / 2, (work_h - h) / 2),
        }
    }

    /// Grid after `level` doublings of the coarsest one.
    pub(super) fn grid(&self, level: u32) -> MapGrid {
        let shrink = self.doublings - level;
        MapGrid::centered(
            self.finest.w >> shrink,
            self.finest.h >> shrink,
            self.finest.cell_m * f64::from(1_u32 << shrink),
        )
    }
}

/// Lake level of a world cell and the land around the lake.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct NearLake {
    pub(super) level_m: f32,
    pub(super) closed: bool,
}

/// Everything a region takes from the world. Regions with equal snapshots and settings are equal.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionSnapshot {
    pub(super) frame: RegionFrame,
    pub(super) projection: Projection,
    pub(super) levels: Levels,
    /// Height of a world cell (`rad`).
    pub(super) world_cell_rad: f64,
    pub(super) layout: PatchLayout,
    /// Height of the world relative to sea level (`m`).
    pub(super) elevation_m: Vec<f32>,
    /// The same, averaged along rows near the poles to cells that are about square.
    pub(super) smooth_elevation_m: Vec<f32>,
    /// Annual runoff (`mm`), continued over the sea near land.
    pub(super) runoff_mm: Vec<f32>,
    /// Annual potential evaporation (`mm`), continued like the runoff.
    pub(super) pet_mm: Vec<f32>,
    /// Annual evaporation of open water less rain, plus the runoff that a lake replaces (`mm`).
    pub(super) lake_loss_mm: Vec<f32>,
    pub(super) climate: ClimatePatch,
    pub(super) lakes: Vec<Option<NearLake>>,
    pub(super) rivers: Vec<MainRiver>,
}

impl RegionSnapshot {
    /// Copies what `frame` needs at `detail`. `elevation_m` is relative to sea level; `hydrology`
    /// and `climate` belong to it.
    pub fn take(
        frame: RegionFrame,
        detail: RegionDetail,
        elevation_m: &Grid<f32>,
        hydrology: &HydrologyMaps,
        climate: &WorldClimate<'_>,
    ) -> Result<Self, EngineError> {
        let rivers = MainRivers::trace(elevation_m, hydrology)?;
        Self::take_with_rivers(frame, detail, elevation_m, hydrology, climate, &rivers)
    }

    /// Like [`Self::take`] with the main rivers of the same world, which take longer to find than
    /// everything else and serve any number of regions.
    pub(crate) fn take_with_rivers(
        frame: RegionFrame,
        detail: RegionDetail,
        elevation_m: &Grid<f32>,
        hydrology: &HydrologyMaps,
        climate: &WorldClimate<'_>,
        rivers: &MainRivers,
    ) -> Result<Self, EngineError> {
        frame.validate()?;
        let (w, h) = (elevation_m.width(), elevation_m.height());
        let ground = climate.surface_elevation_m;
        for (actual_width, actual_height) in [
            (hydrology.flow_dir.width(), hydrology.flow_dir.height()),
            (ground.width(), ground.height()),
        ] {
            if (actual_width, actual_height) != (w, h) {
                return Err(EngineError::GridDimensionMismatch {
                    context: "RegionSnapshot::take",
                    expected_width: w,
                    expected_height: h,
                    actual_width,
                    actual_height,
                });
            }
        }
        let projection = Projection::new(frame.center_lat_deg, frame.center_lon_deg);
        let levels = Levels::new(&frame, detail, elevation_m.dy_m());
        let layout = patch_under(&frame, projection, &levels, (w, h));
        let patch_elevation_m = layout.copy(elevation_m);
        let passes = |river: &&MainRiver| {
            river
                .points
                .iter()
                .any(|p| is_near(projection, &levels, p.source))
        };
        let rivers = rivers.0.iter().filter(passes).cloned().collect();
        let on_land = |field| spread_over_sea(&layout, &patch_elevation_m, field);
        Ok(Self {
            frame,
            projection,
            levels,
            world_cell_rad: elevation_m.dlat_rad(),
            layout,
            smooth_elevation_m: square_rows(&layout, elevation_m, &patch_elevation_m),
            lake_loss_mm: on_land(lake_loss_mm(&layout, hydrology)),
            runoff_mm: on_land(layout.copy(&hydrology.annual_runoff_mm)),
            pet_mm: on_land(layout.copy(&hydrology.annual_pet_mm)),
            climate: ClimatePatch::take(&layout, climate)?,
            lakes: near_lakes(&layout, &patch_elevation_m, hydrology),
            elevation_m: patch_elevation_m,
            rivers,
        })
    }

    #[must_use]
    pub(crate) const fn frame_meta(&self) -> (f64, usize, usize) {
        (
            self.levels.finest.cell_m,
            self.levels.frame_cells.0,
            self.levels.frame_cells.1,
        )
    }

    #[must_use]
    pub(crate) const fn working_cells(&self) -> usize {
        self.levels.finest.w * self.levels.finest.h
    }

    /// Encodes the main rivers for Zstd storage.
    #[must_use]
    pub(crate) fn encode_rivers(&self) -> Vec<u8> {
        encode_rivers(&self.rivers)
    }

    /// `river_bytes` is the length of [`Self::encode_rivers`].
    #[must_use]
    pub(crate) const fn encode_header(&self, river_bytes: usize) -> SnapshotHeader {
        SnapshotHeader {
            frame: self.frame,
            projection: self.projection,
            levels: self.levels,
            world_cell_rad: self.world_cell_rad,
            layout: self.layout,
            lapse_rate_c_per_m: self.climate.lapse_rate_c_per_m,
            river_bytes: Some(river_bytes),
            rivers: Vec::new(),
        }
    }

    /// Encodes all snapshot rasters as exact little-endian bytes for Zstd storage.
    #[must_use]
    pub(crate) fn encode_rasters(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.layout.len() * SNAPSHOT_BYTES_PER_CELL);
        let statics = [
            &self.elevation_m,
            &self.smooth_elevation_m,
            &self.runoff_mm,
            &self.pet_mm,
            &self.lake_loss_mm,
        ];
        let monthly = [&self.climate.sealevel_temp_c, &self.climate.precip_mm];
        for raster in statics.into_iter().chain(monthly.into_iter().flatten()) {
            extend_f32_slice_le_bytes(&mut out, raster);
        }
        for lake in &self.lakes {
            let (kind, level_m) = match lake {
                None => (LakeKind::None, 0.0),
                Some(near) if near.closed => (LakeKind::Endorheic, near.level_m),
                Some(near) => (LakeKind::Freshwater, near.level_m),
            };
            out.push(kind.id());
            out.extend_from_slice(&level_m.to_le_bytes());
        }
        out
    }

    /// Reconstructs and validates a [`RegionSnapshot`] from its archived header, raster bytes, and
    /// river bytes. `rivers` is `None` for files that keep them in the header.
    pub(crate) fn from_archive(
        header: SnapshotHeader,
        rasters: &[u8],
        rivers: Option<&[u8]>,
    ) -> Result<Self, EngineError> {
        let expected_bytes = header.expected_raster_bytes()?;
        header.expected_working_cells()?;
        if rasters.len() != expected_bytes {
            return Err(EngineError::BufferLengthMismatch {
                expected: expected_bytes,
                actual: rasters.len(),
            });
        }
        let rivers = match rivers {
            Some(bytes) => decode_rivers(bytes).ok_or_else(|| EngineError::InvalidProject {
                detail: "damaged region snapshot rivers".to_string(),
            })?,
            None => header.rivers,
        };
        let patch_len = header.layout.len();
        let mut cursor = rasters;
        let mut take_f32s = |count: usize| -> Vec<f32> {
            let (head, rest) = cursor.split_at(count * 4);
            cursor = rest;
            let (chunks, _) = head.as_chunks::<4>();
            chunks.iter().map(|&b| f32::from_le_bytes(b)).collect()
        };
        let elevation_m = take_f32s(patch_len);
        let smooth_elevation_m = take_f32s(patch_len);
        let runoff_mm = take_f32s(patch_len);
        let pet_mm = take_f32s(patch_len);
        let lake_loss_mm = take_f32s(patch_len);
        let sealevel_temp_c = (0..MONTHS_PER_YEAR).map(|_| take_f32s(patch_len)).collect();
        let precip_mm = (0..MONTHS_PER_YEAR).map(|_| take_f32s(patch_len)).collect();
        let mut lakes = Vec::with_capacity(patch_len);
        for _ in 0..patch_len {
            let kind = cursor[0];
            let level_m = f32::from_le_bytes([cursor[1], cursor[2], cursor[3], cursor[4]]);
            cursor = &cursor[5..];
            let kind = LakeKind::from_id(kind).ok_or_else(|| EngineError::InvalidProject {
                detail: format!("unknown snapshot lake kind {kind}"),
            })?;
            lakes.push((kind != LakeKind::None).then_some(NearLake {
                level_m,
                closed: kind == LakeKind::Endorheic,
            }));
        }
        Ok(Self {
            frame: header.frame,
            projection: header.projection,
            levels: header.levels,
            world_cell_rad: header.world_cell_rad,
            layout: header.layout,
            elevation_m,
            smooth_elevation_m,
            runoff_mm,
            pet_mm,
            lake_loss_mm,
            climate: ClimatePatch {
                sealevel_temp_c,
                precip_mm,
                lapse_rate_c_per_m: header.lapse_rate_c_per_m,
            },
            lakes,
            rivers,
        })
    }
}

/// JSON metadata stored alongside `snapshot.bin.zst` in `.aether` project archives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SnapshotHeader {
    frame: RegionFrame,
    projection: Projection,
    levels: Levels,
    world_cell_rad: f64,
    layout: PatchLayout,
    lapse_rate_c_per_m: f32,
    /// Length of `rivers.bin.zst`, if the file has one.
    #[serde(default)]
    river_bytes: Option<usize>,
    /// Rivers of files without `rivers.bin.zst`. Large worlds have too many of them for JSON.
    #[serde(default, skip_serializing)]
    rivers: Vec<MainRiver>,
}

impl SnapshotHeader {
    /// Checks that the world of the snapshot is within `most` columns and rows, which limits the
    /// sizes of everything stored with it.
    pub(crate) fn check_world(&self, most: (usize, usize)) -> Result<(), EngineError> {
        let (width, height) = (self.layout.world_w, self.layout.world_h);
        if width <= most.0 && height <= most.1 {
            return Ok(());
        }
        Err(EngineError::InvalidProject {
            detail: format!("region snapshot has an unsupported world size ({width}x{height})"),
        })
    }

    /// Validates layout dimensions and returns the exact byte length of `snapshot.bin.zst`.
    pub(crate) fn expected_raster_bytes(&self) -> Result<usize, EngineError> {
        self.frame.validate()?;
        if !self.world_cell_rad.is_finite()
            || self.world_cell_rad <= 0.0
            || !self.lapse_rate_c_per_m.is_finite()
        {
            return Err(EngineError::InvalidProject {
                detail: "invalid region snapshot scale or lapse rate".to_string(),
            });
        }
        let l = self.layout;
        if l.w == 0
            || l.h == 0
            || l.world_w == 0
            || l.world_h == 0
            || l.w > l.world_w
            || l.h > l.world_h
        {
            return Err(EngineError::InvalidProject {
                detail: "invalid region snapshot patch dimensions".to_string(),
            });
        }
        l.w.checked_mul(l.h)
            .and_then(|cells| cells.checked_mul(SNAPSHOT_BYTES_PER_CELL))
            .ok_or_else(|| EngineError::InvalidProject {
                detail: "region snapshot raster size overflow".to_string(),
            })
    }

    /// Returns the exact byte length of `rivers.bin.zst`, or `None` if the file has none.
    pub(crate) fn expected_river_bytes(&self) -> Result<Option<usize>, EngineError> {
        let l = self.layout;
        let most = l
            .world_w
            .saturating_mul(l.world_h)
            .saturating_mul(MAX_RIVER_BYTES_PER_WORLD_CELL);
        if self.river_bytes.is_some_and(|bytes| bytes > most) {
            return Err(EngineError::InvalidProject {
                detail: "region snapshot has more rivers than its world can hold".to_string(),
            });
        }
        Ok(self.river_bytes)
    }

    /// Validates working-grid metadata and returns `finest.w * finest.h`.
    pub(crate) fn expected_working_cells(&self) -> Result<usize, EngineError> {
        let g = self.levels.finest;
        let (fw, fh) = self.levels.frame_cells;
        let (bx, by) = self.levels.border;
        let expected_w = fw.checked_add(bx.saturating_mul(2));
        let expected_h = fh.checked_add(by.saturating_mul(2));
        if !g.cell_m.is_finite()
            || g.cell_m <= 0.0
            || fw == 0
            || fh == 0
            || expected_w != Some(g.w)
            || expected_h != Some(g.h)
        {
            return Err(EngineError::InvalidProject {
                detail: "invalid region snapshot working grid".to_string(),
            });
        }
        let cells =
            g.w.checked_mul(g.h)
                .ok_or_else(|| EngineError::InvalidProject {
                    detail: "region working grid size overflow".to_string(),
                })?;
        if cells > MAX_REGION_WORK_CELLS {
            return Err(EngineError::InvalidProject {
                detail: format!(
                    "region working grid ({cells} cells) exceeds safety limit ({MAX_REGION_WORK_CELLS})"
                ),
            });
        }
        Ok(cells)
    }
}

/// Whether a point lies in the working area or close to it.
fn is_near(projection: Projection, levels: &Levels, p: super::frame::Vec3) -> bool {
    if dot(p, projection.to_globe(0.0, 0.0)) < 0.5 {
        return false;
    }
    let (east_m, north_m) = projection.to_map(p);
    let grid = &levels.finest;
    let reach_m = 0.5 * grid.cell_m;
    east_m.abs() <= grid.w as f64 * reach_m && north_m.abs() <= grid.h as f64 * reach_m
}

fn patch_under(
    frame: &RegionFrame,
    projection: Projection,
    levels: &Levels,
    world: (usize, usize),
) -> PatchLayout {
    let grid = levels.finest;
    let (width_m, height_m) = (grid.w as f64 * grid.cell_m, grid.h as f64 * grid.cell_m);
    let at = |i: usize| i as f64 / (OUTLINE_POINTS - 1) as f64 - 0.5;
    let points = (0..OUTLINE_POINTS * OUTLINE_POINTS).map(|i| {
        projection.map_to_lat_lon(
            at(i % OUTLINE_POINTS) * width_m,
            at(i / OUTLINE_POINTS) * height_m,
        )
    });
    let pole = [0.0, 0.0, frame.center_lat_deg.signum()];
    PatchLayout::around(
        world,
        frame.center_lon_deg,
        points,
        is_near(projection, levels, pole),
        PATCH_MARGIN,
    )
}

/// World cells near a pole are slivers. Averages over neighbours on the same row keep them from
/// showing as rays around it.
fn square_rows(layout: &PatchLayout, world_m: &Grid<f32>, patch_m: &[f32]) -> Vec<f32> {
    (0..layout.len())
        .map(|i| {
            let (x, y) = layout.world_cell(i);
            let reach = slivers(world_m, y) / 2;
            if reach == 0 {
                return patch_m[i];
            }
            let w = layout.world_w;
            let row = (0..=2 * reach).map(|k| *world_m.get((x + w + k - reach) % w, y));
            row.sum::<f32>() / (2 * reach + 1) as f32
        })
        .collect()
}

/// Number of world cells that make up a square one on row `y`.
fn slivers(world_m: &Grid<f32>, y: usize) -> usize {
    let across = super::frame::cell_count(world_m.dy_m() / world_m.dx_m(y));
    across.min(world_m.width() / 4)
}

/// Yearly loss of a lake in every cell, as for the lakes of the world: evaporation of open water less
/// rain. The runoff of the land that it covers is part of its inflow, so it is added back.
fn lake_loss_mm(layout: &PatchLayout, hydrology: &HydrologyMaps) -> Vec<f32> {
    let evaporation = to_f32(HydrologyConfig::default().open_water_evap_factor);
    let pet_mm = layout.copy(&hydrology.annual_pet_mm);
    let rain_mm = layout.copy(&hydrology.annual_precip_mm);
    let runoff_mm = layout.copy(&hydrology.annual_runoff_mm);
    (0..layout.len())
        .map(|i| evaporation * pet_mm[i] - rain_mm[i] + runoff_mm[i])
        .collect()
}

/// Gives sea cells near land the average of their neighbours.
fn spread_over_sea(layout: &PatchLayout, elevation_m: &[f32], field: Vec<f32>) -> Vec<f32> {
    let mut known: Vec<bool> = elevation_m.iter().map(|&e| e >= 0.0).collect();
    let mut field = field;
    for _ in 0..SPREAD_ROUNDS {
        let (was_known, before) = (known.clone(), field.clone());
        for i in (0..layout.len()).filter(|&i| !was_known[i]) {
            let (sum, count) = neighbors(layout, i)
                .filter(|&n| was_known[n])
                .fold((0.0, 0.0), |(sum, count), n| (sum + before[n], count + 1.0));
            if count > 0.0 {
                field[i] = sum / count;
                known[i] = true;
            }
        }
    }
    field
}

fn neighbors(layout: &PatchLayout, i: usize) -> impl Iterator<Item = usize> {
    let (x, y) = ((i % layout.w).cast_signed(), (i / layout.w).cast_signed());
    let layout = *layout;
    crate::d8::D8_OFFSETS
        .iter()
        .map(move |&(dx, dy)| layout.index(x + dx, y + dy))
}

/// Lakes with their shores: the land beside a lake that stands above its level.
fn near_lakes(
    layout: &PatchLayout,
    elevation_m: &[f32],
    hydrology: &HydrologyMaps,
) -> Vec<Option<NearLake>> {
    let kinds = layout.copy(&hydrology.lake_mask);
    let depths_m = layout.copy(&hydrology.lake_depth_m);
    let lake = |i: usize| {
        (kinds[i] != LakeKind::None.id()).then(|| NearLake {
            level_m: elevation_m[i] + depths_m[i],
            closed: kinds[i] == LakeKind::Endorheic.id(),
        })
    };
    (0..layout.len())
        .map(|i| {
            lake(i).or_else(|| {
                neighbors(layout, i)
                    .filter_map(lake)
                    .filter(|shore| elevation_m[i] >= shore.level_m)
                    .max_by(|a, b| a.level_m.total_cmp(&b.level_m))
            })
        })
        .collect()
}
