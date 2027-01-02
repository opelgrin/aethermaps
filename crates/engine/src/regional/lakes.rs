//! Lakes too small for the world map.
//!
//! Ice dug hollows into cold land, and wind digs them into deserts. Rivers fill hollows with
//! sediment, and those that are young or deep enough to survive hold a lake, a salt lake, or a dry
//! pan, depending on how much water flows in and evaporates. See `docs/ARCHITECTURE.md` (Regional Maps).

use std::sync::atomic::{AtomicU64, Ordering};

use rayon::prelude::*;

use crate::climate::MM_YR_M2_TO_M3PS;
use crate::erosion::DrainageNetwork;
use crate::grid::EARTH_RADIUS_M;
use crate::math::cell_u32;
use crate::noise::SphericalNoise;

use super::discharge::own_runoff;
use super::frame::MapGrid;
use super::snapshot::RegionSnapshot;
use super::terrain::{Surface, USUAL_RUNOFF_MM, sample_map};
use super::water::Cover;

/// Potential evaporation (`mm/yr`) below which land was fully under ice, and above which it never
/// was. It stands for the warmth of the year.
const ICE_PET_MM: (f64, f64) = (480.0, 720.0);
/// Depth of hollows that ice dug into level ground, where it dug most (`m`).
const ICE_DEPTH_M: f64 = 25.0;
/// The same relative to the relief around it. Ice in valleys is thicker and faster.
const ICE_DEPTH_PER_RELIEF: f64 = 0.35;
/// Width of the largest hollows (`km`).
const HOLLOW_KM: f64 = 26.0;
/// Noise from which ice dug, and further noise until it dug most.
const ICE_NOISE: (f64, f64) = (0.06, 0.3);
/// Runoff (`mm/yr`) from which plants and wet ground keep the wind from digging.
const WIND_RUNOFF_MM: f64 = 40.0;
/// Depth of hollows that wind dug into level ground, where it dug most (`m`).
const WIND_DEPTH_M: f64 = 18.0;
/// Noise from which wind dug, and further noise until it dug most. Pans are rarer than lakes in cold
/// land.
const WIND_NOISE: (f64, f64) = (0.18, 0.25);
/// Relief (`m`) from which ice kept to the valleys, and from which wind digs little.
const VALLEY_RELIEF_M: f64 = 30.0;
/// Spacing (`m`) at which relief and valleys are measured.
const RELIEF_CELL_M: f64 = 1_000.0;
/// Seed salt of the hollows.
const HOLLOW_SALT: u64 = 0x6963_6521;

/// Sediment that usual land loses (`m/Myr`).
const SEDIMENT_M_PER_MYR: f64 = 25.0;
/// Age of hollows that ice dug, and of others (`Myr`).
const HOLLOW_AGE_MYR: (f64, f64) = (0.012, 0.6);
/// Shallowest lake (`m`).
const SHALLOWEST_M: f64 = 1.5;
/// Fewest cells of a lake.
const FEWEST_CELLS: usize = 4;
/// Fewest cells of a pan. Smaller ones would only speckle the map.
const FEWEST_PAN_CELLS: usize = 12;
/// Share of a hollow that water has to cover on average for the lake to spill over in wet years, and
/// so to stay fresh.
const NEARLY_FULL: f64 = 0.5;
/// Share of a dry hollow that its pan covers.
const PAN_SHARE: f64 = 0.4;

const NO_HOLLOW: u32 = u32::MAX;

/// Ground that is lower than everything around it.
struct Hollow {
    cells: Vec<u32>,
    /// Level at which it spills over (`m`).
    level_m: f64,
    deepest_m: f64,
    /// Whether a main river of the world runs through it.
    on_main_river: bool,
    /// Water that arrives, runoff of the hollow included (`m³/s`).
    inflow_m3ps: f64,
}

/// What a hollow becomes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fate {
    /// Full of sediment.
    Plain,
    /// Lake that spills over.
    Lake,
    /// Lake without outlet over this many of the deepest cells.
    ClosedLake(usize),
    /// Dry floor of this many of the deepest cells.
    Pan(usize),
}

