//! Deterministic spherical hydraulic & thermal terrain erosion.
//!
//! Provides two complementary planetary-scale erosion workflows:
//! 1. **Global erosion ([`erode_global`]):** Hybrid implicit stream-power fluvial incision
//!    (Braun & Willett 2013 *Fastscape* `O(N)` solver over Barnes 2014 Priority-Flood spherical
//!    D8 drainage), alluvial sediment deposition, optional Airy-style isostatic relief
//!    preservation, and symmetric mass-conserving spherical thermal talus creep. Optionally
//!    weights drainage by cached annual runoff/precipitation from a completed climate simulation.
//! 2. **Interactive brush erosion ([`erode_brush_patch`]):** Fast local spherical hydraulic
//!    droplet erosion and/or thermal talus creep operating on a `±180°`-wrapped local patch
//!    masked by brush falloff and land/ocean lock.
//!
//! All physics are parameterized in physical units (`m`, `km`, `deg`, `m/m`) using true spherical
//! cell areas and neighbor distances—never hardcoded grid dimensions.

use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::time::Instant;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::error::EngineError;
use crate::grid::{EARTH_RADIUS_M, Grid, lat_deg_for_row, lon_deg_for_col, to_f32};
use crate::hydrology::D8_OFFSETS;
use crate::params::BoundedParam;
use crate::sculpt::{BrushFalloff, BrushLock, MAX_SCULPT_ELEVATION_M, MIN_SCULPT_ELEVATION_M};

/// Earth radius in kilometers for brush distance math.
const EARTH_RADIUS_KM: f64 = EARTH_RADIUS_M * 1.0e-3;
/// Sentinel indicating no downstream D8 receiver (ocean cell or global sink).
const NO_RECEIVER: u32 = u32::MAX;
/// Physical reference drainage basin area (`50,000 km²` in `m²`) for resolution-independent
/// stream-power scaling (`(A / A_ref)^m`).
const STREAM_POWER_REF_AREA_M2: f64 = 5.0e10;
/// Stream-power area exponent `m` (standard Hack/fluvial geomorphology value `0.5`).
const STREAM_POWER_M: f64 = 0.5;
/// Base physical knickpoint retreat length scale (`m` per iteration at `A = A_ref`, `strength = 1`).
const BASE_ERODIBILITY_M: f64 = 12_500.0;
/// Maximum thermal creep transfer rate per iteration (`<= 0.45` ensures unconditional stability).
const MAX_THERMAL_RATE: f64 = 0.42;
/// Minimum rainfall erosion weight floor so arid mountain belts still form wadis/canyons.
const RAIN_WEIGHT_FLOOR: f64 = 0.18;
/// Upper cap on relative rainfall weight so extreme monsoons do not obliterate landmasses.
const RAIN_WEIGHT_CAP: f64 = 4.0;
/// Fallback reference annual runoff (`mm/yr`) if a rain grid has negligible wet land.
const DEFAULT_RAIN_REF_MM: f64 = 350.0;
/// Reference elevation scale (`m`) over which isostatic uplift tapers smoothly to zero at coasts.
const ISOSTATIC_COAST_TAPER_M: f32 = 450.0;
/// Maximum elevation deposit per cell per iteration (`m`) to keep alluvial fans smooth.
const MAX_DEPOSIT_PER_STEP_M: f32 = 180.0;
/// Minimum elevation (`m`) preserved on coastal land cells during terrestrial erosion so
/// base-level incision approaches sea level smoothly without creating flat `0.0 m` coastal slabs.
const MIN_COAST_LAND_M: f32 = 2.5;
/// Coastal elevation band (`m`) over which brush hydraulic incision tapers smoothly to zero.
const BRUSH_COAST_TAPER_M: f64 = 80.0;

/// Narrows a grid cell index (`usize`) to compact `u32` storage.
#[inline]
const fn cell_u32(idx: usize) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "edit grid cell indices fit in u32"
    )]
    let v = idx as u32;
    v
}

/// Sub-mode for the interactive `Erode` sculpting brush.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErosionBrushMode {
    /// Hydraulic droplets followed by a light thermal smoothing finish (default).
    #[default]
    Combined,
    /// Hydraulic water droplets carving localized gullies and alluvial fans.
    Hydraulic,
    /// Thermal talus-angle weathering softening steep cliffs into scree aprons.
    Thermal,
}

/// Named presets for global planetary erosion passes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErosionPreset {
    /// Light weathering: crispens procedural or sculpted ridges without major reshaping.
    Subtle,
    /// Balanced planetary geomorphology: clear dendritic valleys, faceted divides, natural fans.
    #[default]
    Mature,
    /// High-relief alpine incision: deeper canyons, sharper mountain spines, steeper talus.
    Alpine,
    /// Long-timescale weathering: broad river basins and heavily softened ancient ranges.
    Ancient,
}

impl ErosionPreset {
    /// Returns the canonical [`GlobalErosionConfig`] for this preset.
    #[must_use]
    pub const fn config(self) -> GlobalErosionConfig {
        match self {
            Self::Subtle => GlobalErosionConfig {
                iterations: 8,
                hydraulic_strength: 0.32,
                thermal_strength: 0.25,
                talus_angle_deg: 2.2,
                deposition_fraction: 0.30,
                uplift_preservation: 0.30,
                protect_ocean: true,
                use_simulated_rain: true,
                seed: 42,
            },
            Self::Mature => GlobalErosionConfig {
                iterations: 16,
                hydraulic_strength: 0.55,
                thermal_strength: 0.42,
                talus_angle_deg: 1.6,
                deposition_fraction: 0.35,
                uplift_preservation: 0.28,
                protect_ocean: true,
                use_simulated_rain: true,
                seed: 42,
            },
            Self::Alpine => GlobalErosionConfig {
                iterations: 22,
                hydraulic_strength: 0.78,
                thermal_strength: 0.26,
                talus_angle_deg: 2.8,
                deposition_fraction: 0.25,
                uplift_preservation: 0.45,
                protect_ocean: true,
                use_simulated_rain: true,
                seed: 42,
            },
            Self::Ancient => GlobalErosionConfig {
                iterations: 32,
                hydraulic_strength: 0.65,
                thermal_strength: 0.78,
                talus_angle_deg: 0.9,
                deposition_fraction: 0.45,
                uplift_preservation: 0.10,
                protect_ocean: true,
                use_simulated_rain: true,
                seed: 42,
            },
        }
    }
}

/// User-facing physical configuration for a global planetary erosion pass.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalErosionConfig {
    /// Number of coupled fluvial + thermal geomorphology steps (`1..=60`).
    pub iterations: u32,
    /// Fluvial stream-power incision strength (`0.0..=1.0`).
    pub hydraulic_strength: f32,
    /// Thermal talus-creep weathering strength (`0.0..=1.0`).
    pub thermal_strength: f32,
    /// Physical macro-scale talus repose angle (`deg`, `0.5..=20.0`).
    pub talus_angle_deg: f32,
    /// Fraction of incised fluvial sediment deposited onto low-slope plains & basins (`0.0..=1.0`).
    pub deposition_fraction: f32,
    /// Isostatic relief preservation factor (`0.0..=1.0`): lifts divides slightly as valleys carve.
    pub uplift_preservation: f32,
    /// When `true`, underwater ocean cells (`effective_elevation_m < 0`) remain strictly untouched.
    pub protect_ocean: bool,
    /// When `true` and a cached climate simulation exists, weight fluvial erosion by simulated runoff.
    pub use_simulated_rain: bool,
    /// Explicit deterministic seed for tie-breaking.
    pub seed: u64,
}

impl Default for GlobalErosionConfig {
    fn default() -> Self {
        ErosionPreset::Mature.config()
    }
}

impl GlobalErosionConfig {
    /// Minimum allowed iteration count.
    pub const MIN_ITERATIONS: u32 = 1;
    /// Maximum allowed iteration count.
    pub const MAX_ITERATIONS: u32 = 60;
    /// Minimum allowed talus repose angle (`deg`).
    pub const MIN_TALUS_ANGLE_DEG: f32 = 0.3;
    /// Maximum allowed talus repose angle (`deg`).
    pub const MAX_TALUS_ANGLE_DEG: f32 = 15.0;

