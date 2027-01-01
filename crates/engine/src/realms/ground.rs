//! What travellers and settlers find in each cell of the [`TravelGrid`].

use rayon::prelude::*;

use crate::d8::{D8_OFFSETS, FloodQueue, d8_neighbor};
use crate::error::EngineError;
use crate::grid::{EARTH_RADIUS_M, Grid, to_f32};
use crate::math::cell_u32;

use super::grid::TravelGrid;
use super::rivers::Rivers;

/// Marks a cell without a river that leaves it.
pub(super) const NO_RECEIVER: u32 = u32::MAX;
/// Distance over which relief is measured (`m`), the same on every world grid.
pub(super) const RELIEF_REACH_M: f64 = 40_000.0;

/// Sub-linear scaling factor relating terrain relief measured at `reach_m` to the world
/// [`RELIEF_REACH_M`] baseline (`~L^0.65`). Returns `1.0` on world grids.
#[inline]
pub(super) fn relief_scale(reach_m: f64) -> f64 {
    (reach_m / RELIEF_REACH_M).clamp(0.05, 1.0).powf(0.65)
}
/// Columns of the terrain that relief is measured on. Finer terrain is averaged first, so that its
/// small-scale relief does not make it steeper.
const RELIEF_COLUMNS: usize = 1_024;
/// Distance from the shore up to which it is measured (`km`).
pub(super) const OPEN_SEA_KM: f32 = 500.0;

/// Rasters of a world that the political map is made from. All have the same size.
pub(super) struct GroundRasters<'a> {
    /// Effective elevation (`m`); negative values are sea.
    pub(super) elevation_m: &'a Grid<f32>,
    pub(super) discharge_m3ps: &'a Grid<f32>,
    pub(super) flow_dir: &'a Grid<u8>,
    pub(super) lake_mask: &'a Grid<u8>,
    /// How many times slower the climate makes travel by land.
    pub(super) drag: &'a Grid<f32>,
    /// Share of the year in which the sea is frozen, on a grid of any size.
    pub(super) ice_share: &'a Grid<f32>,
}

/// Lie of the land around a cell.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Setting {
    /// How far the land rises on two opposite sides and falls on the other two (`m`).
    pub(super) pass_m: f32,
    /// Share of directions in which there is land.
    pub(super) land_share: f32,
}

/// Inputs for constructing a planar regional [`Ground`].
pub(super) struct PlanarGroundInput {
    pub(super) grid: TravelGrid,
    pub(super) elevation_m: Vec<f32>,
    pub(super) water: Vec<bool>,
    pub(super) buildable: Vec<bool>,
    pub(super) discharge_m3ps: Vec<f32>,
    pub(super) receiver: Vec<u32>,
    pub(super) drag: Vec<f32>,
    pub(super) ice_share: Vec<f32>,
    /// Physical distance (`m`) over which local relief, passes, and coastal shelter are measured.
    pub(super) relief_reach_m: f64,
}

/// Physical conditions of every cell.
pub(super) struct Ground {
    pub(super) grid: TravelGrid,
    pub(super) elevation_m: Vec<f32>,
    /// Sea or lake.
    pub(super) water: Vec<bool>,
    /// Whether settlements can stand on this cell (dry land excluding marshes, pans, and cliffs).
    pub(super) buildable: Vec<bool>,
    /// Sea or lake in each raster cell, of which a cell near the poles merges several.
    raster_water: Vec<bool>,
    /// Typical height difference (`m`) to places `relief_reach_m` away; zero on water.
    pub(super) relief_m: Vec<f32>,
    /// Physical distance (`m`) over which `relief_m` and `setting` were measured.
    pub(super) relief_reach_m: f64,
    /// What else lies [`RELIEF_REACH_M`] away.
    pub(super) setting: Vec<Setting>,
    /// Discharge of the river in each land cell (`m³/s`).
    pub(super) discharge_m3ps: Vec<f32>,
    /// Cell that the river flows to, or [`NO_RECEIVER`].
    pub(super) receiver: Vec<u32>,
    /// Lines of the rivers that carry boats.
    pub(super) rivers: Rivers,
    pub(super) drag: Vec<f32>,
    pub(super) ice_share: Vec<f32>,
    /// Distance of water from the nearest land (`km`), at most [`OPEN_SEA_KM`]; zero on land.
    pub(super) shore_km: Vec<f32>,
    /// Nearest land cell of water within [`OPEN_SEA_KM`]; elsewhere the cell itself.
    pub(super) shore_cell: Vec<u32>,
}

