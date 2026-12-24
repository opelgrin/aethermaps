//! Relief: mountains rise, spread under their own weight, and are carved by rivers.
//!
//! The long history runs once, on a fixed reference grid, so its outcome never depends on the
//! resolution a world is edited at. Finer grids start from it and add detail (`refine`).
//!
//! Height follows from crust thickness. Each step thickens crust along active boundaries, lets
//! thick crust flow outwards, erodes the surface, and lets the crust rebound where rock was
//! removed. No height limit is imposed: mountains stop rising where flow and erosion carry rock
//! away as fast as plates supply it.

mod diffusion;
mod refine;
mod rivers;
#[cfg(test)]
mod tests;

use rayon::prelude::*;

use crate::d8::d8_neighbor_indices;
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::math::smoothstep;
use crate::noise::SphericalNoise;
use crate::world_build::{NoopWorldBuildObserver, WorldBuildStage};

use super::progress::Progress;
use super::provinces::CrustSample;
use super::random::Fractal;
use super::sphere::weighted_quantile;
use super::{LAND_M_PER_KM, TectonicWorld, cell_center};
use diffusion::Sphere;
use refine::FineCrust;
use rivers::{ErosionStep, Rivers};

/// Height of the reference grid (`1024 x 512`, cells of about 40 km).
const REFERENCE_HEIGHT: usize = 512;
/// Largest number of doublings offered for editing (`4096 x 2048`).
const MAX_DOUBLINGS: u32 = 2;
/// Duration of the simulated uplift history (`Myr`).
const HISTORY_MYR: f64 = 30.0;
/// Time step of the history (`Myr`).
const STEP_MYR: f64 = 0.5;
/// Sea level of the ice age that ends the history, relative to today (`m`). Flooding afterwards
/// drowns the lower valleys.
const LOWSTAND_M: f64 = -110.0;
/// Time rivers spend cutting down to the ice-age shore (`Myr`): long enough for the lower reaches of
/// large rivers only.
const LOWSTAND_MYR: f64 = 0.5;
/// Uneven ground inherited from before the history (`m`). It gives the first rivers natural courses
/// instead of straight runs down smooth slopes.
const INHERITED_ROUGHNESS_M: f64 = 260.0;
/// Drowned hollows smaller than this silt up after flooding (`km²`).
const SMALLEST_SEA_KM2: f64 = 60_000.0;
/// Crust supplied by active boundaries over the history, relative to what stands today. The excess
/// replaces rock lost to erosion.
const SUPPLY_FACTOR: f64 = 3.0;
/// Elevation (`m`) at which crust flows with [`FLOW_REF_M2_PER_YR`]. Higher ground weighs more
/// than plates can push up: 5 km of extra height presses outwards with about `6e12 N/m`, close to
/// the largest known plate-driving forces.
const FLOW_REF_ELEVATION_M: f64 = 5_000.0;
/// Diffusivity of thick, hot lower crust at the reference elevation (`m²/yr`).
const FLOW_REF_M2_PER_YR: f64 = 3.0e4;
/// Stress exponent of crustal flow: flow is negligible under hills and rapid under high plateaus.
const FLOW_EXPONENT: i32 = 5;
/// Distance (`m`) over which the stiff outer crust spreads the rebound from erosion.
const FLEXURE_M: f64 = 90_000.0;
/// Share of eroded thickness that rises back: `2800 / 3300`.
const REBOUND: f64 = 0.8485;

/// Share of a doubling's run time spent on sampling the crust. Only progress reports use this.
const SAMPLING_SHARE: f64 = 0.25;

/// Largest sideways shift that bends the history grid's straight valley steps into natural courses,
/// in cells of that grid and before noise (which rarely passes `0.5`).
const BEND_CELLS: f64 = 1.1;

/// Finished terrain at one resolution.
#[derive(Debug, Clone, PartialEq)]
pub struct ReliefMaps {
    /// Elevation relative to sea level (`m`).
    pub elevation_m: Grid<f32>,
}

/// Terrain while it is being shaped, with heights relative to today's sea level.
struct Surface {
    elevation_m: Vec<f64>,
    /// Crust thickness averaged over valleys and ridges (`km`).
    crust_km: Vec<f64>,
}

impl TectonicWorld {
    /// Builds finished terrain at `1024 x 512` and `doublings` successive doublings of it.
    ///
    /// The history always runs on the same grid and each finer level refines the one before. The
    /// coarsest map is the average of the next finer one, so it shows the same valleys and coasts.
    pub fn build_relief(&self, doublings: u32) -> Result<Vec<ReliefMaps>, EngineError> {
        let mut observer = NoopWorldBuildObserver;
        let mut progress = Progress::new(&mut observer, doublings.max(1));
        self.build_relief_from(REFERENCE_HEIGHT, doublings, &mut progress)
    }