/// Climate of a hollow.
#[derive(Debug, Clone, Copy)]
struct HollowClimate {
    /// Share of the land around that was under ice.
    ice: f64,
    /// Water that a cell under water loses, its rain subtracted (`m³/s`).
    loss_m3ps: f64,
    cell_m2: f64,
}

/// Digs hollows and fills them with water or marks them as pans. Hollows that silted up keep their
/// height; `plains::level_out` takes care of them.
pub(super) fn add_lakes(world: &RegionSnapshot, variation: u64, surface: &mut Surface) {
    dig(world, variation, surface);
    let mut own_m3ps = own_runoff(world, surface);
    for inflow in &surface.waters.inflows {
        own_m3ps[inflow.cell as usize] += inflow.discharge_m3ps;
    }
    let (heights, network) = surface.drainage();
    let (mut hollows, hollow_of) = find_hollows(surface, &network, &heights);
    let fates = decide(
        world,
        surface,
        &network,
        &own_m3ps,
        &mut hollows,
        &hollow_of,
    );
    for (hollow, fate) in hollows.iter().zip(fates) {
        surface.settle(hollow, fate);
    }
}

/// Lowers the ground where ice or wind dug into it.
fn dig(world: &RegionSnapshot, variation: u64, surface: &mut Surface) {
    let noise = SphericalNoise::new(variation.wrapping_add(HOLLOW_SALT));
    let hollow_rad = 1.0e3 * HOLLOW_KM / EARTH_RADIUS_M;
    let form = LandForm::new(surface);
    let grid = surface.grid;
    let (cover, sites) = (&surface.waters.cover, &surface.sites);
    surface
        .height_m
        .par_iter_mut()
        .enumerate()
        .for_each(|(i, e)| {
            let (ice, wind) = (world.ice(&sites[i]), world.wind(&sites[i]));
            if cover[i] != Cover::Land || ice.max(wind) <= 0.0 {
                return;
            }
            let p = world.point(&grid, i).map(|c| c / hollow_rad);
            let rough = noise.fbm_sphere(p, 1.0, 6, 2.1, 0.55);
            let strength = |(start, range): (f64, f64)| ((rough - start) / range).clamp(0.0, 1.0);
            let (ice, wind) = (ice * strength(ICE_NOISE), wind * strength(WIND_NOISE));
            if ice.max(wind) <= 0.0 {
                return;
            }
            let (relief_m, valley) = form.at(&grid, i);
            let ice_m = ice * (ICE_DEPTH_M + ICE_DEPTH_PER_RELIEF * relief_m);
            let wind_m = wind * WIND_DEPTH_M * VALLEY_RELIEF_M / (VALLEY_RELIEF_M + relief_m);
            // The floor stays above the sea, which would flood it.
            let floor_m = LOWEST_FLOOR_M.min(*e);
            *e = (*e - valley * ice_m.max(wind_m)).max(floor_m);
        });
}

/// Lowest floor of a lake (`m`).
const LOWEST_FLOOR_M: f64 = 0.02;

/// Relief and valleys on a coarse grid.
struct LandForm {
    grid: MapGrid,
    relief_m: Vec<f64>,
    /// `1` on valley floors and level ground, `0` on ridges and beside main rivers, which would leave
    /// their beds.
    valley: Vec<f64>,
}

impl LandForm {
    /// Reach of the neighbourhood that sets relief, in coarse cells.
    const REACH: usize = 2;

