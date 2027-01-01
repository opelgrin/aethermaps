//! Where a region lies: its frame on the ground, its projection, and its grid.

use serde::{Deserialize, Serialize};

use crate::error::EngineError;
use crate::grid::{EARTH_RADIUS_KM, EARTH_RADIUS_M, to_f32};
use crate::noise::SphericalNoise;

pub(super) type Vec3 = [f64; 3];

/// Most visible cells along one side of a region, matching baseline WebGL2 `MAX_TEXTURE_SIZE`.
pub const MAX_REGION_CELLS: usize = 4_096;
/// Smallest cell size of a region (`m`).
pub const MIN_REGION_CELL_M: f64 = 100.0;
/// Hidden land around the frame, in world cells. It keeps edge effects out of the finished map.
pub const BORDER_WORLD_CELLS: f64 = 1.5;
/// Widest border in cells of the finished map, which limits the work in coarse worlds.
pub const WIDEST_BORDER: usize = 600;
/// Shortest side of a region (`km`).
pub const MIN_REGION_KM: f32 = 20.0;
/// Longest side of a region (`km`).
pub const MAX_REGION_KM: f32 = 2_000.0;
/// Width and height of a region that the user did not size (`km`).
pub const DEFAULT_REGION_KM: (f32, f32) = (400.0, 300.0);

/// Working-cell budget that determines a region's cell size (visible frame plus hidden border).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegionDetail {
    /// `1M` working cells (`~0.5M` visible on a typical frame), for quick iteration.
    Draft,
    /// `4M` working cells (`~2M` visible), matching the detailed world grid and a 1080p viewport.
    #[default]
    Standard,
    /// `16M` working cells (`~8M` visible), matching the power-user world grid.
    Detailed,
}

impl RegionDetail {
    /// All tiers, fastest first.
    pub const ALL: [Self; 3] = [Self::Draft, Self::Standard, Self::Detailed];

    /// Stable identifier used in JSON and the CLI.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Standard => "standard",
            Self::Detailed => "detailed",
        }
    }

    /// Label shown to the user.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Draft => "Draft",
            Self::Standard => "Standard",
            Self::Detailed => "Detailed",
        }
    }

    /// Maximum cells in the working grid (visible frame plus hidden border).
    #[must_use]
    pub const fn max_working_cells(self) -> usize {
        match self {
            Self::Draft => 1_000_000,
            Self::Standard => 4_000_000,
            Self::Detailed => 16_000_000,
        }
    }
}

/// Rectangle on the ground, with north up at its centre.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RegionFrame {
    /// Latitude of the centre (`deg`).
    pub center_lat_deg: f64,
    /// Longitude of the centre (`deg`).
    pub center_lon_deg: f64,
    /// Extent from west to east (`km`).
    pub width_km: f64,
    /// Extent from north to south (`km`).
    pub height_km: f64,
}

impl RegionFrame {
    /// Rejects frames that no region can cover.
    pub fn validate(&self) -> Result<(), EngineError> {
        let sides_km = (f64::from(MIN_REGION_KM), f64::from(MAX_REGION_KM));
        for (name, value, min, max) in [
            ("center_lat_deg", self.center_lat_deg, -90.0, 90.0),
            ("center_lon_deg", self.center_lon_deg, -180.0, 180.0),
            ("width_km", self.width_km, sides_km.0, sides_km.1),
            ("height_km", self.height_km, sides_km.0, sides_km.1),
        ] {
            if !(min..=max).contains(&value) {
                return Err(EngineError::InvalidParameter {
                    name,
                    value: to_f32(value),
                    min: to_f32(min),
                    max: to_f32(max),
                });
            }
        }
        Ok(())
    }

    /// Cell size (`m`) that fits the working grid (frame plus hidden border) inside `detail`'s
    /// budget and keeps each visible side within [`MAX_REGION_CELLS`].
    #[must_use]
    pub fn cell_m_for(&self, detail: RegionDetail, world_cell_m: f64) -> f64 {
        let width_m = self.width_km * 1.0e3;
        let height_m = self.height_km * 1.0e3;
        let min_for_side = width_m.max(height_m) / MAX_REGION_CELLS as f64;
        let budget = working_cell_budget(detail);
        let min_for_budget =
            cell_m_for_budget(width_m, height_m, world_cell_m.max(0.0), budget as f64);
        snap_cell_m(MIN_REGION_CELL_M.max(min_for_side).max(min_for_budget))
    }

