//! How well a region agrees with its world.

use serde::Serialize;

use crate::grid::{EARTH_RADIUS_M, Grid};

use super::Region;
use super::discharge::gauges;
use super::frame::{MapGrid, Projection, lat_lon_deg};
use super::patch::whole;
use super::snapshot::RegionSnapshot;
use super::water::Cover;

/// Least discharge of a river in another region, relative to this one, to count as the same river.
const SAME_RIVER_SHARE: f64 = 0.8;
/// Share of a world cell that has to be in the frame for its average height to be compared.
const COVERED_SHARE: f64 = 0.97;

/// Discharge of one main river where it passes a world cell.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct RiverCheck {
    /// Column and row in the region.
    pub cell: (usize, usize),
    /// Level that the river should have (`m`).
    pub bed_m: f64,
    /// Height in the region (`m`).
    pub height_m: f32,
    /// Discharge in the world (`m³/s`).
    pub world_m3ps: f64,
    /// Discharge in the region (`m³/s`).
    pub region_m3ps: f64,
}

/// Differences between a region and its world.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RegionChecks {
    /// World cells that lie fully in the frame and on land in both.
    pub land_cells: usize,
    /// Difference of their average height (`m`), without sign: the median and the 95th percentile.
    pub elevation_error_p50_m: f64,
    /// See [`Self::elevation_error_p50_m`].
    pub elevation_error_p95_m: f64,
    /// Share of the frame that is not sea in the world and in the region.
    pub world_land_share: f64,
    /// See [`Self::world_land_share`].
    pub region_land_share: f64,
    /// Share of the region that is land or sea more than half a world cell away from any in the world.
    pub misplaced_coast_share: f64,
    /// Main rivers where they pass from one world cell to the next, except in lakes.
    pub rivers: Vec<RiverCheck>,
    /// Relative difference in discharge, without sign: the median and the 95th percentile.
    pub discharge_error_p50: f64,
    /// See [`Self::discharge_error_p50`].
    pub discharge_error_p95: f64,
}

/// Differences between two regions of one world where they overlap.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct OverlapCheck {
    /// Cells of the first region that lie in the second.
    pub cells: usize,
    /// Share of them that is sea in one region only.
    pub coast_mismatch_share: f64,
    /// Share of the main river cells of the first region without a river of similar size nearby in the
    /// second.
    pub river_mismatch_share: f64,
    /// Median difference in height on land (`m`), without sign.
    pub height_difference_p50_m: f64,
}

/// Value below which a share `q` of `values` lies.
fn percentile(mut values: Vec<f64>, q: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a position within the list"
    )]
    let at = (q * values.len().saturating_sub(1) as f64).round() as usize;
    values.get(at).copied().unwrap_or(0.0)
}

impl Region {
    /// Compares the region with another one of the same world, for rivers of at least `river_m3ps`.
    /// `reach_m` is the distance within which rivers count as the same.
    #[must_use]
    pub fn check_overlap(&self, other: &Self, river_m3ps: f32, reach_m: f64) -> OverlapCheck {
        let grid = self.grid();
        let other_grid = other.grid();
        let (here, there) = (self.projection(), other.projection());
        let reach = super::frame::cell_count(reach_m / other.cell_m);
        let (mut cells, mut coast, mut rivers, mut strays) = (0_usize, 0_u32, 0_u32, 0_u32);
        let mut differences = Vec::new();
        for i in 0..self.cover.len() {
            let (east_m, north_m) = grid.center_of(i);
            let (east_m, north_m) = there.to_map(here.to_globe(east_m, north_m));
            let Some(j) = other_grid.cell_at(east_m, north_m, reach) else {
                continue;
            };
            cells += 1;
            let covers = (self.cover_of(i), other.cover_of(j));
            coast += u32::from((covers.0 == Cover::Sea) != (covers.1 == Cover::Sea));
            if !(covers.0.has_rivers() && covers.1.has_rivers()) {
                continue;
            }
            let heights = (
                self.elevation_m.as_slice()[i],
                other.elevation_m.as_slice()[j],
            );
            differences.push(f64::from(heights.0 - heights.1).abs());
            let discharge = self.discharge_m3ps.as_slice()[i];
            if discharge >= river_m3ps {
                let (x, y) = (j % other_grid.w, j / other_grid.w);
                let found = wettest(&other.discharge_m3ps, x, y, reach);
                rivers += 1;
                strays += u32::from(found < SAME_RIVER_SHARE * f64::from(discharge));
            }
        }
        OverlapCheck {
            cells,
            coast_mismatch_share: f64::from(coast) / cells.max(1) as f64,
            river_mismatch_share: f64::from(strays) / f64::from(rivers.max(1)),
            height_difference_p50_m: percentile(differences, 0.5),
        }
    }

    /// What covers a cell.
    #[must_use]
    pub fn cover_at(&self, x: usize, y: usize) -> Cover {
        self.cover_of(y * self.cover.width() + x)
    }

    fn cover_of(&self, cell: usize) -> Cover {
        Cover::from_id(self.cover.as_slice()[cell]).unwrap_or(Cover::Land)
    }

    fn grid(&self) -> MapGrid {
        MapGrid::centered(
            self.elevation_m.width(),
            self.elevation_m.height(),
            self.cell_m,
        )
    }

    fn projection(&self) -> Projection {
        Projection::new(self.frame.center_lat_deg, self.frame.center_lon_deg)
    }

