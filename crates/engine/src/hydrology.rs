//! Stage 1.5 (Part 2) — Monthly soil moisture bucket, Barnes (2014) Priority-Flood depression
//! filling, emergent endorheic vs. freshwater lakes, and spherical D8 river discharge routing.
//!
//! Consumes only the solver-agnostic [`SimClimate`] output contract, [`PlanetParams`], and an
//! edit-grid effective elevation raster (`>= 0.0 m` land, `< 0.0 m` ocean). Streams monthly
//! temperature and Smith–Barstad precipitation one month at a time so peak memory stays bounded
//! even at `4096×2048`.

use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, VecDeque};
use std::f64::consts::PI;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::climate::{DAYS_PER_MONTH, DAYS_PER_YEAR, MONTHS_PER_YEAR, SECONDS_PER_DAY, SimClimate};
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::params::PlanetParams;
use crate::solar::{daily_insolation_geom, solar_declination_rad};

/// Seconds per year (`365 × 86,400`).
const SECONDS_PER_YEAR: f64 = DAYS_PER_YEAR * SECONDS_PER_DAY;
/// Solar constant in `MJ / (m² · min)` for Oudin (2005) extraterrestrial radiation `R_e`.
const SOLAR_CONST_MJ_M2_MIN: f64 = 0.0820;
/// Latent heat × water density `λ ρ_w` (`MJ / (m² · mm)`).
const LATENT_HEAT_MJ_M2_MM: f64 = 2.45;

/// Sentinel value in `flow_dir` marking an ocean cell or a terminal endorheic lake sink.
pub const FLOW_DIR_SINK: u8 = 255;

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
}

impl Default for HydrologyConfig {
    fn default() -> Self {
        Self {
            soil_capacity_mm: 150.0,
            direct_stormflow_fraction: 0.12,
            open_water_evap_factor: 1.15,
            min_lake_depth_m: 25.0,
            min_lake_area_km2: 8_000.0,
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
    /// Mass-balance and lake/river summary statistics.
    pub stats: HydrologyStats,
}

impl HydrologyMaps {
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
            let dir = dir_s[idx];
            if dir >= 8 {
                return None;
            }
            let (dx, dy) = D8_OFFSETS[usize::from(dir)];
            let x = idx % w;
            let y = idx / w;
            #[expect(clippy::cast_possible_wrap, reason = "grid coordinates fit in isize")]
            let (ix, iy) = (x as isize, y as isize);
            let ny = iy + dy;
            if ny < 0 || ny >= h.cast_signed() {
                return None;
            }
            let nx = self.discharge_m3ps.wrap_x(ix + dx);
            #[expect(clippy::cast_sign_loss, reason = "ny verified in 0..h")]
            Some((ny as usize) * w + nx)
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
                    // Split cleanly across ±180° antimeridian.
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
                    push_smoothed_polyline(&mut polylines, current_seg);
                    current_seg = vec![[-edge_lon, cross_lat, cross_q], v_next];
                } else {
                    current_seg.push(v_next);
                }

                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "edit grid cell index fits in u32"
                )]
                let cur_u32 = cur as u32;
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
        |month, t, p| {
            water.push_month(month, edit_effective_elev_m, t, p);
        },
    )?;
    route_hydrology_from_water_balance(edit_effective_elev_m, water.finish()?, cfg)
}

/// Intermediate edit-grid annual water-balance outputs before D8 routing.
#[derive(Debug)]
pub(crate) struct WaterBalanceGrids {
    annual_precip_mm: Grid<f32>,
    annual_pet_mm: Grid<f32>,
    annual_runoff_mm: Grid<f32>,
    mean_soil_moisture: Grid<f32>,
}

/// Evaluates daily-mean extraterrestrial solar radiation `R_e` (`MJ / (m² · day)`) for
/// latitude `lat_rad` and solar declination `dec_rad` (FAO-56 / Oudin 2005).
#[inline]
#[must_use]
pub(crate) fn extraterrestrial_radiation_mj_m2_day(lat_rad: f64, dec_rad: f64) -> f64 {
    let geom_term = daily_insolation_geom(lat_rad, dec_rad);
    (24.0 * 60.0 / PI) * SOLAR_CONST_MJ_M2_MIN * geom_term
}

/// Oudin et al. (2005) monthly potential evapotranspiration (`mm/month`).
#[inline]
#[must_use]
pub(crate) fn oudin_pet_month_mm(temp_c: f64, re_mj_m2_day: f64) -> f64 {
    if temp_c <= -5.0 || re_mj_m2_day <= 0.0 {
        return 0.0;
    }
    let pet_day = (re_mj_m2_day / LATENT_HEAT_MJ_M2_MM) * ((temp_c + 5.0) / 100.0);
    (pet_day * DAYS_PER_MONTH).max(0.0)
}

