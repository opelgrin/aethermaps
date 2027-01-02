//! Sediment on its way to the sea: banks, river beds, and floodplains.

use crate::math::cell_u32;

use super::super::config::NO_RECEIVER;
use super::{ErosionStep, Rivers};

/// How readily rivers drop their load (dimensionless `G` of Davy & Lague 2009).
pub(crate) const SETTLING: f64 = 1.0;
/// Bank height (`m`) that a river wears back as fast as it would lower its bed. Real rivers move
/// sideways far faster than they cut down, and this sets how wide their plains become.
const BANK_M: f64 = 50.0;
/// Banks of a river that runs in its own valley.
const USUAL_BANKS: f64 = 2.0;
/// Upper bound on D8 neighbors of a merged cell (8 away from polar merge transitions, at most 10 at transitions).
const MAX_NEIGHBORS: usize = 16;

impl Rivers {
    /// Carries sediment to the sea. On the way, rivers undercut their banks, fill hollows, raise
    /// their beds, and spread what is left over the low ground beside them.
    pub(super) fn settle(
        &mut self,
        elevation_m: &mut [f64],
        lost_m: &mut [f64],
        step: &ErosionStep,
    ) {
        self.load_m3.resize(elevation_m.len(), 0.0);
        self.load_m3.fill(0.0);
        // Build a headwaters-first Kahn BFS order so neighboring valleys sharing a bank settle at
        // matching elevations rather than one entire basin draining to sea level before the next.
        self.build_settle_order();
        let mut neighbors = [(0_usize, 0.0_f64); MAX_NEIGHBORS];
        for i in 0..self.settle_order.len() {
            let u = self.settle_order[i] as usize;
            let area = self.geom.cell_area_m2(u);
            let inv_area = 1.0 / area;
            let settling_per_m3 = self.settling / f64::from(self.flow.drainage_m2[u]).max(area);
            let on_land = self.above_sea_m[u] >= 0.0;
            let mut load = self.load_m3[u] + lost_m[u] * area;
            let receiver = self.flow.receiver[u] as usize;

            if !on_land {
                let hollow_m = f64::from(self.flow.filled_elev[u] - self.above_sea_m[u]).max(0.0);
                let along_river_m = load * settling_per_m3;
                let settled_m = hollow_m.max(along_river_m).min(load * inv_area);
                elevation_m[u] += settled_m;
                lost_m[u] -= settled_m;
                load -= settled_m * area;
                self.load_m3[receiver] += load.max(0.0);
                continue;
            }

            // Collect `(neighbor, 1 / dist_m)` once when this cell interacts with its neighbors.
            let mut n_nbrs = 0_usize;
            let mut loaded_nbrs = false;
            let mut ensure_nbrs = |nbrs: &mut [(usize, f64); MAX_NEIGHBORS]| -> usize {
                if !loaded_nbrs {
                    self.geom.for_each_neighbor_inv(u, |n, inv_dist_m| {
                        if n_nbrs < MAX_NEIGHBORS {
                            nbrs[n_nbrs] = (n, inv_dist_m);
                            n_nbrs += 1;
                        }
                    });
                    loaded_nbrs = true;
                }
                n_nbrs
            };

            let initial_settling = load * settling_per_m3;
            if initial_settling > 0.0 {
                let count = ensure_nbrs(&mut neighbors);
                load += self.widen_valley_with_neighbors(
                    u,
                    initial_settling,
                    &neighbors[..count],
                    elevation_m,
                    lost_m,
                    step,
                );
            }

            let hollow_m = f64::from(self.flow.filled_elev[u] - self.above_sea_m[u]).max(0.0);
            let along_river_m = load * settling_per_m3;
            let mut settled_m = hollow_m.max(along_river_m).min(load * inv_area);
            if settled_m > hollow_m {
                // A river that rises above its lowest bank leaves its bed.
                let count = ensure_nbrs(&mut neighbors);
                let mut bank = f64::INFINITY;
                for &(n, _) in &neighbors[..count] {
                    if n != receiver {
                        bank = bank.min(elevation_m[n]);
                    }
                }
                let bank_m = bank - elevation_m[u];
                settled_m = settled_m.min(bank_m.max(hollow_m));
            }
            elevation_m[u] += settled_m;
            lost_m[u] -= settled_m;
            load -= settled_m * area;
            if load > 0.0 && along_river_m > 0.0 {
                let count = ensure_nbrs(&mut neighbors);
                load -= self.flood_plain_with_neighbors(
                    u,
                    receiver,
                    load,
                    along_river_m,
                    &neighbors[..count],
                    elevation_m,
                    lost_m,
                );
            }

            self.load_m3[receiver] += load.max(0.0);
        }
    }

    /// Builds a headwaters-first Kahn BFS order into `self.settle_order` from `self.flow`.
    fn build_settle_order(&mut self) {
        let n = self.flow.receiver.len();
        self.settle_rem.resize(n, 0);
        self.settle_order.clear();
        self.settle_order.reserve(self.flow.order.len());
        for (idx, &receiver) in self.flow.receiver.iter().enumerate() {
            if receiver == NO_RECEIVER {
                continue;
            }
            let count = self.flow.donor_count(idx);
            self.settle_rem[idx] = count;
            if count == 0 {
                self.settle_order.push(cell_u32(idx));
            }
        }
        let mut head = 0_usize;
        while head < self.settle_order.len() {
            let r = self.flow.receiver[self.settle_order[head] as usize];
            head += 1;
            let r_idx = r as usize;
            if self.flow.receiver[r_idx] == NO_RECEIVER {
                continue;
            }
            self.settle_rem[r_idx] = self.settle_rem[r_idx].saturating_sub(1);
            if self.settle_rem[r_idx] == 0 {
                self.settle_order.push(r);
            }
        }
    }

