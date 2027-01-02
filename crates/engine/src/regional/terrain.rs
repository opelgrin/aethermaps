//! Relief of a region, from the shapes of the world down to small valleys.
//!
//! Every level doubles the resolution of the one before, adds bumps in proportion to the relief
//! around them, and lets rivers carve valleys between them. The sea, lakes, and beds of main rivers
//! come from the world and hold their level throughout. After every round of carving, land rises
//! until its average over every world cell is that of the world again, as if uplift kept pace.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::climate::MM_YR_M2_TO_M3PS;
use crate::erosion::{D8Geometry, DrainageNetwork, ErosionStep, GROUND_PER_MYR, Rivers};
use crate::error::EngineError;
use crate::grid::{EARTH_RADIUS_M, to_f32};
use crate::math::cell_u32;
use crate::noise::SphericalNoise;
use crate::params::BoundedParam;

use super::frame::{MapGrid, Vec3};
use super::patch::bicubic;
use super::snapshot::RegionSnapshot;
use super::warp::{Bends, Octaves};
use super::water::{Cover, Waters, base_heights};
use super::{lakes, plains};

/// Rounds of carving per level.
const ROUNDS: u32 = 8;
/// Duration of one round (`Myr`). Rivers cut in proportion to `√area / length`, which does not
/// depend on the size of the cells, so all levels take the same time.
const ROUND_MYR: f64 = 0.4;
/// Spacing of new valleys in cells.
const VALLEY_CELLS: f64 = 1.5;
/// Height of new bumps relative to the relief around them, before noise.
const ROUGHNESS: f64 = 0.45;
/// Height of bumps on level ground with cells of 1 km (`m`), before noise.
const LEVEL_GROUND_BUMPS_M: f64 = 7.0;
/// Fewest cells of a grid in one bump.
const MIN_CELLS_PER_BUMP: f64 = 3.0;
/// Lowest land (`m`).
const LOWEST_LAND_M: f64 = 0.5;
/// Seed salt of the bumps.
const BUMP_SALT: u64 = 0x6275_6d70;
/// Seed salt of hard and soft rock.
const ROCK_SALT: u64 = 0x726f_636b;
/// Width of bodies of hard and soft rock (`km`).
const ROCK_KM: f64 = 60.0;
/// Runoff (`mm`) at which rock wears at its usual rate.
pub(super) const USUAL_RUNOFF_MM: f64 = 350.0;
/// Least and most water relative to usual runoff. Dry land was carved in wetter times.
const RAIN_RANGE: (f64, f64) = (0.18, 4.0);
/// Rounds of raising land to the world's averages.
const RAISE_PASSES: u32 = 2;
/// Share of a world cell that has to be on the grid for its average to count.
const COVERED_SHARE: f64 = 0.9;
/// Minimum cell count before splitting Rayon parallel loops across worker threads.
const PAR_MIN_CELLS: usize = 16_384;

/// Least and greatest ruggedness. At zero, all land would be as smooth as on the world map.
const MIN_RUGGEDNESS: f32 = 0.25;
const MAX_RUGGEDNESS: f32 = 2.5;

/// Choices that change a region's relief but not its main rivers, lakes, and coasts.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RegionSettings {
    /// Seed of the small-scale relief.
    pub variation: u64,
    /// Height of the added relief, `1.0` as usual.
    pub ruggedness: f32,
}

impl RegionSettings {
    /// Every control with its engine-enforced bounds.
    #[must_use]
    pub const fn bounded_fields(&self) -> [BoundedParam; 1] {
        [BoundedParam {
            name: "ruggedness",
            value: self.ruggedness,
            min: MIN_RUGGEDNESS,
            max: MAX_RUGGEDNESS,
        }]
    }

    /// Rejects settings outside their bounds.
    pub fn validate(&self) -> Result<(), EngineError> {
        self.bounded_fields()
            .into_iter()
            .try_for_each(BoundedParam::check)
    }
}

impl Default for RegionSettings {
    fn default() -> Self {
        Self {
            variation: 0,
            ruggedness: 1.0,
        }
    }
}

/// Where a cell lies in the world.
#[derive(Debug, Clone, Copy)]
pub(super) struct Site {
    /// Column and row of the patch at the middle of the cell.
    here: [f32; 2],
    /// Column and row of the place that the bends move here.
    source: [f32; 2],
}