impl Ground {
    pub(super) fn new(rasters: &GroundRasters<'_>) -> Result<Self, EngineError> {
        let grid = TravelGrid::globe(rasters.elevation_m);
        let geom = &grid.geom;
        let (elevation, lakes) = (rasters.elevation_m.as_slice(), rasters.lake_mask.as_slice());
        let cells = || (0..grid.len()).into_par_iter();
        let raster_water: Vec<bool> = elevation
            .par_iter()
            .zip(lakes)
            .map(|(&height_m, &lake)| height_m < 0.0 || lake != 0)
            .collect();
        let water: Vec<bool> = cells()
            .map(|c| {
                let span = geom.raster_span(c);
                let wet = span.clone().filter(|&i| raster_water[i]);
                2 * wet.count() > span.len()
            })
            .collect();
        let outflows: Vec<(f32, u32)> = cells()
            .map(|c| {
                let (discharge, receiver) = outflow(rasters, &grid, c);
                (if water[c] { 0.0 } else { discharge }, receiver)
            })
            .collect();
        let mut elevation_m = Vec::new();
        geom.merge_into_f32(elevation, &mut elevation_m);
        let mut drag = Vec::new();
        geom.merge_into_f32(rasters.drag.as_slice(), &mut drag);
        let ice_share = cells()
            .map(|c| {
                let (lat, lon) = grid.lat_lon_deg(c);
                rasters.ice_share.sample_bilinear(lat, lon)
            })
            .collect();
        let (relief_m, setting) = surroundings(rasters.elevation_m, &grid, &water)?;
        let (shore_km, shore_cell) = nearest_shore(&grid, &water);
        let (discharge_m3ps, receiver) = outflows.into_iter().unzip();
        let rivers = Rivers::new(rasters, &grid.geom);
        let buildable = water.iter().map(|&w| !w).collect();
        Ok(Self {
            grid,
            elevation_m,
            water,
            buildable,
            raster_water,
            relief_m,
            relief_reach_m: RELIEF_REACH_M,
            setting,
            discharge_m3ps,
            receiver,
            rivers,
            drag,
            ice_share,
            shore_km,
            shore_cell,
        })
    }

    /// Builds a [`Ground`] on a flat equal-area regional [`TravelGrid`].
    pub(super) fn from_planar(input: PlanarGroundInput) -> Self {
        Self::from_planar_with_options(input, true)
    }

    /// Lightweight planar ground for habitability/population queries only, skipping the full-grid
    /// `nearest_shore` Dijkstra that `habitability::people_per_km2` does not use.
    pub(super) fn from_planar_for_population(input: PlanarGroundInput) -> Self {
        Self::from_planar_with_options(input, false)
    }

    fn from_planar_with_options(input: PlanarGroundInput, compute_shore: bool) -> Self {
        let (relief_m, setting) = planar_surroundings(
            &input.elevation_m,
            &input.grid,
            &input.water,
            input.relief_reach_m,
        );
        let n = input.grid.len();
        let (shore_km, shore_cell) = if compute_shore {
            nearest_shore(&input.grid, &input.water)
        } else {
            (vec![0.0; n], vec![0; n])
        };
        let raster_water = input.water.clone();
        Self {
            grid: input.grid,
            elevation_m: input.elevation_m,
            water: input.water,
            buildable: input.buildable,
            raster_water,
            relief_m,
            relief_reach_m: input.relief_reach_m,
            setting,
            discharge_m3ps: input.discharge_m3ps,
            receiver: input.receiver,
            rivers: Rivers::default(),
            drag: input.drag,
            ice_share: input.ice_share,
            shore_km,
            shore_cell,
        }
    }

    /// Latitude and longitude (`deg`) of a city in `cell`: its middle, or the closest dry ground if
    /// part of the cell is water.
    pub(super) fn city_lat_lon_deg(&self, cell: usize) -> (f64, f64) {
        let geom = &self.grid.geom;
        let (lat_deg, middle_deg) = self.grid.lat_lon_deg(cell);
        let span = geom.raster_span(cell);
        if span
            .clone()
            .all(|i| self.raster_water[i] == self.water[cell])
        {
            return (lat_deg, middle_deg);
        }
        let lon_deg = |i: usize| ((i % geom.w) as f64 + 0.5) * 360.0 / geom.w as f64 - 180.0;
        let closest = span
            .filter(|&i| !self.raster_water[i])
            .map(lon_deg)
            .min_by(|a, b| (a - middle_deg).abs().total_cmp(&(b - middle_deg).abs()));
        (lat_deg, closest.unwrap_or(middle_deg))
    }