    fn new(surface: &Surface) -> Self {
        let (fine, height_m) = (&surface.grid, &surface.height_m);
        let block = super::frame::cell_count(RELIEF_CELL_M / fine.cell_m);
        let (w, h) = (fine.w.div_ceil(block), fine.h.div_ceil(block));
        let grid = MapGrid {
            w,
            h,
            cell_m: fine.cell_m * block as f64,
            west_m: fine.west_m,
            north_m: fine.north_m,
        };
        let mean: Vec<f64> = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (x0, y0) = (i % w * block, i / w * block);
                let (mut sum, mut count) = (0.0, 0.0);
                for y in y0..(y0 + block).min(fine.h) {
                    for x in x0..(x0 + block).min(fine.w) {
                        sum += height_m[y * fine.w + x].max(0.0);
                        count += 1.0;
                    }
                }
                sum / count
            })
            .collect();
        let mut beside_river = vec![false; w * h];
        for i in (0..height_m.len()).filter(|&i| surface.waters.is_fixed(i)) {
            let (x, y) = (i % fine.w / block, i / fine.w / block);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                beside_river[ny * w + x.saturating_sub(1)..=ny * w + (x + 1).min(w - 1)].fill(true);
            }
        }
        let (relief_m, valley) = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
                for ny in y.saturating_sub(Self::REACH)..=(y + Self::REACH).min(h - 1) {
                    for nx in x.saturating_sub(Self::REACH)..=(x + Self::REACH).min(w - 1) {
                        let e = mean[ny * w + nx];
                        low = low.min(e);
                        high = high.max(e);
                    }
                }
                let relief_m = high - low;
                let position = (mean[i] - low) / (relief_m + VALLEY_RELIEF_M);
                let valley = if beside_river[i] {
                    0.0
                } else {
                    (1.0 - position).powi(3)
                };
                (relief_m, valley)
            })
            .unzip();
        Self {
            grid,
            relief_m,
            valley,
        }
    }

    /// Relief (`m`) and nearness to the valley floor at a fine cell.
    fn at(&self, fine: &MapGrid, i: usize) -> (f64, f64) {
        let (east_m, north_m) = fine.center_of(i);
        let place = self.grid.frac(east_m, north_m);
        let relief_m = sample_map(&self.grid, &self.relief_m, place).max(0.0);
        let valley = sample_map(&self.grid, &self.valley, place).clamp(0.0, 1.0);
        (relief_m, valley)
    }
}

/// Finds the hollows on land and tells for every cell which one it is in.
fn find_hollows(
    surface: &Surface,
    network: &DrainageNetwork,
    heights: &[f32],
) -> (Vec<Hollow>, Vec<u32>) {
    let filled = &network.filled_elev;
    let waters = &surface.waters;
    let is_low = |i: usize| filled[i] > heights[i] && waters.cover[i] == Cover::Land;
    let mut hollow_of = vec![NO_HOLLOW; heights.len()];
    let mut hollows = Vec::new();
    for start in 0..heights.len() {
        if hollow_of[start] != NO_HOLLOW || !is_low(start) {
            continue;
        }
        let number = cell_u32(hollows.len());
        let level = filled[start];
        hollow_of[start] = number;
        let mut hollow = Hollow {
            cells: vec![cell_u32(start)],
            level_m: f64::from(level),
            deepest_m: 0.0,
            on_main_river: false,
            inflow_m3ps: 0.0,
        };
        let mut next = 0;
        while let Some(&cell) = hollow.cells.get(next) {
            next += 1;
            let cell = cell as usize;
            hollow.deepest_m = hollow.deepest_m.max(f64::from(level - heights[cell]));
            hollow.on_main_river |= waters.is_fixed(cell);
            surface.geom.for_each_neighbor(cell, |n, _| {
                let same = hollow_of[n] == NO_HOLLOW && filled[n].to_bits() == level.to_bits();
                if same && is_low(n) {
                    hollow_of[n] = number;
                    hollow.cells.push(cell_u32(n));
                }
            });
        }
        hollows.push(hollow);
    }
    (hollows, hollow_of)
}

