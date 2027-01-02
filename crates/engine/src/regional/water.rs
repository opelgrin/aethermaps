//! Water that the world gives a region: sea, lakes, and main rivers.

use rayon::prelude::*;

use crate::hydrology::LakeKind;
use crate::math::cell_u32;

use super::frame::{MapGrid, Vec3, normalized};
use super::patch::catmull_rom_weights;
use super::snapshot::RegionSnapshot;
use super::terrain::Site;
use super::trunks::{Course, MainRiver, RiverPoint};
use super::warp::{Bends, Octaves};

/// Points along a main river per cell.
const STEPS_PER_CELL: f64 = 3.0;
/// Rivers from outside start this many cells inside the open edge, which would swallow them.
const EDGE_CELLS: usize = 2;
/// Minimum cell count before splitting Rayon parallel loops across worker threads.
const PAR_MIN_CELLS: usize = 16_384;

/// What covers a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Cover {
    /// Dry land and rivers.
    Land = 0,
    /// Sea.
    Sea = 1,
    /// Lake with an outlet.
    Lake = 2,
    /// Lake without an outlet.
    ClosedLake = 3,
    /// Flat floor of a dried-out lake.
    Pan = 4,
    /// Wet, level ground by a river or lake.
    Marsh = 5,
}

impl Cover {
    /// All kinds in the order of their ids.
    pub const ALL: [Self; 6] = [
        Self::Land,
        Self::Sea,
        Self::Lake,
        Self::ClosedLake,
        Self::Pan,
        Self::Marsh,
    ];

    /// Number of this kind in rasters.
    #[must_use]
    pub const fn id(self) -> u8 {
        self as u8
    }

    /// Kind with a number in rasters.
    #[must_use]
    pub fn from_id(id: u8) -> Option<Self> {
        Self::ALL.get(usize::from(id)).copied()
    }

    /// Stable identifier used in the user interface.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Land => "land",
            Self::Sea => "sea",
            Self::Lake => "lake",
            Self::ClosedLake => "closed_lake",
            Self::Pan => "pan",
            Self::Marsh => "marsh",
        }
    }

    /// Whether rivers run over it: it is neither a lake nor the sea.
    #[must_use]
    pub const fn has_rivers(self) -> bool {
        matches!(self, Self::Land | Self::Marsh)
    }

    /// Whether it is open water: the sea or a lake.
    #[must_use]
    pub const fn is_water(self) -> bool {
        matches!(self, Self::Sea | Self::Lake | Self::ClosedLake)
    }

    /// The same kind of lake on the world map.
    #[must_use]
    pub const fn lake_kind(self) -> LakeKind {
        match self {
            Self::Lake => LakeKind::Freshwater,
            Self::ClosedLake => LakeKind::Endorheic,
            Self::Land | Self::Sea | Self::Pan | Self::Marsh => LakeKind::None,
        }
    }
}

/// Water of a river that comes from outside.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Inflow {
    pub(super) cell: u32,
    pub(super) discharge_m3ps: f64,
}

/// Standing water and main rivers on one grid.
pub(super) struct Waters {
    pub(super) cover: Vec<Cover>,
    /// Surface of lakes, bed of main rivers, and floor of the sea (`m`); `NaN` on other land.
    pub(super) level_m: Vec<f64>,
    /// Water entering with rivers from outside.
    pub(super) inflows: Vec<Inflow>,
    /// Cells where rivers end on land or leave the grid.
    pub(super) sinks: Vec<u32>,
}

impl Waters {
    /// `base_m` is the height of the smooth world at every site.
    pub(super) fn new(
        world: &RegionSnapshot,
        grid: &MapGrid,
        bends: &Bends,
        sites: &[Site],
        base_m: &[f32],
    ) -> Self {
        let (cover, level_m): (Vec<_>, Vec<_>) = sites
            .par_iter()
            .zip(base_m)
            .with_min_len(PAR_MIN_CELLS)
            .map(|(site, &base_m)| standing_water(world, site, base_m))
            .unzip();
        let sinks = (0..cover.len())
            .filter(|&i| cover[i] == Cover::ClosedLake)
            .map(cell_u32)
            .collect();
        let mut waters = Self {
            cover,
            level_m,
            inflows: Vec::new(),
            sinks,
        };
        waters.close_lakes_at_edges(grid);
        waters.add_rivers(world, grid, bends);
        waters
    }

