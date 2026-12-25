//! Sediment on its way to the sea: banks, river beds, and floodplains.

use super::super::config::NO_RECEIVER;
use super::{ErosionStep, Rivers};

/// How readily rivers drop their load (dimensionless `G` of Davy & Lague 2009).
pub(crate) const SETTLING: f64 = 1.0;
/// Bank height (`m`) that a river wears back as fast as it would lower its bed. Real rivers move
/// sideways far faster than they cut down, and this sets how wide their plains become.
const BANK_M: f64 = 50.0;
/// Banks of a river that runs in its own valley.
const USUAL_BANKS: f64 = 2.0;

impl Rivers {
    /// Carries sediment to the sea. On the way, rivers undercut their banks, fill hollows, raise
    /// their beds, and spread what is left over the low ground beside them.
    pub(super) fn settle(&self, elevation_m: &mut [f64], lost_m: &mut [f64], step: &ErosionStep) {
        let mut load_m3 = vec![0.0_f64; elevation_m.len()];
        for &u in &self.flow.order {
            let u = u as usize;
            let area = self.geom.cell_area_m2(u);
            let on_land = self.above_sea_m[u] >= 0.0;
            let mut load = load_m3[u] + lost_m[u] * area;
            if on_land {
                load += self.widen_valley(u, load, elevation_m, lost_m, step);
            }

            let hollow_m = f64::from(self.flow.filled_elev[u] - self.above_sea_m[u]).max(0.0);
            let along_river_m = self.settling_m(u, load, step);
            let mut settled_m = hollow_m.max(along_river_m).min(load / area);
            if on_land {
                // A river that rises above its lowest bank leaves its bed.
                let bank_m = self.lowest_bank_m(u, elevation_m) - elevation_m[u];
                settled_m = settled_m.min(bank_m.max(hollow_m));
            }
            elevation_m[u] += settled_m;
            lost_m[u] -= settled_m;
            load -= settled_m * area;
            if on_land {
                load -= self.flood_plain(u, load, along_river_m, elevation_m, lost_m);
            }

            let receiver = self.flow.receiver[u];
            if receiver != NO_RECEIVER {
                load_m3[receiver as usize] += load.max(0.0);
            }
        }
    }

    /// Thickness (`m`) that river `u` drops along its course out of `load` (`m³`).
    fn settling_m(&self, u: usize, load: f64, step: &ErosionStep) -> f64 {
        let area = self.geom.cell_area_m2(u);
        step.settling * load / f64::from(self.flow.drainage_m2[u]).max(area)
    }

    /// Lowest ground (`m`) beside river `u`, other than where it flows to.
    fn lowest_bank_m(&self, u: usize, elevation_m: &[f64]) -> f64 {
        let receiver = self.flow.receiver[u] as usize;
        let mut bank = f64::INFINITY;
        self.geom.for_each_neighbor(u, |n, _| {
            if n != receiver {
                bank = bank.min(elevation_m[n]);
            }
        });
        bank
    }

    /// River `u` undercuts the higher ground beside it. Returns the rock it takes up (`m³`).
    ///
    /// A river spends its energy on whatever rock it can reach. Settling sediment shields the bed
    /// and leaves energy for the banks, so mountain streams cut gorges and lowland rivers wander.
    pub(super) fn widen_valley(
        &self,
        u: usize,
        load: f64,
        elevation_m: &mut [f64],
        lost_m: &mut [f64],
        step: &ErosionStep,
    ) -> f64 {
        let bed = elevation_m[u].max(step.sea_level_m);
        let is_bank = |n: usize, height: f64| self.above_sea_m[n] >= 0.0 && height > bed;
        let mut banks = 0.0_f64;
        self.geom.for_each_neighbor(u, |n, _| {
            if is_bank(n, elevation_m[n]) {
                banks += 1.0;
            }
        });
        let settling = self.settling_m(u, load, step);
        let working = settling + lost_m[u].max(0.0);
        if banks == 0.0 || working <= 0.0 {
            return 0.0;
        }
        // Once for how much of the bed is shielded, once for how often the river reaches a bank.
        let shielded = (settling / working).clamp(0.0, 1.0).powi(2);
        let reach = f64::from(self.flow.drainage_m2[u]).max(0.0).sqrt()
            * BANK_M
            * step.duration_myr
            * shielded
            * USUAL_BANKS
            / banks.max(USUAL_BANKS);
        let mut taken_m3 = 0.0;
        self.geom.for_each_neighbor(u, |n, dist_m| {
            if is_bank(n, elevation_m[n]) {
                let cut = (self.erodibility[n] * reach / dist_m).min(elevation_m[n] - bed);
                elevation_m[n] -= cut;
                lost_m[n] += cut;
                taken_m3 += cut * self.geom.cell_area_m2(n);
            }
        });
        taken_m3
    }

    /// Floods of river `u` cover lower ground beside it with up to `layer_m` of its `load` (`m³`),
    /// at most up to the river. Returns the sediment left there (`m³`).
    pub(super) fn flood_plain(
        &self,
        u: usize,
        load: f64,
        layer_m: f64,
        elevation_m: &mut [f64],
        lost_m: &mut [f64],
    ) -> f64 {
        let level = elevation_m[u];
        let receiver = self.flow.receiver[u] as usize;
        let mut left_m3 = 0.0;
        self.geom.for_each_neighbor(u, |n, _| {
            if n == receiver || self.above_sea_m[n] < 0.0 || elevation_m[n] >= level {
                return;
            }
            let area = self.geom.cell_area_m2(n);
            let fill = (level - elevation_m[n])
                .min(layer_m)
                .min((load - left_m3) / area)
                .max(0.0);
            elevation_m[n] += fill;
            lost_m[n] -= fill;
            left_m3 += fill * area;
        });
        left_m3
    }
}