    /// River `u` undercuts the higher ground beside it. Returns the rock it takes up (`m³`).
    ///
    /// A river spends its energy on whatever rock it can reach. Settling sediment shields the bed
    /// and leaves energy for the banks, so mountain streams cut gorges and lowland rivers wander.
    #[cfg(test)]
    pub(super) fn widen_valley(
        &self,
        u: usize,
        load: f64,
        elevation_m: &mut [f64],
        lost_m: &mut [f64],
        step: &ErosionStep,
    ) -> f64 {
        let area = self.geom.cell_area_m2(u);
        let settling = self.settling * load / f64::from(self.flow.drainage_m2[u]).max(area);
        if settling <= 0.0 {
            return 0.0;
        }
        let mut neighbors = [(0_usize, 0.0_f64); MAX_NEIGHBORS];
        let mut count = 0;
        self.geom.for_each_neighbor_inv(u, |n, inv_dist_m| {
            if count < MAX_NEIGHBORS {
                neighbors[count] = (n, inv_dist_m);
                count += 1;
            }
        });
        self.widen_valley_with_neighbors(
            u,
            settling,
            &neighbors[..count],
            elevation_m,
            lost_m,
            step,
        )
    }

    fn widen_valley_with_neighbors(
        &self,
        u: usize,
        settling: f64,
        neighbors: &[(usize, f64)],
        elevation_m: &mut [f64],
        lost_m: &mut [f64],
        step: &ErosionStep,
    ) -> f64 {
        let working = settling + lost_m[u].max(0.0);
        if working <= 0.0 {
            return 0.0;
        }
        let bed = elevation_m[u].max(step.sea_level_m);
        let mut bank_cells = [(0_usize, 0.0_f64); MAX_NEIGHBORS];
        let mut n_banks = 0_usize;
        for &(n, inv_dist_m) in neighbors {
            if self.above_sea_m[n] >= 0.0 && elevation_m[n] > bed {
                bank_cells[n_banks] = (n, inv_dist_m);
                n_banks += 1;
            }
        }
        if n_banks == 0 {
            return 0.0;
        }
        let banks = n_banks as f64;
        // Once for how much of the bed is shielded, once for how often the river reaches a bank.
        let shielded = (settling / working).clamp(0.0, 1.0).powi(2);
        let reach = f64::from(self.flow.drainage_m2[u]).max(0.0).sqrt()
            * BANK_M
            * step.duration_myr
            * shielded
            * USUAL_BANKS
            / banks.max(USUAL_BANKS);
        let mut taken_m3 = 0.0;
        for &(n, inv_dist_m) in &bank_cells[..n_banks] {
            let height = elevation_m[n];
            let cut = (self.erodibility[n] * reach * inv_dist_m).min(height - bed);
            elevation_m[n] = height - cut;
            lost_m[n] += cut;
            taken_m3 += cut * self.geom.cell_area_m2(n);
        }
        taken_m3
    }

    /// Floods of river `u` cover lower ground beside it with up to `layer_m` of its `load` (`m³`),
    /// at most up to the river. Returns the sediment left there (`m³`).
    #[cfg(test)]
    pub(super) fn flood_plain(
        &self,
        u: usize,
        load: f64,
        layer_m: f64,
        elevation_m: &mut [f64],
        lost_m: &mut [f64],
    ) -> f64 {
        let mut neighbors = [(0_usize, 0.0_f64); MAX_NEIGHBORS];
        let mut count = 0;
        self.geom.for_each_neighbor_inv(u, |n, inv_dist_m| {
            if count < MAX_NEIGHBORS {
                neighbors[count] = (n, inv_dist_m);
                count += 1;
            }
        });
        let receiver = self.flow.receiver[u] as usize;
        self.flood_plain_with_neighbors(
            u,
            receiver,
            load,
            layer_m,
            &neighbors[..count],
            elevation_m,
            lost_m,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "hot per-cell sediment deposition kernel"
    )]
    fn flood_plain_with_neighbors(
        &self,
        u: usize,
        receiver: usize,
        load: f64,
        layer_m: f64,
        neighbors: &[(usize, f64)],
        elevation_m: &mut [f64],
        lost_m: &mut [f64],
    ) -> f64 {
        let level = elevation_m[u];
        let mut remaining = load;
        for &(n, _) in neighbors {
            if n == receiver || self.above_sea_m[n] < 0.0 || elevation_m[n] >= level {
                continue;
            }
            let area = self.geom.cell_area_m2(n);
            let want_m = (level - elevation_m[n]).min(layer_m);
            let want_m3 = want_m * area;
            if want_m3 >= remaining {
                let fill = remaining / area;
                elevation_m[n] += fill;
                lost_m[n] -= fill;
                return load;
            }
            elevation_m[n] += want_m;
            lost_m[n] -= want_m;
            remaining -= want_m3;
        }
        load - remaining
    }
}