    /// Number of doublings that turn the reference grid into `width x height`.
    pub(super) fn doublings_for(width: usize, height: usize) -> Result<u32, EngineError> {
        (0..=MAX_DOUBLINGS)
            .find(|&d| height == REFERENCE_HEIGHT << d && width == 2 * height)
            .ok_or(EngineError::InvalidDimensions { width, height })
    }

    /// Finished terrain after `doublings` of the reference grid.
    pub(super) fn build_finest(
        &self,
        doublings: u32,
        progress: &mut Progress<'_>,
    ) -> Result<Grid<f32>, EngineError> {
        let mut levels = self.build_relief_from(REFERENCE_HEIGHT, doublings, progress)?;
        // One level per doubling and the reference grid, so there is always a last one.
        Ok(levels.swap_remove(doublings as usize).elevation_m)
    }

    /// [`Self::build_relief`] with a history grid of `2h x h` cells.
    fn build_relief_from(
        &self,
        h: usize,
        doublings: u32,
        progress: &mut Progress<'_>,
    ) -> Result<Vec<ReliefMaps>, EngineError> {
        progress.begin(WorldBuildStage::Mountains, "")?;
        let w = 2 * h;
        let samples = self.sample_grid(w, h);
        let mut base = self.elevation_grid(&samples, w, h)?;
        let carved = self.run_history(&samples, &base, progress)?;
        let mut raw = Grid::from_vec(w, h, carved.iter().map(|&e| to_f32(e)).collect())?;
        let sea_level_m = self.flooded_sea_level(&raw);
        silt_up_hollows(&mut raw, to_f32(sea_level_m));

        let mut levels = Vec::new();
        for level in 1..=doublings.max(1) {
            let (w, h) = (w << level, h << level);
            let mut finished = |share| {
                progress.doubling_done(level, share);
                progress.begin(WorldBuildStage::Valleys, format!("{w} × {h}"))
            };
            finished(0.0)?;
            let samples = self.sample_grid(w, h);
            finished(SAMPLING_SHARE)?;
            let fine_base = self.elevation_grid(&samples, w, h)?;
            // Only the history leaves straight valley steps. Bending again would move valleys that
            // the coarser level already shows.
            let bend_cells = if level == 1 { BEND_CELLS } else { 0.0 };
            let target = self.bend_courses(&raw, &base, &fine_base, bend_cells);
            let crust = FineCrust {
                base: &fine_base,
                samples: &samples,
            };
            raw = self.refine(&raw, target, &crust, sea_level_m, |share| {
                finished((1.0 - SAMPLING_SHARE) * share)
            })?;
            silt_up_hollows(&mut raw, to_f32(sea_level_m));
            base = fine_base;
            let map = self.flood(raw.clone());
            if levels.is_empty() {
                let averaged = map
                    .elevation_m
                    .downsample_elevation_for_sim(w / 2, h / 2, 0.0)?;
                levels.push(self.flood(averaged));
            }
            levels.push(map);
        }
        levels.truncate(doublings as usize + 1);
        Ok(levels)
    }

    /// Measures heights from the sea level that covers the requested share of `terrain`.
    fn flood(&self, mut terrain: Grid<f32>) -> ReliefMaps {
        /// Silting shrinks the sea slightly, which raises its level; this settles at once.
        const ROUNDS: u32 = 2;
        for _ in 0..ROUNDS {
            let sea_level_m = to_f32(self.flooded_sea_level(&terrain));
            terrain = terrain.map(|&e| e - sea_level_m);
            silt_up_hollows(&mut terrain, 0.0);
        }
        ReliefMaps {
            elevation_m: terrain,
        }
    }

    fn elevation_grid(
        &self,
        samples: &[CrustSample],
        w: usize,
        h: usize,
    ) -> Result<Grid<f32>, EngineError> {
        let elevation = samples.par_iter().map(|s| to_f32(self.elevation_m(s)));
        Grid::from_vec(w, h, elevation.collect())
    }