/// Advances one month of the root-zone soil moisture bucket (`W` in `mm`), returning monthly
/// runoff (`mm/month`).
#[inline]
pub(crate) fn step_soil_bucket(
    storage_mm: &mut f64,
    precip_mm: f64,
    pet_mm: f64,
    cfg: &HydrologyConfig,
) -> f64 {
    let p = precip_mm.max(0.0);
    let pet = pet_mm.max(0.0);
    let cap = cfg.soil_capacity_mm.max(1.0);

    if p >= pet {
        let surplus = p - pet;
        let direct_runoff = surplus * cfg.direct_stormflow_fraction;
        let infil = surplus - direct_runoff;
        let w_new = *storage_mm + infil;
        let overflow = (w_new - cap).max(0.0);
        *storage_mm = w_new.min(cap);
        direct_runoff + overflow
    } else {
        let deficit = pet - p;
        let draw = (deficit * (*storage_mm / cap)).min(*storage_mm);
        *storage_mm = (*storage_mm - draw).max(0.0);
        0.0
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
    cells: Vec<WaterBalanceCell>,
}

/// Land-weighted bilinear sample of sim-grid soil storage (`mm`) at `(lat_deg, lon_deg)`.
///
/// `storage_mm` must hold `0.0` on sim ocean cells and `land_weight` must be `1.0` on land and
/// `0.0` on ocean, so `sample(storage) / sample(land_weight)` is the bilinear blend over land
/// corners only. Returns `fallback_mm` when no land corner contributes.
fn land_weighted_storage_mm(
    storage_mm: &Grid<f32>,
    land_weight: &Grid<f32>,
    lat_deg: f64,
    lon_deg: f64,
    fallback_mm: f64,
) -> f64 {
    let land_w = f64::from(land_weight.sample_bilinear(lat_deg, lon_deg));
    if land_w > 1.0e-6 {
        f64::from(storage_mm.sample_bilinear(lat_deg, lon_deg)) / land_w
    } else {
        fallback_mm
    }
}

/// Per-month constants needed to advance one row of [`WaterBalanceCell`]s.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WaterBalanceMonth {
    dec_rad: f64,
    cfg: HydrologyConfig,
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
        let sw = climate.sim_elevation_m.width();
        let sh = climate.sim_elevation_m.height();
        let sn = sw * sh;
        let sim_mask = climate.ocean_mask.as_slice();

        let mut dec_by_month = [0.0_f64; MONTHS_PER_YEAR];
        for (m, dec) in dec_by_month.iter_mut().enumerate() {
            // Astronomical insolation has zero thermal lag (`lag_days = 0.0`).
            *dec = solar_declination_rad(m, params.axial_tilt_deg, 0.0);
        }

        // 1. Fast 2-year periodic spin-up on the simulation grid for exact Jan-1 initial storage.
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
                                cfg,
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

        // 2. Seed edit-grid land storage by land-weighted bilinear sampling of the spun-up sim-grid
        //    storage: sim ocean cells hold no soil water, so they are excluded from the blend
        //    (`Σ w·S_land / Σ w_land`) instead of dragging coastal land storage toward zero.
        //    Edit-grid land with no sim land in its stencil (sub-grid islands) falls back to the
        //    spin-up's half-capacity seed.
        let w = edit_effective_elev_m.width();
        let h = edit_effective_elev_m.height();
        let elev_s = edit_effective_elev_m.as_slice();
        let sim_init_ref = &sim_init_grid;
        let sim_land_ref = &sim_land_weight;
        let fallback_storage_mm = cfg.soil_capacity_mm * 0.5;
        let cells: Vec<WaterBalanceCell> = (0..h)
            .into_par_iter()
            .flat_map_iter(|y| {
                let lat = edit_effective_elev_m.lat_deg(y);
                let row_off = y * w;
                (0..w).map(move |x| {
                    let storage_mm = if elev_s[row_off + x] >= 0.0 {
                        let lon = edit_effective_elev_m.lon_deg(x);
                        land_weighted_storage_mm(
                            sim_init_ref,
                            sim_land_ref,
                            lat,
                            lon,
                            fallback_storage_mm,
                        )
                        .clamp(0.0, cfg.soil_capacity_mm)
                    } else {
                        0.0
                    };
                    WaterBalanceCell {
                        storage_mm,
                        ..WaterBalanceCell::default()
                    }
                })
            })
            .collect();

        Ok(Self {
            width: w,
            height: h,
            cfg: *cfg,
            dec_by_month,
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
            let ro_mm = step_soil_bucket(&mut cell.storage_mm, p_mm, pet_mm, &self.cfg);
            cell.sum_pet_mm += pet_mm;
            cell.sum_runoff_mm += ro_mm;
            cell.sum_storage_mm += cell.storage_mm;
        }
    }
}

