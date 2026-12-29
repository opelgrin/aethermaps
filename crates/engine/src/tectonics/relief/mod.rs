//! Relief: mountains rise, spread under their own weight, and are carved by rivers.
//!
//! Every world is built at the finest size, and smaller sizes are averages of it, so all of them
//! show the same valleys and coasts. The long history runs on a grid of half that size, and
//! `refine` adds the detail that grid could not hold.
//!
//! Height follows from crust thickness. Each step thickens crust along active boundaries, lets
//! thick crust flow outwards, erodes the surface, and lets the crust rebound where rock was
//! removed. No height limit is imposed: mountains stop rising where flow and erosion carry rock
//! away as fast as plates supply it.

mod refine;
mod rock;
#[cfg(test)]
mod tests;

use rayon::prelude::*;

use crate::d8::d8_neighbor_indices;
use crate::erosion::{
    Coasts, ErosionStep, FLEXURE_M, RIVER_GRID_HEIGHT, SETTLING, Sphere, WAVE_CUT_M,
};
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::math::smoothstep;
use crate::noise::SphericalNoise;
use crate::world_build::{NoopWorldBuildObserver, WorldBuildStage};

use super::progress::Progress;
use super::provinces::CrustSample;
use super::random::{Fractal, salts};
use super::sphere::{km_to_rad, weighted_quantile_by_row};
use super::{GridCoords, LAND_M_PER_KM, TectonicWorld};
use refine::FineCrust;

/// Height of the history grid (`2048 x 1024`, cells of about 20 km). Rivers lie at least a few
/// cells apart, so coarser cells fill plains with ridges and valleys much wider than real ones.
const HISTORY_HEIGHT: usize = RIVER_GRID_HEIGHT;
/// Duration of the simulated uplift history (`Myr`).
const HISTORY_MYR: f64 = 30.0;
/// Time step of the history (`Myr`).
const STEP_MYR: f64 = 0.5;
/// Sea level of the ice age that ends the history, relative to the level before it (`m`). Flooding
/// afterwards drowns the lower valleys.
const LOWSTAND_M: f64 = -110.0;
/// Time rivers spend cutting down to the ice-age shore (`Myr`): long enough for the lower reaches of
/// large rivers only.
const LOWSTAND_MYR: f64 = 0.5;
/// Uneven ground inherited from before the history (`m`). It gives the first rivers natural courses
/// instead of straight runs down smooth slopes.
const INHERITED_ROUGHNESS_M: f64 = 260.0;
/// Width of the largest bumps in that ground (`km`).
const INHERITED_WAVELENGTH_KM: f64 = 625.0;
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
/// Share of eroded thickness that rises back: `2800 / 3300`.
const REBOUND: f64 = 0.8485;

/// Share of the detail stage's run time spent on sampling the crust. Only progress reports use this.
const SAMPLING_SHARE: f64 = 0.5;

/// Terrain while it is being shaped.
struct Surface {
    elevation_m: Vec<f64>,
    /// Crust thickness averaged over valleys and ridges (`km`).
    crust_km: Vec<f64>,
    /// Level that covers the requested share of the surface (`m`). Rivers drain to it, so plains
    /// grade to the shores of the finished map.
    sea_level_m: f64,
}

/// What the uplift history leaves for the finer grid.
struct History {
    /// Height of the crust before mountains and erosion (`m`).
    base: Grid<f32>,
    /// Height after the history (`m`).
    terrain: Grid<f32>,
    /// Final sea level on the scale of both (`m`).
    sea_level_m: f64,
}

impl TectonicWorld {
    /// Heights of the edit grids, smallest first; each is twice as wide.
    const EDIT_HEIGHTS: [usize; 3] = [HISTORY_HEIGHT / 2, HISTORY_HEIGHT, 2 * HISTORY_HEIGHT];

    /// Builds finished terrain (`m` relative to sea level) at every edit size, smallest first:
    /// `1024 x 512`, `2048 x 1024`, and `4096 x 2048`.
    pub fn build_relief(&self) -> Result<Vec<Grid<f32>>, EngineError> {
        let mut observer = NoopWorldBuildObserver;
        let finest = self.build_finest(HISTORY_HEIGHT, &mut Progress::new(&mut observer))?;
        let [small, medium, _] = Self::EDIT_HEIGHTS;
        Ok(vec![
            self.averaged(&finest, small)?,
            self.averaged(&finest, medium)?,
            finest,
        ])
    }

    /// Rejects grids that [`Self::build_terrain`] cannot make.
    pub(super) fn check_edit_size(width: usize, height: usize) -> Result<(), EngineError> {
        if Self::EDIT_HEIGHTS.contains(&height) && width == 2 * height {
            return Ok(());
        }
        Err(EngineError::InvalidDimensions { width, height })
    }

    /// Builds finished terrain on the edit grid with `height` rows.
    pub(super) fn build_terrain(
        &self,
        height: usize,
        progress: &mut Progress<'_>,
    ) -> Result<Grid<f32>, EngineError> {
        let finest = self.build_finest(HISTORY_HEIGHT, progress)?;
        if height == finest.height() {
            return Ok(finest);
        }
        self.averaged(&finest, height)
    }