    /// Continuous bounded parameters with their valid ranges (single source of truth for TS codegen).
    #[must_use]
    pub fn bounded_fields(&self) -> [BoundedParam; 6] {
        let Self {
            iterations,
            hydraulic_strength,
            thermal_strength,
            talus_angle_deg,
            deposition_fraction,
            uplift_preservation,
            protect_ocean: _,
            use_simulated_rain: _,
            seed: _,
        } = *self;
        let param = |name, value, min, max| BoundedParam {
            name,
            value,
            min,
            max,
        };
        [
            param(
                "iterations",
                iterations as f32,
                Self::MIN_ITERATIONS as f32,
                Self::MAX_ITERATIONS as f32,
            ),
            param("hydraulic_strength", hydraulic_strength, 0.0, 1.0),
            param("thermal_strength", thermal_strength, 0.0, 1.0),
            param(
                "talus_angle_deg",
                talus_angle_deg,
                Self::MIN_TALUS_ANGLE_DEG,
                Self::MAX_TALUS_ANGLE_DEG,
            ),
            param("deposition_fraction", deposition_fraction, 0.0, 1.0),
            param("uplift_preservation", uplift_preservation, 0.0, 1.0),
        ]
    }

    /// Validates all parameters against their physical bounds.
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.iterations < Self::MIN_ITERATIONS || self.iterations > Self::MAX_ITERATIONS {
            return Err(EngineError::InvalidParameter {
                name: "iterations",
                value: self.iterations as f32,
                min: Self::MIN_ITERATIONS as f32,
                max: Self::MAX_ITERATIONS as f32,
            });
        }
        self.bounded_fields()
            .into_iter()
            .try_for_each(BoundedParam::check)
    }
}

/// Progress update emitted during [`erode_global`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErosionProgress {
    /// Current completed or active iteration (`1..=total_iterations`).
    pub iteration: u32,
    /// Total iterations configured.
    pub total_iterations: u32,
    /// Normalized progress fraction (`0.0..=1.0`).
    pub fraction: f32,
    /// Human-readable status message.
    pub message: String,
}

/// Cooperative progress and cancellation callback for [`erode_global`].
pub trait ErosionObserver {
    /// Reports progress updates during global erosion.
    fn on_progress(&mut self, _progress: ErosionProgress) {}

    /// Returns `true` if the erosion pass was cancelled by a newer user action.
    fn is_cancelled(&self) -> bool {
        false
    }
}

/// No-op [`ErosionObserver`] for headless CLI and unit test calls.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopErosionObserver;

impl ErosionObserver for NoopErosionObserver {}

/// Summary diagnostics returned after a global erosion pass.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GlobalErosionSummary {
    /// Number of iterations executed.
    pub iterations: u32,
    /// Total wall-clock elapsed time (`ms`).
    pub elapsed_ms: f64,
    /// Mean absolute elevation change across land cells (`m`).
    pub mean_abs_delta_m: f64,
    /// Peak downward incision across the grid (`m`, `>= 0`).
    pub max_incision_m: f32,
    /// Peak upward alluvial/talus deposition across the grid (`m`, `>= 0`).
    pub max_deposition_m: f32,
    /// Whether cached climate runoff/precipitation weighting was applied.
    pub used_simulated_rain: bool,
}

/// Priority-Flood heap entry ordered by ascending filled elevation, then deterministic cell index.
#[derive(Debug, Clone, Copy)]
struct FloodEntry {
    elev_m: f32,
    idx: u32,
}

impl PartialEq for FloodEntry {
    fn eq(&self, other: &Self) -> bool {
        self.elev_m.to_bits() == other.elev_m.to_bits() && self.idx == other.idx
    }
}

impl Eq for FloodEntry {}

impl PartialOrd for FloodEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for FloodEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.elev_m
            .total_cmp(&other.elev_m)
            .then_with(|| self.idx.cmp(&other.idx))
    }
}

/// Precomputed spherical step distances (`m`) to each of the 8 D8 neighbors from row `y`.
fn precompute_row_d8_distances(w: usize, h: usize) -> Vec<[f64; 8]> {
    let dy_m = std::f64::consts::PI * EARTH_RADIUS_M / h as f64;
    let dlon = 2.0 * std::f64::consts::PI / w as f64;
    let dx_for = |y: usize| {
        let lat_rad = lat_deg_for_row(y, h).to_radians();
        (EARTH_RADIUS_M * lat_rad.cos().abs() * dlon).max(1.0)
    };
    (0..h)
        .map(|y| {
            let dx_row = dx_for(y);
            let dx_n = if y > 0 {
                f64::midpoint(dx_row, dx_for(y - 1))
            } else {
                dx_row
            };
            let dx_s = if y + 1 < h {
                f64::midpoint(dx_row, dx_for(y + 1))
            } else {
                dx_row
            };
            let diag_n = dx_n.hypot(dy_m);
            let diag_s = dx_s.hypot(dy_m);
            [
                dy_m,   // 0: N
                diag_n, // 1: NE
                dx_row, // 2: E
                diag_s, // 3: SE
                dy_m,   // 4: S
                diag_s, // 5: SW
                dx_row, // 6: W
                diag_n, // 7: NW
            ]
        })
        .collect()
}

/// Resolves wrapped D8 neighbor `(nx, ny)` for `(x, y)` and direction `dir in 0..8`.
#[inline]
const fn d8_neighbor(x: usize, y: usize, dir: usize, w: usize, h: usize) -> Option<(usize, usize)> {
    let (dx, dy) = D8_OFFSETS[dir];
    let ny_i = y.cast_signed() + dy;
    if ny_i < 0 || ny_i >= h.cast_signed() {
        return None;
    }
    let ny = ny_i.cast_unsigned();
    let nx = match dx {
        ..0 => {
            if x == 0 {
                w - 1
            } else {
                x - 1
            }
        }
        1.. => {
            if x + 1 == w {
                0
            } else {
                x + 1
            }
        }
        0 => x,
    };
    Some((nx, ny))
}

/// Computes normalized per-cell rainfall erosion weights (`[RAIN_WEIGHT_FLOOR, RAIN_WEIGHT_CAP]`).
fn build_rain_weights(
    eff_elev_m: &[f32],
    w: usize,
    row_area_m2: &[f64],
    rainfall_mm: Option<&Grid<f32>>,
) -> (Vec<f32>, bool) {
    let n = eff_elev_m.len();
    let Some(rain_grid) = rainfall_mm else {
        return (vec![1.0_f32; n], false);
    };
    if rain_grid.len() != n {
        return (vec![1.0_f32; n], false);
    }

    let rain_s = rain_grid.as_slice();
    let mut sum_weighted = 0.0_f64;
    let mut sum_area = 0.0_f64;
    for (idx, (&elev, &r)) in eff_elev_m.iter().zip(rain_s).enumerate() {
        if elev >= 0.0 && r.is_finite() && r > 0.0 {
            let area = row_area_m2[idx / w];
            sum_weighted += f64::from(r) * area;
            sum_area += area;
        }
    }
    let rain_ref = if sum_area > 0.0 && sum_weighted / sum_area > 10.0 {
        sum_weighted / sum_area
    } else {
        DEFAULT_RAIN_REF_MM
    };

    let inv_ref = 1.0 / rain_ref;
    let weights = rain_s
        .par_iter()
        .map(|&r| {
            let norm = if r.is_finite() && r > 0.0 {
                f64::from(r) * inv_ref
            } else {
                0.0
            };
            let w_val = (RAIN_WEIGHT_FLOOR + (1.0 - RAIN_WEIGHT_FLOOR) * norm)
                .clamp(RAIN_WEIGHT_FLOOR, RAIN_WEIGHT_CAP);
            to_f32(w_val)
        })
        .collect();
    (weights, true)
}

/// Reusable scratch buffers for [`erode_global`] so iterations allocate zero memory.
struct ErosionScratch {
    filled_elev: Vec<f32>,
    flood_rank: Vec<u32>,
    visited: Vec<u8>,
    receiver: Vec<u32>,
    receiver_dist_m: Vec<f32>,
    donor_count: Vec<u8>,
    order: Vec<u32>,
    drainage_m2: Vec<f32>,
    incised_m: Vec<f32>,
    sediment_m3: Vec<f32>,
    thermal_buf: Vec<f32>,
}

