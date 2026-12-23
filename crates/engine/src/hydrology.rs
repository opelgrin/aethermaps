//! Stage 1.5 (Part 2) — Monthly soil moisture bucket, Barnes (2014) Priority-Flood depression
//! filling, emergent endorheic vs. freshwater lakes, and spherical D8 river discharge routing.
//!
//! Consumes only the solver-agnostic [`SimClimate`] output contract, [`PlanetParams`], and an
//! edit-grid effective elevation raster (`>= 0.0 m` land, `< 0.0 m` ocean). Streams monthly
//! temperature and Smith–Barstad precipitation one month at a time so peak memory stays bounded
//! even at `4096×2048`.

use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap, VecDeque};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::climate::{
    DAYS_PER_YEAR, MONTHS_PER_YEAR, SECONDS_PER_DAY, SimClimate, apply_lapse_rate_c,
};
use crate::error::EngineError;
use crate::grid::{BilinearStencil, Grid, lat_deg_for_row, lon_deg_for_col, to_f32};
use crate::lakes::{LakeCellSample, SimLakes};
use crate::math::cell_u32;
use crate::params::PlanetParams;
use crate::solar::solar_declination_rad;
use crate::water_balance::{
    DEFAULT_DIRECT_STORMFLOW_FRACTION, DEFAULT_SOIL_CAPACITY_MM, SoilBucketParams,
    extraterrestrial_radiation_mj_m2_day, oudin_pet_month_mm, step_soil_bucket,
};

mod outlets;

pub(crate) use outlets::OutletCut;
use outlets::{Overflow, RoutedPass, cut_outlets};

/// Seconds per year (`365 × 86,400`).
const SECONDS_PER_YEAR: f64 = DAYS_PER_YEAR * SECONDS_PER_DAY;

/// Default minimum river discharge (`m³/s`) for extracted river networks, masks, and renders.
pub const DEFAULT_RIVER_MIN_DISCHARGE_M3PS: f32 = 600.0;

/// Sentinel value in `flow_dir` marking an ocean cell or a terminal endorheic lake sink.
pub const FLOW_DIR_SINK: u8 = 255;

/// Sentinel value in `downstream_idx` marking an ocean cell or a terminal endorheic lake sink.
const NO_DOWNSTREAM: u32 = u32::MAX;
/// Temporary unvisited marker used inside `reroute_endorheic_basin_inward`.
const BASIN_UNVISITED: u32 = u32::MAX - 1;

/// 8-connected D8 neighbor offsets `(dx, dy)` in clockwise order starting from North.
///
/// Remember universal grid orientation: `y = 0` is North (`+90°`), `y = height - 1` is South.
pub const D8_OFFSETS: [(isize, isize); 8] = [
    (0, -1),  // 0: N
    (1, -1),  // 1: NE
    (1, 0),   // 2: E
    (1, 1),   // 3: SE
    (0, 1),   // 4: S
    (-1, 1),  // 5: SW
    (-1, 0),  // 6: W
    (-1, -1), // 7: NW
];

/// Lake classification per cell (`0 = None`, `1 = Freshwater`, `2 = Endorheic`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum LakeKind {
    /// Dry land or open ocean (not an inland lake).
    None = 0,
    /// Exorheic freshwater lake filled to its spill lip with river outflow toward the ocean.
    Freshwater = 1,
    /// Closed-basin (endorheic) salt/inland lake balanced by surface evaporation below spill height.
    Endorheic = 2,
}

impl LakeKind {
    /// Converts a raw `u8` lake mask value into [`LakeKind`].
    #[must_use]
    pub const fn from_id(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::None),
            1 => Some(Self::Freshwater),
            2 => Some(Self::Endorheic),
            _ => None,
        }
    }

    /// Returns the numeric `u8` mask ID (`0..=2`).
    #[must_use]
    pub const fn id(self) -> u8 {
        self as u8
    }
}

/// Physical configuration for Stage 1.5 hydrology & lake equilibrium (parameterized in SI units).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HydrologyConfig {
    /// Root-zone soil water storage capacity (`mm`).
    pub soil_capacity_mm: f64,
    /// Direct surface stormflow fraction of wet-month precipitation surplus `(P - PET)+`.
    pub direct_stormflow_fraction: f64,
    /// Open-water lake evaporation multiplier relative to reference Oudin PET (`~1.15`).
    pub open_water_evap_factor: f64,
    /// Minimum depression depth (`m`) required to classify a pit as a visible lake rather than
    /// micro-relief noise.
    pub min_lake_depth_m: f32,
    /// Minimum standing lake surface area (`km²`) required to classify a depression as a lake.
    pub min_lake_area_km2: f64,
    /// Length (`km`) of barrier that a lake outlet of `1000 m³/s` has cut through over the age of
    /// the landscape; scales with the square root of discharge. `0` keeps every barrier.
    pub outlet_retreat_km: f64,
    /// Deepest gorge (`m`) an outlet cuts below the original terrain.
    pub max_outlet_incision_m: f32,
}

impl Default for HydrologyConfig {
    fn default() -> Self {
        Self {
            soil_capacity_mm: DEFAULT_SOIL_CAPACITY_MM,
            direct_stormflow_fraction: DEFAULT_DIRECT_STORMFLOW_FRACTION,
            open_water_evap_factor: 1.15,
            min_lake_depth_m: 25.0,
            min_lake_area_km2: 8_000.0,
            outlet_retreat_km: 200.0,
            max_outlet_incision_m: 300.0,
        }
    }
}

impl HydrologyConfig {
    /// Extracts the shared root-zone soil-bucket parameters from this hydrology config.
    #[inline]
    #[must_use]
    pub(crate) const fn soil_bucket_params(&self) -> SoilBucketParams {
        SoilBucketParams {
            soil_capacity_mm: self.soil_capacity_mm,
            direct_stormflow_fraction: self.direct_stormflow_fraction,
        }
    }
}

/// Summary diagnostics emitted by [`compute_hydrology`] for validation and UI inspection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HydrologyStats {
    /// Number of exorheic freshwater lakes.
    pub freshwater_lake_count: usize,
    /// Number of emergent endorheic (closed-basin) lakes.
    pub endorheic_lake_count: usize,
    /// Total spherical surface area of freshwater lakes (`km²`).
    pub freshwater_lake_area_km2: f64,
    /// Total spherical surface area of endorheic lakes (`km²`).
    pub endorheic_lake_area_km2: f64,
    /// Peak volumetric river discharge anywhere on the grid (`m³/s`).
    pub max_discharge_m3ps: f32,
    /// Global sum of local land runoff (`m³/s`).
    pub total_runoff_m3ps: f64,
    /// Total river discharge reaching ocean cells (`m³/s`).
    pub ocean_outflow_m3ps: f64,
    /// Total net water evaporated from lake surfaces & dry closed basins (`m³/s`).
    pub lake_evap_m3ps: f64,
}

/// A single contiguous river polyline split cleanly at the `±180°` antimeridian.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RiverPolyline {
    /// Ordered vertices `[lon_deg, lat_deg, discharge_m3ps]` from upstream to downstream.
    pub vertices: Vec<[f32; 3]>,
}

/// Extracted vector river network ready for 2D/3D GPU ribbon rendering and JSON export.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RiverNetwork {
    /// Minimum discharge threshold (`m³/s`) used to filter river cells.
    pub min_discharge_m3ps: f32,
    /// Peak discharge (`m³/s`) across the full hydrology grid (for width normalization).
    pub max_discharge_m3ps: f32,
    /// Contiguous mainstem and tributary polylines.
    pub polylines: Vec<RiverPolyline>,
}

/// Complete edit-grid hydrology, lake, and river network outputs.
#[derive(Debug, Clone, PartialEq)]
pub struct HydrologyMaps {
    /// Annual Smith–Barstad downscaled precipitation (`mm/yr`, `>= 0.0`, ocean cells included).
    pub annual_precip_mm: Grid<f32>,
    /// Annual potential evapotranspiration (`mm/yr`, `>= 0.0`, `0.0` on ocean).
    pub annual_pet_mm: Grid<f32>,
    /// Annual local runoff (`mm/yr`, `>= 0.0`, `0.0` on ocean).
    pub annual_runoff_mm: Grid<f32>,
    /// Mean annual normalized soil moisture (`0.0..=1.0`, `0.0` on ocean).
    pub mean_soil_moisture: Grid<f32>,
    /// Volumetric river discharge (`m³/s`, `>= 0.0`, `0.0` on ocean).
    pub discharge_m3ps: Grid<f32>,
    /// D8 downstream neighbor index (`0..8` clockwise from North, `255` = ocean or endorheic sink).
    pub flow_dir: Grid<u8>,
    /// Lake mask (`0 = None`, `1 = Freshwater`, `2 = Endorheic`).
    pub lake_mask: Grid<u8>,
    /// Standing water depth above terrain inside lakes (`m`, `>= 0.0`).
    pub lake_depth_m: Grid<f32>,
    /// Annual evaporation of every lake cell, feeding [`Self::sim_lakes`].
    pub(crate) lake_evap: Vec<LakeCellEvap>,
    /// Gorges that lake outlets cut below the terrain, reusable as a head start when routing the
    /// same terrain under a slightly different climate.
    pub(crate) outlet_cuts: Vec<OutletCut>,
    /// Mass-balance and lake/river summary statistics.
    pub stats: HydrologyStats,
}

/// Annual evaporation (`mm/yr`) from edit-grid lake cell `idx`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LakeCellEvap {
    idx: u32,
    evap_mm_yr: f32,
}

impl HydrologyMaps {
    /// Aggregates the lakes onto a `(sim_w, sim_h)` climate grid; `None` in a world without lakes.
    /// `edit_effective_elev_m` must be the terrain these maps were routed over.
    pub fn sim_lakes(
        &self,
        edit_effective_elev_m: &Grid<f32>,
        (sim_w, sim_h): (usize, usize),
    ) -> Result<Option<SimLakes>, EngineError> {
        let w = edit_effective_elev_m.width();
        let (elev_s, depth_s) = (
            edit_effective_elev_m.as_slice(),
            self.lake_depth_m.as_slice(),
        );
        let cells = self.lake_evap.iter().map(|cell| {
            let i = cell.idx as usize;
            LakeCellSample {
                x: i % w,
                y: i / w,
                surface_elev_m: f64::from(elev_s[i] + depth_s[i]),
                depth_m: f64::from(depth_s[i]),
                evap_mm_yr: f64::from(cell.evap_mm_yr),
            }
        });
        SimLakes::aggregate(cells, edit_effective_elev_m, (sim_w, sim_h))
    }

    /// Terrain with every lake filled to its water surface (`m`), i.e. the elevation the air above
    /// each cell actually sees.
    #[must_use]
    pub fn water_surface_elev_m(&self, edit_effective_elev_m: &Grid<f32>) -> Grid<f32> {
        let mut surface = edit_effective_elev_m.clone();
        let (surface_s, depth_s) = (surface.as_mut_slice(), self.lake_depth_m.as_slice());
        for cell in &self.lake_evap {
            let i = cell.idx as usize;
            surface_s[i] += depth_s[i];
        }
        surface
    }

    /// Verifies that all hydrology rasters match `(width, height)`, contain finite non-negative
    /// values, use valid D8/lake codes, and conserve global water within `1%` relative tolerance.
    #[must_use]
    pub fn is_valid_for(&self, width: usize, height: usize) -> bool {
        let nonneg_f32 = |g: &Grid<f32>| {
            g.width() == width
                && g.height() == height
                && g.as_slice().iter().all(|&v| v.is_finite() && v >= 0.0)
        };
        let soil_ok = self.mean_soil_moisture.width() == width
            && self.mean_soil_moisture.height() == height
            && self
                .mean_soil_moisture
                .as_slice()
                .iter()
                .all(|&v| v.is_finite() && (0.0..=1.001).contains(&v));
        let dir_ok = self.flow_dir.width() == width
            && self.flow_dir.height() == height
            && self
                .flow_dir
                .as_slice()
                .iter()
                .all(|&d| d < 8 || d == FLOW_DIR_SINK);
        let lake_ok = self.lake_mask.width() == width
            && self.lake_mask.height() == height
            && self.lake_mask.as_slice().iter().all(|&id| id <= 2);

        let balance_ok = if self.stats.total_runoff_m3ps > 1.0 {
            let accounted = self.stats.ocean_outflow_m3ps + self.stats.lake_evap_m3ps;
            ((accounted - self.stats.total_runoff_m3ps).abs() / self.stats.total_runoff_m3ps) < 0.02
        } else {
            true
        };

        nonneg_f32(&self.annual_precip_mm)
            && nonneg_f32(&self.annual_pet_mm)
            && nonneg_f32(&self.annual_runoff_mm)
            && nonneg_f32(&self.discharge_m3ps)
            && nonneg_f32(&self.lake_depth_m)
            && soil_ok
            && dir_ok
            && lake_ok
            && balance_ok
    }