    /// Number of visible columns and rows at `cell_m`, both even.
    #[must_use]
    pub fn cells_for(&self, cell_m: f64) -> (usize, usize) {
        let count = |km: f64| 2 * cell_count(0.5 * km * 1.0e3 / cell_m);
        (count(self.width_km), count(self.height_km))
    }
}

/// Working-cell budget used by [`RegionFrame::cell_m_for`].
#[cfg(not(test))]
const fn working_cell_budget(detail: RegionDetail) -> usize {
    detail.max_working_cells()
}

#[cfg(test)]
std::thread_local! {
    static TEST_WORKING_CELLS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn working_cell_budget(detail: RegionDetail) -> usize {
    TEST_WORKING_CELLS
        .with(std::cell::Cell::get)
        .unwrap_or_else(|| detail.max_working_cells())
}

/// Runs `f` on the current thread with a smaller working-grid cell budget for fast unit tests.
/// Production budgets and [`RegionDetail::max_working_cells`] remain unchanged.
#[cfg(test)]
pub(crate) fn with_test_working_cells<R>(cells: usize, f: impl FnOnce() -> R) -> R {
    struct Reset(Option<usize>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_WORKING_CELLS.with(|slot| slot.set(self.0));
        }
    }
    let prev = TEST_WORKING_CELLS.with(|slot| slot.replace(Some(cells)));
    let _reset = Reset(prev);
    f()
}

/// Cells of hidden land along each side of a frame.
pub(super) fn border_cells(world_cell_m: f64, cell_m: f64) -> usize {
    cell_count(BORDER_WORLD_CELLS * world_cell_m / cell_m).min(WIDEST_BORDER)
}

/// Smallest cell size (`m`) whose working grid (frame plus hidden border) fits in `budget`.
fn cell_m_for_budget(width_m: f64, height_m: f64, world_cell_m: f64, budget: f64) -> f64 {
    let border_m = BORDER_WORLD_CELLS * world_cell_m;
    let widest_border = WIDEST_BORDER as f64;
    let from_world_border =
        ((width_m + 2.0 * border_m) * (height_m + 2.0 * border_m) / budget).sqrt();
    if border_m <= widest_border * from_world_border {
        return from_world_border;
    }
    // When the border hits its cell cap, solve `(W*u + 2b)(H*u + 2b) = budget` for `u = 1/cell_m`.
    let k = 2.0 * widest_border;
    if budget <= k * k {
        return border_m / widest_border;
    }
    let area = width_m * height_m;
    let disc = (k * (width_m - height_m)).powi(2) + 4.0 * area * budget;
    let inv_cell_m = (-k * (width_m + height_m) + disc.sqrt()) / (2.0 * area);
    1.0 / inv_cell_m
}

/// Rounds a cell size (`m`) up to a clean human-readable step without big jumps.
fn snap_cell_m(raw_m: f64) -> f64 {
    let step = if raw_m < 200.0 {
        10.0
    } else if raw_m < 500.0 {
        25.0
    } else if raw_m < 1_000.0 {
        50.0
    } else {
        100.0
    };
    (raw_m / step).ceil() * step
}

/// Rounds a positive number of cells to at least one.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "cell counts are small and positive"
)]
pub(super) fn cell_count(cells: f64) -> usize {
    (cells.round() as usize).max(1)
}

/// Lambert azimuthal equal-area projection around the centre of a frame.
///
/// Map positions are metres east and north of the centre.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Projection {
    center: Vec3,
    east: Vec3,
    north: Vec3,
}

impl Projection {
    /// Projection centred on a point (`deg`).
    #[must_use]
    pub fn new(lat_deg: f64, lon_deg: f64) -> Self {
        let (lat, lon) = (lat_deg.to_radians(), lon_deg.to_radians());
        Self {
            center: SphericalNoise::unit_sphere(lat, lon),
            east: [-lon.sin(), lon.cos(), 0.0],
            north: [-lat.sin() * lon.cos(), -lat.sin() * lon.sin(), lat.cos()],
        }
    }

    /// Map position (`m` east, `m` north) of a point on the unit sphere.
    pub(crate) fn to_map(self, p: Vec3) -> (f64, f64) {
        let scale = EARTH_RADIUS_M * (2.0 / (1.0 + dot(p, self.center)).max(1.0e-9)).sqrt();
        (scale * dot(p, self.east), scale * dot(p, self.north))
    }