impl ErosionScratch {
    fn new(n: usize) -> Self {
        Self {
            filled_elev: vec![0.0; n],
            flood_rank: vec![0; n],
            visited: vec![0; n],
            receiver: vec![NO_RECEIVER; n],
            receiver_dist_m: vec![1.0; n],
            donor_count: vec![0; n],
            order: Vec::with_capacity(n),
            drainage_m2: vec![0.0; n],
            incised_m: vec![0.0; n],
            sediment_m3: vec![0.0; n],
            thermal_buf: vec![0.0; n],
        }
    }
}

/// Barnes (2014) Priority-Flood pass filling depressions and assigning strict monotone `flood_rank`.
fn priority_flood_order(
    eff_m: &[f32],
    w: usize,
    h: usize,
    protect_ocean: bool,
    scratch: &mut ErosionScratch,
) {
    let n = eff_m.len();
    scratch.visited.fill(0);
    scratch.filled_elev.copy_from_slice(eff_m);
    scratch.flood_rank.fill(u32::MAX);

    let mut heap: BinaryHeap<Reverse<FloodEntry>> = BinaryHeap::new();
    let mut has_ocean = false;

    if protect_ocean {
        for (idx, &elev) in eff_m.iter().enumerate() {
            if elev < 0.0 {
                has_ocean = true;
                scratch.visited[idx] = 1;
                scratch.flood_rank[idx] = 0;
                // Only coastal ocean cells adjacent to land need to seed the priority queue.
                let x = idx % w;
                let y = idx / w;
                let mut touches_land = false;
                for dir in 0..8 {
                    if let Some((nx, ny)) = d8_neighbor(x, y, dir, w, h)
                        && eff_m[ny * w + nx] >= 0.0
                    {
                        touches_land = true;
                        break;
                    }
                }
                if touches_land {
                    heap.push(Reverse(FloodEntry {
                        elev_m: 0.0,
                        idx: cell_u32(idx),
                    }));
                }
            }
        }
    }

    if !has_ocean {
        // All-land world (or ocean-unprotected): seed from the global lowest cell so drainage has
        // a valid base level everywhere without artificial polar walls.
        let mut min_idx = 0_usize;
        let mut min_elev = f32::INFINITY;
        for (idx, &elev) in eff_m.iter().enumerate() {
            if elev < min_elev {
                min_elev = elev;
                min_idx = idx;
            }
        }
        scratch.visited[min_idx] = 1;
        scratch.flood_rank[min_idx] = 0;
        heap.push(Reverse(FloodEntry {
            elev_m: min_elev,
            idx: cell_u32(min_idx),
        }));
    }

    let mut rank_counter = 1_u32;
    while let Some(Reverse(entry)) = heap.pop() {
        let u = entry.idx as usize;
        let x = u % w;
        let y = u / w;
        let u_fill = entry.elev_m;
        for dir in 0..8 {
            let Some((nx, ny)) = d8_neighbor(x, y, dir, w, h) else {
                continue;
            };
            let v = ny * w + nx;
            if scratch.visited[v] != 0 {
                continue;
            }
            scratch.visited[v] = 1;
            let fill_v = eff_m[v].max(u_fill);
            scratch.filled_elev[v] = fill_v;
            scratch.flood_rank[v] = rank_counter;
            rank_counter = rank_counter.saturating_add(1);
            heap.push(Reverse(FloodEntry {
                elev_m: fill_v,
                idx: cell_u32(v),
            }));
        }
    }

    debug_assert_eq!(scratch.filled_elev.len(), n);
}

