//! River erosion and deposition in physical time.

use rayon::prelude::*;

use crate::erosion::{
    DrainageNetwork, FlowWindow, NO_RECEIVER, SphericalD8Geometry, thermal_talus_pass,
};
use crate::grid::{Grid, to_f32};
use crate::noise::SphericalNoise;

use super::super::provinces::CrustSample;
use super::super::random::Fractal;
use super::super::sphere::Vec3;

/// Erodibility (`1/Myr`) of the hardest shield rock, for `E = K √A S`.
const HARD_ROCK_PER_MYR: f64 = 0.02;
/// Erodibility of loose sediment (`1/Myr`).
const SOFT_ROCK_PER_MYR: f64 = 0.8;
/// Extra erodibility of rock being broken up by active mountain building, per `km` of crust still
/// being added.
const FRACTURING_PER_KM: f64 = 0.25;
/// Spread of hardness between neighbouring rock bodies (natural logarithm of erodibility).
const ROCK_VARIETY: f64 = 2.2;
/// Steepest average slope the ground can hold across [`SLOPE_REF_M`] before landslides lower it.
/// Large mountainsides stand less steeply than small ones, so the limit falls as `1/√distance`.
const STEEPEST_SLOPE: f64 = 0.036;
const SLOPE_REF_M: f64 = 40_000.0;
/// Landslide rounds per erosion step.
const SLIDE_PASSES: u32 = 4;
/// How readily rivers drop their load (dimensionless `G` of Davy & Lague 2009).
const SETTLING: f64 = 1.0;

/// One step of river work.
#[derive(Debug, Clone, Copy)]
pub(super) struct ErosionStep {
    /// Level the rivers drain to (`m`).
    pub(super) sea_level_m: f64,
    pub(super) duration_myr: f64,
    /// Whether rivers also build floodplains and fill hollows.
    pub(super) deposit: bool,
}

/// River network of one grid with its rock properties.
pub(super) struct Rivers {
    geom: SphericalD8Geometry,
    flow: DrainageNetwork,
    /// Erodibility per cell (`1/Myr`).
    erodibility: Vec<f64>,
    /// Width over which slope runoff gathers (`m`).
    valley_width_m: f64,
    above_sea_m: Vec<f32>,
    rain: Vec<f32>,
    gathered_m2: Vec<f32>,
    /// Total height change of every cell so far (`m`).
    carved_m: Vec<f64>,
}

impl Rivers {
    /// Rivers whose valleys are at least `valley_width_m` apart, or one cell if that is wider.
    /// `position` gives the cell centers in the generated frame.
    pub(super) fn new(
        grid: &Grid<f32>,
        samples: &[CrustSample],
        valley_width_m: f64,
        seed: u64,
        position: impl Fn(usize) -> Vec3 + Sync,
    ) -> Self {
        let geom = SphericalD8Geometry::from_grid(grid);
        let n = geom.cell_count();
        let rock_bodies = Fractal {
            noise: SphericalNoise::new(seed.wrapping_add(0x726f_636b)),
            wavelength_rad: 0.08,
            gain: 0.85,
        };
        let min_wavelength_rad = 2.0 * std::f64::consts::PI / grid.height() as f64;
        let hardness = (HARD_ROCK_PER_MYR / SOFT_ROCK_PER_MYR).ln();
        let erodibility: Vec<f64> = samples
            .par_iter()
            .enumerate()
            .map(|(i, s)| {
                let variety = rock_bodies.sample(position(i), 0, 8, min_wavelength_rad);
                let intact = SOFT_ROCK_PER_MYR * (hardness * s.rock_strength).exp();
                intact * (ROCK_VARIETY * variety).exp() * (1.0 + FRACTURING_PER_KM * s.growing_km)
            })
            .collect();
        Self {
            flow: DrainageNetwork::new(n),
            erodibility: geom.merge(&erodibility),
            carved_m: vec![0.0; n],
            geom,
            valley_width_m,
            above_sea_m: vec![0.0; n],
            rain: vec![1.0; n],
            gathered_m2: vec![0.0; n],
        }
    }

    /// Erodes `elevation_m` and returns the net rock removed per raster cell (`m`, negative where
    /// sediment settled).
    pub(super) fn erode(&mut self, elevation_m: &mut [f64], step: &ErosionStep) -> Vec<f64> {
        let before_m = self.geom.merge(elevation_m);
        let mut cells_m = before_m.clone();
        let lost_m = self.erode_cells(&mut cells_m, step);
        for ((change, before), carved) in cells_m.iter_mut().zip(&before_m).zip(&mut self.carved_m)
        {
            *change -= before;
            *carved += *change;
        }
        let geom = &self.geom;
        elevation_m
            .par_iter_mut()
            .enumerate()
            .for_each(|(i, e)| *e += cells_m[geom.cell_at(i).0]);
        (0..elevation_m.len())
            .into_par_iter()
            .map(|i| lost_m[geom.cell_at(i).0])
            .collect()
    }