    /// Point on the unit sphere at a map position (`m`).
    pub(crate) fn to_globe(self, east_m: f64, north_m: f64) -> Vec3 {
        let (x, y) = (east_m / EARTH_RADIUS_M, north_m / EARTH_RADIUS_M);
        let r2 = x * x + y * y;
        let along = (1.0 - 0.25 * r2).max(0.0).sqrt();
        [0, 1, 2].map(|k| {
            (1.0 - 0.5 * r2) * self.center[k] + along * (x * self.east[k] + y * self.north[k])
        })
    }

    /// Map position (`m` east, `m` north) of a point (`deg`).
    #[must_use]
    pub fn lat_lon_to_map(self, lat_deg: f64, lon_deg: f64) -> (f64, f64) {
        self.to_map(SphericalNoise::unit_sphere(
            lat_deg.to_radians(),
            lon_deg.to_radians(),
        ))
    }

    /// Latitude and longitude (`deg`) at a map position (`m`).
    #[must_use]
    pub fn map_to_lat_lon(self, east_m: f64, north_m: f64) -> (f64, f64) {
        lat_lon_deg(self.to_globe(east_m, north_m))
    }
}

/// Square cells of a flat map: `x = 0` is west and `y = 0` is north.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(super) struct MapGrid {
    pub(super) w: usize,
    pub(super) h: usize,
    pub(super) cell_m: f64,
    /// Map position of the north-western corner (`m`).
    pub(super) west_m: f64,
    pub(super) north_m: f64,
}

impl MapGrid {
    /// Grid of `w x h` cells around the centre of the projection.
    pub(super) fn centered(w: usize, h: usize, cell_m: f64) -> Self {
        Self {
            w,
            h,
            cell_m,
            west_m: -0.5 * w as f64 * cell_m,
            north_m: 0.5 * h as f64 * cell_m,
        }
    }

    /// Map position of the middle of a cell (`m`).
    pub(super) fn center_m(&self, x: usize, y: usize) -> (f64, f64) {
        (
            self.west_m + (x as f64 + 0.5) * self.cell_m,
            self.north_m - (y as f64 + 0.5) * self.cell_m,
        )
    }

    /// [`Self::center_m`] of a cell given by its index.
    pub(super) fn center_of(&self, cell: usize) -> (f64, f64) {
        self.center_m(cell % self.w, cell / self.w)
    }

    /// Fractional column and row of a map position, whole numbers at the middle of cells.
    pub(super) fn frac(&self, east_m: f64, north_m: f64) -> (f64, f64) {
        (
            (east_m - self.west_m) / self.cell_m - 0.5,
            (self.north_m - north_m) / self.cell_m - 0.5,
        )
    }

    /// Cells on the straight line between two cells, without the first one unless it is the only one.
    pub(super) fn line(&self, from: usize, to: usize) -> impl Iterator<Item = usize> + use<> {
        let w = self.w;
        let place = |cell: usize| [(cell % w).cast_signed(), (cell / w).cast_signed()];
        let (a, b) = (place(from), place(to));
        let steps = (b[0] - a[0]).abs().max((b[1] - a[1]).abs()).max(1);
        (1..=steps).map(move |step| {
            let [x, y] = [0, 1].map(|k| {
                let doubled = 2 * (b[k] - a[k]) * step + steps;
                (a[k] + doubled.div_euclid(2 * steps)).cast_unsigned()
            });
            y * w + x
        })
    }

    /// Cell that contains a map position, if it lies at least `inset` cells inside the grid.
    pub(super) fn cell_at(&self, east_m: f64, north_m: f64, inset: usize) -> Option<usize> {
        let (fx, fy) = self.frac(east_m, north_m);
        let within = |f: f64, n: usize| {
            let i = (f + 0.5).floor();
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "checked to lie within the grid"
            )]
            (i >= inset as f64 && i + (inset as f64) < n as f64).then_some(i as usize)
        };
        Some(within(fy, self.h)? * self.w + within(fx, self.w)?)
    }
}

pub(super) fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(super) fn normalized(p: Vec3) -> Vec3 {
    let inverse = 1.0 / dot(p, p).sqrt().max(1.0e-12);
    p.map(|c| c * inverse)
}

/// Distance along the ground (`km`).
pub(super) fn distance_km(a: Vec3, b: Vec3) -> f64 {
    let chord = [0, 1, 2].map(|k| a[k] - b[k]);
    2.0 * EARTH_RADIUS_KM * (0.5 * dot(chord, chord).sqrt()).min(1.0).asin()
}