/// Runs one coupled Fastscape fluvial incision + alluvial deposition + isostatic rebound step.
#[expect(
    clippy::too_many_arguments,
    reason = "internal helper taking preallocated buffers and grid geometry"
)]
fn step_fluvial_fastscape(
    eff_m: &mut [f32],
    w: usize,
    h: usize,
    row_d8_dist: &[[f64; 8]],
    row_area_m2: &[f64],
    rain_weights: &[f32],
    config: &GlobalErosionConfig,
    scratch: &mut ErosionScratch,
) {
    let n = eff_m.len();
    priority_flood_order(eff_m, w, h, config.protect_ocean, scratch);

    // 1. Parallel steepest-descent D8 receiver selection on `(filled_elev, flood_rank)`.
    let filled = &scratch.filled_elev;
    let rank = &scratch.flood_rank;
    let protect_ocean = config.protect_ocean;

    scratch
        .receiver
        .par_chunks_exact_mut(w)
        .zip(scratch.receiver_dist_m.par_chunks_exact_mut(w))
        .enumerate()
        .for_each(|(y, (rec_row, dist_row))| {
            let dists = &row_d8_dist[y];
            let row_off = y * w;
            for x in 0..w {
                let idx = row_off + x;
                let h_self = eff_m[idx];
                if (protect_ocean && h_self < 0.0) || rank[idx] == 0 {
                    rec_row[x] = NO_RECEIVER;
                    dist_row[x] = 1.0;
                    continue;
                }
                let f_self = filled[idx];
                let r_self = rank[idx];

                let mut best_rec = NO_RECEIVER;
                let mut best_slope = -1.0_f64;
                let mut best_rank = u32::MAX;
                let mut best_dist = f64::INFINITY;

                for (dir, &dist_m) in dists.iter().enumerate() {
                    let Some((nx, ny)) = d8_neighbor(x, y, dir, w, h) else {
                        continue;
                    };
                    let n_idx = ny * w + nx;
                    let f_n = filled[n_idx];
                    let r_n = rank[n_idx];
                    if f_n < f_self {
                        let slope = f64::from(f_self - f_n) / dist_m;
                        if slope > best_slope + 1.0e-12 {
                            best_slope = slope;
                            best_rec = cell_u32(n_idx);
                            best_rank = r_n;
                            best_dist = dist_m;
                        }
                    } else if f_n.to_bits() == f_self.to_bits()
                        && r_n < r_self
                        && best_slope <= 0.0
                        && (r_n < best_rank || (r_n == best_rank && dist_m < best_dist))
                    {
                        best_slope = 0.0;
                        best_rec = cell_u32(n_idx);
                        best_rank = r_n;
                        best_dist = dist_m;
                    }
                }

                rec_row[x] = best_rec;
                dist_row[x] = if best_rec == NO_RECEIVER {
                    1.0
                } else {
                    to_f32(best_dist.max(1.0))
                };
            }
        });

    // 2. O(N) Kahn topological sort from headwaters downstream (`order` = upstream → downstream).
    scratch.donor_count.fill(0);
    for (idx, &rec) in scratch.receiver.iter().enumerate() {
        if rec != NO_RECEIVER {
            let r = rec as usize;
            if scratch.receiver[r] != NO_RECEIVER || !protect_ocean || eff_m[r] >= 0.0 {
                scratch.donor_count[r] = scratch.donor_count[r].saturating_add(1);
            }
        }
        let _ = idx;
    }

    scratch.order.clear();
    for idx in 0..n {
        if scratch.receiver[idx] != NO_RECEIVER && scratch.donor_count[idx] == 0 {
            scratch.order.push(cell_u32(idx));
        }
    }
    let mut head = 0_usize;
    while head < scratch.order.len() {
        let u = scratch.order[head] as usize;
        head += 1;
        let rec = scratch.receiver[u];
        if rec == NO_RECEIVER {
            continue;
        }
        let r = rec as usize;
        if scratch.receiver[r] == NO_RECEIVER {
            continue;
        }
        let next = scratch.donor_count[r].saturating_sub(1);
        scratch.donor_count[r] = next;
        if next == 0 {
            scratch.order.push(rec);
        }
    }

    // 3. Accumulate rainfall-weighted spherical drainage area (upstream → downstream).
    for (y, &area) in row_area_m2.iter().enumerate().take(h) {
        let row_off = y * w;
        for x in 0..w {
            let idx = row_off + x;
            scratch.drainage_m2[idx] = if scratch.receiver[idx] == NO_RECEIVER {
                0.0
            } else {
                to_f32(area * f64::from(rain_weights[idx]))
            };
        }
    }
    for &u_u32 in &scratch.order {
        let u = u_u32 as usize;
        let rec = scratch.receiver[u];
        if rec != NO_RECEIVER {
            let r = rec as usize;
            scratch.drainage_m2[r] += scratch.drainage_m2[u];
        }
    }

    // 4. Braun & Willett (2013) implicit stream-power incision (downstream → upstream).
    scratch.incised_m.fill(0.0);
    let k_step_m = BASE_ERODIBILITY_M * f64::from(config.hydraulic_strength);
    let inv_ref_area = 1.0 / STREAM_POWER_REF_AREA_M2;
    let mut sum_incised_area_m3 = 0.0_f64;
    let mut sum_land_area_m2 = 0.0_f64;

    for &u_u32 in scratch.order.iter().rev() {
        let u = u_u32 as usize;
        let rec = scratch.receiver[u];
        if rec == NO_RECEIVER {
            continue;
        }
        let r = rec as usize;
        let h_u = eff_m[u];
        let h_r = if protect_ocean && eff_m[r] < 0.0 {
            MIN_COAST_LAND_M.min(h_u)
        } else {
            eff_m[r]
        };

        let area_u = row_area_m2[u / w];
        sum_land_area_m2 += area_u;

        if h_u > h_r {
            let q_norm =
                (f64::from(scratch.drainage_m2[u]).max(0.0) * inv_ref_area).powf(STREAM_POWER_M);
            let dist_m = f64::from(scratch.receiver_dist_m[u]).max(1.0);
            let factor = (k_step_m * q_norm) / dist_m;
            let h_new = to_f32((f64::from(h_u) + factor * f64::from(h_r)) / (1.0 + factor));
            let dh = (h_u - h_new).max(0.0);
            eff_m[u] = h_new;
            scratch.incised_m[u] = dh;
            sum_incised_area_m3 += f64::from(dh) * area_u;
        }
    }

    // 5. Alluvial deposition along gentle plains, piedmonts, and inland pits (upstream → downstream).
    if config.deposition_fraction > 1.0e-4 {
        scratch.sediment_m3.fill(0.0);
        let dep_frac = f64::from(config.deposition_fraction);
        // Gentle slope threshold (`m/m`) below which carrying capacity drops and fans form.
        let alluvial_slope_ref = 0.008_f64;

        for &u_u32 in &scratch.order {
            let u = u_u32 as usize;
            let area_u = row_area_m2[u / w];
            let incoming = f64::from(scratch.sediment_m3[u])
                + f64::from(scratch.incised_m[u]) * area_u * dep_frac;

            let rec = scratch.receiver[u];
            if rec == NO_RECEIVER {
                continue;
            }
            let r = rec as usize;
            let h_u = eff_m[u];
            let h_r = if protect_ocean && eff_m[r] < 0.0 {
                0.0_f32
            } else {
                eff_m[r]
            };
            let dist_m = f64::from(scratch.receiver_dist_m[u]).max(1.0);
            let slope = f64::from(h_u - h_r) / dist_m;

            let mut remaining = incoming;
            if incoming > 0.0 && (!protect_ocean || h_u >= 0.0) {
                if slope <= 0.0 {
                    // Inside a closed depression pit: deposit smoothly up toward the spill rim.
                    let headroom_m = f64::from((h_r - h_u).min(MAX_DEPOSIT_PER_STEP_M)).max(0.0);
                    let avail_m = (incoming / area_u).min(headroom_m * 0.5);
                    if avail_m > 0.0 {
                        eff_m[u] = h_u + to_f32(avail_m);
                        remaining = (incoming - avail_m * area_u).max(0.0);
                    }
                } else if slope < alluvial_slope_ref {
                    // Foothill / coastal plain deposition: stronger as slope flattens out.
                    let flat_factor = 1.0 - (slope / alluvial_slope_ref);
                    let deposit_ratio = (0.35 * flat_factor * flat_factor).clamp(0.0, 0.35);
                    let dep_m = ((incoming * deposit_ratio) / area_u)
                        .min(f64::from(MAX_DEPOSIT_PER_STEP_M))
                        .min(f64::from(h_u - h_r).max(0.0) * 0.25 + 15.0);
                    if dep_m > 0.0 {
                        eff_m[u] = h_u + to_f32(dep_m);
                        remaining = (incoming - dep_m * area_u).max(0.0);
                    }
                }
            }

            if scratch.receiver[r] != NO_RECEIVER {
                scratch.sediment_m3[r] += to_f32(remaining);
            }
        }
    }

    // 6. Optional Airy-style isostatic relief preservation: broad upland rebound tapered cleanly
    //    to zero at sea level so coastlines stay anchored while ridges stand proud of valleys.
    if config.uplift_preservation > 1.0e-4 && sum_land_area_m2 > 0.0 && sum_incised_area_m3 > 0.0 {
        let mean_incised_m = sum_incised_area_m3 / sum_land_area_m2;
        let rebound_m = to_f32(mean_incised_m * f64::from(config.uplift_preservation));
        if rebound_m > 1.0e-4 {
            eff_m.par_iter_mut().for_each(|elev| {
                if *elev > 0.0 {
                    let taper = (*elev / ISOSTATIC_COAST_TAPER_M).clamp(0.0, 1.0);
                    *elev += rebound_m * taper;
                }
            });
        }
    }
}

/// One symmetric, spherically volume-conserving parallel thermal talus-creep pass.
///
/// For every pair of adjacent cells `(a, b)` with physical slope exceeding `tan(talus_angle_deg)`,
/// moves excess volume `ΔV = (rate / 8) * excess_m * min(A_a, A_b)` from the higher cell to the
/// lower cell. Because every directed edge is symmetric, total spherical volume `Σ h_i A_i` is
/// conserved exactly (up to floating-point rounding) while running lock-free in parallel.
#[expect(
    clippy::too_many_arguments,
    reason = "internal helper taking preallocated buffers and grid geometry"
)]
fn step_thermal_talus(
    eff_m: &mut [f32],
    w: usize,
    h: usize,
    row_d8_dist: &[[f64; 8]],
    row_area_m2: &[f64],
    talus_tan: f64,
    rate: f64,
    protect_ocean: bool,
    scratch_buf: &mut [f32],
) {
    scratch_buf.copy_from_slice(eff_m);
    let src: &[f32] = scratch_buf;
    let coeff = (rate.clamp(0.0, MAX_THERMAL_RATE)) / 8.0;

    eff_m
        .par_chunks_exact_mut(w)
        .enumerate()
        .for_each(|(y, dst_row)| {
            let area_i = row_area_m2[y];
            let inv_area_i = 1.0 / area_i;
            let dists = &row_d8_dist[y];
            let row_off = y * w;

            for (x, dst_cell) in dst_row.iter_mut().enumerate().take(w) {
                let idx = row_off + x;
                let h_i = src[idx];
                if protect_ocean && h_i < 0.0 {
                    *dst_cell = h_i;
                    continue;
                }

                let mut net_vol_m3 = 0.0_f64;
                for (dir, &dist_m) in dists.iter().enumerate() {
                    let Some((nx, ny)) = d8_neighbor(x, y, dir, w, h) else {
                        continue;
                    };
                    let n_idx = ny * w + nx;
                    let h_n = src[n_idx];
                    if protect_ocean && h_n < 0.0 {
                        continue;
                    }

                    // Use exact symmetric pair distance (average of row `y` and row `ny` edge
                    // lengths, which is identical for N/S/E/W and diagonal neighbors!).
                    let opp_dir = (dir + 4) & 7;
                    let pair_dist_m = f64::midpoint(dist_m, row_d8_dist[ny][opp_dir]);
                    let thresh_m = talus_tan * pair_dist_m;
                    let dh = f64::from(h_i) - f64::from(h_n);
                    let pair_area = area_i.min(row_area_m2[ny]);

                    if dh > thresh_m {
                        net_vol_m3 -= coeff * (dh - thresh_m) * pair_area;
                    } else if -dh > thresh_m {
                        net_vol_m3 += coeff * (-dh - thresh_m) * pair_area;
                    }
                }

                *dst_cell = h_i + to_f32(net_vol_m3 * inv_area_i);
            }
        });
}