    /// Extracts contiguous river mainstem & tributary polylines above `min_discharge_m3ps` (`m³/s`),
    /// cleanly split at the `±180°` antimeridian with light interior smoothing so D8 rivers render
    /// smoothly on both 2D equirectangular and 3D spherical globe canvases.
    #[must_use]
    pub fn extract_river_polylines(&self, min_discharge_m3ps: f32) -> RiverNetwork {
        let threshold = min_discharge_m3ps.max(1.0);
        let w = self.discharge_m3ps.width();
        let h = self.discharge_m3ps.height();
        let total = w * h;
        let q_s = self.discharge_m3ps.as_slice();
        let dir_s = self.flow_dir.as_slice();
        let lake_s = self.lake_mask.as_slice();

        let is_river = |idx: usize| q_s[idx] >= threshold && lake_s[idx] == 0 && dir_s[idx] < 8;

        let downstream_of = |idx: usize| -> Option<usize> {
            let dir = usize::from(dir_s[idx]);
            if dir >= D8_OFFSETS.len() {
                return None;
            }
            d8_neighbor(idx % w, idx / w, dir, w, h).map(|(nx, ny)| ny * w + nx)
        };

        // Track the dominant (highest-discharge) upstream river cell entering each river cell
        // so mainstems form single continuous polylines while tributaries terminate cleanly on
        // the confluence vertex.
        // Use u32 sentinel (`u32::MAX`) instead of Option<usize> (4x smaller at 4096×2048: 33 MB vs 134 MB).
        let mut primary_upstream: Vec<u32> = vec![u32::MAX; total];
        for idx in 0..total {
            if !is_river(idx) {
                continue;
            }
            let Some(next) = downstream_of(idx) else {
                continue;
            };
            if !is_river(next) {
                continue;
            }
            let prev = primary_upstream[next];
            let replace = prev == u32::MAX || q_s[idx] > q_s[prev as usize];
            if replace {
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "edit grid cell indices fit in u32"
                )]
                {
                    primary_upstream[next] = idx as u32;
                }
            }
        }

        let cell_vertex = |idx: usize, q_override: Option<f32>| -> [f32; 3] {
            let x = idx % w;
            let y = idx / w;
            let lon = to_f32(self.discharge_m3ps.lon_deg(x));
            let lat = to_f32(self.discharge_m3ps.lat_deg(y));
            [lon, lat, q_override.unwrap_or(q_s[idx])]
        };

        let mut polylines = Vec::new();
        for start in 0..total {
            if !is_river(start) || primary_upstream[start] != u32::MAX {
                continue;
            }

            let mut current_seg: Vec<[f32; 3]> = Vec::new();
            let mut cur = start;
            let mut steps = 0_usize;
            current_seg.push(cell_vertex(cur, None));

            while let Some(next) = downstream_of(cur) {
                steps += 1;
                if steps > total {
                    break;
                }
                let next_is_river = is_river(next);
                let v_prev = *current_seg.last().unwrap_or(&cell_vertex(cur, None));
                // Keep discharge continuous at the mouth cell (ocean/lake cell has q=0).
                let v_next = cell_vertex(next, (!next_is_river).then_some(q_s[cur]));

                let dlon = v_next[0] - v_prev[0];
                if dlon.abs() > 180.0 {
                    split_antimeridian_segment(&mut polylines, &mut current_seg, v_prev, v_next);
                } else {
                    current_seg.push(v_next);
                }

                let cur_u32 = cell_u32(cur);
                if !next_is_river || primary_upstream[next] != cur_u32 {
                    break;
                }
                cur = next;
            }

            push_smoothed_polyline(&mut polylines, current_seg);
        }

        RiverNetwork {
            min_discharge_m3ps: threshold,
            max_discharge_m3ps: self.stats.max_discharge_m3ps,
            polylines,
        }
    }
}

/// Splits a river segment crossing the `±180°` antimeridian, pushing the completed segment and
/// starting a fresh segment on the opposite side of the wrap.
fn split_antimeridian_segment(
    polylines: &mut Vec<RiverPolyline>,
    current_seg: &mut Vec<[f32; 3]>,
    v_prev: [f32; 3],
    v_next: [f32; 3],
) {
    let dlon = v_next[0] - v_prev[0];
    let edge_lon = if dlon > 180.0 { -180.0_f32 } else { 180.0_f32 };
    let wrapped_next_lon = if dlon > 180.0 {
        v_next[0] - 360.0
    } else {
        v_next[0] + 360.0
    };
    let denom = wrapped_next_lon - v_prev[0];
    let t = if denom.abs() > 1e-6 {
        ((edge_lon - v_prev[0]) / denom).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let cross_lat = v_prev[1] + (v_next[1] - v_prev[1]) * t;
    let cross_q = v_prev[2] + (v_next[2] - v_prev[2]) * t;

    current_seg.push([edge_lon, cross_lat, cross_q]);
    let finished = std::mem::replace(current_seg, vec![[-edge_lon, cross_lat, cross_q], v_next]);
    push_smoothed_polyline(polylines, finished);
}

/// Applies one light 3-point smoothing pass to interior vertices (anchoring endpoints) to reduce
/// D8 grid stair-stepping before pushing a valid polyline.
fn push_smoothed_polyline(out: &mut Vec<RiverPolyline>, mut vertices: Vec<[f32; 3]>) {
    if vertices.len() < 2 {
        return;
    }
    if vertices.len() >= 3 {
        let mut smoothed = vertices.clone();
        for i in 1..vertices.len() - 1 {
            smoothed[i][0] =
                0.25 * vertices[i - 1][0] + 0.5 * vertices[i][0] + 0.25 * vertices[i + 1][0];
            smoothed[i][1] =
                0.25 * vertices[i - 1][1] + 0.5 * vertices[i][1] + 0.25 * vertices[i + 1][1];
        }
        vertices = smoothed;
    }
    out.push(RiverPolyline { vertices });
}

/// Computes full edit-grid hydrology (soil moisture bucket, Priority-Flood depression filling,
/// emergent endorheic & freshwater lakes, and spherical D8 river discharge) using default settings.
pub fn compute_hydrology(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
    params: &PlanetParams,
) -> Result<HydrologyMaps, EngineError> {
    compute_hydrology_with_config(
        climate,
        edit_effective_elev_m,
        params,
        &HydrologyConfig::default(),
    )
}

/// Computes full edit-grid hydrology with explicit [`HydrologyConfig`].
///
/// When edit-grid classification is also needed, prefer
/// [`compute_edit_products_with_config`](crate::compute_edit_products_with_config), which shares
/// a single monthly downscale pass between both products.
pub fn compute_hydrology_with_config(
    climate: &SimClimate,
    edit_effective_elev_m: &Grid<f32>,
    params: &PlanetParams,
    cfg: &HydrologyConfig,
) -> Result<HydrologyMaps, EngineError> {
    let mut water = WaterBalanceAccumulator::new(climate, edit_effective_elev_m, params, cfg)?;
    crate::edit_products::stream_downscaled_months(
        climate,
        edit_effective_elev_m,
        false,
        |month, t, p| {
            water.push_month(month, edit_effective_elev_m, t, p);
        },
    )?;
    route_hydrology_from_water_balance(edit_effective_elev_m, water.finish()?, cfg, Vec::new())
}

/// Intermediate edit-grid annual water-balance outputs before D8 routing.
#[derive(Debug)]
pub(crate) struct WaterBalanceGrids {
    pub(crate) annual_precip_mm: Grid<f32>,
    pub(crate) annual_pet_mm: Grid<f32>,
    pub(crate) annual_runoff_mm: Grid<f32>,
    pub(crate) mean_soil_moisture: Grid<f32>,
    /// Climate for re-evaluating PET at a lake's water surface; `None` uses `annual_pet_mm` as is.
    pub(crate) open_water: Option<OpenWaterClimate>,
}

/// Compact sim-grid climate (`< 1 MB` at `180×90`) for evaluating PET at a lake's water surface.
///
/// `annual_pet_mm` is downscaled to the terrain, which under a lake is its bed: hundreds of metres
/// lower, and therefore warmer, than the water that actually evaporates.
#[derive(Debug, Clone)]
pub(crate) struct OpenWaterClimate {
    sealevel_temp_monthly_c: [Grid<f32>; MONTHS_PER_YEAR],
    lapse_rate_c_per_m: f32,
    dec_by_month: [f64; MONTHS_PER_YEAR],
}

impl OpenWaterClimate {
    pub(crate) fn new(climate: &SimClimate, dec_by_month: [f64; MONTHS_PER_YEAR]) -> Self {
        Self {
            sealevel_temp_monthly_c: climate.temperature.sealevel_temp_monthly_c.clone(),
            lapse_rate_c_per_m: climate.temperature.lapse_rate_c_per_m,
            dec_by_month,
        }
    }

    /// Annual Oudin PET (`mm/yr`) at `(lat_deg, lon_deg)` for a surface at `surface_elev_m`.
    fn annual_pet_mm(&self, lat_deg: f64, lon_deg: f64, surface_elev_m: f32) -> f64 {
        let stencil = self.sealevel_temp_monthly_c[0].bilinear_stencil(lat_deg, lon_deg);
        self.sealevel_temp_monthly_c
            .iter()
            .zip(&self.dec_by_month)
            .map(|(sealevel_c, &dec_rad)| {
                let temp_c = apply_lapse_rate_c(
                    sealevel_c.sample_stencil(stencil),
                    surface_elev_m,
                    self.lapse_rate_c_per_m,
                );
                let re = extraterrestrial_radiation_mj_m2_day(lat_deg.to_radians(), dec_rad);
                oudin_pet_month_mm(f64::from(temp_c), re)
            })
            .sum()
    }
}

/// Per-cell root-zone soil bucket state and running annual water-balance sums (`mm`).
#[derive(Debug, Clone, Copy, Default)]
#[expect(
    clippy::struct_field_names,
    reason = "explicit physical unit suffix (_mm) per repo convention"
)]
pub(crate) struct WaterBalanceCell {
    storage_mm: f64,
    sum_precip_mm: f64,
    sum_pet_mm: f64,
    sum_runoff_mm: f64,
    sum_storage_mm: f64,
}

/// Edit-grid soil-moisture bucket and annual water-balance sums, fed one downscaled month at a
/// time (avoids holding 12 full-res grids in RAM).
pub(crate) struct WaterBalanceAccumulator {
    width: usize,
    height: usize,
    cfg: HydrologyConfig,
    dec_by_month: [f64; MONTHS_PER_YEAR],
    open_water: OpenWaterClimate,
    cells: Vec<WaterBalanceCell>,
}

/// Land-weighted bilinear sample of sim-grid soil storage (`mm`) using a precomputed stencil.
#[inline]
fn land_weighted_storage_stencil(
    storage_mm: &Grid<f32>,
    land_weight: &Grid<f32>,
    sim_stencil: BilinearStencil,
    fallback_mm: f64,
) -> f64 {
    let land_w = f64::from(land_weight.sample_stencil(sim_stencil));
    if land_w > 1.0e-6 {
        f64::from(storage_mm.sample_stencil(sim_stencil)) / land_w
    } else {
        fallback_mm
    }
}

/// Land-weighted bilinear sample of sim-grid soil storage (`mm`) at `(lat_deg, lon_deg)`.
///
/// `storage_mm` must hold `0.0` on sim ocean cells and `land_weight` must be `1.0` on land and
/// `0.0` on ocean, so `sample(storage) / sample(land_weight)` is the bilinear blend over land
/// corners only. Returns `fallback_mm` when no land corner contributes.
#[cfg(test)]
fn land_weighted_storage_mm(
    storage_mm: &Grid<f32>,
    land_weight: &Grid<f32>,
    lat_deg: f64,
    lon_deg: f64,
    fallback_mm: f64,
) -> f64 {
    land_weighted_storage_stencil(
        storage_mm,
        land_weight,
        storage_mm.bilinear_stencil(lat_deg, lon_deg),
        fallback_mm,
    )
}

/// Per-month constants needed to advance one row of [`WaterBalanceCell`]s.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WaterBalanceMonth {
    dec_rad: f64,
    cfg: HydrologyConfig,
}

/// Compact sim-grid soil-storage spinup state (`< 0.3 ms`, `< 200 KB`) used to seed edit-grid
/// land cells with accurate Jan-1 soil storage without allocating full-grid accumulators.
pub(crate) struct WaterBalanceSpinup {
    sim_init_grid: Grid<f32>,
    sim_land_weight: Grid<f32>,
    pub(crate) dec_by_month: [f64; MONTHS_PER_YEAR],
    fallback_storage_mm: f64,
    soil_capacity_mm: f64,
}