    /// Simulates uplift, crustal flow, erosion, and rebound; returns heights (`m`).
    fn run_history(
        &self,
        samples: &[CrustSample],
        base: &Grid<f32>,
        progress: &mut Progress<'_>,
    ) -> Result<Vec<f64>, EngineError> {
        let sphere = Sphere::new(base);
        let mut rivers = Rivers::new(base, samples, 0.0, self.layout.params.detail_seed, |i| {
            self.globe
                .apply_inverse(cell_center(i, base.width(), base.height()))
        });
        let cell_rad = std::f64::consts::PI / base.height() as f64;
        let inherited = Fractal {
            noise: SphericalNoise::new(self.layout.params.detail_seed.wrapping_add(0x696e_6865)),
            wavelength_rad: 16.0 * cell_rad,
            gain: 0.7,
        };
        let mut surface = Surface {
            elevation_m: base
                .as_slice()
                .iter()
                .zip(samples)
                .enumerate()
                .map(|(i, (&e, s))| {
                    let ground = f64::from(e) - LAND_M_PER_KM * s.growing_km;
                    let p = self
                        .globe
                        .apply_inverse(cell_center(i, base.width(), base.height()));
                    let uneven = INHERITED_ROUGHNESS_M * inherited.sample(p, 0, 4, cell_rad);
                    // Shores keep the outline of the layout.
                    ground + uneven * smoothstep(0.0, 400.0, ground)
                })
                .collect(),
            crust_km: samples
                .iter()
                .map(|s| s.thickness_km - s.growing_km)
                .collect(),
        };
        let mut time_myr = 0.0;
        while time_myr < HISTORY_MYR {
            progress.begin(
                WorldBuildStage::Mountains,
                format!("{time_myr:.0} of {HISTORY_MYR:.0} million years"),
            )?;
            self.thicken(&mut surface, samples, &sphere);
            let step = ErosionStep {
                sea_level_m: if time_myr < HISTORY_MYR - LOWSTAND_MYR {
                    0.0
                } else {
                    LOWSTAND_M
                },
                duration_myr: STEP_MYR,
                deposit: true,
            };
            let mut lost_m = rivers.erode(&mut surface.elevation_m, &step);
            rebound(&mut surface, &mut lost_m, &sphere);
            time_myr += STEP_MYR;
            progress.history_done(STEP_MYR / HISTORY_MYR);
        }
        rivers.blend_merged_cells(&mut surface.elevation_m);
        Ok(surface.elevation_m)
    }

    /// Adds crust along active boundaries and lets high ground spread under its own weight.
    fn thicken(&self, surface: &mut Surface, samples: &[CrustSample], sphere: &Sphere) {
        let supply = SUPPLY_FACTOR * STEP_MYR / HISTORY_MYR;
        let mut crust: Vec<f64> = surface
            .crust_km
            .iter()
            .zip(samples)
            .map(|(t, s)| t + supply * s.growing_km)
            .collect();
        let spread: Vec<f64> = crust
            .iter()
            .map(|&t| {
                let height = self.base_elevation_m(t).max(0.0) / FLOW_REF_ELEVATION_M;
                FLOW_REF_M2_PER_YR * height.powi(FLOW_EXPONENT) * STEP_MYR * 1.0e6
            })
            .collect();
        sphere.diffuse(&mut crust, &|i| spread[i]);
        for ((elevation, old), new) in surface
            .elevation_m
            .iter_mut()
            .zip(&mut surface.crust_km)
            .zip(crust)
        {
            *elevation += LAND_M_PER_KM * (new - *old);
            *old = new;
        }
    }

    /// Height that leaves the requested share of the finished surface under water (`m`).
    fn flooded_sea_level(&self, elevation: &Grid<f32>) -> f64 {
        let w = elevation.width();
        let samples = elevation
            .as_slice()
            .iter()
            .enumerate()
            .map(|(i, &e)| (f64::from(e), elevation.cell_area_m2(i / w)))
            .collect();
        weighted_quantile(samples, f64::from(self.layout.params.ocean_fraction))
    }
}

/// Raises the surface where erosion unloaded the crust. `lost_m` is net rock removed (`m`).
fn rebound(surface: &mut Surface, lost_m: &mut [f64], sphere: &Sphere) {
    sphere.diffuse(lost_m, &|_| FLEXURE_M * FLEXURE_M);
    for ((elevation, crust), lost) in surface
        .elevation_m
        .iter_mut()
        .zip(&mut surface.crust_km)
        .zip(lost_m)
    {
        *elevation += REBOUND * *lost;
        *crust -= *lost * 1.0e-3;
    }
}

/// Raises small bodies of water that are cut off from the sea to just above it: rivers fill such
/// hollows with mud soon after the sea rises.
fn silt_up_hollows(elevation: &mut Grid<f32>, sea_level_m: f32) {
    const MUDFLAT_M: f32 = 5.0;
    let (w, h) = (elevation.width(), elevation.height());
    let areas_km2: Vec<f64> = (0..h).map(|y| elevation.cell_area_m2(y) * 1.0e-6).collect();
    let cells = elevation.as_mut_slice();
    let mut seen = vec![false; cells.len()];
    let mut body = Vec::new();
    for start in 0..cells.len() {
        if seen[start] || cells[start] >= sea_level_m {
            continue;
        }
        body.clear();
        body.push(start);
        seen[start] = true;
        let (mut area_km2, mut next) = (0.0, 0);
        while let Some(&i) = body.get(next) {
            next += 1;
            area_km2 += areas_km2[i / w];
            for (_, n) in d8_neighbor_indices(i, w, h) {
                if !seen[n] && cells[n] < sea_level_m {
                    seen[n] = true;
                    body.push(n);
                }
            }
        }
        if area_km2 < SMALLEST_SEA_KM2 {
            for &i in &body {
                cells[i] = sea_level_m + MUDFLAT_M;
            }
        }
    }
}