    /// Averages finished terrain over the cells of a coarser grid with `h` rows.
    fn averaged(&self, finest: &Grid<f32>, h: usize) -> Result<Grid<f32>, EngineError> {
        Ok(self.flood(finest.downsample_elevation_for_sim(2 * h, h, 0.0)?))
    }

    /// Runs the history on `2h x h` cells and adds the detail of a grid twice as fine.
    fn build_finest(
        &self,
        h: usize,
        progress: &mut Progress<'_>,
    ) -> Result<Grid<f32>, EngineError> {
        progress.begin(WorldBuildStage::Mountains, "")?;
        let History {
            base,
            terrain,
            sea_level_m,
        } = self.finished_history(h, progress)?;

        let mut finished = |share| {
            progress.detail_done(share);
            progress.begin(WorldBuildStage::Valleys, "")
        };
        finished(0.0)?;
        let (w, h) = (4 * h, 2 * h);
        let samples = self.sample_grid(w, h);
        finished(SAMPLING_SHARE)?;
        let fine_base = self.elevation_grid(&samples, w, h)?;
        let target = self.bend_courses(&terrain, &base, &fine_base)?;
        let crust = FineCrust {
            base: &fine_base,
            samples: &samples,
        };
        let mut fine = self.refine(&terrain, target, &crust, sea_level_m, |share| {
            finished((1.0 - SAMPLING_SHARE) * share)
        })?;
        silt_up_hollows(&mut fine, to_f32(sea_level_m));
        Ok(self.flood(fine))
    }

    /// Runs the history on `2h x h` cells and floods what it left.
    fn finished_history(
        &self,
        h: usize,
        progress: &mut Progress<'_>,
    ) -> Result<History, EngineError> {
        let w = 2 * h;
        let samples = self.sample_grid(w, h);
        let base = self.elevation_grid(&samples, w, h)?;
        let carved = self.run_history(&samples, &base, progress)?.elevation_m;
        let sea_level_m = self.flooded_sea_level(&carved, &base);
        let mut terrain = Grid::from_vec(w, h, carved.into_iter().map(to_f32).collect())?;
        silt_up_hollows(&mut terrain, to_f32(sea_level_m));
        Ok(History {
            base,
            terrain,
            sea_level_m,
        })
    }

    /// Measures heights from the sea level that covers the requested share of `terrain`.
    fn flood(&self, mut terrain: Grid<f32>) -> Grid<f32> {
        /// Silting shrinks the sea slightly, which raises its level; this settles at once.
        const ROUNDS: u32 = 2;
        for _ in 0..ROUNDS {
            let sea_level_m = to_f32(self.flooded_sea_level(terrain.as_slice(), &terrain));
            terrain
                .as_mut_slice()
                .par_iter_mut()
                .for_each(|e| *e -= sea_level_m);
            silt_up_hollows(&mut terrain, 0.0);
        }
        terrain
    }

    /// Simulates uplift, crustal flow, erosion, and rebound.
    fn run_history(
        &self,
        samples: &[CrustSample],
        base: &Grid<f32>,
        progress: &mut Progress<'_>,
    ) -> Result<Surface, EngineError> {
        let mut sphere = Sphere::new(base);
        let mut rivers = self.rivers(base, samples, 0.0, SETTLING);
        let coasts = Coasts::new(rivers.geom(), WAVE_CUT_M, None);
        let inherited = Fractal {
            noise: SphericalNoise::new(
                self.layout
                    .params
                    .detail_seed
                    .wrapping_add(salts::INHERITED_ROUGHNESS),
            ),
            wavelength_rad: km_to_rad(INHERITED_WAVELENGTH_KM),
            gain: 0.7,
        };
        let (w, h) = (base.width(), base.height());
        let coords = GridCoords::new(w, h);
        let mut surface = Surface {
            elevation_m: base
                .as_slice()
                .par_chunks_exact(w)
                .zip(samples.par_chunks_exact(w))
                .enumerate()
                .flat_map_iter(|(y, (elev_row, sample_row))| {
                    let coords = &coords;
                    let inherited = &inherited;
                    let dlat = base.dlat_rad();
                    elev_row
                        .iter()
                        .zip(sample_row)
                        .enumerate()
                        .map(move |(x, (&e, s))| {
                            let ground = f64::from(e) - LAND_M_PER_KM * s.growing_km;
                            let p = self.globe.apply_inverse(coords.unit_vec(x, y));
                            let uneven = INHERITED_ROUGHNESS_M * inherited.sample(p, 0, 4, dlat);
                            // Shores keep the outline of the layout.
                            ground + uneven * smoothstep(0.0, 400.0, ground)
                        })
                })
                .collect(),
            crust_km: samples
                .iter()
                .map(|s| s.thickness_km - s.growing_km)
                .collect(),
            sea_level_m: 0.0,
        };
        let mut time_myr = 0.0;
        let mut carved_m = vec![0.0; rivers.geom().cell_count()];
        let mut crust_buf = vec![0.0; samples.len()];
        let mut spread_buf = vec![0.0; samples.len()];
        while time_myr < HISTORY_MYR {
            progress.begin(
                WorldBuildStage::Mountains,
                format!("{time_myr:.0} of {HISTORY_MYR:.0} million years"),
            )?;
            self.thicken(
                &mut surface,
                samples,
                &mut sphere,
                &mut crust_buf,
                &mut spread_buf,
            );
            surface.sea_level_m = self.flooded_sea_level(&surface.elevation_m, base);
            let step = ErosionStep {
                sea_level_m: if time_myr < HISTORY_MYR - LOWSTAND_MYR {
                    surface.sea_level_m
                } else {
                    surface.sea_level_m + LOWSTAND_M
                },
                duration_myr: STEP_MYR,
            };
            let mut lost_m = erode_surface(
                &mut rivers,
                &coasts,
                &step,
                &mut surface.elevation_m,
                &mut carved_m,
            );
            rebound(&mut surface, &mut lost_m, &mut sphere);
            time_myr += STEP_MYR;
            progress.history_done(STEP_MYR / HISTORY_MYR);
        }
        let geom = rivers.geom();
        surface
            .elevation_m
            .par_iter_mut()
            .enumerate()
            .for_each(|(i, e)| {
                let (cell, merged) = geom.cell_at(i);
                if merged > 1 {
                    *e += geom.interpolate(&carved_m, i) - carved_m[cell];
                }
            });
        Ok(surface)
    }