impl WaterBalanceSpinup {
    /// Runs a 2-year periodic soil-moisture spin-up on the tiny simulation grid (`< 0.3 ms`).
    pub(crate) fn new(
        climate: &SimClimate,
        params: &PlanetParams,
        cfg: &HydrologyConfig,
    ) -> Result<Self, EngineError> {
        let sw = climate.sim_elevation_m.width();
        let sh = climate.sim_elevation_m.height();
        let sn = sw * sh;
        let sim_mask = climate.ocean_mask.as_slice();

        let mut dec_by_month = [0.0_f64; MONTHS_PER_YEAR];
        for (m, dec) in dec_by_month.iter_mut().enumerate() {
            // Astronomical insolation has zero thermal lag (`lag_days = 0.0`).
            *dec = solar_declination_rad(m, params.axial_tilt_deg, 0.0);
        }

        let mut sim_storage = vec![cfg.soil_capacity_mm * 0.5; sn];
        for _year in 0..2 {
            for (m, &dec_rad) in dec_by_month.iter().enumerate() {
                let t_s = climate.temperature.surface_temp_monthly_c[m].as_slice();
                let p_s = climate.moisture.precip_synoptic_monthly_mm[m].as_slice();
                for y in 0..sh {
                    let re = extraterrestrial_radiation_mj_m2_day(
                        climate.sim_elevation_m.lat_deg(y).to_radians(),
                        dec_rad,
                    );
                    let row_off = y * sw;
                    for x in 0..sw {
                        let idx = row_off + x;
                        if sim_mask[idx] == 0 {
                            let pet = oudin_pet_month_mm(f64::from(t_s[idx]), re);
                            let _ = step_soil_bucket(
                                &mut sim_storage[idx],
                                f64::from(p_s[idx]),
                                pet,
                                cfg.soil_bucket_params(),
                            );
                        } else {
                            sim_storage[idx] = 0.0;
                        }
                    }
                }
            }
        }
        let sim_init_grid = Grid::from_vec(sw, sh, sim_storage.into_iter().map(to_f32).collect())?;
        let sim_land_weight = climate.ocean_mask.map(|&is_ocean| f32::from(is_ocean == 0));

        Ok(Self {
            sim_init_grid,
            sim_land_weight,
            dec_by_month,
            fallback_storage_mm: cfg.soil_capacity_mm * 0.5,
            soil_capacity_mm: cfg.soil_capacity_mm,
        })
    }

    /// Seeds one edit-grid land cell's Jan-1 soil water storage (`mm`) using a precomputed
    /// sim-grid [`BilinearStencil`].
    #[inline]
    #[must_use]
    pub(crate) fn seed_land_storage_stencil(&self, sim_stencil: BilinearStencil) -> f64 {
        land_weighted_storage_stencil(
            &self.sim_init_grid,
            &self.sim_land_weight,
            sim_stencil,
            self.fallback_storage_mm,
        )
        .clamp(0.0, self.soil_capacity_mm)
    }

    /// Seeds one edit-grid land cell's Jan-1 soil water storage (`mm`) by land-weighted bilinear
    /// interpolation of the spun-up sim grid.
    #[inline]
    #[must_use]
    pub(crate) fn seed_land_storage_mm(&self, lat_deg: f64, lon_deg: f64) -> f64 {
        self.seed_land_storage_stencil(self.sim_init_grid.bilinear_stencil(lat_deg, lon_deg))
    }
}

impl WaterBalanceAccumulator {
    /// Runs a 2-year periodic soil-moisture spin-up on the tiny simulation grid (`< 0.3 ms`) to
    /// obtain accurate Jan-1 initial soil storage, then seeds every edit-grid land cell from it.
    pub(crate) fn new(
        climate: &SimClimate,
        edit_effective_elev_m: &Grid<f32>,
        params: &PlanetParams,
        cfg: &HydrologyConfig,
    ) -> Result<Self, EngineError> {
        let spinup = WaterBalanceSpinup::new(climate, params, cfg)?;
        let w = edit_effective_elev_m.width();
        let h = edit_effective_elev_m.height();
        let elev_s = edit_effective_elev_m.as_slice();
        let mut cells = vec![WaterBalanceCell::default(); w * h];
        cells
            .par_chunks_exact_mut(w)
            .enumerate()
            .for_each(|(y, row)| {
                let lat = edit_effective_elev_m.lat_deg(y);
                let elev_row = &elev_s[y * w..(y + 1) * w];
                for (x, (cell, &elev_m)) in row.iter_mut().zip(elev_row).enumerate() {
                    if elev_m >= 0.0 {
                        let lon = edit_effective_elev_m.lon_deg(x);
                        cell.storage_mm = spinup.seed_land_storage_mm(lat, lon);
                    }
                }
            });

        Ok(Self {
            width: w,
            height: h,
            cfg: *cfg,
            dec_by_month: spinup.dec_by_month,
            open_water: OpenWaterClimate::new(climate, spinup.dec_by_month),
            cells,
        })
    }

    /// Splits out month `month`'s row-update constants and the mutable per-cell state (row-major),
    /// for fused multi-product streaming passes.
    pub(crate) fn month_cells_mut(
        &mut self,
        month: usize,
    ) -> (WaterBalanceMonth, &mut [WaterBalanceCell]) {
        let ctx = WaterBalanceMonth {
            dec_rad: self.dec_by_month[month],
            cfg: self.cfg,
        };
        (ctx, &mut self.cells)
    }

    /// Advances every cell by month `month` from full-grid downscaled temperature (`°C`) and
    /// precipitation (`mm/month`) slices.
    pub(crate) fn push_month(
        &mut self,
        month: usize,
        edit_effective_elev_m: &Grid<f32>,
        temp_c: &[f32],
        precip_mm: &[f32],
    ) {
        let w = self.width;
        let elev_s = edit_effective_elev_m.as_slice();
        let (ctx, cells) = self.month_cells_mut(month);
        cells.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let span = y * w..(y + 1) * w;
            ctx.push_row(
                edit_effective_elev_m.lat_deg(y),
                row,
                &elev_s[span.clone()],
                &temp_c[span.clone()],
                &precip_mm[span],
            );
        });
    }

    /// Converts the 12-month sums into annual water-balance rasters.
    pub(crate) fn finish(self) -> Result<WaterBalanceGrids, EngineError> {
        let (w, h) = (self.width, self.height);
        let inv_soil_norm = 1.0 / (MONTHS_PER_YEAR as f64 * self.cfg.soil_capacity_mm.max(1.0));
        let cells = &self.cells;
        let collect = |f: &(dyn Fn(&WaterBalanceCell) -> f32 + Sync)| -> Vec<f32> {
            cells.par_iter().map(f).collect()
        };
        Ok(WaterBalanceGrids {
            annual_precip_mm: Grid::from_vec(w, h, collect(&|c| to_f32(c.sum_precip_mm)))?,
            annual_pet_mm: Grid::from_vec(w, h, collect(&|c| to_f32(c.sum_pet_mm)))?,
            annual_runoff_mm: Grid::from_vec(w, h, collect(&|c| to_f32(c.sum_runoff_mm)))?,
            mean_soil_moisture: Grid::from_vec(
                w,
                h,
                collect(&|c| to_f32((c.sum_storage_mm * inv_soil_norm).clamp(0.0, 1.0))),
            )?,
            open_water: Some(self.open_water),
        })
    }
}

impl WaterBalanceMonth {
    /// Advances one row at latitude `lat_deg`: precipitation sums on every cell (ocean
    /// included), soil bucket, PET, runoff, and storage sums on land only.
    #[inline]
    pub(crate) fn push_row(
        &self,
        lat_deg: f64,
        cells_row: &mut [WaterBalanceCell],
        elev_row_m: &[f32],
        temp_row_c: &[f32],
        precip_row_mm: &[f32],
    ) {
        let re = extraterrestrial_radiation_mj_m2_day(lat_deg.to_radians(), self.dec_rad);
        for (((cell, &elev_m), &t_c), &p) in cells_row
            .iter_mut()
            .zip(elev_row_m)
            .zip(temp_row_c)
            .zip(precip_row_mm)
        {
            let p_mm = f64::from(p).max(0.0);
            cell.sum_precip_mm += p_mm;
            if elev_m < 0.0 {
                continue;
            }
            let pet_mm = oudin_pet_month_mm(f64::from(t_c), re);
            let ro_mm = step_soil_bucket(
                &mut cell.storage_mm,
                p_mm,
                pet_mm,
                self.cfg.soil_bucket_params(),
            );
            cell.sum_pet_mm += pet_mm;
            cell.sum_runoff_mm += ro_mm;
            cell.sum_storage_mm += cell.storage_mm;
        }
    }
}