    /// Waters of a finished map, whose `cover` is known and whose ground no longer changes: only
    /// the beds of main rivers have a level.
    pub(super) fn from_cover(
        world: &RegionSnapshot,
        grid: &MapGrid,
        bends: &Bends,
        cover: Vec<Cover>,
    ) -> Self {
        let sinks = (0..cover.len())
            .filter(|&i| matches!(cover[i], Cover::ClosedLake | Cover::Pan))
            .map(cell_u32)
            .collect();
        let mut waters = Self {
            level_m: vec![f64::NAN; cover.len()],
            cover,
            inflows: Vec::new(),
            sinks,
        };
        waters.add_rivers(world, grid, bends);
        waters.release_levels();
        waters
    }

    /// Drops `level_m` once terrain building no longer needs fixed-water levels (saves `8 B/cell`).
    pub(super) fn release_levels(&mut self) {
        self.level_m = Vec::new();
    }

    fn add_rivers(&mut self, world: &RegionSnapshot, grid: &MapGrid, bends: &Bends) {
        let octaves = bends.octaves(grid.cell_m / crate::grid::EARTH_RADIUS_M);
        for river in &world.rivers {
            self.add_river(world, grid, bends, octaves, river);
        }
    }

    /// Lakes that reach the open edge would lose all their water there. A low rim makes them use the
    /// edge only when their outlet lies outside.
    fn close_lakes_at_edges(&mut self, grid: &MapGrid) {
        /// Less than the height of banks, over which water would leave otherwise.
        const RIM_M: f64 = 0.25;
        let (w, h) = (grid.w, grid.h);
        for y in 0..h {
            let step = if y == 0 || y + 1 == h {
                1
            } else {
                (w - 1).max(1)
            };
            for x in (0..w).step_by(step) {
                let i = y * w + x;
                if self.cover[i] == Cover::Lake {
                    self.level_m[i] += RIM_M;
                }
            }
        }
    }

    /// Whether a cell keeps its level whatever rivers do around it.
    pub(super) fn is_fixed(&self, cell: usize) -> bool {
        !self.level_m[cell].is_nan()
    }

    fn add_river(
        &mut self,
        world: &RegionSnapshot,
        grid: &MapGrid,
        bends: &Bends,
        octaves: Octaves,
        river: &MainRiver,
    ) {
        let mut inside = false;
        let mut last_cell = None;
        for (segment, ends) in river.points.windows(2).enumerate() {
            let (from, to) = (&ends[0], &ends[1]);
            if !may_touch(world, grid, from) && !may_touch(world, grid, to) {
                inside = false;
                continue;
            }
            let length_m = 1.0e3 * super::frame::distance_km(from.source, to.source);
            let steps = super::frame::cell_count(STEPS_PER_CELL * length_m / grid.cell_m);
            let along = |step: usize| step as f64 / steps as f64;
            let cells: Vec<Option<usize>> = (0..=steps)
                .into_par_iter()
                .map(|step| {
                    let place = bends.ragged(curve(&river.points, segment, along(step)), octaves);
                    let (east_m, north_m) = world.projection.to_map(place);
                    grid.cell_at(east_m, north_m, EDGE_CELLS)
                })
                .collect();
            for (step, cell) in cells.into_iter().enumerate() {
                let Some(cell) = cell else {
                    inside = false;
                    continue;
                };
                if !std::mem::replace(&mut inside, true) {
                    // The first cell of a river inside the region gathers its own water.
                    let from_outside = segment > 0 || step > 0;
                    let inflow_m3ps = if from_outside {
                        from.discharge_m3ps
                    } else {
                        0.0
                    };
                    last_cell = self.enter(grid, last_cell, cell, inflow_m3ps);
                }
                // Bends stretch a river, so that a step can be longer than a cell.
                let bed_m = bed_between(from, to, along(step));
                for between in grid.line(last_cell.unwrap_or(cell), cell) {
                    self.lay_bed(between, bed_m);
                }
                last_cell = Some(cell);
            }
        }
        if !inside || river.ends_inland {
            self.sinks.extend(last_cell.map(cell_u32));
        }
    }

