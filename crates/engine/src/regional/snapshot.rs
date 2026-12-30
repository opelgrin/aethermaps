//! Copy of the world data that a region is made from.

use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::hydrology::{HydrologyConfig, HydrologyMaps, LakeKind};

use super::climate::{ClimatePatch, WorldClimate};
use super::frame::{
    BORDER_WORLD_CELLS, MapGrid, Projection, RegionDetail, RegionFrame, WIDEST_BORDER, dot,
};
use super::patch::PatchLayout;
use super::trunks::{MainRiver, main_rivers};

/// Largest cells of the first level, relative to a world cell.
const COARSEST_CELL: f64 = 0.6;
/// World cells kept around the working area, for smooth sampling and bends.
const PATCH_MARGIN: usize = 5;
/// Points per side at which the working area is measured on the globe.
const OUTLINE_POINTS: usize = 48;
/// Rounds that spread the runoff of the land over nearby sea, so that bent coasts find it.
const SPREAD_ROUNDS: u32 = 3;

/// Grids that terrain is built on, from the coarsest to that of the finished map.
#[derive(Debug, Clone, Copy, PartialEq)]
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
        let border =
            super::frame::cell_count(BORDER_WORLD_CELLS * world_cell_m / cell_m).min(WIDEST_BORDER);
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
        let mut rivers = main_rivers(elevation_m, hydrology)?;
        rivers.retain(|river| {
            river
                .points
                .iter()
                .any(|p| is_near(projection, &levels, p.source))
        });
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

    /// Frame of the region.
    #[must_use]
    pub const fn frame(&self) -> &RegionFrame {
        &self.frame
    }

    /// Projection of the region.
    #[must_use]
    pub const fn projection(&self) -> Projection {
        self.projection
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