/// Priority-Flood heap entry ordered by ascending filled elevation, then cell index for exact
/// determinism across ties (`8` bytes per entry for cache-friendly heaps at 4K).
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
fn precompute_row_d8_distances(grid: &Grid<f32>) -> Vec<[f64; 8]> {
    let h = grid.height();
    let dy_m = grid.dy_m();
    (0..h)
        .map(|y| {
            let dx_row = grid.dx_m(y).max(1.0);
            let dx_n = if y > 0 {
                f64::midpoint(dx_row, grid.dx_m(y - 1).max(1.0))
            } else {
                dx_row
            };
            let dx_s = if y + 1 < h {
                f64::midpoint(dx_row, grid.dx_m(y + 1).max(1.0))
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

/// Wrapped D8 neighbors `(dir, neighbor_idx)` of flat row-major cell `(x, y)`, in direction order.
#[inline]
fn d8_neighbor_indices_xy(
    x: usize,
    y: usize,
    w: usize,
    h: usize,
) -> impl Iterator<Item = (usize, usize)> {
    (0..8).filter_map(move |dir| d8_neighbor(x, y, dir, w, h).map(|(nx, ny)| (dir, ny * w + nx)))
}

/// Wrapped D8 neighbors `(dir, neighbor_idx)` of flat row-major cell `idx`, in direction order.
#[inline]
fn d8_neighbor_indices(idx: usize, w: usize, h: usize) -> impl Iterator<Item = (usize, usize)> {
    d8_neighbor_indices_xy(idx % w, idx / w, w, h)
}

/// Narrows a D8 direction index (`0..8`) to its `u8` flow-direction code.
#[inline]
const fn d8_dir_code(dir: usize) -> u8 {
    debug_assert!(dir < 8);
    #[expect(clippy::cast_possible_truncation, reason = "D8 direction is in 0..8")]
    let code = dir as u8;
    code
}

/// Read-only edit-grid geometry shared by every hydrology routing stage.
struct RoutingGrid<'a> {
    /// Effective elevation (`m`, `< 0.0` is ocean), row-major.
    elev_s: &'a [f32],
    w: usize,
    h: usize,
    /// Spherical step distance (`m`) to each D8 neighbor, per row.
    row_d8_dist: Vec<[f64; 8]>,
    /// Spherical cell area (`m²`), per row.
    row_area_m2: Vec<f64>,
}

impl<'a> RoutingGrid<'a> {
    fn new(edit_effective_elev_m: &'a Grid<f32>) -> Self {
        let h = edit_effective_elev_m.height();
        Self {
            elev_s: edit_effective_elev_m.as_slice(),
            w: edit_effective_elev_m.width(),
            h,
            row_d8_dist: precompute_row_d8_distances(edit_effective_elev_m),
            row_area_m2: (0..h)
                .map(|y| edit_effective_elev_m.cell_area_m2(y))
                .collect(),
        }
    }

    const fn len(&self) -> usize {
        self.elev_s.len()
    }

    fn neighbors(&self, idx: usize) -> impl Iterator<Item = (usize, usize)> {
        d8_neighbor_indices(idx, self.w, self.h)
    }

    fn neighbors_xy(&self, x: usize, y: usize) -> impl Iterator<Item = (usize, usize)> {
        d8_neighbor_indices_xy(x, y, self.w, self.h)
    }

    /// Volumetric flow (`m³/s`) of `1 mm/yr` over one cell of row `y`.
    fn mm_yr_to_m3ps(&self, y: usize) -> f64 {
        1.0e-3 * self.row_area_m2[y] / SECONDS_PER_YEAR
    }

    fn cell_area_km2(&self, idx: usize) -> f64 {
        self.row_area_m2[idx / self.w] * 1.0e-6
    }
}

/// Core Barnes (2014) Priority-Flood + emergent endorheic lake equilibrium + spherical D8 routing.
///
/// Factored separately from [`WaterBalanceAccumulator`] so unit tests can directly verify
/// depression equilibrium, antimeridian river wrapping, and exact water mass conservation on
/// synthetic elevation + runoff + PET rasters. Each numbered stage is its own helper below;
/// transient buffers are dropped as soon as their last consumer finishes to keep `4096×2048` peak
/// RSS bounded.
pub(crate) fn route_hydrology_from_water_balance(
    edit_effective_elev_m: &Grid<f32>,
    wb: WaterBalanceGrids,
    cfg: &HydrologyConfig,
    mut outlet_cuts: Vec<OutletCut>,
) -> Result<HydrologyMaps, EngineError> {
    let WaterBalanceGrids {
        annual_precip_mm,
        annual_pet_mm,
        annual_runoff_mm,
        mean_soil_moisture,
        open_water,
    } = wb;
    let (w, h) = (
        edit_effective_elev_m.width(),
        edit_effective_elev_m.height(),
    );
    let climate = LakeClimateGrids {
        precip_s: annual_precip_mm.as_slice(),
        pet_s: annual_pet_mm.as_slice(),
        runoff_s: annual_runoff_mm.as_slice(),
        open_water: open_water.as_ref(),
    };
    let terrain_m = edit_effective_elev_m.as_slice();

    // Overflowing lakes cut their outlets; a cut can expose further sills behind it, so route
    // again over the cut surface until nothing changes.
    let mut cut_surface: Option<Grid<f32>> = None;
    lower_outlets(&mut cut_surface, edit_effective_elev_m, &outlet_cuts);
    let max_passes = if outlet_cuts.is_empty() {
        MAX_OUTLET_PASSES
    } else {
        REFINE_OUTLET_PASSES
    };
    let mut pass = 0;
    let (routing, lakes, discharge, total_runoff_m3ps) = loop {
        let surface_m = cut_surface.as_ref().unwrap_or(edit_effective_elev_m);
        let last = pass == max_passes || cfg.outlet_retreat_km <= 0.0;
        match route_once(surface_m, terrain_m, &climate, cfg, last) {
            RouteOutcome::Settled(result) => break *result,
            RouteOutcome::Cut(cuts) => {
                lower_outlets(&mut cut_surface, edit_effective_elev_m, &cuts);
                outlet_cuts.extend(cuts);
            }
        }
        pass += 1;
    };

    Ok(HydrologyMaps {
        annual_precip_mm,
        annual_pet_mm,
        annual_runoff_mm,
        mean_soil_moisture,
        discharge_m3ps: Grid::from_vec(w, h, discharge.discharge_m3ps)?,
        flow_dir: Grid::from_vec(w, h, routing.flow_dir)?,
        lake_mask: Grid::from_vec(w, h, lakes.lake_mask)?,
        lake_depth_m: Grid::from_vec(w, h, lakes.lake_depth_m)?,
        lake_evap: lakes.lake_evap,
        outlet_cuts,
        stats: HydrologyStats {
            freshwater_lake_count: lakes.freshwater_lake_count,
            endorheic_lake_count: lakes.endorheic_lake_count,
            freshwater_lake_area_km2: lakes.freshwater_lake_area_km2,
            endorheic_lake_area_km2: lakes.endorheic_lake_area_km2,
            max_discharge_m3ps: discharge.max_discharge_m3ps,
            total_runoff_m3ps,
            ocean_outflow_m3ps: discharge.ocean_outflow_m3ps,
            lake_evap_m3ps: discharge.lake_evap_m3ps,
        },
    })
}

/// Most times water is rerouted after cutting lake outlets. Three passes come within about 5% of the
/// settled lake area; the rest are small lakes nested behind several sills.
const MAX_OUTLET_PASSES: usize = 3;
/// The same limit when starting from the outlets of an earlier routing. Nested sills are already
/// exposed then, so one pass covers lakes whose outflow changed or that newly overflow.
const REFINE_OUTLET_PASSES: usize = 1;

/// Annual climate rasters driving lake balance and runoff.
struct LakeClimateGrids<'a> {
    precip_s: &'a [f32],
    pet_s: &'a [f32],
    runoff_s: &'a [f32],
    open_water: Option<&'a OpenWaterClimate>,
}

/// Applies `cuts` to `cut_surface`, which starts as a copy of `terrain` on the first cut.
fn lower_outlets(cut_surface: &mut Option<Grid<f32>>, terrain: &Grid<f32>, cuts: &[OutletCut]) {
    if cuts.is_empty() {
        return;
    }
    let surface_s = cut_surface
        .get_or_insert_with(|| terrain.clone())
        .as_mut_slice();
    for cut in cuts {
        let e = &mut surface_s[cut.idx as usize];
        *e = e.min(cut.level_m);
    }
}

enum RouteOutcome {
    /// Outlet cells to lower before routing again.
    Cut(Vec<OutletCut>),
    /// Routing, lakes, discharge, and total runoff (`m³/s`) over a settled surface.
    Settled(Box<(FlowRouting, LakeState, DischargeSummary, f64)>),
}

/// Routes water over `surface_m` (`terrain_m` with some lake outlets cut). Unless this is the
/// `last` pass, asks for a reroute when lakes cut their outlets further.
fn route_once(
    surface_m: &Grid<f32>,
    terrain_m: &[f32],
    climate: &LakeClimateGrids<'_>,
    cfg: &HydrologyConfig,
    last: bool,
) -> RouteOutcome {
    let grid = RoutingGrid::new(surface_m);
    // 1. Depression filling (ocean cells = outlets).
    let surface = priority_flood_fill(&grid);
    // 2. Cycle-free flat-aware D8 flow directions on the filled surface.
    let mut routing = compute_flow_directions(&grid, &surface);
    // 3. Group depressions into connected basins, then drop the filled surface (unless outlets
    //    still need it) before allocating runoff/discharge buffers.
    let mut basins = identify_depression_basins(&grid, &surface);
    let filled_m = (!last).then_some(surface.filled_m);
    // 4. Per-cell volumetric local runoff (`m³/s`).
    let (local_q_m3ps, total_runoff_m3ps) = compute_local_runoff_m3ps(&grid, climate.runoff_s);
    // 5. Initial exorheic flow accumulation (zero lake evaporation).
    let mut q_acc = accumulate_discharge_dag(grid.elev_s, &routing.downstream_idx, &local_q_m3ps);
    // 6. Emergent endorheic / exorheic lake balance (drops `q_acc` and `basins` right after).
    let lakes = resolve_depression_lakes(
        &grid,
        cfg,
        &LakeClimate {
            precip_s: climate.precip_s,
            pet_s: climate.pet_s,
            local_q_m3ps: &local_q_m3ps,
            open_water: climate.open_water,
        },
        &mut basins,
        &mut routing,
        &mut q_acc,
    );
    drop(q_acc);
    if let Some(filled_m) = filled_m {
        let cuts = cut_outlets(
            &RoutedPass {
                grid: &grid,
                filled_m: &filled_m,
                routing: &routing,
                depressions: &basins,
                lakes: &lakes,
            },
            terrain_m,
            cfg,
        );
        if !cuts.is_empty() {
            return RouteOutcome::Cut(cuts);
        }
    }
    drop(basins);
    // 7. Final mass-conserving discharge accumulation & scalar summary (reuses `local_q_m3ps`
    //    in-place and avoids dense `outflow`/`evaporated` buffers).
    let discharge = accumulate_and_summarize_discharge(
        grid.elev_s,
        &routing.downstream_idx,
        local_q_m3ps,
        &lakes.lake_mask,
        &lakes.freshwater_evap_sink_m3ps,
    );
    RouteOutcome::Settled(Box::new((routing, lakes, discharge, total_runoff_m3ps)))
}

/// Depression-filled surface produced by Priority-Flood.
struct FilledSurface {
    /// Elevation raised to each depression's spill lip (`m`, `>= elev`; ocean cells unchanged).
    filled_m: Vec<f32>,
    /// Breadth-first distance (cells) from a flat's spill edge, used to drain flats without cycles.
    flat_step: Vec<u32>,
}

/// Stage 1: Barnes (2014) Priority-Flood depression filling, seeded from coastal ocean cells
/// (or from the global minimum cell on an all-land world).
fn priority_flood_fill(grid: &RoutingGrid<'_>) -> FilledSurface {
    let elev_s = grid.elev_s;
    let n = grid.len();
    let w = grid.w;
    let h = grid.h;
    let mut visited = vec![false; n];
    let mut filled_m = elev_s.to_vec();
    let mut flat_step = vec![0_u32; n];
    let mut open: BinaryHeap<Reverse<FloodEntry>> = BinaryHeap::new();
    let mut pit_queue: VecDeque<u32> = VecDeque::new();

    let mut ocean_count = 0_usize;
    for y in 0..h {
        let row_off = y * w;
        for x in 0..w {
            let idx = row_off + x;
            let e = elev_s[idx];
            if e < 0.0 {
                visited[idx] = true;
                ocean_count += 1;
                // Only push coastal ocean cells (adjacent to land) to keep the min-heap compact.
                if grid.neighbors_xy(x, y).any(|(_, nb)| elev_s[nb] >= 0.0) {
                    open.push(Reverse(FloodEntry {
                        elev_m: e,
                        idx: cell_u32(idx),
                    }));
                }
            }
        }
    }

    // Fallback for an all-land world with zero ocean cells: seed the global minimum cell.
    if ocean_count == 0 && n > 0 {
        let mut min_idx = 0_usize;
        let mut min_e = elev_s[0];
        for (i, &e) in elev_s.iter().enumerate().skip(1) {
            if e < min_e {
                min_e = e;
                min_idx = i;
            }
        }
        visited[min_idx] = true;
        open.push(Reverse(FloodEntry {
            elev_m: min_e,
            idx: cell_u32(min_idx),
        }));
    }

    while !open.is_empty() || !pit_queue.is_empty() {
        let c_idx = if let Some(p_idx) = pit_queue.pop_front() {
            p_idx as usize
        } else if let Some(Reverse(entry)) = open.pop() {
            entry.idx as usize
        } else {
            break;
        };

        let c_fill = filled_m[c_idx];
        let c_step = flat_step[c_idx];
        for (_, n_idx) in grid.neighbors(c_idx) {
            if visited[n_idx] {
                continue;
            }
            visited[n_idx] = true;
            let ne = elev_s[n_idx];
            if ne <= c_fill {
                filled_m[n_idx] = c_fill;
                flat_step[n_idx] = c_step.saturating_add(1);
                pit_queue.push_back(cell_u32(n_idx));
            } else {
                filled_m[n_idx] = ne;
                flat_step[n_idx] = 0;
                open.push(Reverse(FloodEntry {
                    elev_m: ne,
                    idx: cell_u32(n_idx),
                }));
            }
        }
    }

    FilledSurface {
        filled_m,
        flat_step,
    }
}

/// D8 drainage graph (`FLOW_DIR_SINK` / `NO_DOWNSTREAM` on ocean cells and terminal sinks).
struct FlowRouting {
    flow_dir: Vec<u8>,
    downstream_idx: Vec<u32>,
}

/// Stage 2: cycle-free, flat-aware D8 flow directions on the filled surface.
fn compute_flow_directions(grid: &RoutingGrid<'_>, surface: &FilledSurface) -> FlowRouting {
    let n = grid.len();
    let w = grid.w;
    let mut flow_dir = vec![FLOW_DIR_SINK; n];
    let mut downstream_idx = vec![NO_DOWNSTREAM; n];

    flow_dir
        .par_chunks_mut(w)
        .zip(downstream_idx.par_chunks_mut(w))
        .zip(grid.row_d8_dist.par_iter())
        .enumerate()
        .for_each(|(y, ((dir_row, ds_row), dists))| {
            let row_off = y * w;
            for x in 0..w {
                let idx = row_off + x;
                if grid.elev_s[idx] < 0.0 {
                    continue;
                }
                if let Some((dir, ds)) = select_downstream_neighbor(grid, surface, x, y, idx, dists)
                {
                    dir_row[x] = dir;
                    ds_row[x] = cell_u32(ds);
                }
            }
        });

    FlowRouting {
        flow_dir,
        downstream_idx,
    }
}

/// Picks the D8 receiver `(dir, neighbor_idx)` of land cell `(x, y)` / `idx`, or `None` for a sink.
///
/// The receiver is always strictly lower in the lexicographic key
/// `(filled_m, flat_step, elev_m, idx)`, which keeps the drainage graph acyclic: the steepest
/// spherical slope among strictly downhill neighbors wins, else the smallest
/// `(flat_step, elev_m, dist_m, idx)` across the flat.
fn select_downstream_neighbor(
    grid: &RoutingGrid<'_>,
    surface: &FilledSurface,
    x: usize,
    y: usize,
    idx: usize,
    dists: &[f64; 8],
) -> Option<(u8, usize)> {
    let FilledSurface {
        filled_m,
        flat_step,
    } = surface;
    let elev_s = grid.elev_s;
    let f_c = filled_m[idx];
    let step_c = flat_step[idx];
    let e_c = elev_s[idx];

    let mut best_slope = 0.0_f64;
    let mut best_downhill: Option<(u8, usize)> = None;
    let mut best_flat_key = (u32::MAX, f32::INFINITY, f64::INFINITY, usize::MAX);
    let mut best_flat: Option<(u8, usize)> = None;

    for (dir, n_idx) in grid.neighbors_xy(x, y) {
        let dist_m = dists[dir];
        let f_n = filled_m[n_idx];
        match f_n.total_cmp(&f_c) {
            Ordering::Less => {
                let slope = f64::from(f_c - f_n) / dist_m;
                if slope > best_slope {
                    best_slope = slope;
                    best_downhill = Some((d8_dir_code(dir), n_idx));
                }
            }
            Ordering::Equal => {
                let n_step = flat_step[n_idx];
                let n_e = elev_s[n_idx];
                let strictly_lower = n_step
                    .cmp(&step_c)
                    .then_with(|| n_e.total_cmp(&e_c))
                    .then_with(|| n_idx.cmp(&idx))
                    .is_lt();
                if strictly_lower {
                    let is_better = n_step
                        .cmp(&best_flat_key.0)
                        .then_with(|| n_e.total_cmp(&best_flat_key.1))
                        .then_with(|| dist_m.total_cmp(&best_flat_key.2))
                        .then_with(|| n_idx.cmp(&best_flat_key.3))
                        .is_lt();
                    if is_better {
                        best_flat_key = (n_step, n_e, dist_m, n_idx);
                        best_flat = Some((d8_dir_code(dir), n_idx));
                    }
                }
            }
            Ordering::Greater => {}
        }
    }

    best_downhill.or(best_flat)
}

/// Stage 4: converts annual local runoff (`mm/yr`) into per-cell volumetric runoff (`m³/s`, zero
/// on ocean) in parallel over rows, returning `(local_q_m3ps, total_runoff_m3ps)`.
fn compute_local_runoff_m3ps(grid: &RoutingGrid<'_>, runoff_s: &[f32]) -> (Vec<f64>, f64) {
    let n = grid.len();
    let w = grid.w;
    let elev_s = grid.elev_s;
    let mut local_q_m3ps = vec![0.0_f64; n];

    // Reduce row totals deterministically in row order `0..h`.
    let row_totals: Vec<f64> = local_q_m3ps
        .par_chunks_exact_mut(w)
        .zip(grid.row_area_m2.par_iter())
        .enumerate()
        .map(|(y, (q_row, &area_m2))| {
            let mm_yr_to_m3ps = (1.0e-3 * area_m2) / SECONDS_PER_YEAR;
            let row_off = y * w;
            let elev_row = &elev_s[row_off..row_off + w];
            let ro_row = &runoff_s[row_off..row_off + w];
            let mut row_sum = 0.0_f64;
            for ((dst, &e), &ro) in q_row.iter_mut().zip(elev_row).zip(ro_row) {
                if e >= 0.0 {
                    let q = f64::from(ro).max(0.0) * mm_yr_to_m3ps;
                    *dst = q;
                    row_sum += q;
                }
            }
            row_sum
        })
        .collect();

    let total_runoff_m3ps: f64 = row_totals.into_iter().sum();
    (local_q_m3ps, total_runoff_m3ps)
}

struct DepressionBasin {
    id: u32,
    spill_elev_m: f32,
    max_depth_m: f32,
    max_step: u32,
    cells: Vec<u32>,
}

impl DepressionBasin {
    /// Water surface elevation (`m`) of a closed lake covering the `eq_count >= 1` deepest cells
    /// (`cells` sorted floor-upward).
    fn closed_lake_surface_m(&self, elev_s: &[f32], eq_count: usize) -> f32 {
        if eq_count < self.cells.len() {
            f32::midpoint(
                elev_s[self.cells[eq_count - 1] as usize],
                elev_s[self.cells[eq_count] as usize],
            )
        } else {
            self.spill_elev_m
        }
    }
}

/// Every filled depression on the edit grid.
struct DepressionBasins {
    /// Basin id per cell (`u32::MAX` outside any depression).
    basin_id: Vec<u32>,
    /// Basins ordered upstream to downstream (highest spill elevation first).
    basins: Vec<DepressionBasin>,
}

/// Stage 3: groups filled land cells into connected depression basins sharing one spill
/// elevation, ordered upstream to downstream.
fn identify_depression_basins(grid: &RoutingGrid<'_>, surface: &FilledSurface) -> DepressionBasins {
    let elev_s = grid.elev_s;
    let FilledSurface {
        filled_m,
        flat_step,
    } = surface;
    let n = grid.len();
    let mut basin_id = vec![u32::MAX; n];
    let mut basins: Vec<DepressionBasin> = Vec::new();
    let mut bfs: VecDeque<u32> = VecDeque::new();

    for i in 0..n {
        if elev_s[i] < 0.0 || basin_id[i] != u32::MAX || filled_m[i] <= elev_s[i] {
            continue;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "number of distinct basins fits well within u32"
        )]
        let bid = basins.len() as u32;
        let spill_elev_m = filled_m[i];
        let mut cells = Vec::new();
        let mut max_depth_m = 0.0_f32;
        let mut max_step = 0_u32;

        basin_id[i] = bid;
        bfs.push_back(cell_u32(i));
        while let Some(c_u32) = bfs.pop_front() {
            let c = c_u32 as usize;
            cells.push(c_u32);
            max_depth_m = max_depth_m.max(filled_m[c] - elev_s[c]);
            max_step = max_step.max(flat_step[c]);
            for (_, n_idx) in grid.neighbors(c) {
                if elev_s[n_idx] >= 0.0
                    && basin_id[n_idx] == u32::MAX
                    && filled_m[n_idx] > elev_s[n_idx]
                    && (filled_m[n_idx] - spill_elev_m).abs() < 1.0e-4
                {
                    basin_id[n_idx] = bid;
                    bfs.push_back(cell_u32(n_idx));
                }
            }
        }

        basins.push(DepressionBasin {
            id: bid,
            spill_elev_m,
            max_depth_m,
            max_step,
            cells,
        });
    }

    // Sort basins upstream-to-downstream (highest spill elevation first, tie-break by flat_step).
    basins.sort_by(|a, b| {
        b.spill_elev_m
            .total_cmp(&a.spill_elev_m)
            .then_with(|| b.max_step.cmp(&a.max_step))
            .then_with(|| a.id.cmp(&b.id))
    });

    DepressionBasins { basin_id, basins }
}

/// Lake rasters and tallies produced by the basin water-balance solve.
struct LakeState {
    lake_mask: Vec<u8>,
    lake_depth_m: Vec<f32>,
    /// Sparse lake evaporation (`m³/s`) debited at each freshwater lake's spill exit cells, where
    /// the whole lake's inflow has gathered (a lake cell's own flow may not cover its evaporation).
    freshwater_evap_sink_m3ps: HashMap<u32, f64>,
    lake_evap: Vec<LakeCellEvap>,
    overflows: Vec<Overflow>,
    freshwater_lake_count: usize,
    endorheic_lake_count: usize,
    freshwater_lake_area_km2: f64,
    endorheic_lake_area_km2: f64,
}

impl LakeState {
    fn new(n: usize) -> Self {
        Self {
            lake_mask: vec![LakeKind::None.id(); n],
            lake_depth_m: vec![0.0_f32; n],
            freshwater_evap_sink_m3ps: HashMap::new(),
            lake_evap: Vec::new(),
            overflows: Vec::new(),
            freshwater_lake_count: 0,
            endorheic_lake_count: 0,
            freshwater_lake_area_km2: 0.0,
            endorheic_lake_area_km2: 0.0,
        }
    }

    /// Floods an exorheic basin to its spill lip and debits the lake's evaporation from `exits`.
    /// Returns that total evaporation (`m³/s`).
    fn fill_freshwater_lake(
        &mut self,
        grid: &RoutingGrid<'_>,
        cfg: &HydrologyConfig,
        basin: &DepressionBasin,
        cell_evap_m3ps: &[f64],
        exits: &[SpillExit],
    ) -> f64 {
        let mut lake_evap_m3ps = 0.0_f64;
        let mut lake_area_km2 = 0.0_f64;
        for (&c_u32, &cell_evap) in basin.cells.iter().zip(cell_evap_m3ps) {
            let c = c_u32 as usize;
            let depth = (basin.spill_elev_m - grid.elev_s[c]).max(0.0);
            if depth > 0.0 {
                self.lake_mask[c] = LakeKind::Freshwater.id();
                self.lake_depth_m[c] = depth;
                lake_evap_m3ps += cell_evap;
                lake_area_km2 += grid.cell_area_km2(c);
            }
        }
        if lake_area_km2 >= cfg.min_lake_area_km2 {
            self.freshwater_lake_count += 1;
            self.freshwater_lake_area_km2 += lake_area_km2;
        }
        self.freshwater_evap_sink_m3ps.extend(
            split_across_exits(exits, lake_evap_m3ps).map(|(exit, share)| (exit.from, share)),
        );
        lake_evap_m3ps
    }

    /// Records what each visible lake cell among `cells` evaporates: the rain and river water it
    /// loses, with `net_loss_m3ps` scaled so the lake as a whole loses exactly `lake_loss_m3ps`.
    fn record_evaporation(
        &mut self,
        grid: &RoutingGrid<'_>,
        climate: &LakeClimate<'_>,
        cells: &[u32],
        net_loss_m3ps: &[f64],
        lake_loss_m3ps: f64,
    ) {
        let net_sum: f64 = net_loss_m3ps.iter().sum();
        let scale = if net_sum > 0.0 {
            lake_loss_m3ps / net_sum
        } else {
            0.0
        };
        for (&idx, &net_loss) in cells.iter().zip(net_loss_m3ps) {
            let c = idx as usize;
            if self.lake_mask[c] == LakeKind::None.id() {
                continue;
            }
            // `local_q` was counted as inflow, so only the rest of the rain is added back.
            let inflow_loss_mm =
                (net_loss * scale - climate.local_q_m3ps[c]) / grid.mm_yr_to_m3ps(c / grid.w);
            let evap_mm = (inflow_loss_mm + f64::from(climate.precip_s[c])).max(0.0);
            self.lake_evap.push(LakeCellEvap {
                idx,
                evap_mm_yr: to_f32(evap_mm),
            });
        }
    }

    /// Marks the closed salt lake covering the `eq_count` deepest cells of an endorheic basin
    /// (cells sorted floor-upward), when inflow sustains a visible water area.
    fn fill_endorheic_lake(
        &mut self,
        grid: &RoutingGrid<'_>,
        cfg: &HydrologyConfig,
        basin: &DepressionBasin,
        eq_count: usize,
    ) {
        let elev_s = grid.elev_s;
        let lake_cells = &basin.cells[..eq_count];
        let eq_area_km2: f64 = lake_cells
            .iter()
            .map(|&c| grid.cell_area_km2(c as usize))
            .sum();
        if eq_count > 0 && eq_area_km2 >= cfg.min_lake_area_km2 {
            let water_surface_m = basin.closed_lake_surface_m(elev_s, eq_count);
            self.endorheic_lake_count += 1;
            self.endorheic_lake_area_km2 += eq_area_km2;
            for &c_u32 in lake_cells {
                let c = c_u32 as usize;
                self.lake_mask[c] = LakeKind::Endorheic.id();
                self.lake_depth_m[c] = (water_surface_m - elev_s[c]).max(0.5);
            }
        }
    }
}

/// A basin cell whose water leaves the basin.
#[derive(Debug, Clone, Copy)]
struct SpillExit {
    from: u32,
    /// Receiving cell outside the basin (or [`NO_DOWNSTREAM`]).
    to: u32,
    discharge_m3ps: f64,
}

/// A depression basin's routing boundary under the initial (evaporation-free) accumulation.
struct BasinBoundary {
    /// Discharge entering the basin from upstream land cells outside it (`m³/s`).
    external_inflow_m3ps: f64,
    exits: Vec<SpillExit>,
}

fn basin_boundary(
    grid: &RoutingGrid<'_>,
    basin: &DepressionBasin,
    basin_id: &[u32],
    downstream_idx: &[u32],
    q_acc: &[f64],
) -> BasinBoundary {
    let elev_s = grid.elev_s;
    let bid = basin.id;
    let mut external_inflow_m3ps = 0.0_f64;
    let mut exits: Vec<SpillExit> = Vec::new();
    for &c_u32 in &basin.cells {
        let c = c_u32 as usize;
        let ds = downstream_idx[c];
        if ds == NO_DOWNSTREAM || elev_s[ds as usize] < 0.0 || basin_id[ds as usize] != bid {
            exits.push(SpillExit {
                from: c_u32,
                to: ds,
                discharge_m3ps: q_acc[c],
            });
        }
        for (_, n_idx) in grid.neighbors(c) {
            if elev_s[n_idx] >= 0.0 && basin_id[n_idx] != bid && downstream_idx[n_idx] == c_u32 {
                external_inflow_m3ps += q_acc[n_idx];
            }
        }
    }
    BasinBoundary {
        external_inflow_m3ps,
        exits,
    }
}

/// A cell joins a closed lake while the inflow not yet evaporated by deeper cells still covers
/// at least this fraction of the cell's own open-water evaporation.
const ENDORHEIC_MIN_COVERED_EVAP_FRACTION: f64 = 0.35;

/// Number of a closed basin's deepest cells (`cell_evap_m3ps` sorted floor-upward) that its lake
/// covers once open-water evaporation balances `inflow_m3ps`.
fn endorheic_equilibrium_cell_count(cell_evap_m3ps: &[f64], inflow_m3ps: f64) -> usize {
    let mut cum_evap = 0.0_f64;
    let mut eq_count = 0_usize;
    if inflow_m3ps > 0.0 {
        for (k, &cell_evap) in cell_evap_m3ps.iter().enumerate() {
            let remaining = inflow_m3ps - cum_evap;
            if cell_evap <= 0.0 || remaining >= ENDORHEIC_MIN_COVERED_EVAP_FRACTION * cell_evap {
                eq_count = k + 1;
            }
            cum_evap += cell_evap;
            if cum_evap >= inflow_m3ps {
                break;
            }
        }
    }
    eq_count
}

/// Fewest lake cells worth handing to another thread. Most basins are far smaller, and waking the
/// thread pool costs more than evaluating their evaporation.
const MIN_LAKE_CELLS_PER_TASK: usize = 1024;

/// Annual climate inputs for a depression's open-water balance on the edit grid.
struct LakeClimate<'a> {
    precip_s: &'a [f32],
    /// Annual PET at the terrain (lake bed) elevation, used when `open_water` is `None`.
    pet_s: &'a [f32],
    local_q_m3ps: &'a [f64],
    open_water: Option<&'a OpenWaterClimate>,
}