impl Site {
    pub(super) fn here(&self) -> (f64, f64) {
        (f64::from(self.here[0]), f64::from(self.here[1]))
    }

    pub(super) fn source(&self) -> (f64, f64) {
        (f64::from(self.source[0]), f64::from(self.source[1]))
    }
}

/// Finished heights and waters on one grid.
pub(super) struct Surface {
    pub(super) grid: MapGrid,
    pub(super) geom: D8Geometry,
    pub(super) sites: Vec<Site>,
    pub(super) waters: Waters,
    /// Height of the ground, or surface of lakes (`m`).
    pub(super) height_m: Vec<f64>,
    /// Cells of hollows that filled up with sediment.
    pub(super) silted: Vec<u32>,
}

/// Land that has to stand above the water beside it.
struct Bank {
    cell: u32,
    lowest_m: f64,
}

/// Fixed inputs of all levels.
struct Builder<'a> {
    world: &'a RegionSnapshot,
    settings: RegionSettings,
    bends: Bends,
    bumps: SphericalNoise,
    rock: SphericalNoise,
}

/// Builds the terrain of a region. `progress` receives the share of the work that is finished and may
/// stop it.
pub(super) fn build(
    world: &RegionSnapshot,
    settings: RegionSettings,
    mut progress: impl FnMut(f64) -> Result<(), EngineError>,
) -> Result<Surface, EngineError> {
    let builder = Builder {
        world,
        settings,
        bends: Bends::new(world.world_cell_rad),
        bumps: SphericalNoise::new(settings.variation.wrapping_add(BUMP_SALT)),
        rock: SphericalNoise::new(settings.variation.wrapping_add(ROCK_SALT)),
    };
    let last = world.levels.doublings;
    // Each level has four times as many cells as the one before.
    let share_after = |level: u32| 0.25_f64.powi((last - level).cast_signed());
    let mut surface = builder.level(0, None, |carved| progress(share_after(0) * carved))?;
    for level in 1..=last {
        let (from, to) = (share_after(level - 1), share_after(level));
        surface = builder.level(level, Some(surface), |carved| {
            progress(from + (to - from) * carved)
        })?;
    }
    lakes::add_lakes(world, settings.variation, &mut surface);
    plains::level_out(world, settings.variation, &mut surface);
    // `waters.level_m` is only needed during carving, lake digging, and plain leveling; release it
    // before `discharge::route` allocates the final `DrainageNetwork`.
    surface.waters.release_levels();
    progress(1.0)?;
    Ok(surface)
}