    /// Compares the region with the world it was made from.
    #[must_use]
    pub fn check(&self, world: &RegionSnapshot) -> RegionChecks {
        let grid = self.grid();
        let errors = self.elevation_errors(world, &grid);
        let coast = self.coast(world, &grid);
        let rivers = self.rivers(world, &grid);
        let off: Vec<f64> = rivers
            .iter()
            .map(|r| (r.region_m3ps / r.world_m3ps - 1.0).abs())
            .collect();
        RegionChecks {
            land_cells: errors.len(),
            elevation_error_p50_m: percentile(errors.clone(), 0.5),
            elevation_error_p95_m: percentile(errors, 0.95),
            world_land_share: coast.world_land,
            region_land_share: coast.region_land,
            misplaced_coast_share: coast.misplaced,
            rivers,
            discharge_error_p50: percentile(off.clone(), 0.5),
            discharge_error_p95: percentile(off, 0.95),
        }
    }

    fn elevation_errors(&self, world: &RegionSnapshot, grid: &MapGrid) -> Vec<f64> {
        let square = world.square_cells();
        let mut sums = vec![(0.0_f64, 0_u32, false); square.area_m2.len()];
        for i in 0..self.elevation_m.len() {
            let cell = world.layout.nearest(place(world, grid, i));
            let slot = &mut sums[square.of[cell] as usize];
            slot.0 += f64::from(self.elevation_m.as_slice()[i] - world.elevation_m[cell]);
            slot.1 += 1;
            // Local lakes and pans stand about as high as the land that they replace.
            slot.2 |= self.cover_of(i) == Cover::Sea || world.lakes[cell].is_some();
        }
        sums.iter()
            .zip(&square.area_m2)
            .filter(|((_, cells, wet), area_m2)| {
                !wet && f64::from(*cells) * self.cell_m.powi(2) >= COVERED_SHARE * *area_m2
            })
            .map(|((sum, cells, _), _)| (sum / f64::from(*cells)).abs())
            .collect()
    }

    fn coast(&self, world: &RegionSnapshot, grid: &MapGrid) -> CoastCheck {
        /// Eight directions around a point.
        const AROUND: [(f64, f64); 9] = [
            (0.0, 0.0),
            (1.0, 0.0),
            (-1.0, 0.0),
            (0.0, 1.0),
            (0.0, -1.0),
            (0.7, 0.7),
            (0.7, -0.7),
            (-0.7, 0.7),
            (-0.7, -0.7),
        ];
        let half_m = 0.5 * world.world_cell_rad * EARTH_RADIUS_M;
        let (mut world_land, mut region_land, mut misplaced) = (0_u32, 0_u32, 0_u32);
        for i in 0..self.cover.len() {
            let sea = self.cover_of(i) == Cover::Sea;
            let (east_m, north_m) = grid.center_of(i);
            let world_sea = |(dx, dy): (f64, f64)| {
                let (lat, lon) = world
                    .projection
                    .map_to_lat_lon(east_m + dx * half_m, north_m + dy * half_m);
                world.elevation_m[world.layout.nearest(world.layout.frac(lat, lon))] < 0.0
            };
            world_land += u32::from(!world_sea((0.0, 0.0)));
            region_land += u32::from(!sea);
            misplaced += u32::from(!AROUND.iter().any(|&step| world_sea(step) == sea));
        }
        let cells = self.cover.len() as f64;
        CoastCheck {
            world_land: f64::from(world_land) / cells,
            region_land: f64::from(region_land) / cells,
            misplaced: f64::from(misplaced) / cells,
        }
    }

    /// Discharge at the gauges, read from the wettest cell close to them.
    fn rivers(&self, world: &RegionSnapshot, grid: &MapGrid) -> Vec<RiverCheck> {
        const REACH: usize = 2;
        gauges(world, grid, REACH)
            .into_iter()
            .map(|gauge| {
                let cell = gauge.cell as usize;
                (gauge, cell % grid.w, cell / grid.w)
            })
            .filter(|&(_, x, y)| self.cover_at(x, y).has_rivers())
            .map(|(gauge, x, y)| RiverCheck {
                cell: (x, y),
                bed_m: gauge.bed_m,
                height_m: *self.elevation_m.get(x, y),
                world_m3ps: gauge.discharge_m3ps,
                region_m3ps: wettest(&self.discharge_m3ps, x, y, REACH),
            })
            .collect()
    }

    /// Latitude and longitude (`deg`) of the middle of a cell.
    #[must_use]
    pub fn lat_lon_deg(&self, x: usize, y: usize) -> (f64, f64) {
        let (east_m, north_m) = self.grid().center_m(x, y);
        lat_lon_deg(self.projection().to_globe(east_m, north_m))
    }

    /// Column and row of the cell nearest to a point (`deg`).
    #[must_use]
    pub fn nearest_cell(&self, lat_deg: f64, lon_deg: f64) -> (usize, usize) {
        let grid = self.grid();
        let (east_m, north_m) = self.projection().lat_lon_to_map(lat_deg, lon_deg);
        let (fx, fy) = grid.frac(east_m, north_m);
        let within =
            |f: f64, n: usize| whole(f + 0.5).clamp(0, n.cast_signed() - 1).cast_unsigned();
        (within(fx, grid.w), within(fy, grid.h))
    }
}

/// Column and row of the patch at the middle of a cell.
fn place(world: &RegionSnapshot, grid: &MapGrid, i: usize) -> (f64, f64) {
    let (east_m, north_m) = grid.center_of(i);
    let (lat, lon) = world.projection.map_to_lat_lon(east_m, north_m);
    world.layout.frac(lat, lon)
}

struct CoastCheck {
    world_land: f64,
    region_land: f64,
    misplaced: f64,
}

fn wettest(discharge: &Grid<f32>, x: usize, y: usize, reach: usize) -> f64 {
    let around = (y - reach..=y + reach)
        .flat_map(|ny| (x - reach..=x + reach).map(move |nx| *discharge.get(nx, ny)));
    f64::from(around.fold(0.0, f32::max))
}