impl LakeClimate<'_> {
    /// Water each of `cells` loses (`m³/s`) once submerged by a lake whose surface is at
    /// `surface_m`: open-water evaporation minus rain, plus the local runoff already counted as
    /// inflow (capped `>= 0` so wet lakes don't synthesize extra water).
    fn submerged_evap_m3ps(
        &self,
        grid: &RoutingGrid<'_>,
        cfg: &HydrologyConfig,
        cells: &[u32],
        surface_m: f32,
    ) -> Vec<f64> {
        cells
            .par_iter()
            .with_min_len(MIN_LAKE_CELLS_PER_TASK)
            .map(|&c_u32| {
                let c = c_u32 as usize;
                let (x, y) = (c % grid.w, c / grid.w);
                let pet_mm = self.open_water.map_or_else(
                    || f64::from(self.pet_s[c]),
                    |climate| {
                        let lat_deg = lat_deg_for_row(y, grid.h);
                        let lon_deg = lon_deg_for_col(x, grid.w);
                        climate.annual_pet_mm(lat_deg, lon_deg, surface_m)
                    },
                );
                let net_evap_mm = cfg.open_water_evap_factor * pet_mm.max(0.0)
                    - f64::from(self.precip_s[c]).max(0.0);
                (net_evap_mm * grid.mm_yr_to_m3ps(y) + self.local_q_m3ps[c]).max(0.0)
            })
            .collect()
    }
}