impl Builder<'_> {
    /// Terrain on the grid of `level`. `carving` receives the share of its carving that is done.
    fn level(
        &self,
        level: u32,
        coarse: Option<Surface>,
        carving: impl FnMut(f64) -> Result<(), EngineError>,
    ) -> Result<Surface, EngineError> {
        let grid = self.world.levels.grid(level);
        let octaves = self.bends.octaves(grid.cell_m / EARTH_RADIUS_M);
        let sites = self.sites(&grid, octaves);
        let base_m = base_heights(self.world, &sites);
        let waters = Waters::new(self.world, &grid, &self.bends, &sites, &base_m);
        let mut height_m = match coarse.as_ref() {
            None => base_m.iter().map(|&e| f64::from(e)).collect(),
            Some(coarse) => self.refined(&grid, coarse, octaves),
        };
        drop(base_m);
        self.add_bumps(&grid, coarse.as_ref(), &mut height_m);
        // Drop the coarser level before allocating carving buffers (`Rivers`, `DrainageNetwork`,
        // `FlowWindow`) to keep peak RSS down on the finest level.
        drop(coarse);
        let mut surface = Surface {
            geom: D8Geometry::planar(grid.w, grid.h, grid.cell_m),
            grid,
            sites,
            waters,
            height_m,
            silted: Vec::new(),
        };
        self.carve(&mut surface, carving)?;
        Ok(surface)
    }

    fn point(&self, grid: &MapGrid, i: usize) -> Vec3 {
        self.world.point(grid, i)
    }

    fn sites(&self, grid: &MapGrid, octaves: Octaves) -> Vec<Site> {
        grid_sites(self.world, grid, &self.bends, octaves)
    }

    /// Heights of the coarser level at every cell, bent by what the finer cells can show in addition.
    fn refined(&self, grid: &MapGrid, coarse: &Surface, octaves: Octaves) -> Vec<f64> {
        let shown = self.bends.octaves(coarse.grid.cell_m / EARTH_RADIUS_M);
        let new = Octaves {
            first: shown.end,
            end: octaves.end,
        };
        (0..grid.w * grid.h)
            .into_par_iter()
            .with_min_len(PAR_MIN_CELLS)
            .map(|i| {
                let source = self.bends.source(self.point(grid, i), new);
                let (east_m, north_m) = self.world.projection.to_map(source);
                sample_map(
                    &coarse.grid,
                    &coarse.height_m,
                    coarse.grid.frac(east_m, north_m),
                )
            })
            .collect()
    }

    /// Adds uneven ground that guides new valleys (`m`) directly onto `height_m` in place.
    fn add_bumps(&self, grid: &MapGrid, coarse: Option<&Surface>, height_m: &mut [f64]) {
        let octaves = |cell_m: f64| self.bump_octaves(cell_m);
        let first = coarse.map_or(0, |coarse| octaves(coarse.grid.cell_m));
        let end = octaves(grid.cell_m);
        let (relief_grid, relief) = match coarse {
            Some(coarse) => (coarse.grid, relief_m(&coarse.grid, &coarse.height_m)),
            None => (*grid, relief_m(grid, height_m)),
        };
        let level_ground_m = LEVEL_GROUND_BUMPS_M * (grid.cell_m * 1.0e-3).sqrt();
        height_m
            .par_iter_mut()
            .with_min_len(PAR_MIN_CELLS)
            .enumerate()
            .for_each(|(i, e)| {
                let p = self.point(grid, i);
                let noise: f64 = (first..end)
                    .map(|octave| {
                        let q = p.map(|c| {
                            c * f64::from(1_u32 << octave) / self.longest_bump_rad()
                                + 11.7 * f64::from(octave)
                        });
                        self.bumps.sample_3d(q[0], q[1], q[2])
                    })
                    .sum();
                let (east_m, north_m) = grid.center_of(i);
                let around_m = sample_map(&relief_grid, &relief, relief_grid.frac(east_m, north_m));
                let bump = f64::from(self.settings.ruggedness)
                    * noise
                    * (ROUGHNESS * around_m.max(0.0) + level_ground_m);
                *e = (*e + bump).max(LOWEST_LAND_M);
            });
    }

    /// Wavelength of the first octave of bumps: two world cells.
    fn longest_bump_rad(&self) -> f64 {
        2.0 * self.world.world_cell_rad
    }

    /// Number of octaves of bumps that cells of `cell_m` can show.
    fn bump_octaves(&self, cell_m: f64) -> u32 {
        let shortest_rad = MIN_CELLS_PER_BUMP * cell_m / EARTH_RADIUS_M;
        let mut end = 0;
        while self.longest_bump_rad() / f64::from(1_u32 << end) >= shortest_rad {
            end += 1;
        }
        end
    }

    fn carve(
        &self,
        surface: &mut Surface,
        mut progress: impl FnMut(f64) -> Result<(), EngineError>,
    ) -> Result<(), EngineError> {
        let geom = D8Geometry::planar(surface.grid.w, surface.grid.h, surface.grid.cell_m);
        let mut rivers = Rivers::new(
            geom,
            self.erodibility(&surface.grid),
            VALLEY_CELLS * surface.grid.cell_m,
            0.0,
        );
        rivers.set_rain(self.rain(surface));
        rivers.set_sinks(surface.waters.sinks.clone());
        let step = ErosionStep {
            sea_level_m: 0.0,
            duration_myr: ROUND_MYR,
        };
        let banks = surface.banks();
        surface.hold_waters();
        surface.raise_banks(&banks);
        // Streams would cut straight trenches across hollows.
        plains::level_out(self.world, self.settings.variation, surface);
        let averages = WorldAverages::new(self.world, surface);
        for round in 0..ROUNDS {
            progress(f64::from(round) / f64::from(ROUNDS))?;
            rivers.carve_in_place(&mut surface.height_m, &step);
            rivers.slide(&mut surface.height_m, step.sea_level_m);
            for _ in 0..RAISE_PASSES {
                surface.raise_to_world(self.world, &averages);
            }
            surface.hold_waters();
            surface.raise_banks(&banks);
        }
        Ok(())
    }

    /// How fast rivers cut every cell (`1/Myr`).
    fn erodibility(&self, grid: &MapGrid) -> Vec<f64> {
        /// Factor between usual rock and the hardest or softest, before noise.
        const CONTRAST: f64 = 5.0;
        let frequency = 1.0e3 * ROCK_KM / EARTH_RADIUS_M;
        (0..grid.w * grid.h)
            .into_par_iter()
            .with_min_len(PAR_MIN_CELLS)
            .map(|i| {
                let q = self.point(grid, i).map(|c| c / frequency);
                let noise = self.rock.fbm_sphere(q, 1.0, 3, 2.1, 0.5);
                GROUND_PER_MYR * CONTRAST.powf(2.0 * noise)
            })
            .collect()
    }

    /// Water of every cell relative to usual runoff, with rivers from outside.
    fn rain(&self, surface: &Surface) -> Vec<f32> {
        let mut rain: Vec<f32> = surface
            .sites
            .par_iter()
            .with_min_len(PAR_MIN_CELLS)
            .map(|site| {
                let relative = self.world.runoff_mm(site) / USUAL_RUNOFF_MM;
                to_f32(relative.clamp(RAIN_RANGE.0, RAIN_RANGE.1))
            })
            .collect();
        let usual_m3ps = USUAL_RUNOFF_MM * surface.grid.cell_m.powi(2) * MM_YR_M2_TO_M3PS;
        for inflow in &surface.waters.inflows {
            rain[inflow.cell as usize] += to_f32(inflow.discharge_m3ps / usual_m3ps);
        }
        rain
    }
}