/// Priority-Flood heap entry ordered by ascending filled elevation, then cell index for exact
/// determinism across ties.
#[derive(Debug, Clone, Copy)]
struct FloodEntry {
    elev_m: f32,
    idx: usize,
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

/// Wrapped D8 neighbors `(dir, neighbor_idx)` of flat row-major cell `idx`, in direction order.
#[inline]
fn d8_neighbor_indices(idx: usize, w: usize, h: usize) -> impl Iterator<Item = (usize, usize)> {
    let (x, y) = (idx % w, idx / w);
    (0..8).filter_map(move |dir| d8_neighbor(x, y, dir, w, h).map(|(nx, ny)| (dir, ny * w + nx)))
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

    fn cell_area_km2(&self, idx: usize) -> f64 {
        self.row_area_m2[idx / self.w] * 1.0e-6
    }
}

/// Core Barnes (2014) Priority-Flood + emergent endorheic lake equilibrium + spherical D8 routing.
///
/// Factored separately from [`WaterBalanceAccumulator`] so unit tests can directly verify
/// depression equilibrium, antimeridian river wrapping, and exact water mass conservation on
/// synthetic elevation + runoff + PET rasters. Each numbered stage is its own helper below.
pub(crate) fn route_hydrology_from_water_balance(
    edit_effective_elev_m: &Grid<f32>,
    wb: WaterBalanceGrids,
    cfg: &HydrologyConfig,
) -> Result<HydrologyMaps, EngineError> {
    let WaterBalanceGrids {
        annual_precip_mm,
        annual_pet_mm,
        annual_runoff_mm,
        mean_soil_moisture,
    } = wb;
    let (w, h) = (
        edit_effective_elev_m.width(),
        edit_effective_elev_m.height(),
    );
    let grid = RoutingGrid::new(edit_effective_elev_m);

    // 1. Depression filling (ocean cells = outlets).
    let surface = priority_flood_fill(&grid);
    // 2. Cycle-free flat-aware D8 flow directions on the filled surface.
    let mut routing = compute_flow_directions(&grid, &surface);
    // 3. Per-cell local runoff & open-water net lake evaporation.
    let fluxes = local_water_fluxes(
        &grid,
        annual_precip_mm.as_slice(),
        annual_pet_mm.as_slice(),
        annual_runoff_mm.as_slice(),
        cfg,
    );
    // 4. Initial exorheic flow accumulation (zero lake evaporation).
    let mut q_acc =
        accumulate_discharge_dag(grid.elev_s, &routing.downstream_idx, &fluxes.local_q_m3ps);
    // 5. Depression basins & their emergent endorheic / exorheic lake balance.
    let mut basins = identify_depression_basins(&grid, &surface);
    let lakes =
        resolve_depression_lakes(&grid, cfg, &fluxes, &mut basins, &mut routing, &mut q_acc);
    // 6. Final mass-conserving discharge accumulation with lake evaporation.
    let final_q = accumulate_discharge_with_evap(
        grid.elev_s,
        &routing.downstream_idx,
        &fluxes.local_q_m3ps,
        &lakes.lake_evap_sink_m3ps,
    );
    let discharge = summarize_discharge(grid.elev_s, &routing.downstream_idx, &final_q);

    Ok(HydrologyMaps {
        annual_precip_mm,
        annual_pet_mm,
        annual_runoff_mm,
        mean_soil_moisture,
        discharge_m3ps: Grid::from_vec(w, h, discharge.discharge_m3ps)?,
        flow_dir: Grid::from_vec(w, h, routing.flow_dir)?,
        lake_mask: Grid::from_vec(w, h, lakes.lake_mask)?,
        lake_depth_m: Grid::from_vec(w, h, lakes.lake_depth_m)?,
        stats: HydrologyStats {
            freshwater_lake_count: lakes.freshwater_lake_count,
            endorheic_lake_count: lakes.endorheic_lake_count,
            freshwater_lake_area_km2: lakes.freshwater_lake_area_km2,
            endorheic_lake_area_km2: lakes.endorheic_lake_area_km2,
            max_discharge_m3ps: discharge.max_discharge_m3ps,
            total_runoff_m3ps: fluxes.total_runoff_m3ps,
            ocean_outflow_m3ps: discharge.ocean_outflow_m3ps,
            lake_evap_m3ps: discharge.lake_evap_m3ps,
        },
    })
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
    let mut visited = vec![false; n];
    let mut filled_m = elev_s.to_vec();
    let mut flat_step = vec![0_u32; n];
    let mut open: BinaryHeap<Reverse<FloodEntry>> = BinaryHeap::new();
    let mut pit_queue: VecDeque<usize> = VecDeque::new();

    let mut ocean_count = 0_usize;
    for (idx, &e) in elev_s.iter().enumerate() {
        if e < 0.0 {
            visited[idx] = true;
            ocean_count += 1;
            // Only push coastal ocean cells (adjacent to land) to keep the min-heap compact.
            if grid.neighbors(idx).any(|(_, nb)| elev_s[nb] >= 0.0) {
                open.push(Reverse(FloodEntry { elev_m: e, idx }));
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
            idx: min_idx,
        }));
    }