/// Maximum refinements of a closed lake's level against its level-dependent evaporation. A level
/// shift of 100 m changes PET by only a few percent, so the cell count settles almost at once.
const CLOSED_LAKE_LEVEL_ITERS: usize = 4;

/// Number of the basin's deepest cells covered by a closed lake that evaporates `inflow_m3ps`,
/// with those cells' evaporation (`m³/s`) at the lake's level. Starts from `spill_evap_m3ps`
/// (evaporation with the surface at the spill lip).
fn solve_closed_lake(
    grid: &RoutingGrid<'_>,
    cfg: &HydrologyConfig,
    climate: &LakeClimate<'_>,
    basin: &DepressionBasin,
    spill_evap_m3ps: Vec<f64>,
    inflow_m3ps: f64,
) -> (usize, Vec<f64>) {
    let mut evap_m3ps = spill_evap_m3ps;
    let mut eq_count = endorheic_equilibrium_cell_count(&evap_m3ps, inflow_m3ps);
    for _ in 0..CLOSED_LAKE_LEVEL_ITERS {
        if eq_count == 0 {
            break;
        }
        let surface_m = basin.closed_lake_surface_m(grid.elev_s, eq_count);
        evap_m3ps = climate.submerged_evap_m3ps(grid, cfg, &basin.cells, surface_m);
        let refined = endorheic_equilibrium_cell_count(&evap_m3ps, inflow_m3ps);
        if refined == eq_count {
            break;
        }
        eq_count = refined;
    }
    evap_m3ps.truncate(eq_count);
    (eq_count, evap_m3ps)
}

/// Stage 6: solves each significant depression's water balance, upstream to downstream.
///
/// A basin whose full open-water evaporation is below its inflow becomes an exorheic freshwater
/// lake that spills downstream minus its evaporation. Otherwise it becomes a closed endorheic
/// basin: its spill outflow is cut off downstream and its cells are rerouted inward to its floor.
/// `q_acc` is kept up to date so downstream basins see the reduced inflow.
fn resolve_depression_lakes(
    grid: &RoutingGrid<'_>,
    cfg: &HydrologyConfig,
    climate: &LakeClimate<'_>,
    depressions: &mut DepressionBasins,
    routing: &mut FlowRouting,
    q_acc: &mut [f64],
) -> LakeState {
    let elev_s = grid.elev_s;
    let DepressionBasins { basin_id, basins } = depressions;
    let mut lakes = LakeState::new(grid.len());

    for (basin_idx, basin) in basins.iter_mut().enumerate() {
        // Skip tiny quantization micro-pits (keep them filled and spilling cleanly).
        let basin_area_km2: f64 = basin
            .cells
            .iter()
            .map(|&c| grid.cell_area_km2(c as usize))
            .sum();
        if basin.max_depth_m < cfg.min_lake_depth_m || basin_area_km2 < cfg.min_lake_area_km2 {
            continue;
        }

        let boundary = basin_boundary(grid, basin, basin_id, &routing.downstream_idx, q_acc);
        let internal_runoff_m3ps: f64 = basin
            .cells
            .iter()
            .map(|&c| climate.local_q_m3ps[c as usize])
            .sum();
        let initial_outflow_m3ps = boundary.external_inflow_m3ps + internal_runoff_m3ps;

        // Sort basin cells from deepest floor upward to evaluate lake level equilibrium.
        basin.cells.sort_by(|&a, &b| {
            elev_s[a as usize]
                .total_cmp(&elev_s[b as usize])
                .then_with(|| a.cmp(&b))
        });

        let spill_evap_m3ps =
            climate.submerged_evap_m3ps(grid, cfg, &basin.cells, basin.spill_elev_m);
        let full_evap_m3ps = spill_evap_m3ps.iter().fold(0.0_f64, |acc, &e| acc + e);

        if full_evap_m3ps < initial_outflow_m3ps {
            // Exorheic freshwater lake: fills to spill elevation and overflows downstream, so
            // propagate its evaporation loss downstream for the basins below it.
            let lake_evap_m3ps =
                lakes.fill_freshwater_lake(grid, cfg, basin, &spill_evap_m3ps, &boundary.exits);
            lakes.record_evaporation(
                grid,
                climate,
                &basin.cells,
                &spill_evap_m3ps,
                lake_evap_m3ps,
            );
            subtract_split_across_exits(
                &boundary.exits,
                lake_evap_m3ps,
                elev_s,
                &routing.downstream_idx,
                q_acc,
            );
            if let Some(&exit) = boundary
                .exits
                .iter()
                .max_by(|a, b| a.discharge_m3ps.total_cmp(&b.discharge_m3ps))
            {
                lakes.overflows.push(Overflow {
                    basin: basin_idx,
                    exit,
                    outflow_m3ps: initial_outflow_m3ps - lake_evap_m3ps,
                });
            }
        } else {
            // Endorheic closed basin: evaporation balances inflow below the spill lip, so no
            // spill river leaves it.
            let (eq_count, evap_m3ps) = solve_closed_lake(
                grid,
                cfg,
                climate,
                basin,
                spill_evap_m3ps,
                initial_outflow_m3ps,
            );
            lakes.fill_endorheic_lake(grid, cfg, basin, eq_count);
            lakes.record_evaporation(
                grid,
                climate,
                &basin.cells[..eq_count],
                &evap_m3ps,
                initial_outflow_m3ps,
            );
            subtract_split_across_exits(
                &boundary.exits,
                initial_outflow_m3ps,
                elev_s,
                &routing.downstream_idx,
                q_acc,
            );
            reroute_endorheic_basin_inward(
                &basin.cells,
                basin.id,
                grid.w,
                grid.h,
                elev_s,
                basin_id,
                &mut routing.flow_dir,
                &mut routing.downstream_idx,
            );
        }
    }

    lakes
}

/// Edit-grid discharge raster and global routing totals from the final accumulation.
#[expect(
    clippy::struct_field_names,
    reason = "explicit physical unit suffix (_m3ps) per repo convention"
)]
struct DischargeSummary {
    /// River discharge per cell (`m³/s`, `0.0` on ocean).
    discharge_m3ps: Vec<f32>,
    max_discharge_m3ps: f32,
    ocean_outflow_m3ps: f64,
    lake_evap_m3ps: f64,
}

/// Visits every land cell in upstream-to-downstream topological (Kahn) order along
/// `downstream_idx`, calling `visit(u, ds)` with `u`'s land downstream neighbor (if any) before
/// that neighbor itself is visited.
fn for_each_land_cell_topological(
    elev_s: &[f32],
    downstream_idx: &[u32],
    mut visit: impl FnMut(usize, Option<usize>),
) {
    let n = elev_s.len();
    let land_ds = |i: usize| {
        let ds = downstream_idx[i];
        (ds != NO_DOWNSTREAM && elev_s[ds as usize] >= 0.0).then_some(ds as usize)
    };
    // Every cell has at most 8 D8 upstream neighbors, so `u8` saves 24 MiB at 4K.
    let mut in_deg = vec![0_u8; n];
    for (i, &e) in elev_s.iter().enumerate() {
        if e >= 0.0
            && let Some(ds) = land_ds(i)
        {
            in_deg[ds] += 1;
        }
    }

    let mut queue: VecDeque<u32> = VecDeque::new();
    for (i, &e) in elev_s.iter().enumerate() {
        if e >= 0.0 && in_deg[i] == 0 {
            queue.push_back(cell_u32(i));
        }
    }
    while let Some(u_u32) = queue.pop_front() {
        let u = u_u32 as usize;
        let ds = land_ds(u);
        visit(u, ds);
        if let Some(ds) = ds {
            in_deg[ds] -= 1;
            if in_deg[ds] == 0 {
                queue.push_back(cell_u32(ds));
            }
        }
    }
}

/// Topological accumulation of `local_q_m3ps` across all land cells along `downstream_idx`.
fn accumulate_discharge_dag(
    elev_s: &[f32],
    downstream_idx: &[u32],
    local_q_m3ps: &[f64],
) -> Vec<f64> {
    let mut q_acc = local_q_m3ps.to_vec();
    for_each_land_cell_topological(elev_s, downstream_idx, |u, ds| {
        if let Some(ds) = ds {
            q_acc[ds] += q_acc[u];
        }
    });
    q_acc
}