impl RegionSnapshot {
    /// Place on the globe at the middle of a map cell.
    pub(super) fn point(&self, grid: &MapGrid, i: usize) -> Vec3 {
        let (east_m, north_m) = grid.center_of(i);
        self.projection.to_globe(east_m, north_m)
    }

    /// Annual runoff at a site (`mm`).
    pub(super) fn runoff_mm(&self, site: &Site) -> f64 {
        self.sample(&self.runoff_mm, site).max(0.0)
    }

    /// Annual potential evaporation at a site (`mm`).
    pub(super) fn pet_mm(&self, site: &Site) -> f64 {
        self.sample(&self.pet_mm, site)
    }

    /// Water that a lake at a site loses in a year, rain subtracted (`mm`). Negative where it gains.
    pub(super) fn lake_loss_mm(&self, site: &Site) -> f64 {
        self.sample(&self.lake_loss_mm, site)
    }

    /// Value of a field of the world at a site.
    pub(super) fn sample(&self, field: &[f32], site: &Site) -> f64 {
        self.sample_at(field, site.source())
    }

    /// Value of a field of the world at a column and row of the patch.
    pub(super) fn sample_at(&self, field: &[f32], source: (f64, f64)) -> f64 {
        f64::from(self.layout.sample(field, source))
    }
}

impl Surface {
    /// Ways of the water over the ground, and the heights (`m`) that they follow.
    pub(super) fn drainage(&self) -> (Vec<f32>, DrainageNetwork) {
        let heights: Vec<f32> = self.height_m.par_iter().map(|&e| to_f32(e)).collect();
        let mut network = DrainageNetwork::new(heights.len());
        network.sinks.clone_from(&self.waters.sinks);
        network.find_ways(&heights, &self.geom);
        (heights, network)
    }

    /// Puts the sea floor, lakes, and beds of main rivers back to their level.
    fn hold_waters(&mut self) {
        self.height_m
            .par_iter_mut()
            .zip(&self.waters.level_m)
            .with_min_len(PAR_MIN_CELLS)
            .for_each(|(e, &level)| {
                if !level.is_nan() {
                    *e = level;
                }
            });
    }

    /// Lifts land beside lakes and main rivers above them, so that they stay in their beds.
    fn raise_banks(&mut self, banks: &[Bank]) {
        for bank in banks {
            let e = &mut self.height_m[bank.cell as usize];
            *e = e.max(bank.lowest_m);
        }
    }

    /// Land beside lakes and main rivers.
    fn banks(&self) -> Vec<Bank> {
        /// Height of banks above the water (`m`).
        const BANK_M: f64 = 0.5;
        let (waters, geom) = (&self.waters, &self.geom);
        (0..self.height_m.len())
            .into_par_iter()
            .with_min_len(PAR_MIN_CELLS)
            .filter(|&i| !waters.is_fixed(i))
            .filter_map(|i| {
                let mut water_m = f64::NEG_INFINITY;
                geom.for_each_neighbor(i, |n, _| {
                    if waters.is_fixed(n) && waters.cover[n] != Cover::Sea {
                        water_m = water_m.max(waters.level_m[n]);
                    }
                });
                water_m.is_finite().then(|| Bank {
                    cell: cell_u32(i),
                    lowest_m: water_m + BANK_M,
                })
            })
            .collect()
    }

