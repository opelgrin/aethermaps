//! Rivers, landslides, and waves shape the land, in physical time.

mod coast;
mod sediment;
#[cfg(test)]
mod tests;

use rayon::prelude::*;

use crate::grid::to_f32;

use super::drainage::{DrainageNetwork, SphericalD8Geometry};
use super::flow_width::FlowWindow;
use super::thermal::thermal_talus_pass;
pub(crate) use coast::{Coasts, WAVE_CUT_M, Waves};
pub(crate) use sediment::SETTLING;

/// Erodibility (`1/Myr`) of the hardest shield rock, for `E = K √A S`.
pub(crate) const HARD_ROCK_PER_MYR: f64 = 0.02;
/// Erodibility of loose sediment (`1/Myr`).
pub(crate) const SOFT_ROCK_PER_MYR: f64 = 0.8;
/// Steepest average slope the ground can hold across [`SLOPE_REF_M`] before landslides lower it.
/// Large mountainsides stand less steeply than small ones, so the limit falls as `1/√distance`.
const STEEPEST_SLOPE: f64 = 0.036;
const SLOPE_REF_M: f64 = 40_000.0;
/// Landslide rounds per erosion step.
const SLIDE_PASSES: u32 = 4;
/// One step of river work.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ErosionStep {
    /// Level the rivers drain to (`m`).
    pub(crate) sea_level_m: f64,
    pub(crate) duration_myr: f64,
    /// How readily rivers drop their load, usually [`SETTLING`]. Rivers with a settling of zero carry
    /// all of it to the sea and build no floodplains.
    pub(crate) settling: f64,
    /// Strength of waves, usually [`WAVE_CUT_M`].
    pub(crate) wave_cut_m: f64,
}

/// River network of one grid with its rock properties.
pub(crate) struct Rivers {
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
    coasts: Coasts,
}

impl Rivers {
    /// Rivers whose valleys are at least `valley_width_m` apart, or one cell if that is wider, in
    /// rock of the given erodibility (`1/Myr`, per merged cell).
    pub(crate) fn new(
        geom: SphericalD8Geometry,
        erodibility: Vec<f64>,
        valley_width_m: f64,
    ) -> Self {
        let n = geom.cell_count();
        Self {
            flow: DrainageNetwork::new(n),
            erodibility,
            carved_m: vec![0.0; n],
            coasts: Coasts::new(&geom),
            geom,
            valley_width_m,
            above_sea_m: vec![0.0; n],
            rain: vec![1.0; n],
            gathered_m2: vec![0.0; n],
        }
    }

    /// Weights every merged cell by its rain, relative to usual rain.
    pub(crate) fn set_rain(&mut self, rain: Vec<f32>) {
        self.rain = rain;
    }

    /// Erodes `elevation_m` and returns the net rock removed per raster cell (`m`, negative where
    /// sediment settled).
    pub(crate) fn erode(&mut self, elevation_m: &mut [f64], step: &ErosionStep) -> Vec<f64> {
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
    pub(crate) fn blend_merged_cells(&self, elevation_m: &mut [f64]) {
        elevation_m.par_iter_mut().enumerate().for_each(|(i, e)| {
            let (cell, merged) = self.geom.cell_at(i);
            if merged > 1 {
                *e += self.geom.interpolate(&self.carved_m, i) - self.carved_m[cell];
            }
        });
    }

    pub(crate) const fn geom(&self) -> &SphericalD8Geometry {
        &self.geom
    }

    /// [`Self::erode`] on merged cells.
    pub(crate) fn erode_cells(&mut self, elevation_m: &mut [f64], step: &ErosionStep) -> Vec<f64> {
        let mut lost_m = self.carve(elevation_m, step);
        self.slide(elevation_m, step.sea_level_m);
        self.coasts.wear(
            &self.geom,
            &self.erodibility,
            elevation_m,
            &mut lost_m,
            step,
        );
        lost_m
    }

    /// Lets rivers cut their beds and spread sediment. Returns the net rock removed per merged cell
    /// (`m`, negative where sediment settled).
    pub(crate) fn carve(&mut self, elevation_m: &mut [f64], step: &ErosionStep) -> Vec<f64> {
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
        if step.settling > 0.0 {
            self.settle(elevation_m, &mut lost_m, step);
        }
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
}