    /// Adds crust along active boundaries and lets high ground spread under its own weight.
    fn thicken(
        &self,
        surface: &mut Surface,
        samples: &[CrustSample],
        sphere: &mut Sphere,
        crust: &mut [f64],
        spread: &mut [f64],
    ) {
        let supply = SUPPLY_FACTOR * STEP_MYR / HISTORY_MYR;
        crust
            .par_iter_mut()
            .zip(&surface.crust_km)
            .zip(samples)
            .for_each(|((dst, t), s)| *dst = t + supply * s.growing_km);
        spread.par_iter_mut().zip(&*crust).for_each(|(dst, &t)| {
            let height = self.base_elevation_m(t).max(0.0) / FLOW_REF_ELEVATION_M;
            *dst = FLOW_REF_M2_PER_YR * height.powi(FLOW_EXPONENT) * STEP_MYR * 1.0e6;
        });
        sphere.diffuse(crust, &|i| spread[i]);
        surface
            .elevation_m
            .par_iter_mut()
            .zip(&mut surface.crust_km)
            .zip(crust.par_iter())
            .for_each(|((elevation, old), &new)| {
                *elevation += LAND_M_PER_KM * (new - *old);
                *old = new;
            });
    }

    /// Height that leaves the requested share of the surface under water (`m`). Without land the sea
    /// stays where it was. `heights` holds one value per cell of `grid`.
    fn flooded_sea_level<T: Copy + Sync + Into<f64>>(
        &self,
        heights: &[T],
        grid: &Grid<f32>,
    ) -> f64 {
        if !self.layout.ocean_share_sets_sea_level() {
            return 0.0;
        }
        let row_area_m2: Vec<f64> = (0..grid.height()).map(|y| grid.cell_area_m2(y)).collect();
        weighted_quantile_by_row(
            heights,
            grid.width(),
            &row_area_m2,
            f64::from(self.layout.params.ocean_fraction),
        )
    }
}

/// Runs one merged-cell erosion step against raster `elevation_m`, accumulating total merged-cell
/// change in `carved_m` and returning net rock removed per raster cell (`m`).
fn erode_surface(
    rivers: &mut crate::erosion::Rivers,
    coasts: &Coasts,
    step: &ErosionStep,
    elevation_m: &mut [f64],
    carved_m: &mut [f64],
) -> Vec<f64> {
    let before_m = rivers.geom().merge(elevation_m);
    let mut cells_m = before_m.clone();
    let lost_m = rivers.erode_cells(&mut cells_m, coasts, step);
    for ((change, before), carved) in cells_m.iter_mut().zip(&before_m).zip(carved_m.iter_mut()) {
        *change -= before;
        *carved += *change;
    }
    let geom = rivers.geom();
    elevation_m
        .par_iter_mut()
        .enumerate()
        .for_each(|(i, e)| *e += cells_m[geom.cell_at(i).0]);
    (0..elevation_m.len())
        .into_par_iter()
        .map(|i| lost_m[geom.cell_at(i).0])
        .collect()
}

/// Raises the surface where erosion unloaded the crust. `lost_m` is net rock removed (`m`).
fn rebound(surface: &mut Surface, lost_m: &mut [f64], sphere: &mut Sphere) {
    sphere.diffuse(lost_m, &|_| FLEXURE_M * FLEXURE_M);
    surface
        .elevation_m
        .par_iter_mut()
        .zip(&mut surface.crust_km)
        .zip(lost_m)
        .for_each(|((elevation, crust), lost)| {
            *elevation += REBOUND * *lost;
            *crust -= *lost * 1.0e-3;
        });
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