/// Runs a deterministic global hydraulic + thermal erosion pass on `sculpted_m` in place.
///
/// Operates on effective elevation (`sculpted_m - sea_level_offset_m`), optionally weighting
/// fluvial incision by `rainfall_mm` (e.g. cached annual runoff or precipitation in `mm/yr`),
/// and writes clamped sculpted elevation back into `sculpted_m`.
pub fn erode_global(
    sculpted_m: &mut Grid<f32>,
    sea_level_offset_m: f32,
    config: &GlobalErosionConfig,
    rainfall_mm: Option<&Grid<f32>>,
    observer: &mut dyn ErosionObserver,
) -> Result<GlobalErosionSummary, EngineError> {
    config.validate()?;
    if !sea_level_offset_m.is_finite() {
        return Err(EngineError::NonFiniteValue {
            context: "erode_global sea_level_offset_m",
        });
    }
    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    let started = Instant::now();
    let w = sculpted_m.width();
    let h = sculpted_m.height();
    let n = w * h;

    let mut eff_m: Vec<f32> = sculpted_m
        .as_slice()
        .par_iter()
        .map(|&s| s - sea_level_offset_m)
        .collect();
    let initial_eff_m = eff_m.clone();

    let row_d8_dist = precompute_row_d8_distances(w, h);
    let row_area_m2: Vec<f64> = (0..h).map(|y| sculpted_m.cell_area_m2(y)).collect();
    let effective_rain = config.use_simulated_rain.then_some(rainfall_mm).flatten();
    let (rain_weights, used_simulated_rain) =
        build_rain_weights(&eff_m, w, &row_area_m2, effective_rain);

    let talus_tan = f64::from(config.talus_angle_deg).to_radians().tan();
    let thermal_rate = f64::from(config.thermal_strength) * MAX_THERMAL_RATE;
    let run_hydraulic = config.hydraulic_strength > 1.0e-4;
    let run_thermal = config.thermal_strength > 1.0e-4;

    let mut scratch = ErosionScratch::new(n);

    for iter in 0..config.iterations {
        if observer.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        observer.on_progress(ErosionProgress {
            iteration: iter + 1,
            total_iterations: config.iterations,
            fraction: iter as f32 / config.iterations as f32,
            message: format!("Eroding terrain ({}/{})…", iter + 1, config.iterations),
        });

        if run_hydraulic {
            step_fluvial_fastscape(
                &mut eff_m,
                w,
                h,
                &row_d8_dist,
                &row_area_m2,
                &rain_weights,
                config,
                &mut scratch,
            );
        }

        if run_thermal {
            step_thermal_talus(
                &mut eff_m,
                w,
                h,
                &row_d8_dist,
                &row_area_m2,
                talus_tan,
                thermal_rate,
                config.protect_ocean,
                &mut scratch.thermal_buf,
            );
        }
    }

    if observer.is_cancelled() {
        return Err(EngineError::Cancelled);
    }

    // Write back clamped sculpted elevation and compute summary diagnostics.
    let mut sum_abs_delta_m = 0.0_f64;
    let mut land_count = 0_usize;
    let mut max_incision_m = 0.0_f32;
    let mut max_deposition_m = 0.0_f32;

    let dst = sculpted_m.as_mut_slice();
    for idx in 0..n {
        let clamped_sculpted =
            (eff_m[idx] + sea_level_offset_m).clamp(MIN_SCULPT_ELEVATION_M, MAX_SCULPT_ELEVATION_M);
        let final_eff = clamped_sculpted - sea_level_offset_m;
        dst[idx] = clamped_sculpted;

        let delta = final_eff - initial_eff_m[idx];
        if initial_eff_m[idx] >= 0.0 || final_eff >= 0.0 {
            sum_abs_delta_m += f64::from(delta.abs());
            land_count += 1;
        }
        if delta < 0.0 {
            max_incision_m = max_incision_m.max(-delta);
        } else if delta > 0.0 {
            max_deposition_m = max_deposition_m.max(delta);
        }
    }

    observer.on_progress(ErosionProgress {
        iteration: config.iterations,
        total_iterations: config.iterations,
        fraction: 1.0,
        message: "Erosion complete".to_string(),
    });

    Ok(GlobalErosionSummary {
        iterations: config.iterations,
        elapsed_ms: started.elapsed().as_secs_f64() * 1_000.0,
        mean_abs_delta_m: if land_count > 0 {
            sum_abs_delta_m / land_count as f64
        } else {
            0.0
        },
        max_incision_m,
        max_deposition_m,
        used_simulated_rain,
    })
}

/// Fast deterministic `SplitMix64` PRNG for repeatable hydraulic brush droplets.
#[derive(Debug, Clone, Copy)]
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    #[inline]
    const fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform `f64` in `[0.0, 1.0)`.
    #[inline]
    fn next_f64(&mut self) -> f64 {
        const INV: f64 = 1.0 / ((1_u64 << 53) as f64);
        ((self.next_u64() >> 11) as f64) * INV
    }
}

/// Parameters for a single local erosion brush stamp.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ErosionBrushParams {
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub radius_km: f32,
    pub strength: f32,
    pub falloff: BrushFalloff,
    pub lock: BrushLock,
    pub mode: ErosionBrushMode,
    pub seed: u64,
}

/// Applies local hydraulic droplet and/or thermal talus erosion inside the spherical brush
/// footprint, wrapping seamlessly across the `±180°` antimeridian.
pub(crate) fn apply_erosion_brush(
    sculpted_m: &mut Grid<f32>,
    sea_level_offset_m: f32,
    y_min: usize,
    y_max: usize,
    col_list: &[usize],
    params: ErosionBrushParams,
) {
    const HALO: usize = 2;

    let w = sculpted_m.width();
    let h = sculpted_m.height();
    if col_list.is_empty() || y_min > y_max || params.strength <= 1.0e-5 {
        return;
    }

    // Build a contiguous `±180°`-wrapped local patch with a 2-cell halo so droplet/thermal
    // stencils never branch on antimeridian wrap.
    let py_min = y_min.saturating_sub(HALO);
    let py_max = (y_max + HALO).min(h - 1);
    let ph = py_max - py_min + 1;

    let full_wrap = col_list.len() + HALO * 2 >= w;
    let patch_cols: Vec<usize> = if full_wrap {
        (0..w).collect()
    } else {
        // Order columns contiguously around the brush center even when crossing ±180°.
        let mut cols = Vec::with_capacity(col_list.len() + HALO * 2);
        let first = col_list[0];
        let mut contiguous = true;
        for pair in col_list.windows(2) {
            if pair[1] != (pair[0] + 1) % w {
                contiguous = false;
                break;
            }
        }
        let ordered_start = if contiguous {
            first
        } else {
            // Find the wrap break: `col_list` is sorted ascending, so the split is where a gap > 1 occurs.
            let mut split_start = col_list[0];
            for pair in col_list.windows(2) {
                if pair[1] > pair[0] + 1 {
                    split_start = pair[1];
                    break;
                }
            }
            split_start
        };
        let total = col_list.len() + HALO * 2;
        let start = (ordered_start + w - HALO % w) % w;
        for offset in 0..total {
            cols.push((start + offset) % w);
        }
        cols
    };
    let pw = patch_cols.len();

    let mut patch_eff = vec![0.0_f32; pw * ph];
    let mut patch_weight = vec![0.0_f32; pw * ph];
    let mut active_cells: Vec<(usize, usize)> = Vec::new();

    let lat_c_rad = params.lat_deg.to_radians();
    let lon_c_rad = params.lon_deg.to_radians();
    let sin_lat_c = lat_c_rad.sin();
    let cos_lat_c = lat_c_rad.cos();
    let radius_km = f64::from(params.radius_km);

    let src = sculpted_m.as_slice();
    for ly in 0..ph {
        let gy = py_min + ly;
        let lat_rad = lat_deg_for_row(gy, h).to_radians();
        let sin_lat = lat_rad.sin();
        let cos_lat = lat_rad.cos();
        let row_off = ly * pw;

        for (lx, &gx) in patch_cols.iter().enumerate() {
            let eff = src[gy * w + gx] - sea_level_offset_m;
            patch_eff[row_off + lx] = eff;

            let lon_rad = lon_deg_for_col(gx, w).to_radians();
            let dlon_rad = lon_rad - lon_c_rad;
            let cos_angle =
                (sin_lat_c * sin_lat + cos_lat_c * cos_lat * dlon_rad.cos()).clamp(-1.0, 1.0);
            let dist_km = EARTH_RADIUS_KM * cos_angle.acos();
            if dist_km > radius_km {
                continue;
            }
            let lock_ok = match params.lock {
                BrushLock::None => true,
                BrushLock::LandOnly => eff >= 0.0,
                BrushLock::OceanOnly => eff < 0.0,
            };
            if !lock_ok {
                continue;
            }
            let wt = params.falloff.weight(to_f32(dist_km / radius_km));
            if wt > 1.0e-5 {
                patch_weight[row_off + lx] = wt;
                active_cells.push((lx, ly));
            }
        }
    }

    if active_cells.is_empty() {
        return;
    }

    let dy_m = sculpted_m.dy_m();
    let row_dx_m: Vec<f64> = (0..ph)
        .map(|ly| sculpted_m.dx_m(py_min + ly).max(1.0))
        .collect();

    let run_hydraulic = matches!(
        params.mode,
        ErosionBrushMode::Combined | ErosionBrushMode::Hydraulic
    );
    let run_thermal = matches!(
        params.mode,
        ErosionBrushMode::Combined | ErosionBrushMode::Thermal
    );

    if run_hydraulic {
        run_brush_droplets(
            &mut patch_eff,
            &patch_weight,
            &active_cells,
            pw,
            ph,
            dy_m,
            &row_dx_m,
            params,
        );
    }

    if run_thermal {
        let thermal_iters = match params.mode {
            ErosionBrushMode::Thermal => 5,
            ErosionBrushMode::Combined => 2,
            ErosionBrushMode::Hydraulic => 0,
        };
        let talus_deg = match params.mode {
            ErosionBrushMode::Thermal => 1.2_f64,
            ErosionBrushMode::Combined | ErosionBrushMode::Hydraulic => 1.8_f64,
        };
        let talus_tan = talus_deg.to_radians().tan();
        let rate = (0.18 + 0.24 * f64::from(params.strength)).min(MAX_THERMAL_RATE);
        run_brush_thermal(
            &mut patch_eff,
            &patch_weight,
            pw,
            ph,
            dy_m,
            &row_dx_m,
            talus_tan,
            rate,
            thermal_iters,
            full_wrap,
        );
    }

    // Write back only weighted brush cells (respecting BrushLock and sculpted bounds).
    let dst = sculpted_m.as_mut_slice();
    for ly in 0..ph {
        let gy = py_min + ly;
        let row_off = ly * pw;
        for (lx, &gx) in patch_cols.iter().enumerate() {
            if patch_weight[row_off + lx] <= 0.0 {
                continue;
            }
            let updated_sculpted = (patch_eff[row_off + lx] + sea_level_offset_m)
                .clamp(MIN_SCULPT_ELEVATION_M, MAX_SCULPT_ELEVATION_M);
            dst[gy * w + gx] = updated_sculpted;
        }
    }
}