/// Stage 7: final mass-conserving topological discharge accumulation and scalar summary.
///
/// Reuses `discharge_buf` (initialized with `local_q_m3ps`) in-place and accumulates
/// `ocean_outflow_m3ps` / `lake_evap_m3ps` directly without allocating dense `outflow` or
/// `evaporated` buffers (-192 MiB at `4096×2048`).
fn accumulate_and_summarize_discharge(
    elev_s: &[f32],
    downstream_idx: &[u32],
    mut discharge_buf: Vec<f64>,
    lake_mask: &[u8],
    freshwater_evap_sink_m3ps: &HashMap<u32, f64>,
) -> DischargeSummary {
    let n = elev_s.len();
    let mut discharge_m3ps = vec![0.0_f32; n];
    let mut max_discharge_m3ps = 0.0_f32;
    let mut ocean_outflow_m3ps = 0.0_f64;
    let mut lake_evap_m3ps = 0.0_f64;
    let freshwater_id = LakeKind::Freshwater.id();

    for_each_land_cell_topological(elev_s, downstream_idx, |u, land_ds| {
        let avail = discharge_buf[u].max(0.0);
        let evap = if lake_mask[u] == freshwater_id {
            freshwater_evap_sink_m3ps
                .get(&cell_u32(u))
                .copied()
                .unwrap_or(0.0)
                .clamp(0.0, avail)
        } else {
            0.0
        };
        // A lake's evaporation is debited at its spill exits, so they report the river leaving it.
        let out = (avail - evap).max(0.0);
        lake_evap_m3ps += evap;
        let q_f32 = to_f32(out);
        discharge_m3ps[u] = q_f32;
        max_discharge_m3ps = max_discharge_m3ps.max(q_f32);

        if let Some(ds) = land_ds {
            discharge_buf[ds] += out;
        } else {
            let raw_ds = downstream_idx[u];
            if raw_ds == NO_DOWNSTREAM {
                // Terminal endorheic sink: all remaining water reaching the sink evaporates.
                lake_evap_m3ps += out;
            } else {
                // `land_ds` is `None` and `raw_ds != NO_DOWNSTREAM`, so `raw_ds` is an ocean cell.
                ocean_outflow_m3ps += out;
            }
        }
    });

    DischargeSummary {
        discharge_m3ps,
        max_discharge_m3ps,
        ocean_outflow_m3ps,
        lake_evap_m3ps,
    }
}

/// Splits `total_m3ps` across a basin's spill `exits` in proportion to each exit's discharge,
/// falling back to an even split when no exit carries flow.
fn split_across_exits(
    exits: &[SpillExit],
    total_m3ps: f64,
) -> impl Iterator<Item = (SpillExit, f64)> {
    let exit_q_sum: f64 = exits.iter().map(|e| e.discharge_m3ps.max(0.0)).sum();
    exits.iter().map(move |&exit| {
        let share = if exit_q_sum > 0.0 {
            total_m3ps * (exit.discharge_m3ps.max(0.0) / exit_q_sum)
        } else {
            total_m3ps / exits.len() as f64
        };
        (exit, share)
    })
}

/// Removes `total_m3ps` from the rivers leaving a basin through `exits` and propagates each
/// exit's share downstream.
fn subtract_split_across_exits(
    exits: &[SpillExit],
    total_m3ps: f64,
    elev_s: &[f32],
    downstream_idx: &[u32],
    q_acc: &mut [f64],
) {
    if total_m3ps <= 0.0 {
        return;
    }
    for (exit, share) in split_across_exits(exits, total_m3ps) {
        subtract_downstream_q(exit.to, share, elev_s, downstream_idx, q_acc);
    }
}

/// Propagates a discharge reduction `delta_q` downstream from `start` along the DAG.
fn subtract_downstream_q(
    start: u32,
    delta_q: f64,
    elev_s: &[f32],
    downstream_idx: &[u32],
    q_acc: &mut [f64],
) {
    let mut cur = start;
    let mut guard = 0_usize;
    let max_steps = elev_s.len();
    while cur != NO_DOWNSTREAM && elev_s[cur as usize] >= 0.0 && guard < max_steps {
        let idx = cur as usize;
        q_acc[idx] = (q_acc[idx] - delta_q).max(0.0);
        cur = downstream_idx[idx];
        guard += 1;
    }
}