pub(super) fn lat_lon_deg(p: Vec3) -> (f64, f64) {
    (
        p[2].clamp(-1.0, 1.0).asin().to_degrees(),
        p[1].atan2(p[0]).to_degrees(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_round_trips_and_keeps_areas_even_at_a_pole() {
        for (lat, lon) in [(0.0, 0.0), (52.0, 179.5), (-90.0, 0.0), (88.0, -120.0)] {
            let map = Projection::new(lat, lon);
            for (x, y) in [(0.0, 0.0), (9.0e5, -8.0e5), (-1.0e6, 1.0e6)] {
                let (bx, by) = map.to_map(map.to_globe(x, y));
                assert!((bx - x).hypot(by - y) < 1.0e-3, "{x},{y} -> {bx},{by}");
                let (lat, lon) = map.map_to_lat_lon(x, y);
                let (bx, by) = map.lat_lon_to_map(lat, lon);
                assert!((bx - x).hypot(by - y) < 1.0e-2);

                // The parallelogram spanned by two steps on the globe has the area of the cell.
                let step = 1_000.0;
                let p = map.to_globe(x, y);
                let side = |q: Vec3| [0, 1, 2].map(|k| (q[k] - p[k]) * EARTH_RADIUS_M);
                let (a, b) = (
                    side(map.to_globe(x + step, y)),
                    side(map.to_globe(x, y + step)),
                );
                let area = (dot(a, a) * dot(b, b) - dot(a, b).powi(2)).sqrt();
                assert!((area / (step * step) - 1.0).abs() < 1.0e-3, "area {area}");
            }
        }
    }

    #[test]
    fn cell_size_fits_working_budget_and_side_cap() {
        let world_cell_m = EARTH_RADIUS_M * std::f64::consts::PI / 512.0;
        let frame = |width_km, height_km| RegionFrame {
            center_lat_deg: 0.0,
            center_lon_deg: 0.0,
            width_km,
            height_km,
        };
        let working_cells = |f: RegionFrame, cell_m: f64| {
            let (w, h) = f.cells_for(cell_m);
            let border = border_cells(world_cell_m, cell_m);
            (w + 2 * border) * (h + 2 * border)
        };
        for detail in RegionDetail::ALL {
            for (w_km, h_km) in [
                (20.0, 20.0),
                (200.0, 200.0),
                (400.0, 300.0),
                (401.0, 401.0),
                (2_000.0, 200.0),
                (2_000.0, 2_000.0),
            ] {
                let f = frame(w_km, h_km);
                let cell_m = f.cell_m_for(detail, world_cell_m);
                assert!(cell_m >= MIN_REGION_CELL_M);
                let (w, h) = f.cells_for(cell_m);
                assert!(w <= MAX_REGION_CELLS && h <= MAX_REGION_CELLS);
                assert!(
                    working_cells(f, cell_m) <= detail.max_working_cells() + 100_000,
                    "{detail:?} {w_km}x{h_km}: {cell_m}m -> {} working cells",
                    working_cells(f, cell_m)
                );
            }
        }
        // Elongated frame gets finer cells than a square of the same longest side.
        let strip = frame(2_000.0, 200.0);
        let square = frame(2_000.0, 2_000.0);
        assert!(
            strip.cell_m_for(RegionDetail::Standard, world_cell_m)
                < square.cell_m_for(RegionDetail::Standard, world_cell_m)
        );
        // No cliff jump between 400 and 401 km.
        let c400 = frame(400.0, 400.0).cell_m_for(RegionDetail::Standard, world_cell_m);
        let c401 = frame(401.0, 401.0).cell_m_for(RegionDetail::Standard, world_cell_m);
        assert!(c401 / c400 < 1.2, "{c400} -> {c401}");
        // Higher detail tiers never produce coarser cells.
        let f = frame(400.0, 300.0);
        assert!(
            f.cell_m_for(RegionDetail::Draft, world_cell_m)
                > f.cell_m_for(RegionDetail::Standard, world_cell_m)
        );
        assert!(
            f.cell_m_for(RegionDetail::Standard, world_cell_m)
                > f.cell_m_for(RegionDetail::Detailed, world_cell_m)
        );
        assert!(frame(2_001.0, 100.0).validate().is_err());
        assert!(frame(f64::NAN, 100.0).validate().is_err());
    }
}