/// Deterministic spherical hydraulic droplet kernel over a local brush patch.
#[expect(
    clippy::too_many_arguments,
    reason = "local patch kernel avoids intermediate descriptor allocation per stamp"
)]
fn run_brush_droplets(
    patch_eff: &mut [f32],
    patch_weight: &[f32],
    active_cells: &[(usize, usize)],
    pw: usize,
    ph: usize,
    dy_m: f64,
    row_dx_m: &[f64],
    params: ErosionBrushParams,
) {
    if pw < 3 || ph < 3 {
        return;
    }

    let strength = f64::from(params.strength);
    let base_count = (active_cells.len() * 3).clamp(240, 4_200);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "bounded positive droplet count"
    )]
    let droplet_count = ((base_count as f64) * (0.30 + 0.70 * strength)).round() as usize;

    // Seed mixes stroke seed + quantized brush center so dragging spawns fresh varied droplets
    // while identical strokes replay bit-identically.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "quantized lat/lon degrees fit trivially in i64"
    )]
    let lat_q = (params.lat_deg * 1_000.0).round() as i64;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "quantized lat/lon degrees fit trivially in i64"
    )]
    let lon_q = (params.lon_deg * 1_000.0).round() as i64;
    let mixed_seed = params.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ lat_q.cast_unsigned().wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ lon_q.cast_unsigned().wrapping_mul(0x94D0_49BB_1331_11EB);
    let mut rng = SplitMix64::new(mixed_seed);

    let max_steps = 36_usize;
    let inertia = 0.25_f64;
    let gravity = 4.0_f64;
    let evap_rate = 0.045_f64;
    let erode_speed = 0.28 * (0.45 + 0.55 * strength);
    let deposit_speed = 0.28 * (0.45 + 0.55 * strength);
    let capacity_mult = 1.6_f64;
    let min_slope_m = 4.0_f64;
    let stop_at_sea = params.lock != BrushLock::OceanOnly;
    let seed_cells: Vec<(usize, usize)> = if stop_at_sea {
        active_cells
            .iter()
            .copied()
            .filter(|&(sx, sy)| patch_eff[sy * pw + sx] >= 0.0)
            .collect()
    } else {
        active_cells.to_vec()
    };
    if seed_cells.is_empty() {
        return;
    }

    for _ in 0..droplet_count {
        let pick = usize::try_from(rng.next_u64() % (seed_cells.len() as u64)).unwrap_or(0);
        let (sx, sy) = seed_cells[pick];
        let mut px = (sx as f64 + rng.next_f64() - 0.5).clamp(1.0, (pw - 2) as f64);
        let mut py = (sy as f64 + rng.next_f64() - 0.5).clamp(1.0, (ph - 2) as f64);
        let mut dir_x = 0.0_f64;
        let mut dir_y = 0.0_f64;
        let mut speed = 1.0_f64;
        let mut water = 1.0_f64;
        let mut sediment = 0.0_f64;

        for _step in 0..max_steps {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "px/py clamped inside [1, pw-2] x [1, ph-2]"
            )]
            let ix = px.floor() as usize;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "px/py clamped inside [1, pw-2] x [1, ph-2]"
            )]
            let iy = py.floor() as usize;
            if ix == 0 || iy == 0 || ix + 1 >= pw || iy + 1 >= ph {
                break;
            }
            let fx = px - ix as f64;
            let fy = py - iy as f64;

            let i00 = iy * pw + ix;
            let i10 = i00 + 1;
            let i01 = i00 + pw;
            let i11 = i01 + 1;

            let w_local = f64::from(patch_weight[i00]) * (1.0 - fx) * (1.0 - fy)
                + f64::from(patch_weight[i10]) * fx * (1.0 - fy)
                + f64::from(patch_weight[i01]) * (1.0 - fx) * fy
                + f64::from(patch_weight[i11]) * fx * fy;
            if w_local <= 1.0e-4 {
                break;
            }

            let raw00 = f64::from(patch_eff[i00]);
            let raw10 = f64::from(patch_eff[i10]);
            let raw01 = f64::from(patch_eff[i01]);
            let raw11 = f64::from(patch_eff[i11]);

            let raw_old = raw00 * (1.0 - fx) * (1.0 - fy)
                + raw10 * fx * (1.0 - fy)
                + raw01 * (1.0 - fx) * fy
                + raw11 * fx * fy;
            if stop_at_sea && raw_old < 0.0 {
                break;
            }

            // Treat ocean cells as sea-level (`0 m`) base level when computing terrestrial
            // gradients so steep submarine shelf drop-offs never artificially accelerate shore cuts.
            let sample_base = |v: f64| if stop_at_sea { v.max(0.0) } else { v };
            let h00 = sample_base(raw00);
            let h10 = sample_base(raw10);
            let h01 = sample_base(raw01);
            let h11 = sample_base(raw11);
            let h_old = h00 * (1.0 - fx) * (1.0 - fy)
                + h10 * fx * (1.0 - fy)
                + h01 * (1.0 - fx) * fy
                + h11 * fx * fy;

            // Physical gradient `(dh/dx_m, dh/dy_m)` scaled for spherical cell aspect ratio.
            let dx_m = row_dx_m[iy];
            let grad_x_phys = ((h10 - h00) * (1.0 - fy) + (h11 - h01) * fy) / dx_m;
            let grad_y_phys = ((h01 - h00) * (1.0 - fx) + (h11 - h10) * fx) / dy_m;

            dir_x = dir_x * inertia - grad_x_phys * (1.0 - inertia);
            dir_y = dir_y * inertia - grad_y_phys * (1.0 - inertia);
            let dir_len = dir_x.hypot(dir_y);
            if dir_len < 1.0e-12 {
                let angle = rng.next_f64() * std::f64::consts::TAU;
                dir_x = angle.cos();
                dir_y = angle.sin();
            } else {
                dir_x /= dir_len;
                dir_y /= dir_len;
            }

            // Advance by ~1 physical step (`min(dx_m, dy_m)`) converted into cell coordinates so
            // high-latitude droplets remain isotropic in physical km.
            let step_m = dx_m.min(dy_m);
            let nx = px + dir_x * (step_m / dx_m);
            let ny = py + dir_y * (step_m / dy_m);
            if nx < 1.0 || ny < 1.0 || nx >= (pw - 2) as f64 || ny >= (ph - 2) as f64 {
                break;
            }

            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "nx/ny checked in bounds"
            )]
            let nix = nx.floor() as usize;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "nx/ny checked in bounds"
            )]
            let niy = ny.floor() as usize;
            let nfx = nx - nix as f64;
            let nfy = ny - niy as f64;
            let ni00 = niy * pw + nix;
            let raw_new = f64::from(patch_eff[ni00]) * (1.0 - nfx) * (1.0 - nfy)
                + f64::from(patch_eff[ni00 + 1]) * nfx * (1.0 - nfy)
                + f64::from(patch_eff[ni00 + pw]) * (1.0 - nfx) * nfy
                + f64::from(patch_eff[ni00 + pw + 1]) * nfx * nfy;
            let h_new = sample_base(raw_new);

            let delta_h = h_new - h_old;
            let capacity = (-delta_h).max(min_slope_m) * speed * water * capacity_mult;

            if sediment > capacity || delta_h > 0.0 {
                let deposit = if delta_h > 0.0 {
                    delta_h.min(sediment)
                } else {
                    (sediment - capacity) * deposit_speed
                }
                .max(0.0);
                sediment -= deposit;

                // Bilinear deposit onto the 4 surrounding cells, masked by brush weight.
                let weights_2x2 = [
                    (i00, (1.0 - fx) * (1.0 - fy)),
                    (i10, fx * (1.0 - fy)),
                    (i01, (1.0 - fx) * fy),
                    (i11, fx * fy),
                ];
                for (c_idx, bw) in weights_2x2 {
                    let mask = f64::from(patch_weight[c_idx]);
                    if mask <= 0.0 || (stop_at_sea && patch_eff[c_idx] < 0.0) {
                        continue;
                    }
                    patch_eff[c_idx] += to_f32(deposit * bw * mask);
                }
            } else {
                let erode_amt = ((capacity - sediment) * erode_speed)
                    .min((-delta_h).max(0.0))
                    .min(65.0 * strength);
                if erode_amt > 0.0 {
                    // Smooth 3x3 weighted erosion footprint avoids 1-pixel stair-step artifacts.
                    const K3: [f64; 9] = [
                        0.0625, 0.125, 0.0625, 0.125, 0.25, 0.125, 0.0625, 0.125, 0.0625,
                    ];
                    let mut actual_eroded = 0.0_f64;
                    for ky in 0..3 {
                        let cy = iy + ky - 1;
                        for kx in 0..3 {
                            let cx = ix + kx - 1;
                            let c_idx = cy * pw + cx;
                            let mask = f64::from(patch_weight[c_idx]);
                            if mask <= 0.0 {
                                continue;
                            }
                            let h_cell = f64::from(patch_eff[c_idx]);
                            let mut cut = erode_amt * K3[ky * 3 + kx] * mask;
                            if stop_at_sea {
                                let floor_m = f64::from(MIN_COAST_LAND_M);
                                if h_cell <= floor_m {
                                    continue;
                                }
                                let coast_taper = (h_cell / BRUSH_COAST_TAPER_M).clamp(0.0, 1.0);
                                cut = (cut * coast_taper).min(h_cell - floor_m);
                            }
                            if cut > 0.0 {
                                patch_eff[c_idx] -= to_f32(cut);
                                actual_eroded += cut;
                            }
                        }
                    }
                    sediment += actual_eroded;
                }
            }

            if stop_at_sea && raw_new < 0.0 {
                break;
            }

            // Update kinetic energy and evaporate water.
            let v2 = (speed * speed - delta_h.min(0.0) * gravity * 0.002).clamp(0.05, 16.0);
            speed = v2.sqrt();
            water *= 1.0 - evap_rate;
            px = nx;
            py = ny;
            if water < 0.05 {
                break;
            }
        }
    }
}