    /// Smooths the steps that merged polar cells leave along parallels. Call once, after the last
    /// round of erosion.
    pub(super) fn blend_merged_cells(&self, elevation_m: &mut [f64]) {
        elevation_m.par_iter_mut().enumerate().for_each(|(i, e)| {
            let (cell, merged) = self.geom.cell_at(i);
            if merged > 1 {
                *e += self.geom.interpolate(&self.carved_m, i) - self.carved_m[cell];
            }
        });
    }

    pub(super) const fn geom(&self) -> &SphericalD8Geometry {
        &self.geom
    }

    /// [`Self::erode`] on merged cells.
    pub(super) fn erode_cells(&mut self, elevation_m: &mut [f64], step: &ErosionStep) -> Vec<f64> {
        self.above_sea_m
            .par_iter_mut()
            .zip(&*elevation_m)
            .for_each(|(out, &e)| *out = to_f32(e - step.sea_level_m));
        let above_sea = &self.above_sea_m;
        self.flow.route(above_sea, &self.geom, &self.rain, true);
        FlowWindow::new(&self.geom, self.valley_width_m, |i| above_sea[i] >= 0.0).gather(
            &self.geom,
            &self.flow.drainage_m2,
            &self.flow.receiver,
            &self.flow.receiver_dist_m,
            &mut self.gathered_m2,
        );
        let mut lost_m = self.incise(elevation_m, step);
        if step.deposit {
            self.settle(elevation_m, &mut lost_m);
        }
        self.slide(elevation_m, step.sea_level_m);
        lost_m
    }

    /// Landslides: moves rock downhill wherever the ground stands too steeply.
    fn slide(&mut self, elevation_m: &mut [f64], sea_level_m: f64) {
        let cell_m = self.geom.row_d8_dist[0][0];
        let slope = STEEPEST_SLOPE * (SLOPE_REF_M / cell_m).sqrt();
        let above_sea = &mut self.above_sea_m;
        above_sea
            .par_iter_mut()
            .zip(&*elevation_m)
            .for_each(|(out, &e)| *out = to_f32(e - sea_level_m));
        let before = above_sea.clone();
        for _ in 0..SLIDE_PASSES {
            thermal_talus_pass(
                above_sea,
                &self.geom,
                slope,
                1.0,
                true,
                &mut self.gathered_m2,
            );
        }
        elevation_m
            .par_iter_mut()
            .zip(&*above_sea)
            .zip(&before)
            .for_each(|((e, &after), &before)| *e += f64::from(after - before));
    }

    /// Implicit stream-power incision, downstream to upstream.
    fn incise(&self, elevation_m: &mut [f64], step: &ErosionStep) -> Vec<f64> {
        let mut lost_m = vec![0.0; elevation_m.len()];
        for &u in self.flow.order.iter().rev() {
            let u = u as usize;
            let receiver = self.flow.receiver[u] as usize;
            let bed = elevation_m[receiver].max(step.sea_level_m);
            let height = elevation_m[u];
            if height <= bed {
                continue;
            }
            let factor = self.erodibility[u]
                * step.duration_myr
                * f64::from(self.gathered_m2[u]).max(0.0).sqrt()
                / f64::from(self.flow.receiver_dist_m[u]).max(1.0);
            let lowered = factor.mul_add(bed, height) / (1.0 + factor);
            lost_m[u] = height - lowered;
            elevation_m[u] = lowered;
        }
        lost_m
    }

    /// Drops sediment on the way to the sea: first into hollows, then along the river in proportion
    /// to its load.
    fn settle(&self, elevation_m: &mut [f64], lost_m: &mut [f64]) {
        let mut load_m3 = vec![0.0_f64; elevation_m.len()];
        for &u in &self.flow.order {
            let u = u as usize;
            let area = self.geom.cell_area_m2(u);
            let load = load_m3[u] + lost_m[u] * area;
            let hollow_m = f64::from(self.flow.filled_elev[u] - self.above_sea_m[u]).max(0.0);
            let along_river_m = SETTLING * load / f64::from(self.flow.drainage_m2[u]).max(area);
            let settled_m = hollow_m.max(along_river_m).min(load / area);
            elevation_m[u] += settled_m;
            lost_m[u] -= settled_m;
            let receiver = self.flow.receiver[u];
            if receiver != NO_RECEIVER {
                load_m3[receiver as usize] += (load - settled_m * area).max(0.0);
            }
        }
    }
}