    /// Shifts land smoothly towards the world's average over every world cell. Cells with water in
    /// them are left alone, because their coast fixes their height.
    fn raise_to_world(&mut self, world: &RegionSnapshot, averages: &WorldAverages) {
        let missing_m = averages.missing_heights(&self.height_m);
        let cover = &self.waters.cover;
        self.height_m
            .par_iter_mut()
            .zip(&self.sites)
            .with_min_len(PAR_MIN_CELLS)
            .enumerate()
            .for_each(|(i, (e, site))| {
                if cover[i] == Cover::Land {
                    let shift = world.layout.sample(&missing_m, site.here());
                    *e = (*e + f64::from(shift)).max(LOWEST_LAND_M.min(*e));
                }
            });
    }
}

/// Cells of the patch, with slivers near a pole merged into square ones.
pub(super) struct SquareCells {
    /// Number of the square cell that each cell of the patch belongs to.
    pub(super) of: Vec<u32>,
    /// Area of every square cell (`m²`).
    pub(super) area_m2: Vec<f64>,
}

/// How a grid covers the world cells under it, whatever the heights on it.
struct WorldAverages {
    square: SquareCells,
    /// Square-cell group under every cell of the grid.
    group_of_cell: Vec<u32>,
    /// Sum of world cell elevations (`m`) for all grid cells in each square-cell group.
    target_sum_m: Vec<f64>,
    /// Number of cells of the grid in every square cell; zero where that holds water or is not fully
    /// on the grid.
    cells: Vec<u32>,
}

impl WorldAverages {
    fn new(world: &RegionSnapshot, surface: &Surface) -> Self {
        let square = world.square_cells();
        let group_count = square.area_m2.len();
        let patch_cell: Vec<u32> = surface
            .sites
            .par_iter()
            .with_min_len(PAR_MIN_CELLS)
            .map(|site| cell_u32(world.layout.nearest(site.here())))
            .collect();
        let group_of_cell: Vec<u32> = patch_cell
            .par_iter()
            .with_min_len(PAR_MIN_CELLS)
            .map(|&cell| square.of[cell as usize])
            .collect();
        let mut cells = vec![0_u32; group_count];
        let mut wet = vec![false; group_count];
        let mut target_sum_m = vec![0.0_f64; group_count];
        for ((&cell, &group), &cover) in patch_cell
            .iter()
            .zip(&group_of_cell)
            .zip(&surface.waters.cover)
        {
            let g = group as usize;
            cells[g] += 1;
            wet[g] |= cover != Cover::Land;
            target_sum_m[g] += f64::from(world.elevation_m[cell as usize]);
        }
        let cell_m2 = surface.grid.cell_m.powi(2);
        for ((cells, wet), area_m2) in cells.iter_mut().zip(wet).zip(&square.area_m2) {
            if wet || f64::from(*cells) * cell_m2 < COVERED_SHARE * area_m2 {
                *cells = 0;
            }
        }
        Self {
            square,
            group_of_cell,
            target_sum_m,
            cells,
        }
    }

    /// Average height that land in every world cell lacks (`m`), zero where it does not count.
    fn missing_heights(&self, height_m: &[f64]) -> Vec<f32> {
        const CHUNK: usize = 65_536;
        let group_count = self.cells.len();
        let partials: Vec<Vec<f64>> = self
            .group_of_cell
            .par_chunks(CHUNK)
            .zip(height_m.par_chunks(CHUNK))
            .map(|(groups, heights)| {
                let mut local = vec![0.0_f64; group_count];
                for (&g, &h) in groups.iter().zip(heights) {
                    local[g as usize] += h;
                }
                local
            })
            .collect();
        let mut actual_sum_m = vec![0.0_f64; group_count];
        for part in partials {
            for (dst, src) in actual_sum_m.iter_mut().zip(part) {
                *dst += src;
            }
        }
        let of_group = |&group: &u32| {
            let g = group as usize;
            match self.cells[g] {
                0 => 0.0,
                cells => to_f32((self.target_sum_m[g] - actual_sum_m[g]) / f64::from(cells)),
            }
        };
        self.square.of.iter().map(of_group).collect()
    }
}