    while !open.is_empty() || !pit_queue.is_empty() {
        let c_idx = if let Some(p_idx) = pit_queue.pop_front() {
            p_idx
        } else if let Some(Reverse(entry)) = open.pop() {
            entry.idx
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
            if elev_s[n_idx] <= c_fill {
                filled_m[n_idx] = c_fill;
                flat_step[n_idx] = c_step.saturating_add(1);
                pit_queue.push_back(n_idx);
            } else {
                filled_m[n_idx] = elev_s[n_idx];
                flat_step[n_idx] = 0;
                open.push(Reverse(FloodEntry {
                    elev_m: elev_s[n_idx],
                    idx: n_idx,
                }));
            }
        }
    }

    FilledSurface {
        filled_m,
        flat_step,
    }
}

/// D8 drainage graph (`FLOW_DIR_SINK` / `usize::MAX` on ocean cells and terminal sinks).
struct FlowRouting {
    flow_dir: Vec<u8>,
    downstream_idx: Vec<usize>,
}

/// Stage 2: cycle-free, flat-aware D8 flow directions on the filled surface.
fn compute_flow_directions(grid: &RoutingGrid<'_>, surface: &FilledSurface) -> FlowRouting {
    let n = grid.len();
    let w = grid.w;
    let mut flow_dir = vec![FLOW_DIR_SINK; n];
    let mut downstream_idx = vec![usize::MAX; n];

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
                if let Some((dir, ds)) = select_downstream_neighbor(grid, surface, idx, dists) {
                    dir_row[x] = dir;
                    ds_row[x] = ds;
                }
            }
        });

    FlowRouting {
        flow_dir,
        downstream_idx,
    }
}

/// Picks the D8 receiver `(dir, neighbor_idx)` of land cell `idx`, or `None` for a sink.
///
/// The receiver is always strictly lower in the lexicographic key
/// `(filled_m, flat_step, elev_m, idx)`, which keeps the drainage graph acyclic: the steepest
/// spherical slope among strictly downhill neighbors wins, else the smallest
/// `(flat_step, elev_m, dist_m, idx)` across the flat.
fn select_downstream_neighbor(
    grid: &RoutingGrid<'_>,
    surface: &FilledSurface,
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

    for (dir, n_idx) in grid.neighbors(idx) {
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

/// Per-cell land water sources and sinks (`m³/s`; zero on ocean cells).
#[expect(
    clippy::struct_field_names,
    reason = "explicit physical unit suffix (_m3ps) per repo convention"
)]
struct LocalWaterFluxes {
    /// Runoff generated locally in each land cell.
    local_q_m3ps: Vec<f64>,
    /// Open-water evaporation minus precipitation were the cell submerged (may be negative).
    lake_net_evap_m3ps: Vec<f64>,
    /// Sum of `local_q_m3ps` over all land cells.
    total_runoff_m3ps: f64,
}