/// Follows the water downstream and decides about each hollow. Lakes without outlet keep their water
/// from the hollows below them, which may dry out in turn.
fn decide(
    world: &RegionSnapshot,
    surface: &Surface,
    network: &DrainageNetwork,
    own_m3ps: &[f64],
    hollows: &mut [Hollow],
    hollow_of: &[u32],
) -> Vec<Fate> {
    /// The first round lets all hollows spill over. Few change after the second.
    const ROUNDS: u32 = 3;
    let mut fates = vec![Fate::Plain; hollows.len()];
    let mut water_m3ps = vec![0.0_f64; own_m3ps.len()];
    for _ in 0..ROUNDS {
        water_m3ps.copy_from_slice(own_m3ps);
        let water_bits =
            AtomicU64::from_mut_slice(bytemuck::cast_slice_mut::<f64, u64>(&mut water_m3ps));
        let fates_ref = &fates;
        network.for_each_wave_upstream(|chunk| {
            for &cell_u32 in chunk {
                let u = cell_u32 as usize;
                let u_hollow = hollow_of[u];
                let mut sum = f64::from_bits(water_bits[u].load(Ordering::Relaxed));
                network.for_each_donor(u, |d| {
                    let d_hollow = hollow_of[d];
                    let blocked = d_hollow != NO_HOLLOW
                        && d_hollow != u_hollow
                        && matches!(
                            fates_ref[d_hollow as usize],
                            Fate::ClosedLake(_) | Fate::Pan(_)
                        );
                    if !blocked {
                        sum += f64::from_bits(water_bits[d].load(Ordering::Relaxed));
                    }
                });
                water_bits[u].store(sum.to_bits(), Ordering::Relaxed);
            }
        });
        hollows
            .par_iter_mut()
            .enumerate()
            .for_each(|(h_idx, hollow)| {
                let number = cell_u32(h_idx);
                let mut inflow = 0.0_f64;
                for &cell_u32 in &hollow.cells {
                    let cell = cell_u32 as usize;
                    if let Some(next) = network.downstream(cell)
                        && hollow_of[next] != number
                    {
                        inflow += water_m3ps[cell];
                    }
                }
                hollow.inflow_m3ps = inflow;
            });
        fates = hollows
            .par_iter()
            .map(|hollow| hollow.fate(world.hollow_climate(surface, hollow.cells[0] as usize)))
            .collect();
    }
    fates
}

impl Hollow {
    /// Weighs sediment against depth, and inflow against evaporation.
    fn fate(&self, climate: HollowClimate) -> Fate {
        let count = self.cells.len();
        let area_m2 = count as f64 * climate.cell_m2;
        let usual_m3ps_per_m2 = USUAL_RUNOFF_MM * MM_YR_M2_TO_M3PS;
        // Sediment comes with the water, so that the inflow stands for the land upstream.
        let layers = self.inflow_m3ps / usual_m3ps_per_m2 / area_m2;
        let (young, old) = HOLLOW_AGE_MYR;
        let age_myr = old * (young / old).powf(climate.ice);
        let left_m = self.deepest_m - SEDIMENT_M_PER_MYR * age_myr * layers;
        if count < FEWEST_CELLS || left_m < SHALLOWEST_M {
            return Fate::Plain;
        }
        let loss_m3ps = climate.loss_m3ps * count as f64;
        if self.on_main_river || self.inflow_m3ps >= NEARLY_FULL * loss_m3ps {
            return Fate::Lake;
        }
        let covered = super::frame::cell_count(self.inflow_m3ps / climate.loss_m3ps);
        let floor = super::frame::cell_count(PAN_SHARE * count as f64);
        if covered >= FEWEST_CELLS {
            Fate::ClosedLake(covered.min(count))
        } else if floor >= FEWEST_PAN_CELLS {
            Fate::Pan(floor)
        } else {
            Fate::Plain
        }
    }
}

impl RegionSnapshot {
    /// Share of the land at a site that was under ice.
    fn ice(&self, site: &super::terrain::Site) -> f64 {
        let (full, none) = ICE_PET_MM;
        let cold = ((none - self.pet_mm(site)) / (none - full)).clamp(0.0, 1.0);
        // Ice needs snow.
        cold * (self.runoff_mm(site) / USUAL_RUNOFF_MM)
            .clamp(0.0, 1.0)
            .sqrt()
    }

    /// How freely wind digs at a site, from 0 to 1.
    fn wind(&self, site: &super::terrain::Site) -> f64 {
        (1.0 - self.runoff_mm(site) / WIND_RUNOFF_MM).clamp(0.0, 1.0)
    }

