//! Rivers, landslides, and waves shape the land, in physical time.

mod coast;
mod sediment;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicU64, Ordering};

use rayon::prelude::*;

use crate::grid::to_f32;

use super::config::MAX_THERMAL_RATE;
use super::drainage::{D8Geometry, DrainageNetwork};
use super::flow_width::FlowWindow;
use super::thermal::{Talus, TalusScratch};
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
/// Minimum cell count before splitting Rayon parallel loops across worker threads.
const PAR_MIN_CELLS: usize = 16_384;

/// Time that rivers and waves work at one sea level.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ErosionStep {
    /// Level the rivers drain to (`m`).
    pub(crate) sea_level_m: f64,
    pub(crate) duration_myr: f64,
}

/// River network of one grid with its rock properties.
pub(crate) struct Rivers {
    geom: D8Geometry,
    flow: DrainageNetwork,
    flow_window: FlowWindow,
    /// Erodibility per cell (`1/Myr`).
    erodibility: Vec<f64>,
    /// How readily rivers drop their load, usually [`SETTLING`]. Rivers with a settling of zero carry
    /// all of it to the sea and build no floodplains.
    settling: f64,
    above_sea_m: Vec<f32>,
    rain: Vec<f32>,
    gathered_m2: Vec<f32>,
    /// Reusable sediment-load buffer for [`Self::settle`] (`m³`).
    load_m3: Vec<f64>,
    /// Reusable headwaters-first Kahn order scratch for [`Self::settle`] (only when `settling > 0`).
    settle_order: Vec<u32>,
    settle_rem: Vec<u8>,
    /// Reusable thermal-landslide scratch buffers.
    talus_scratch: TalusScratch,
}

impl Rivers {
    /// Rivers whose valleys are at least `valley_width_m` apart, or one cell if that is wider, in
    /// rock of the given erodibility (`1/Myr`, per merged cell). `settling` is usually [`SETTLING`].
    pub(crate) fn new(
        geom: D8Geometry,
        erodibility: Vec<f64>,
        valley_width_m: f64,
        settling: f64,
    ) -> Self {
        let n = geom.cell_count();
        let flow_window = FlowWindow::new(&geom, valley_width_m);
        Self {
            flow: DrainageNetwork::new(n),
            flow_window,
            erodibility,
            geom,
            settling,
            above_sea_m: vec![0.0; n],
            rain: vec![1.0; n],
            gathered_m2: vec![0.0; n],
            load_m3: if settling > 0.0 {
                vec![0.0; n]
            } else {
                Vec::new()
            },
            settle_order: Vec::new(),
            settle_rem: Vec::new(),
            talus_scratch: TalusScratch::default(),
        }
    }

    /// Weights every merged cell by its rain, relative to usual rain.
    pub(crate) fn set_rain(&mut self, rain: Vec<f32>) {
        self.rain = rain;
    }

    /// Sets cells on land where rivers end, such as lakes without an outlet.
    pub(crate) fn set_sinks(&mut self, sinks: Vec<u32>) {
        self.flow.sinks = sinks;
    }

    pub(crate) const fn geom(&self) -> &D8Geometry {
        &self.geom
    }

    pub(crate) fn into_geom(self) -> D8Geometry {
        self.geom
    }

    /// [`Self::erode_cells`] on merged cells.
    pub(crate) fn erode_cells(
        &mut self,
        elevation_m: &mut [f64],
        coasts: &Coasts,
        step: &ErosionStep,
    ) -> Vec<f64> {
        let mut lost_m = self.carve(elevation_m, step);
        self.slide(elevation_m, step.sea_level_m);
        coasts.wear(
            &self.geom,
            &self.erodibility,
            elevation_m,
            &mut lost_m,
            step,
            false,
        );
        lost_m
    }

    /// Lets rivers cut their beds and spread sediment. Returns the net rock removed per merged cell
    /// (`m`, negative where sediment settled).
    pub(crate) fn carve(&mut self, elevation_m: &mut [f64], step: &ErosionStep) -> Vec<f64> {
        self.prepare_carve(elevation_m, step);
        let mut lost_m = vec![0.0; elevation_m.len()];
        self.incise_into(elevation_m, step, Some(&mut lost_m));
        if self.settling > 0.0 {
            self.settle(elevation_m, &mut lost_m, step);
        }
        lost_m
    }

    /// Lets rivers cut their beds in place without allocating a `lost_m` return buffer when
    /// `settling == 0.0`.
    pub(crate) fn carve_in_place(&mut self, elevation_m: &mut [f64], step: &ErosionStep) {
        if self.settling > 0.0 {
            let _ = self.carve(elevation_m, step);
            return;
        }
        self.prepare_carve(elevation_m, step);
        self.incise_into(elevation_m, step, None);
    }

    fn prepare_carve(&mut self, elevation_m: &[f64], step: &ErosionStep) {
        self.above_sea_m
            .par_iter_mut()
            .zip(elevation_m)
            .with_min_len(PAR_MIN_CELLS)
            .for_each(|(out, &e)| *out = to_f32(e - step.sea_level_m));
        let above_sea = &self.above_sea_m;
        self.flow.route(above_sea, &self.geom, &self.rain);
        self.flow_window.gather_into(
            &self.geom,
            |i| above_sea[i] >= 0.0,
            &self.flow,
            &mut self.gathered_m2,
        );
    }

    /// Landslides: moves rock downhill wherever the ground stands too steeply.
    pub(crate) fn slide(&mut self, elevation_m: &mut [f64], sea_level_m: f64) {
        let landslides = Talus {
            slope: STEEPEST_SLOPE * (SLOPE_REF_M / self.geom.dy_m()).sqrt(),
            rate: MAX_THERMAL_RATE,
            passes: SLIDE_PASSES,
            protect_ocean: true,
        };
        landslides.relax_with(
            elevation_m,
            sea_level_m,
            &self.geom,
            &mut self.talus_scratch,
        );
    }

    /// Implicit stream-power incision, downstream to upstream in parallel over basin waves.
    fn incise_into(&self, elevation_m: &mut [f64], step: &ErosionStep, lost_m: Option<&mut [f64]>) {
        let elev_bits =
            AtomicU64::from_mut_slice(bytemuck::cast_slice_mut::<f64, u64>(elevation_m));
        let lost_bits: Option<&[AtomicU64]> = lost_m
            .map(|buf| &*AtomicU64::from_mut_slice(bytemuck::cast_slice_mut::<f64, u64>(buf)));
        self.flow.for_each_wave_downstream(|chunk| {
            for &u_u32 in chunk.iter().rev() {
                let u = u_u32 as usize;
                let receiver = self.flow.receiver[u] as usize;
                let bed = f64::from_bits(elev_bits[receiver].load(Ordering::Relaxed))
                    .max(step.sea_level_m);
                let height = f64::from_bits(elev_bits[u].load(Ordering::Relaxed));
                if height <= bed {
                    continue;
                }
                let factor = self.erodibility[u]
                    * step.duration_myr
                    * f64::from(self.gathered_m2[u]).max(0.0).sqrt()
                    / f64::from(self.flow.receiver_dist_m[u]).max(1.0);
                let lowered = factor.mul_add(bed, height) / (1.0 + factor);
                if let Some(lost_bits) = lost_bits {
                    lost_bits[u].store((height - lowered).to_bits(), Ordering::Relaxed);
                }
                elev_bits[u].store(lowered.to_bits(), Ordering::Relaxed);
            }
        });
    }
}