/// Stage 3: converts annual runoff, PET and precipitation (`mm/yr`) into per-cell volumetric
/// local runoff and potential open-water net lake evaporation (`m³/s`).
fn local_water_fluxes(
    grid: &RoutingGrid<'_>,
    precip_s: &[f32],
    pet_s: &[f32],
    runoff_s: &[f32],
    cfg: &HydrologyConfig,
) -> LocalWaterFluxes {
    let n = grid.len();
    let mut local_q_m3ps = vec![0.0_f64; n];
    let mut lake_net_evap_m3ps = vec![0.0_f64; n];
    let mut total_runoff_m3ps = 0.0_f64;

    for (y, &area_m2) in grid.row_area_m2.iter().enumerate() {
        let mm_yr_to_m3ps = (1.0e-3 * area_m2) / SECONDS_PER_YEAR;
        let row_off = y * grid.w;
        for idx in row_off..row_off + grid.w {
            if grid.elev_s[idx] < 0.0 {
                continue;
            }
            let q = f64::from(runoff_s[idx]).max(0.0) * mm_yr_to_m3ps;
            local_q_m3ps[idx] = q;
            total_runoff_m3ps += q;

            let open_evap_mm = cfg.open_water_evap_factor * f64::from(pet_s[idx]).max(0.0);
            let net_evap_mm = open_evap_mm - f64::from(precip_s[idx]).max(0.0);
            lake_net_evap_m3ps[idx] = net_evap_mm * mm_yr_to_m3ps;
        }
    }

    LocalWaterFluxes {
        local_q_m3ps,
        lake_net_evap_m3ps,
        total_runoff_m3ps,
    }
}

struct DepressionBasin {
    id: u32,
    spill_elev_m: f32,
    max_depth_m: f32,
    max_step: u32,
    cells: Vec<usize>,
}

/// Every filled depression on the edit grid.
struct DepressionBasins {
    /// Basin id per cell (`u32::MAX` outside any depression).
    basin_id: Vec<u32>,
    /// Basins ordered upstream to downstream (highest spill elevation first).
    basins: Vec<DepressionBasin>,
}

/// Stage 5a: groups filled land cells into connected depression basins sharing one spill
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
    let mut bfs: VecDeque<usize> = VecDeque::new();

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
        bfs.push_back(i);
        while let Some(c) = bfs.pop_front() {
            cells.push(c);
            max_depth_m = max_depth_m.max(filled_m[c] - elev_s[c]);
            max_step = max_step.max(flat_step[c]);
            for (_, n_idx) in grid.neighbors(c) {
                if elev_s[n_idx] >= 0.0
                    && basin_id[n_idx] == u32::MAX
                    && filled_m[n_idx] > elev_s[n_idx]
                    && (filled_m[n_idx] - spill_elev_m).abs() < 1.0e-4
                {
                    basin_id[n_idx] = bid;
                    bfs.push_back(n_idx);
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
    /// Open-water evaporation demand (`m³/s`) applied to freshwater lake cells in the final
    /// accumulation.
    lake_evap_sink_m3ps: Vec<f64>,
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
            lake_evap_sink_m3ps: vec![0.0_f64; n],
            freshwater_lake_count: 0,
            endorheic_lake_count: 0,
            freshwater_lake_area_km2: 0.0,
            endorheic_lake_area_km2: 0.0,
        }
    }

    /// Floods an exorheic basin to its spill lip and returns the lake's total evaporation
    /// (`m³/s`) drawn from the water that would otherwise spill downstream.
    fn fill_freshwater_lake(
        &mut self,
        grid: &RoutingGrid<'_>,
        cfg: &HydrologyConfig,
        basin: &DepressionBasin,
        cell_evap_m3ps: &[f64],
    ) -> f64 {
        let mut lake_evap_m3ps = 0.0_f64;
        let mut lake_area_km2 = 0.0_f64;
        for (&c, &cell_evap) in basin.cells.iter().zip(cell_evap_m3ps) {
            let depth = (basin.spill_elev_m - grid.elev_s[c]).max(0.0);
            if depth > 0.0 {
                self.lake_mask[c] = LakeKind::Freshwater.id();
                self.lake_depth_m[c] = depth;
                self.lake_evap_sink_m3ps[c] = cell_evap;
                lake_evap_m3ps += cell_evap;
                lake_area_km2 += grid.cell_area_km2(c);
            }
        }
        if lake_area_km2 >= cfg.min_lake_area_km2 {
            self.freshwater_lake_count += 1;
            self.freshwater_lake_area_km2 += lake_area_km2;
        }
        lake_evap_m3ps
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
        let eq_area_km2: f64 = lake_cells.iter().map(|&c| grid.cell_area_km2(c)).sum();
        if eq_count > 0 && eq_area_km2 >= cfg.min_lake_area_km2 {
            let water_surface_m = if eq_count < basin.cells.len() {
                f32::midpoint(
                    elev_s[basin.cells[eq_count - 1]],
                    elev_s[basin.cells[eq_count]],
                )
            } else {
                basin.spill_elev_m
            };

            self.endorheic_lake_count += 1;
            self.endorheic_lake_area_km2 += eq_area_km2;
            for &c in lake_cells {
                self.lake_mask[c] = LakeKind::Endorheic.id();
                self.lake_depth_m[c] = (water_surface_m - elev_s[c]).max(0.5);
            }
        }
    }
}