    fn hollow_climate(&self, surface: &Surface, cell: usize) -> HollowClimate {
        let site = &surface.sites[cell];
        let cell_m2 = surface.grid.cell_m.powi(2);
        HollowClimate {
            ice: self.ice(site),
            loss_m3ps: self.lake_loss_mm(site) * cell_m2 * MM_YR_M2_TO_M3PS,
            cell_m2,
        }
    }
}

impl Surface {
    /// Fills a hollow with water, or levels the floor of a dry one.
    fn settle(&mut self, hollow: &Hollow, fate: Fate) {
        let (cover, count) = match fate {
            Fate::Plain => {
                self.silted.extend(&hollow.cells);
                return;
            }
            Fate::Lake => {
                for &cell in &hollow.cells {
                    self.waters.cover[cell as usize] = Cover::Lake;
                    self.height_m[cell as usize] = hollow.level_m;
                }
                return;
            }
            Fate::ClosedLake(count) => (Cover::ClosedLake, count),
            Fate::Pan(count) => (Cover::Pan, count),
        };
        let deepest = self.lowest_ground(&hollow.cells, count);
        let height_m = &mut self.height_m;
        let sum_m: f64 = deepest.iter().map(|&c| height_m[c as usize]).sum();
        let level_m = sum_m / deepest.len().max(1) as f64;
        for &cell in &deepest {
            self.waters.cover[cell as usize] = cover;
            height_m[cell as usize] = level_m;
        }
        self.waters.sinks.extend(deepest);
    }

    /// The `count` cells of a hollow with the lowest ground around them. Single cells do not count,
    /// because the lowest are beds of streams.
    fn lowest_ground(&self, cells: &[u32], count: usize) -> Vec<u32> {
        /// Reach of the ground around a cell, in cells.
        const REACH: usize = 3;
        let (w, h) = (self.grid.w, self.grid.h);
        let mut around: Vec<(f64, u32)> = cells
            .par_iter()
            .map(|&cell| {
                let (x, y) = (cell as usize % w, cell as usize / w);
                let (left, right) = (x.saturating_sub(REACH), (x + REACH).min(w - 1));
                let (top, bottom) = (y.saturating_sub(REACH), (y + REACH).min(h - 1));
                let sum_m: f64 = (top..=bottom)
                    .flat_map(|y| &self.height_m[y * w + left..=y * w + right])
                    .sum();
                let area = (right - left + 1) * (bottom - top + 1);
                (sum_m / area as f64, cell)
            })
            .collect();
        around.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        around.truncate(count);
        around.into_iter().map(|(_, cell)| cell).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fate of a hollow of 100 cells of `200 m` that loses 500 mm a year and gets `inflow` times that.
    fn fate(deepest_m: f64, ice: f64, inflow: f64) -> Fate {
        let cell_m2 = 200.0 * 200.0;
        let loss_m3ps = 500.0 * MM_YR_M2_TO_M3PS * cell_m2;
        let hollow = Hollow {
            cells: (0..100).collect(),
            level_m: 50.0,
            deepest_m,
            on_main_river: false,
            inflow_m3ps: inflow * loss_m3ps * 100.0,
        };
        hollow.fate(HollowClimate {
            ice,
            loss_m3ps,
            cell_m2,
        })
    }

    #[test]
    fn water_decides_between_lake_salt_lake_and_pan() {
        assert_eq!(fate(200.0, 0.0, 2.0), Fate::Lake);
        assert_eq!(fate(200.0, 0.0, 0.2), Fate::ClosedLake(20));
        assert!(matches!(fate(200.0, 0.0, 0.0), Fate::Pan(_)));
    }

    #[test]
    fn sediment_fills_old_hollows_before_young_ones() {
        assert_eq!(fate(5.0, 0.0, 1.0), Fate::Plain);
        assert_eq!(fate(5.0, 1.0, 1.0), Fate::Lake);
        // Large rivers bring enough to fill young ones, too.
        assert_eq!(fate(5.0, 1.0, 50.0), Fate::Plain);
    }
}