/// Local spherical thermal talus-creep passes masked by brush weight.
#[expect(
    clippy::too_many_arguments,
    reason = "local patch helper avoids per-stamp wrapper allocations"
)]
fn run_brush_thermal(
    patch_eff: &mut [f32],
    patch_weight: &[f32],
    pw: usize,
    ph: usize,
    dy_m: f64,
    row_dx_m: &[f64],
    talus_tan: f64,
    rate: f64,
    iterations: usize,
    full_wrap: bool,
) {
    if iterations == 0 || pw < 2 || ph < 2 {
        return;
    }
    let coeff = rate / 8.0;
    let mut src = vec![0.0_f32; pw * ph];

    for _ in 0..iterations {
        src.copy_from_slice(patch_eff);
        for ly in 0..ph {
            let dx_row = row_dx_m[ly];
            let dx_n = if ly > 0 {
                f64::midpoint(dx_row, row_dx_m[ly - 1])
            } else {
                dx_row
            };
            let dx_s = if ly + 1 < ph {
                f64::midpoint(dx_row, row_dx_m[ly + 1])
            } else {
                dx_row
            };
            let dists = [
                dy_m,
                dx_n.hypot(dy_m),
                dx_row,
                dx_s.hypot(dy_m),
                dy_m,
                dx_s.hypot(dy_m),
                dx_row,
                dx_n.hypot(dy_m),
            ];
            let row_off = ly * pw;

            for lx in 0..pw {
                let idx = row_off + lx;
                let w_i = f64::from(patch_weight[idx]);
                if w_i <= 0.0 {
                    continue;
                }
                let h_i = f64::from(src[idx]);
                let mut delta_m = 0.0_f64;

                for (dir, &dist_m) in dists.iter().enumerate() {
                    let (dx, dy) = D8_OFFSETS[dir];
                    let ny_i = ly.cast_signed() + dy;
                    if ny_i < 0 || ny_i >= ph.cast_signed() {
                        continue;
                    }
                    let nx_i = lx.cast_signed() + dx;
                    let nx = if nx_i < 0 {
                        if full_wrap {
                            pw - 1
                        } else {
                            continue;
                        }
                    } else if nx_i >= pw.cast_signed() {
                        if full_wrap {
                            0
                        } else {
                            continue;
                        }
                    } else {
                        nx_i.cast_unsigned()
                    };
                    let n_idx = ny_i.cast_unsigned() * pw + nx;
                    let w_n = f64::from(patch_weight[n_idx]);
                    if w_n <= 0.0 {
                        continue;
                    }
                    let pair_w = w_i.min(w_n);
                    let h_n = f64::from(src[n_idx]);
                    // Never slump material across the 0 m shoreline (prevents deep shelf drops
                    // from dragging coastal plains down into flat 0 m contour slabs).
                    if (h_i >= 0.0) != (h_n >= 0.0) {
                        continue;
                    }
                    let thresh_m = talus_tan * dist_m;
                    let dh = h_i - h_n;
                    if dh > thresh_m {
                        delta_m -= coeff * (dh - thresh_m) * pair_w;
                    } else if -dh > thresh_m {
                        delta_m += coeff * (-dh - thresh_m) * pair_w;
                    }
                }

                patch_eff[idx] = src[idx] + to_f32(delta_m);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::{SyntheticWorldKind, generate_synthetic_world};

    fn total_spherical_volume(grid: &Grid<f32>) -> f64 {
        let w = grid.width();
        let h = grid.height();
        let mut vol = 0.0_f64;
        for y in 0..h {
            let area = grid.cell_area_m2(y);
            let row = &grid.as_slice()[y * w..(y + 1) * w];
            for &v in row {
                vol += f64::from(v) * area;
            }
        }
        vol
    }

    fn max_land_slope(grid: &Grid<f32>) -> f64 {
        let w = grid.width();
        let h = grid.height();
        let dists = precompute_row_d8_distances(w, h);
        let s = grid.as_slice();
        let mut max_s = 0.0_f64;
        for y in 0..h {
            for x in 0..w {
                let h_i = s[y * w + x];
                if h_i < 0.0 {
                    continue;
                }
                for (dir, &d) in dists[y].iter().enumerate() {
                    if let Some((nx, ny)) = d8_neighbor(x, y, dir, w, h) {
                        let h_n = s[ny * w + nx];
                        if h_n >= 0.0 {
                            max_s = max_s.max(f64::from((h_i - h_n).abs()) / d);
                        }
                    }
                }
            }
        }
        max_s
    }

    #[test]
    fn pure_thermal_erosion_conserves_spherical_volume_and_reduces_max_slope() {
        let mut grid = Grid::new(512, 256, 100.0_f32).expect("grid");
        // Build a steep conical massif (`dy_m ≈ 78 km`, peak ~7,300 m -> ~2.6° slope > 0.8° talus).
        for y in 118..138 {
            for x in 246..266 {
                let dx = (x as f32 - 256.0).abs();
                let dy = (y as f32 - 128.0).abs();
                let r = dx.hypot(dy);
                if r < 3.5 {
                    *grid.get_mut(x, y) = 100.0 + (3.5 - r) * 2_200.0;
                }
            }
        }
        let vol_before = total_spherical_volume(&grid);
        let slope_before = max_land_slope(&grid);

        let cfg = GlobalErosionConfig {
            iterations: 20,
            hydraulic_strength: 0.0,
            thermal_strength: 0.90,
            talus_angle_deg: 0.8,
            deposition_fraction: 0.0,
            uplift_preservation: 0.0,
            protect_ocean: true,
            use_simulated_rain: false,
            seed: 7,
        };
        let summary = erode_global(&mut grid, 0.0, &cfg, None, &mut NoopErosionObserver)
            .expect("thermal erosion succeeds");

        let vol_after = total_spherical_volume(&grid);
        let slope_after = max_land_slope(&grid);

        assert!(grid.is_all_finite());
        assert!(
            summary.max_incision_m > 200.0,
            "expected thermal peak slump > 200 m, got {}",
            summary.max_incision_m
        );
        assert!(
            summary.max_deposition_m > 30.0,
            "expected thermal talus apron deposition > 30 m, got {}",
            summary.max_deposition_m
        );
        assert!(
            slope_after < slope_before * 0.85,
            "expected thermal erosion to reduce max slope: {slope_before} -> {slope_after}"
        );
        let rel_vol_err = (vol_after - vol_before).abs() / vol_before.abs().max(1.0);
        assert!(
            rel_vol_err < 1.0e-5,
            "thermal erosion must conserve spherical volume (rel err {rel_vol_err})"
        );
    }

    #[test]
    fn global_erosion_is_deterministic_finite_and_protects_ocean() {
        let world = generate_synthetic_world(
            SyntheticWorldKind::Cordillera,
            256,
            128,
            SyntheticWorldKind::Cordillera.default_seed(),
        )
        .expect("cordillera");
        let mut a = world.sculpted_grid().clone();
        let mut b = world.sculpted_grid().clone();
        let orig = world.sculpted_grid().clone();

        let cfg = ErosionPreset::Mature.config();
        let sa = erode_global(&mut a, 0.0, &cfg, None, &mut NoopErosionObserver).expect("run a");
        let sb = erode_global(&mut b, 0.0, &cfg, None, &mut NoopErosionObserver).expect("run b");

        assert!(a.is_all_finite());
        assert_eq!(
            a.as_slice(),
            b.as_slice(),
            "global erosion must be deterministic"
        );
        assert!(sa.mean_abs_delta_m > 5.0);
        assert!(sa.max_incision_m > 50.0);
        assert!(!sa.used_simulated_rain);
        assert!((sa.mean_abs_delta_m - sb.mean_abs_delta_m).abs() < 1.0e-9);

        // Ocean cells strictly unchanged when protect_ocean = true.
        for (&before, &after) in orig.as_slice().iter().zip(a.as_slice()) {
            if before < 0.0 {
                assert_eq!(
                    before, after,
                    "ocean cell modified under protect_ocean=true"
                );
            }
        }
    }

    #[test]
    fn climate_rain_weighting_carves_wet_side_deeper_than_dry_side() {
        // Symmetric east-west ridge across the equator surrounded by ocean.
        let mut wet_dry = Grid::new(128, 64, -1_000.0_f32).expect("grid");
        let mut rain = Grid::new(128, 64, 0.0_f32).expect("rain");
        for y in 20..44 {
            for x in 44..84 {
                let dist_ridge = (x as f32 - 64.0).abs();
                let dist_y = (y as f32 - 32.0).abs();
                let h = (3_600.0 - dist_ridge * 165.0 - dist_y * 40.0).max(50.0);
                *wet_dry.get_mut(x, y) = h;
                // West flank receives heavy rain (2500 mm/yr); east flank is arid (50 mm/yr).
                *rain.get_mut(x, y) = if x < 64 { 2_500.0 } else { 50.0 };
            }
        }
        let before = wet_dry.clone();
        let cfg = GlobalErosionConfig {
            iterations: 14,
            hydraulic_strength: 0.70,
            thermal_strength: 0.0,
            talus_angle_deg: 3.0,
            deposition_fraction: 0.0,
            uplift_preservation: 0.0,
            protect_ocean: true,
            use_simulated_rain: true,
            seed: 42,
        };
        let summary = erode_global(
            &mut wet_dry,
            0.0,
            &cfg,
            Some(&rain),
            &mut NoopErosionObserver,
        )
        .expect("rain-weighted erosion");
        assert!(summary.used_simulated_rain);

        let mut west_incision = 0.0_f64;
        let mut east_incision = 0.0_f64;
        for y in 22..42 {
            for x in 46..63 {
                west_incision += f64::from(*before.get(x, y) - *wet_dry.get(x, y));
            }
            for x in 65..82 {
                east_incision += f64::from(*before.get(x, y) - *wet_dry.get(x, y));
            }
        }
        assert!(
            west_incision > east_incision * 1.4,
            "expected wet flank incision ({west_incision}) >> dry flank ({east_incision})"
        );
    }

    #[test]
    fn antimeridian_erosion_is_longitudinally_periodic() {
        // Place identical islands centered at lon = 0° and lon = ±180°.
        let w = 128;
        let h = 64;
        let mut g_prime = Grid::new(w, h, -800.0_f32).expect("grid");
        let mut g_anti = Grid::new(w, h, -800.0_f32).expect("grid");

        for y in 22..42 {
            for dx in -12_isize..=12 {
                let r = (dx as f32).hypot(y as f32 - 32.0);
                if r < 11.0 {
                    let elev = 100.0 + (11.0 - r) * 320.0;
                    let x_prime = (64 + dx).cast_unsigned();
                    let x_anti = (dx.rem_euclid(w.cast_signed())).cast_unsigned();
                    *g_prime.get_mut(x_prime, y) = elev;
                    *g_anti.get_mut(x_anti, y) = elev;
                }
            }
        }

        let cfg = ErosionPreset::Mature.config();
        erode_global(&mut g_prime, 0.0, &cfg, None, &mut NoopErosionObserver).expect("prime");
        erode_global(&mut g_anti, 0.0, &cfg, None, &mut NoopErosionObserver).expect("anti");

        for y in 0..h {
            for x in 0..w {
                let shifted_x = (x + w / 2) % w;
                let a = *g_prime.get(shifted_x, y);
                let b = *g_anti.get(x, y);
                assert!(
                    (a - b).abs() < 1.0e-3,
                    "longitude periodicity broken at ({x}, {y}): {a} vs {b}"
                );
            }
        }
    }

    #[test]
    fn cancellation_aborts_cleanly_without_modifying_grid() {
        struct CancelImmediately;
        impl ErosionObserver for CancelImmediately {
            fn is_cancelled(&self) -> bool {
                true
            }
        }
        let mut g = Grid::new(64, 32, 500.0_f32).expect("grid");
        let before = g.clone();
        let res = erode_global(
            &mut g,
            0.0,
            &GlobalErosionConfig::default(),
            None,
            &mut CancelImmediately,
        );
        assert_eq!(res, Err(EngineError::Cancelled));
        assert_eq!(g.as_slice(), before.as_slice());
    }
}