impl RegionSnapshot {
    /// Area of a cell of the patch (`m²`).
    fn cell_area_m2(&self, cell: usize) -> f64 {
        let height_m = self.world_cell_rad * EARTH_RADIUS_M;
        height_m * height_m * self.narrowing(cell / self.layout.w)
    }

    /// Width of the cells on a row of the patch relative to their height.
    fn narrowing(&self, y: usize) -> f64 {
        let row = (self.layout.y0 + y) as f64 + 0.5;
        let square = 2.0 * self.layout.world_h as f64 / self.layout.world_w as f64;
        square * (row * self.world_cell_rad).sin()
    }

    /// Merges neighbours on a row near a pole until their cells are about square.
    pub(super) fn square_cells(&self) -> SquareCells {
        let mut of = Vec::with_capacity(self.layout.len());
        let mut area_m2 = Vec::new();
        for y in 0..self.layout.h {
            let across = super::frame::cell_count(1.0 / self.narrowing(y));
            let first = area_m2.len();
            area_m2.resize(first + self.layout.w.div_ceil(across), 0.0);
            for x in 0..self.layout.w {
                let group = first + x / across;
                area_m2[group] += self.cell_area_m2(of.len());
                of.push(cell_u32(group));
            }
        }
        SquareCells { of, area_m2 }
    }
}

/// World position of every cell of `grid`, before and after bending.
fn grid_sites(
    world: &RegionSnapshot,
    grid: &MapGrid,
    bends: &Bends,
    octaves: Octaves,
) -> Vec<Site> {
    let place = |p: Vec3| {
        let (lat, lon) = super::frame::lat_lon_deg(p);
        let (x, y) = world.layout.frac(lat, lon);
        [to_f32(x), to_f32(y)]
    };
    (0..grid.w * grid.h)
        .into_par_iter()
        .with_min_len(PAR_MIN_CELLS)
        .map(|i| {
            let p = world.point(grid, i);
            Site {
                here: place(p),
                source: place(bends.ragged_source(p, octaves)),
            }
        })
        .collect()
}

/// Reconstructs a finished [`Surface`] from saved working-grid terrain and ground cover so rivers,
/// climate, and biomes can be recalculated without regenerating relief or local lakes.
pub(super) fn surface_from_saved(
    world: &RegionSnapshot,
    terrain: &super::RegionTerrain,
) -> Result<Surface, EngineError> {
    let grid = world.levels.finest;
    terrain.validate(grid.w * grid.h)?;
    let cover = terrain
        .cover
        .par_iter()
        .map(|&id| Cover::from_id(id).unwrap_or(Cover::Land))
        .collect();
    let bends = Bends::new(world.world_cell_rad);
    let octaves = bends.octaves(grid.cell_m / EARTH_RADIUS_M);
    Ok(Surface {
        geom: D8Geometry::planar(grid.w, grid.h, grid.cell_m),
        grid,
        sites: grid_sites(world, &grid, &bends, octaves),
        waters: Waters::from_cover(world, &grid, &bends, cover),
        height_m: terrain
            .elevation_m
            .par_iter()
            .map(|&e| f64::from(e))
            .collect(),
        silted: Vec::new(),
    })
}

/// Smooth height at a fractional column and row of a map.
pub(super) fn sample_map(grid: &MapGrid, field: &[f64], place: (f64, f64)) -> f64 {
    let clamped = |i: isize, n: usize| i.clamp(0, n.cast_signed() - 1).cast_unsigned();
    bicubic(place, |x, y| {
        field[clamped(y, grid.h) * grid.w + clamped(x, grid.w)]
    })
}

/// Difference between the highest and lowest cell around each cell (`m`); the sea is level ground.
fn relief_m(grid: &MapGrid, height_m: &[f64]) -> Vec<f64> {
    (0..height_m.len())
        .into_par_iter()
        .with_min_len(PAR_MIN_CELLS)
        .map(|i| {
            let (x, y) = (i % grid.w, i / grid.w);
            let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
            for ny in y.saturating_sub(1)..=(y + 1).min(grid.h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(grid.w - 1) {
                    let e = height_m[ny * grid.w + nx].max(0.0);
                    low = low.min(e);
                    high = high.max(e);
                }
            }
            high - low
        })
        .collect()
}