    /// Lets a river into the grid at `cell` after it left at `last_cell`, where its water ends: the
    /// land at the edge would dam it up. Returns the cell that the river goes on from, if any.
    fn enter(
        &mut self,
        grid: &MapGrid,
        last_cell: Option<usize>,
        cell: usize,
        inflow_m3ps: f64,
    ) -> Option<usize> {
        /// Rivers that come back this close (cells) have only touched the edge.
        const TOUCH_CELLS: usize = 16;
        let near = last_cell.filter(|last| grid.line(*last, cell).count() <= TOUCH_CELLS);
        if near.is_none() {
            self.sinks.extend(last_cell.map(cell_u32));
            self.inflows.push(Inflow {
                cell: cell_u32(cell),
                discharge_m3ps: inflow_m3ps,
            });
        }
        near
    }

    /// Lowers a cell to the bed of a river unless it lies under water.
    fn lay_bed(&mut self, cell: usize, bed_m: f64) {
        if self.cover[cell] == Cover::Land {
            let level = &mut self.level_m[cell];
            *level = if level.is_nan() {
                bed_m
            } else {
                level.min(bed_m)
            };
        }
    }
}

fn may_touch(world: &RegionSnapshot, grid: &MapGrid, point: &RiverPoint) -> bool {
    let (east_m, north_m) = world.projection.to_map(point.source);
    let margin_m = 3.0 * world.world_cell_rad * crate::grid::EARTH_RADIUS_M;
    let reach = |cells: usize| 0.5 * cells as f64 * grid.cell_m + margin_m;
    east_m.abs() <= reach(grid.w) && north_m.abs() <= reach(grid.h)
}

/// Level of a river between two of its points (`m`).
fn bed_between(from: &RiverPoint, to: &RiverPoint, t: f64) -> f64 {
    /// Rivers stay above the sea until they reach it.
    const AT_THE_SEA_M: f64 = 0.05;
    let end_m = if to.course == Course::Sea {
        AT_THE_SEA_M
    } else {
        to.bed_m
    };
    from.bed_m * (1.0 - t) + end_m * t
}

/// Smooth curve through the points of a river, `t` of the way along a segment.
pub(super) fn curve(points: &[RiverPoint], segment: usize, t: f64) -> Vec3 {
    let at = |offset: isize| {
        let i = (segment.cast_signed() + offset).clamp(0, points.len().cast_signed() - 1);
        points[i.cast_unsigned()].source
    };
    let around = [at(-1), at(0), at(1), at(2)];
    let weights = catmull_rom_weights(t);
    normalized([0, 1, 2].map(|k| (0..4).map(|i| weights[i] * around[i][k]).sum()))
}

/// Sea or lake over a site, and the level that the ground or the lake has there.
fn standing_water(world: &RegionSnapshot, site: &Site, base_m: f32) -> (Cover, f64) {
    let source = site.source();
    let cell = world.layout.nearest(source);
    if world.elevation_m[cell] >= 0.0
        && let Some(lake) = world.lakes[cell].filter(|lake| base_m < lake.level_m)
    {
        let cover = if lake.closed {
            Cover::ClosedLake
        } else {
            Cover::Lake
        };
        return (cover, f64::from(lake.level_m));
    }
    if base_m < 0.0 {
        return (Cover::Sea, f64::from(base_m));
    }
    (Cover::Land, f64::NAN)
}

/// Height of the smooth world at every site (`m`).
pub(super) fn base_heights(world: &RegionSnapshot, sites: &[Site]) -> Vec<f32> {
    sites
        .par_iter()
        .with_min_len(PAR_MIN_CELLS)
        .map(|site| {
            world
                .layout
                .sample_height(&world.smooth_elevation_m, site.source())
        })
        .collect()
}