    /// Whether a river flows from either cell straight into the other.
    #[inline]
    pub(super) fn linked(&self, a: usize, b: usize) -> bool {
        self.receiver[a] as usize == b || self.receiver[b] as usize == a
    }
}

/// Discharge (`m³/s`) of the largest river in `cell`, and the cell that it flows to.
fn outflow(rasters: &GroundRasters<'_>, grid: &TravelGrid, cell: usize) -> (f32, u32) {
    let (w, h) = (grid.geom.w, grid.geom.h);
    let discharge = rasters.discharge_m3ps.as_slice();
    let directions = rasters.flow_dir.as_slice();
    let span = grid.geom.raster_span(cell);
    let largest = span
        .clone()
        .filter(|&i| usize::from(directions[i]) < D8_OFFSETS.len())
        .max_by(|&a, &b| discharge[a].total_cmp(&discharge[b]).then(b.cmp(&a)));
    let Some(largest) = largest else {
        return (0.0, NO_RECEIVER);
    };
    let mut at = largest;
    for _ in 0..=span.len() {
        let dir = usize::from(directions[at]);
        if dir >= D8_OFFSETS.len() {
            break;
        }
        let Some((x, y)) = d8_neighbor(at % w, at / w, dir, w, h) else {
            break;
        };
        at = y * w + x;
        let next = grid.geom.cell_at(at).0;
        if next != cell {
            return (discharge[largest], cell_u32(next));
        }
    }
    (discharge[largest], NO_RECEIVER)
}

/// Root mean square height difference (`m`) between each land cell and eight places around it, and
/// how these places lie. The sea counts as level, so that a steep sea floor does not make the
/// coast steep.
fn surroundings(
    elevation_m: &Grid<f32>,
    grid: &TravelGrid,
    water: &[bool],
) -> Result<(Vec<f32>, Vec<Setting>), EngineError> {
    let mut terrain = if elevation_m.width() > RELIEF_COLUMNS {
        elevation_m.downsample_area_weighted(RELIEF_COLUMNS, RELIEF_COLUMNS / 2)?
    } else {
        elevation_m.clone()
    };
    for e in terrain.as_mut_slice() {
        *e = e.max(0.0);
    }
    let sample = |[x, y, z]: [f64; 3]| {
        let lat_deg = z.clamp(-1.0, 1.0).asin().to_degrees();
        terrain.sample_bilinear(lat_deg, y.atan2(x).to_degrees())
    };
    Ok((0..grid.len())
        .into_par_iter()
        .map(|c| {
            if water[c] {
                return (0.0, Setting::default());
            }
            let up = grid.unit(c);
            let here_m = sample(up);
            let places = places_around(up, RELIEF_REACH_M / EARTH_RADIUS_M);
            let rise_m = places.map(|p| sample(p) - here_m);
            let on_land = places.iter().filter(|&&p| !water[grid.cell_containing(p)]);
            let pass_m = (0..4)
                .map(|k| {
                    let ridge = rise_m[k].min(rise_m[k + 4]);
                    let valley = rise_m[(k + 2) % 8].max(rise_m[(k + 6) % 8]);
                    ridge.min(-valley)
                })
                .fold(0.0, f32::max);
            let setting = Setting {
                pass_m,
                land_share: on_land.count() as f32 / 8.0,
            };
            let squares: f32 = rise_m.iter().map(|r| r * r).sum();
            ((squares / 8.0).sqrt(), setting)
        })
        .unzip())
}

/// Eight places in even directions around `up`, at a distance of `reach_rad`.
fn places_around(up: [f64; 3], reach_rad: f64) -> [[f64; 3]; 8] {
    // Unit vectors to the east and north; no cell center lies on a pole.
    let east_norm = up[0].hypot(up[1]);
    let east = [-up[1] / east_norm, up[0] / east_norm, 0.0];
    let north = [-up[2] * east[1], up[2] * east[0], east_norm];
    let (sin_reach, cos_reach) = reach_rad.sin_cos();
    std::array::from_fn(|k| {
        let (s, c) = (k as f64 * std::f64::consts::FRAC_PI_4).sin_cos();
        [0, 1, 2].map(|i| up[i] * cos_reach + (east[i] * s + north[i] * c) * sin_reach)
    })
}