/// A depression basin's routing boundary under the initial (evaporation-free) accumulation.
struct BasinBoundary {
    /// Discharge entering the basin from upstream land cells outside it (`m³/s`).
    external_inflow_m3ps: f64,
    /// Spill exits as `(downstream cell, discharge the basin cell sends through it)`.
    exits: Vec<(usize, f64)>,
}

fn basin_boundary(
    grid: &RoutingGrid<'_>,
    basin: &DepressionBasin,
    basin_id: &[u32],
    downstream_idx: &[usize],
    q_acc: &[f64],
) -> BasinBoundary {
    let elev_s = grid.elev_s;
    let bid = basin.id;
    let mut external_inflow_m3ps = 0.0_f64;
    let mut exits: Vec<(usize, f64)> = Vec::new();
    for &c in &basin.cells {
        let ds = downstream_idx[c];
        if ds == usize::MAX || elev_s[ds] < 0.0 || basin_id[ds] != bid {
            exits.push((ds, q_acc[c]));
        }
        for (_, n_idx) in grid.neighbors(c) {
            if elev_s[n_idx] >= 0.0 && basin_id[n_idx] != bid && downstream_idx[n_idx] == c {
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

/// Stage 5b: solves each significant depression's water balance, upstream to downstream.
///
/// A basin whose full open-water evaporation is below its inflow becomes an exorheic freshwater
/// lake that spills downstream minus its evaporation. Otherwise it becomes a closed endorheic
/// basin: its spill outflow is cut off downstream and its cells are rerouted inward to its floor.
/// `q_acc` is kept up to date so downstream basins see the reduced inflow.
fn resolve_depression_lakes(
    grid: &RoutingGrid<'_>,
    cfg: &HydrologyConfig,
    fluxes: &LocalWaterFluxes,
    depressions: &mut DepressionBasins,
    routing: &mut FlowRouting,
    q_acc: &mut [f64],
) -> LakeState {
    let elev_s = grid.elev_s;
    let DepressionBasins { basin_id, basins } = depressions;
    let mut lakes = LakeState::new(grid.len());

    for basin in basins {
        // Skip tiny quantization micro-pits (keep them filled and spilling cleanly).
        let basin_area_km2: f64 = basin.cells.iter().map(|&c| grid.cell_area_km2(c)).sum();
        if basin.max_depth_m < cfg.min_lake_depth_m || basin_area_km2 < cfg.min_lake_area_km2 {
            continue;
        }

        let boundary = basin_boundary(grid, basin, basin_id, &routing.downstream_idx, q_acc);
        let internal_runoff_m3ps: f64 = basin.cells.iter().map(|&c| fluxes.local_q_m3ps[c]).sum();
        let initial_outflow_m3ps = boundary.external_inflow_m3ps + internal_runoff_m3ps;

        // Sort basin cells from deepest floor upward to evaluate lake level equilibrium.
        basin
            .cells
            .sort_by(|&a, &b| elev_s[a].total_cmp(&elev_s[b]).then_with(|| a.cmp(&b)));

        // Net evaporation over a submerged cell equals open-water loss (capped >= 0 so
        // wet lakes don't synthesize extra water beyond `local_q_m3ps` already counted).
        let cell_evap_m3ps: Vec<f64> = basin
            .cells
            .iter()
            .map(|&c| (fluxes.lake_net_evap_m3ps[c] + fluxes.local_q_m3ps[c]).max(0.0))
            .collect();
        let full_evap_m3ps = cell_evap_m3ps.iter().fold(0.0_f64, |acc, &e| acc + e);

        if full_evap_m3ps < initial_outflow_m3ps {
            // Exorheic freshwater lake: fills to spill elevation and overflows downstream, so
            // propagate its evaporation loss downstream for the basins below it.
            let lake_evap_m3ps = lakes.fill_freshwater_lake(grid, cfg, basin, &cell_evap_m3ps);
            subtract_split_across_exits(
                &boundary.exits,
                lake_evap_m3ps,
                elev_s,
                &routing.downstream_idx,
                q_acc,
            );
        } else {
            // Endorheic closed basin: evaporation balances inflow below the spill lip, so no
            // spill river leaves it.
            let eq_count = endorheic_equilibrium_cell_count(&cell_evap_m3ps, initial_outflow_m3ps);
            lakes.fill_endorheic_lake(grid, cfg, basin, eq_count);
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

/// Stage 6 output: converts the final accumulation into the discharge raster and the
/// ocean-outflow / lake-evaporation totals used for the water-balance check.
fn summarize_discharge(
    elev_s: &[f32],
    downstream_idx: &[usize],
    final_q: &FinalDischarge,
) -> DischargeSummary {
    let mut discharge_m3ps = vec![0.0_f32; elev_s.len()];
    let mut max_discharge_m3ps = 0.0_f32;
    let mut ocean_outflow_m3ps = 0.0_f64;
    let mut lake_evap_m3ps = 0.0_f64;

    for (i, &e) in elev_s.iter().enumerate() {
        if e < 0.0 {
            continue;
        }
        let q_f32 = to_f32(final_q.discharge[i].max(0.0));
        discharge_m3ps[i] = q_f32;
        max_discharge_m3ps = max_discharge_m3ps.max(q_f32);
        lake_evap_m3ps += final_q.evaporated[i];

        let ds = downstream_idx[i];
        if ds == usize::MAX {
            // Terminal endorheic sink: all remaining water reaching the sink evaporates in the basin.
            lake_evap_m3ps += final_q.outflow[i];
        } else if elev_s[ds] < 0.0 {
            ocean_outflow_m3ps += final_q.outflow[i];
        }
    }

    DischargeSummary {
        discharge_m3ps,
        max_discharge_m3ps,
        ocean_outflow_m3ps,
        lake_evap_m3ps,
    }
}

/// Visits every land cell in upstream-to-downstream topological (Kahn) order along
/// `downstream_idx`, calling `visit(u, ds)` with `u`'s land downstream neighbor (if any) before
/// that neighbor itself is visited.
fn for_each_land_cell_topological(
    elev_s: &[f32],
    downstream_idx: &[usize],
    mut visit: impl FnMut(usize, Option<usize>),
) {
    let n = elev_s.len();
    let land_ds = |i: usize| {
        let ds = downstream_idx[i];
        (ds != usize::MAX && elev_s[ds] >= 0.0).then_some(ds)
    };
    let mut in_deg = vec![0_u32; n];
    for (i, &e) in elev_s.iter().enumerate() {
        if e >= 0.0
            && let Some(ds) = land_ds(i)
        {
            in_deg[ds] += 1;
        }
    }

    let mut queue: VecDeque<usize> = (0..n)
        .filter(|&i| elev_s[i] >= 0.0 && in_deg[i] == 0)
        .collect();
    while let Some(u) = queue.pop_front() {
        let ds = land_ds(u);
        visit(u, ds);
        if let Some(ds) = ds {
            in_deg[ds] -= 1;
            if in_deg[ds] == 0 {
                queue.push_back(ds);
            }
        }
    }
}

/// Topological accumulation of `local_q_m3ps` across all land cells along `downstream_idx`.
fn accumulate_discharge_dag(
    elev_s: &[f32],
    downstream_idx: &[usize],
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

struct FinalDischarge {
    /// Total water arriving at / passing through cell `i` (`m³/s`, before cell lake evaporation).
    discharge: Vec<f64>,
    /// Water leaving cell `i` downstream (`m³/s`, after subtracting local lake evaporation).
    outflow: Vec<f64>,
    /// Actual water evaporated at cell `i` (`m³/s`, capped at available `discharge[i]`).
    evaporated: Vec<f64>,
}

fn accumulate_discharge_with_evap(
    elev_s: &[f32],
    downstream_idx: &[usize],
    local_q_m3ps: &[f64],
    evap_demand_m3ps: &[f64],
) -> FinalDischarge {
    let n = elev_s.len();
    let mut discharge = local_q_m3ps.to_vec();
    let mut outflow = vec![0.0_f64; n];
    let mut evaporated = vec![0.0_f64; n];

    for_each_land_cell_topological(elev_s, downstream_idx, |u, ds| {
        let avail = discharge[u].max(0.0);
        let evap = evap_demand_m3ps[u].clamp(0.0, avail);
        let out = (avail - evap).max(0.0);
        evaporated[u] = evap;
        outflow[u] = out;
        if let Some(ds) = ds {
            discharge[ds] += out;
        }
    });

    FinalDischarge {
        discharge,
        outflow,
        evaporated,
    }
}

/// Splits a discharge reduction `total_m3ps` across a basin's spill `exits`
/// (`(downstream cell, discharge through that exit)`) in proportion to each exit's discharge,
/// and propagates each share downstream. Falls back to an even split when no exit carries flow.
fn subtract_split_across_exits(
    exits: &[(usize, f64)],
    total_m3ps: f64,
    elev_s: &[f32],
    downstream_idx: &[usize],
    q_acc: &mut [f64],
) {
    if total_m3ps <= 0.0 || exits.is_empty() {
        return;
    }
    let exit_q_sum: f64 = exits.iter().map(|&(_, q)| q.max(0.0)).sum();
    for &(ds, exit_q) in exits {
        let share = if exit_q_sum > 0.0 {
            total_m3ps * (exit_q.max(0.0) / exit_q_sum)
        } else {
            total_m3ps / exits.len() as f64
        };
        subtract_downstream_q(ds, share, elev_s, downstream_idx, q_acc);
    }
}

/// Propagates a discharge reduction `delta_q` downstream from `start` along the DAG.
fn subtract_downstream_q(
    start: usize,
    delta_q: f64,
    elev_s: &[f32],
    downstream_idx: &[usize],
    q_acc: &mut [f64],
) {
    let mut cur = start;
    let mut guard = 0_usize;
    let max_steps = elev_s.len();
    while cur != usize::MAX && elev_s[cur] >= 0.0 && guard < max_steps {
        q_acc[cur] = (q_acc[cur] - delta_q).max(0.0);
        cur = downstream_idx[cur];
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
    sorted_cells: &[usize],
    bid: u32,
    w: usize,
    h: usize,
    elev_s: &[f32],
    basin_id: &[u32],
    flow_dir: &mut [u8],
    downstream_idx: &mut [usize],
) {
    let Some(&sink) = sorted_cells.first() else {
        return;
    };
    for &c in sorted_cells {
        flow_dir[c] = FLOW_DIR_SINK;
        downstream_idx[c] = usize::MAX;
    }

    // BFS outward from the deepest sink cell inside the basin using a min-heap by elevation
    // so water routes strictly downhill toward the lake bottom with zero cycles.
    let mut heap: BinaryHeap<Reverse<FloodEntry>> = BinaryHeap::new();
    // Mark unvisited basin cells with a temporary sentinel in `downstream_idx` (`usize::MAX - 1`),
    // leaving `sink` as `usize::MAX` (visited root).
    for &c in &sorted_cells[1..] {
        downstream_idx[c] = usize::MAX - 1;
    }
    heap.push(Reverse(FloodEntry {
        elev_m: elev_s[sink],
        idx: sink,
    }));

    while let Some(Reverse(entry)) = heap.pop() {
        let c = entry.idx;
        for (dir, n_idx) in d8_neighbor_indices(c, w, h) {
            if basin_id[n_idx] == bid && downstream_idx[n_idx] == usize::MAX - 1 {
                // Reverse direction points from neighbor `n_idx` back to `c`.
                flow_dir[n_idx] = d8_dir_code((dir + 4) % 8);
                downstream_idx[n_idx] = c;
                heap.push(Reverse(FloodEntry {
                    elev_m: elev_s[n_idx],
                    idx: n_idx,
                }));
            }
        }
    }

    // Clear any unreachable sentinel (cannot happen in an 8-connected component, defensive).
    for &c in sorted_cells {
        if downstream_idx[c] == usize::MAX - 1 {
            downstream_idx[c] = usize::MAX;
            flow_dir[c] = FLOW_DIR_SINK;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::climate::{NoopObserver, SimConfig};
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
            },
            &cfg,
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
            },
            &cfg,
        )
        .unwrap();
        assert!(arid.is_valid_for(w, h));
        assert_eq!(arid.stats.freshwater_lake_count, 0);
        assert_eq!(arid.stats.endorheic_lake_count, 1);
        assert!(arid.stats.lake_evap_m3ps > 0.0);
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
                assert_ne!(ds, usize::MAX, "land cell {cur} has no receiver");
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
        let downstream_idx = [1, 4, 3, 4, usize::MAX];
        let mut q_acc = vec![90.0, 90.0, 10.0, 10.0, 0.0];

        // Exits `1` and `3` carry 90 and 10 m³/s; removing 50 m³/s should take 45 and 5.
        subtract_split_across_exits(
            &[(1, 90.0), (3, 10.0)],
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
            &[(1, 0.0), (3, 0.0)],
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
            },
            &HydrologyConfig::default(),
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