/// Re-routes all cells of an endorheic basin inward to its lowest cell (`cells[0]`) via BFS so
/// the flow graph remains strictly acyclic and terminates cleanly at the basin sink.
#[expect(
    clippy::too_many_arguments,
    reason = "in-place BFS rerouting over explicit grid slices"
)]
fn reroute_endorheic_basin_inward(
    sorted_cells: &[u32],
    bid: u32,
    w: usize,
    h: usize,
    elev_s: &[f32],
    basin_id: &[u32],
    flow_dir: &mut [u8],
    downstream_idx: &mut [u32],
) {
    let Some(&sink) = sorted_cells.first() else {
        return;
    };
    for &c_u32 in sorted_cells {
        let c = c_u32 as usize;
        flow_dir[c] = FLOW_DIR_SINK;
        downstream_idx[c] = NO_DOWNSTREAM;
    }

    // BFS outward from the deepest sink cell inside the basin using a min-heap by elevation
    // so water routes strictly downhill toward the lake bottom with zero cycles.
    let mut heap: BinaryHeap<Reverse<FloodEntry>> = BinaryHeap::new();
    // Mark unvisited basin cells with a temporary sentinel (`BASIN_UNVISITED`), leaving `sink` as
    // `NO_DOWNSTREAM` (visited root).
    for &c_u32 in &sorted_cells[1..] {
        downstream_idx[c_u32 as usize] = BASIN_UNVISITED;
    }
    heap.push(Reverse(FloodEntry {
        elev_m: elev_s[sink as usize],
        idx: sink,
    }));

    while let Some(Reverse(entry)) = heap.pop() {
        let c_u32 = entry.idx;
        let c = c_u32 as usize;
        for (dir, n_idx) in d8_neighbor_indices(c, w, h) {
            if basin_id[n_idx] == bid && downstream_idx[n_idx] == BASIN_UNVISITED {
                // Reverse direction points from neighbor `n_idx` back to `c`.
                flow_dir[n_idx] = d8_dir_code((dir + 4) % 8);
                downstream_idx[n_idx] = c_u32;
                heap.push(Reverse(FloodEntry {
                    elev_m: elev_s[n_idx],
                    idx: cell_u32(n_idx),
                }));
            }
        }
    }

    // Clear any unreachable sentinel (cannot happen in an 8-connected component, defensive).
    for &c_u32 in sorted_cells {
        let c = c_u32 as usize;
        if downstream_idx[c] == BASIN_UNVISITED {
            downstream_idx[c] = NO_DOWNSTREAM;
            flow_dir[c] = FLOW_DIR_SINK;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::climate::{NoopObserver, STANDARD_LAPSE_RATE_C_PER_M, SimConfig};
    use crate::climate_25d::simulate_climate;
    use crate::terrain::{SyntheticWorldKind, generate_synthetic_world};

    /// Builds a synthetic continent surrounded by ocean containing a deep central bowl depression.
    fn synthetic_bowl_continent(w: usize, h: usize) -> Grid<f32> {
        let cx = w as f64 * 0.5;
        let cy = h as f64 * 0.5;
        let mut data = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let dx = (x as f64 - cx) / (w as f64 * 0.28);
                let dy = (y as f64 - cy) / (h as f64 * 0.34);
                let r = dx.hypot(dy);
                let elev = if r > 1.0 {
                    -500.0
                } else if r > 0.45 {
                    // Outer rim rising from coast (0 m) up to 900 m ridge at r = 0.45
                    let t = (1.0 - r) / 0.55;
                    to_f32(t * 900.0)
                } else {
                    // Inner closed bowl dropping from 900 m lip down to 200 m floor at center
                    let t = r / 0.45;
                    to_f32(200.0 + t * t * 700.0)
                };
                data.push(elev);
            }
        }
        Grid::from_vec(w, h, data).unwrap()
    }

    #[test]
    fn bowl_basin_is_freshwater_exorheic_when_wet_and_endorheic_when_arid() {
        let w = 64;
        let h = 32;
        let elev = synthetic_bowl_continent(w, h);
        let cfg = HydrologyConfig {
            min_lake_depth_m: 15.0,
            min_lake_area_km2: 1_000.0,
            ..HydrologyConfig::default()
        };

        // 1. Wet climate (high precip & runoff, low PET): depression fills and spills to ocean!
        let wet_p = Grid::new(w, h, 2_000.0_f32).unwrap();
        let wet_pet = Grid::new(w, h, 600.0_f32).unwrap();
        let wet_ro = Grid::new(w, h, 1_400.0_f32).unwrap();
        let wet_sm = Grid::new(w, h, 0.9_f32).unwrap();
        let wet = route_hydrology_from_water_balance(
            &elev,
            WaterBalanceGrids {
                annual_precip_mm: wet_p,
                annual_pet_mm: wet_pet,
                annual_runoff_mm: wet_ro,
                mean_soil_moisture: wet_sm,
                open_water: None,
            },
            &cfg,
            Vec::new(),
        )
        .unwrap();
        assert!(wet.is_valid_for(w, h));
        assert_eq!(wet.stats.freshwater_lake_count, 1);
        assert_eq!(wet.stats.endorheic_lake_count, 0);
        assert!(wet.stats.ocean_outflow_m3ps > wet.stats.total_runoff_m3ps * 0.8);

        // 2. Arid climate (small runoff, huge PET): depression forms an emergent endorheic salt lake
        //    with zero spill outflow from the closed basin!
        let arid_p = Grid::new(w, h, 120.0_f32).unwrap();
        let arid_pet = Grid::new(w, h, 2_200.0_f32).unwrap();
        let arid_ro = Grid::new(w, h, 60.0_f32).unwrap();
        let arid_sm = Grid::new(w, h, 0.1_f32).unwrap();
        let arid = route_hydrology_from_water_balance(
            &elev,
            WaterBalanceGrids {
                annual_precip_mm: arid_p,
                annual_pet_mm: arid_pet,
                annual_runoff_mm: arid_ro,
                mean_soil_moisture: arid_sm,
                open_water: None,
            },
            &cfg,
            Vec::new(),
        )
        .unwrap();
        assert!(arid.is_valid_for(w, h));
        assert_eq!(arid.stats.freshwater_lake_count, 0);
        assert_eq!(arid.stats.endorheic_lake_count, 1);
        assert!(arid.stats.lake_evap_m3ps > 0.0);
        // Vapour handed to the climate is the water the lake loses plus the rain that is not
        // already counted as runoff.
        for (hydro, precip_mm, runoff_mm) in [(&wet, 2_000.0, 1_400.0), (&arid, 120.0, 60.0)] {
            let grid = RoutingGrid::new(&elev);
            let (mut vapour_m3ps, mut rain_m3ps) = (0.0_f64, 0.0_f64);
            for cell in &hydro.lake_evap {
                let m3ps_per_mm = grid.mm_yr_to_m3ps(cell.idx as usize / w);
                vapour_m3ps += f64::from(cell.evap_mm_yr) * m3ps_per_mm;
                rain_m3ps += (precip_mm - runoff_mm) * m3ps_per_mm;
            }
            let expected = hydro.stats.lake_evap_m3ps + rain_m3ps;
            assert!(
                (vapour_m3ps / expected - 1.0).abs() < 1.0e-5,
                "vapour {vapour_m3ps:.1} vs water lost {expected:.1} m3/s"
            );
        }
        // Exact mass conservation: runoff = ocean outflow + lake evaporation
        let balance_err = ((arid.stats.ocean_outflow_m3ps + arid.stats.lake_evap_m3ps)
            - arid.stats.total_runoff_m3ps)
            .abs()
            / arid.stats.total_runoff_m3ps;
        assert!(
            balance_err < 1.0e-6,
            "water conservation error too large: {balance_err}"
        );
    }

    /// Plain sloping east to the ocean with a `5 × 5` pit (`pit_depth_m` below the slope) fed by
    /// the rows west of it, so the lake's catchment is several times larger than the lake.
    fn sloping_plain_with_pit(w: usize, h: usize, pit_depth_m: f32) -> Grid<f32> {
        Grid::from_fn(w, h, |x, y| {
            if !(10..40).contains(&x) || !(8..24).contains(&y) {
                return -500.0;
            }
            let plain_m = 2_600.0 - 20.0 * (x - 10) as f32;
            if (28..33).contains(&x) && (14..19).contains(&y) {
                plain_m - pit_depth_m
            } else {
                plain_m
            }
        })
        .unwrap()
    }

    /// Default settings with every lake kept behind its original barrier.
    fn uncut_outlets() -> HydrologyConfig {
        HydrologyConfig {
            outlet_retreat_km: 0.0,
            ..HydrologyConfig::default()
        }
    }

    #[test]
    fn overflowing_lake_evaporates_its_full_open_water_demand() {
        let (w, h) = (64, 32);
        let elev = sloping_plain_with_pit(w, h, 300.0);
        let cfg = uncut_outlets();
        let (precip_mm, pet_mm, runoff_mm) = (1_000.0_f32, 1_200.0_f32, 600.0_f32);
        let hydro = route_hydrology_from_water_balance(
            &elev,
            WaterBalanceGrids {
                annual_precip_mm: Grid::new(w, h, precip_mm).unwrap(),
                annual_pet_mm: Grid::new(w, h, pet_mm).unwrap(),
                annual_runoff_mm: Grid::new(w, h, runoff_mm).unwrap(),
                mean_soil_moisture: Grid::new(w, h, 0.7_f32).unwrap(),
                open_water: None,
            },
            &cfg,
            Vec::new(),
        )
        .unwrap();
        assert!(hydro.is_valid_for(w, h));
        assert_eq!(hydro.stats.freshwater_lake_count, 1);

        // Each lake cell evaporates more than its own runoff; the river feeding the lake covers
        // the rest, wherever in the lake it happens to be routed.
        let net_evap_mm =
            cfg.open_water_evap_factor * f64::from(pet_mm) - f64::from(precip_mm - runoff_mm);
        let demand_m3ps =
            hydro.stats.freshwater_lake_area_km2 * 1.0e3 * net_evap_mm / SECONDS_PER_YEAR;
        let rel_err = (hydro.stats.lake_evap_m3ps - demand_m3ps).abs() / demand_m3ps;
        assert!(
            rel_err < 1.0e-6,
            "lake evaporated {:.1} m3/s of its {demand_m3ps:.1} m3/s demand",
            hydro.stats.lake_evap_m3ps
        );
    }

    #[test]
    fn lake_outflow_does_not_depend_on_how_deep_its_floor_is() {
        // Same lake surface, area, rain, and catchment; only the submerged floor differs. PET at
        // the floor is far higher in the deep pit, but the water evaporates at its surface.
        let (w, h) = (64, 32);
        let climate = OpenWaterClimate {
            sealevel_temp_monthly_c: std::array::from_fn(|_| Grid::new(8, 4, 25.0_f32).unwrap()),
            lapse_rate_c_per_m: STANDARD_LAPSE_RATE_C_PER_M,
            dec_by_month: std::array::from_fn(|m| solar_declination_rad(m, 23.44, 0.0)),
        };
        let route = |pit_depth_m: f32| {
            let elev = sloping_plain_with_pit(w, h, pit_depth_m);
            let bed_pet_mm = Grid::from_fn(w, h, |x, y| {
                let (lat, lon) = (elev.lat_deg(y), elev.lon_deg(x));
                to_f32(climate.annual_pet_mm(lat, lon, *elev.get(x, y)))
            })
            .unwrap();
            route_hydrology_from_water_balance(
                &elev,
                WaterBalanceGrids {
                    annual_precip_mm: Grid::new(w, h, 1_000.0_f32).unwrap(),
                    annual_pet_mm: bed_pet_mm,
                    annual_runoff_mm: Grid::new(w, h, 600.0_f32).unwrap(),
                    mean_soil_moisture: Grid::new(w, h, 0.7_f32).unwrap(),
                    open_water: Some(climate.clone()),
                },
                &uncut_outlets(),
                Vec::new(),
            )
            .unwrap()
        };
        let (shallow, deep) = (route(300.0), route(1_800.0));
        for hydro in [&shallow, &deep] {
            assert!(hydro.is_valid_for(w, h));
            assert_eq!(hydro.stats.freshwater_lake_count, 1);
        }
        assert!(shallow.stats.lake_evap_m3ps > 0.0);
        let (q_shallow, q_deep) = (
            shallow.stats.ocean_outflow_m3ps,
            deep.stats.ocean_outflow_m3ps,
        );
        assert!(
            (q_shallow - q_deep).abs() < 1.0e-6 * q_shallow,
            "deeper floor changed the outflow: shallow={q_shallow:.1}, deep={q_deep:.1} m3/s"
        );
    }

    #[test]
    fn priority_flood_never_lowers_terrain_and_fills_the_bowl() {
        let elev = synthetic_bowl_continent(64, 32);
        let grid = RoutingGrid::new(&elev);
        let surface = priority_flood_fill(&grid);
        for (i, (&e, &f)) in grid.elev_s.iter().zip(&surface.filled_m).enumerate() {
            assert!(f >= e, "cell {i} lowered from {e} to {f}");
            if e < 0.0 {
                assert_eq!(f.to_bits(), e.to_bits(), "ocean cell {i} was modified");
            }
        }
        // The 200 m bowl floor at the centre is filled up to its (much higher) rim.
        let centre = 16 * 64 + 32;
        assert!(surface.filled_m[centre] > grid.elev_s[centre] + 500.0);
    }

    #[test]
    fn flow_directions_drain_every_land_cell_downhill_to_the_ocean() {
        let elev = synthetic_bowl_continent(64, 32);
        let grid = RoutingGrid::new(&elev);
        let surface = priority_flood_fill(&grid);
        let routing = compute_flow_directions(&grid, &surface);
        for start in (0..grid.len()).filter(|&i| grid.elev_s[i] >= 0.0) {
            let mut cur = start;
            for _ in 0..grid.len() {
                let ds = routing.downstream_idx[cur];
                assert_ne!(ds, NO_DOWNSTREAM, "land cell {cur} has no receiver");
                let ds = ds as usize;
                assert!(
                    surface.filled_m[ds] <= surface.filled_m[cur],
                    "cell {cur} routes uphill to {ds}"
                );
                cur = ds;
                if grid.elev_s[cur] < 0.0 {
                    break;
                }
            }
            assert!(
                grid.elev_s[cur] < 0.0,
                "cell {start} never reaches the ocean"
            );
        }
    }

    #[test]
    fn endorheic_lake_grows_with_inflow_until_it_covers_the_basin() {
        let evap = [1.0, 1.0, 1.0, 1.0];
        assert_eq!(endorheic_equilibrium_cell_count(&evap, 0.0), 0);
        // The third cell joins only when the leftover inflow covers enough of its evaporation.
        assert_eq!(endorheic_equilibrium_cell_count(&evap, 2.2), 2);
        assert_eq!(endorheic_equilibrium_cell_count(&evap, 2.5), 3);
        assert_eq!(endorheic_equilibrium_cell_count(&evap, 10.0), 4);
        // Cells that evaporate nothing never limit the lake.
        assert_eq!(endorheic_equilibrium_cell_count(&[0.0, 2.0], 1.0), 2);
    }

    #[test]
    fn coastal_soil_seed_ignores_sim_ocean_cells() {
        // West half land holding 100 mm, east half ocean (storage 0, weight 0).
        let (sw, sh) = (8, 4);
        let storage = Grid::from_fn(sw, sh, |x, _| if x < 4 { 100.0_f32 } else { 0.0 }).unwrap();
        let land = Grid::from_fn(sw, sh, |x, _| if x < 4 { 1.0_f32 } else { 0.0 }).unwrap();

        // Point between the last land column (x = 3) and the first ocean column (x = 4).
        let lat = storage.lat_deg(1);
        let lon = f64::midpoint(storage.lon_deg(3), storage.lon_deg(4));
        assert!(
            storage.sample_bilinear(lat, lon) < 60.0,
            "plain bilinear blends ocean zeros into coastal storage"
        );
        let seeded = land_weighted_storage_mm(&storage, &land, lat, lon, 75.0);
        assert!((seeded - 100.0).abs() < 1.0e-4, "got {seeded}");

        // Fully ocean stencil falls back to the provided seed.
        let open_ocean_lon = f64::midpoint(storage.lon_deg(5), storage.lon_deg(6));
        let fallback = land_weighted_storage_mm(&storage, &land, lat, open_ocean_lon, 75.0);
        assert!((fallback - 75.0).abs() < 1.0e-12);
    }

    #[test]
    fn exit_reduction_is_split_in_proportion_to_exit_discharge() {
        // Two independent land chains `0 -> 1` and `2 -> 3`, each draining to ocean cell `4`.
        let elev_s = [10.0_f32, 5.0, 10.0, 5.0, -10.0];
        let downstream_idx = [1_u32, 4, 3, 4, NO_DOWNSTREAM];
        let mut q_acc = vec![90.0, 90.0, 10.0, 10.0, 0.0];
        let exit = |from, to, discharge_m3ps| SpillExit {
            from,
            to,
            discharge_m3ps,
        };

        // Exits `1` and `3` carry 90 and 10 m³/s; removing 50 m³/s should take 45 and 5.
        subtract_split_across_exits(
            &[exit(0, 1, 90.0), exit(2, 3, 10.0)],
            50.0,
            &elev_s,
            &downstream_idx,
            &mut q_acc,
        );
        assert!((q_acc[1] - 45.0).abs() < 1.0e-12, "got {}", q_acc[1]);
        assert!((q_acc[3] - 5.0).abs() < 1.0e-12, "got {}", q_acc[3]);

        // Zero-flow exits fall back to an even split.
        let mut q_even = vec![0.0, 8.0, 0.0, 8.0, 0.0];
        subtract_split_across_exits(
            &[exit(0, 1, 0.0), exit(2, 3, 0.0)],
            4.0,
            &elev_s,
            &downstream_idx,
            &mut q_even,
        );
        assert!((q_even[1] - 6.0).abs() < 1.0e-12 && (q_even[3] - 6.0).abs() < 1.0e-12);
    }

    #[test]
    fn river_routes_seamlessly_across_antimeridian() {
        let w = 64;
        let h = 32;
        // Continent straddling the ±180° seam: highest ridge at x = w - 4 sloping eastward across
        // x = w - 1 -> x = 0 -> ocean at x = 6.
        let mut data = vec![-200.0_f32; w * h];
        for y in 10..22 {
            for step in 0..10 {
                let x = (w - 4 + step) % w;
                data[y * w + x] = 1_000.0 - step as f32 * 95.0;
            }
        }
        let elev = Grid::from_vec(w, h, data).unwrap();
        let p = Grid::new(w, h, 1_000.0_f32).unwrap();
        let pet = Grid::new(w, h, 400.0_f32).unwrap();
        let ro = Grid::new(w, h, 600.0_f32).unwrap();
        let sm = Grid::new(w, h, 0.7_f32).unwrap();
        let hydro = route_hydrology_from_water_balance(
            &elev,
            WaterBalanceGrids {
                annual_precip_mm: p,
                annual_pet_mm: pet,
                annual_runoff_mm: ro,
                mean_soil_moisture: sm,
                open_water: None,
            },
            &HydrologyConfig::default(),
            Vec::new(),
        )
        .unwrap();
        assert!(hydro.is_valid_for(w, h));
        // River at x = 0 (just east of the seam) must carry accumulated discharge from x = w - 4..w - 1!
        let q_ridge = *hydro.discharge_m3ps.get(w - 4, 16);
        let q_across_seam = *hydro.discharge_m3ps.get(0, 16);
        assert!(
            q_across_seam > q_ridge * 3.0,
            "expected discharge accumulation across ±180° seam: ridge={q_ridge:.1}, seam={q_across_seam:.1}"
        );
    }

    #[test]
    fn cordillera_hydrology_is_valid_conserves_water_and_scales_with_moisture() {
        let world = generate_synthetic_world(
            SyntheticWorldKind::Cordillera,
            128,
            64,
            SyntheticWorldKind::Cordillera.default_seed(),
        )
        .unwrap();
        let edit_elev = world.effective_grid(0.0);
        let sim_cfg = SimConfig::new(72, 36);

        let dry_params = PlanetParams {
            moisture_factor: 0.6,
            ..PlanetParams::default()
        };
        let wet_params = PlanetParams {
            moisture_factor: 1.4,
            ..PlanetParams::default()
        };

        let dry_sim = simulate_climate(&world, &dry_params, &sim_cfg, &mut NoopObserver).unwrap();
        let wet_sim = simulate_climate(&world, &wet_params, &sim_cfg, &mut NoopObserver).unwrap();

        let dry_h = compute_hydrology(&dry_sim, &edit_elev, &dry_params).unwrap();
        let wet_h = compute_hydrology(&wet_sim, &edit_elev, &wet_params).unwrap();

        assert!(dry_h.is_valid_for(128, 64));
        assert!(wet_h.is_valid_for(128, 64));
        assert!(
            wet_h.stats.total_runoff_m3ps > dry_h.stats.total_runoff_m3ps * 2.5,
            "expected wetter world to produce far more runoff: dry={:.0}, wet={:.0}",
            dry_h.stats.total_runoff_m3ps,
            wet_h.stats.total_runoff_m3ps
        );
        assert!(wet_h.stats.max_discharge_m3ps > dry_h.stats.max_discharge_m3ps * 2.0);

        let rivers = wet_h.extract_river_polylines(500.0);
        assert!(
            !rivers.polylines.is_empty(),
            "expected extracted river polylines on wet cordillera"
        );
        for poly in &rivers.polylines {
            assert!(poly.vertices.len() >= 2);
            for pair in poly.vertices.windows(2) {
                assert!(
                    (pair[1][0] - pair[0][0]).abs() <= 180.0,
                    "antimeridian jump must be split: {:?} -> {:?}",
                    pair[0],
                    pair[1]
                );
            }
        }
    }
}