/// Distance of water cells from land (`km`), and the land cell that is nearest.
fn nearest_shore(grid: &TravelGrid, water: &[bool]) -> (Vec<f32>, Vec<u32>) {
    let mut distance = vec![0.0_f32; grid.len()];
    let mut nearest: Vec<u32> = (0..grid.len()).map(cell_u32).collect();
    let mut queue = FloodQueue::default();
    for (cell, &is_water) in water.iter().enumerate() {
        if is_water {
            distance[cell] = OPEN_SEA_KM;
        } else {
            let mut on_shore = false;
            grid.for_each_step(cell, |s| on_shore |= water[s.to as usize]);
            if on_shore {
                queue.push(0.0, cell_u32(cell));
            }
        }
    }
    while let Some((km, cell)) = queue.pop() {
        if km > distance[cell as usize] {
            continue;
        }
        grid.for_each_step(cell as usize, |step| {
            let next = km + step.km;
            let slot = &mut distance[step.to as usize];
            if next < *slot {
                *slot = next;
                nearest[step.to as usize] = nearest[cell as usize];
                queue.push(next, step.to);
            }
        });
    }
    (distance, nearest)
}

/// Planar counterpart to [`surroundings`], sampling eight directions at `reach_m` on a flat grid.
fn planar_surroundings(
    elevation_m: &[f32],
    grid: &TravelGrid,
    water: &[bool],
    reach_m: f64,
) -> (Vec<f32>, Vec<Setting>) {
    let (w, h) = (grid.geom.w, grid.geom.h);
    let cell_m = grid.cell_m().unwrap_or(1_000.0).max(1.0);
    let reach_cells = (reach_m / cell_m).max(1.5);
    let sample_elev = |fx: f64, fy: f64| -> f32 {
        let fx = fx.clamp(0.0, (w - 1) as f64);
        let fy = fy.clamp(0.0, (h - 1) as f64);
        let x0 = super::grid::floor_index(fx, w);
        let y0 = super::grid::floor_index(fy, h);
        let x1 = (x0 + 1).min(w - 1);
        let y1 = (y0 + 1).min(h - 1);
        let tx = to_f32(fx - x0 as f64);
        let ty = to_f32(fy - y0 as f64);
        let at = |x: usize, y: usize| elevation_m[y * w + x].max(0.0);
        let top = at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx;
        let bot = at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx;
        top * (1.0 - ty) + bot * ty
    };
    let sample_water = |fx: f64, fy: f64| -> bool {
        let x = super::grid::floor_index(fx.round(), w);
        let y = super::grid::floor_index(fy.round(), h);
        water[y * w + x]
    };
    let dirs: [(f64, f64); 8] = std::array::from_fn(|k| {
        let (s, c) = (k as f64 * std::f64::consts::FRAC_PI_4).sin_cos();
        (s * reach_cells, -c * reach_cells)
    });
    (0..grid.len())
        .into_par_iter()
        .map(|c| {
            if water[c] {
                return (0.0, Setting::default());
            }
            let (cx, cy) = ((c % w) as f64, (c / w) as f64);
            let here_m = elevation_m[c].max(0.0);
            let mut rise_m = [0.0_f32; 8];
            let mut on_land = 0_u32;
            for (k, &(dx, dy)) in dirs.iter().enumerate() {
                let (px, py) = (cx + dx, cy + dy);
                rise_m[k] = sample_elev(px, py) - here_m;
                on_land += u32::from(!sample_water(px, py));
            }
            let pass_m = (0..4)
                .map(|k| {
                    let ridge = rise_m[k].min(rise_m[k + 4]);
                    let valley = rise_m[(k + 2) % 8].max(rise_m[(k + 6) % 8]);
                    ridge.min(-valley)
                })
                .fold(0.0, f32::max);
            let setting = Setting {
                pass_m,
                land_share: on_land as f32 / 8.0,
            };
            let squares: f32 = rise_m.iter().map(|r| r * r).sum();
            ((squares / 8.0).sqrt(), setting)
        })
        .unzip()
}

/// Share of the year with ice on the sea, from monthly fractions on the simulation grid.
pub(super) fn yearly_ice_share(monthly: &[Grid<f32>]) -> Result<Grid<f32>, EngineError> {
    let first = &monthly[0];
    let inverse = 1.0 / monthly.len() as f64;
    Grid::from_fn(first.width(), first.height(), |x, y| {
        let sum: f64 = monthly.iter().map(|m| f64::from(*m.get(x, y))).sum();
        to_f32(sum * inverse)
    })
}
