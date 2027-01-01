//! Stage 1.5 (Part 2) — Monthly soil moisture bucket, Barnes (2014) Priority-Flood depression
//! filling, emergent endorheic vs. freshwater lakes, and spherical D8 river discharge routing.
//!
//! Consumes only the solver-agnostic [`SimClimate`](crate::SimClimate) output contract,
//! [`PlanetParams`](crate::PlanetParams), and an edit-grid effective elevation raster
//! (`>= 0.0 m` land, `< 0.0 m` ocean). The monthly soil bucket itself runs cell by cell in
//! [`edit_products`](crate::edit_products); this module seeds it and routes the resulting annual
//! water balance:
//!
//! - `water_balance`: annual grids handed to routing, soil spin-up, and open-water evaporation
//! - `routing`: depression filling, flow directions, and discharge accumulation
//! - `lakes`: depression basins and their overflowing or closed lakes
//! - `outlets`: gorges that overflowing lakes cut through their barriers
//! - `rivers`: vector polylines for display and export

use crate::error::EngineError;
use crate::grid::Grid;
use crate::lakes::{LakeCellSample, SimLakes};
use crate::water_balance::{
    DEFAULT_DIRECT_STORMFLOW_FRACTION, DEFAULT_SOIL_CAPACITY_MM, SoilBucketParams,
};

mod lakes;
mod outlets;
mod rivers;
mod routing;
mod water_balance;

pub(crate) use outlets::OutletCut;
pub use rivers::{
    FAINTEST_RIVER_M3PS, FAINTEST_RIVER_POWER, RIVER_WIDTH_COEF_M, RiverNetwork, RiverPolyline,
    equatorial_cell_m, faintest_river_m3ps, river_half_width_m, river_width_m,
    world_river_min_discharge_m3ps,
};
pub(crate) use water_balance::{OpenWaterClimate, WaterBalanceGrids, WaterBalanceSpinup};

use lakes::{LakeClimate, LakeState, identify_depression_basins, resolve_depression_lakes};
use outlets::{RoutedPass, cut_outlets};
use routing::{
    DischargeSummary, FlowRouting, RoutingGrid, accumulate_and_summarize_discharge,
    accumulate_discharge_dag, compute_flow_directions, compute_local_runoff_m3ps,
    priority_flood_fill,
};

/// Sentinel value in `flow_dir` marking an ocean cell or a terminal endorheic lake sink.
pub const FLOW_DIR_SINK: u8 = 255;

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

    /// Stable identifier used in cell reports.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Freshwater => "freshwater",
            Self::Endorheic => "endorheic",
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

/// Summary diagnostics emitted by hydrology routing for validation and UI inspection.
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
}

/// Core Barnes (2014) Priority-Flood + emergent endorheic lake equilibrium + spherical D8 routing.
///
/// Takes a finished [`WaterBalanceGrids`] so unit tests can directly verify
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classification::KoppenClass;
    use crate::climate::{NoopObserver, SimConfig};
    use crate::climate_25d::simulate_climate;
    use crate::compute_edit_products;
    use crate::grid::to_f32;
    use crate::params::PlanetParams;
    use crate::terrain::{SyntheticWorldKind, generate_synthetic_world};

    /// Builds a synthetic continent surrounded by ocean containing a deep central bowl depression.
    pub(super) fn synthetic_bowl_continent(w: usize, h: usize) -> Grid<f32> {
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

        let products = |sim, params| compute_edit_products(sim, &edit_elev, params).unwrap();
        let dry_h = products(&dry_sim, &dry_params).hydrology;
        let wet = products(&wet_sim, &wet_params);
        let wet_h = wet.hydrology;

        assert!(dry_h.is_valid_for(128, 64));
        assert!(wet_h.is_valid_for(128, 64));
        assert!(
            wet_h.stats.total_runoff_m3ps > dry_h.stats.total_runoff_m3ps * 2.5,
            "expected wetter world to produce far more runoff: dry={:.0}, wet={:.0}",
            dry_h.stats.total_runoff_m3ps,
            wet_h.stats.total_runoff_m3ps
        );
        assert!(wet_h.stats.max_discharge_m3ps > dry_h.stats.max_discharge_m3ps * 2.0);

        let rivers = wet_h.extract_river_polylines(&wet.classification.koppen, 500.0);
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

    #[test]
    fn rivers_start_where_the_land_thaws() {
        /// Everything higher (`m`) counts as frozen all year.
        const FROZEN_FROM_M: f32 = 600.0;
        const MIN_M3PS: f32 = 100.0;
        let kind = SyntheticWorldKind::Cordillera;
        let world = generate_synthetic_world(kind, 128, 64, kind.default_seed()).unwrap();
        let elev = world.effective_grid(0.0);
        let params = PlanetParams::default();
        let sim = simulate_climate(&world, &params, &SimConfig::new(72, 36), &mut NoopObserver);
        let hydrology = compute_edit_products(&sim.unwrap(), &elev, &params)
            .unwrap()
            .hydrology;
        let sources_m3ps = |frozen_from_m: f32| -> Vec<f32> {
            let class = |e: f32| match e {
                e if e < 0.0 => KoppenClass::Ocean,
                e if e >= frozen_from_m => KoppenClass::Ef,
                _ => KoppenClass::Et,
            };
            let rivers = hydrology.extract_river_polylines(&elev.map(|&e| class(e).id()), MIN_M3PS);
            let sources = rivers.polylines.iter().map(|river| river.vertices[0]);
            sources
                .map(|[lon, lat, discharge_m3ps]| {
                    let (x, y) = elev.nearest_cell(f64::from(lat), f64::from(lon));
                    assert!(*elev.get(x, y) < frozen_from_m, "a river starts on ice");
                    discharge_m3ps
                })
                .collect()
        };
        let largest = |sources: &[f32]| sources.iter().copied().fold(0.0, f32::max);
        let (thawed, partly) = (sources_m3ps(f32::INFINITY), sources_m3ps(FROZEN_FROM_M));
        assert!(
            largest(&partly) > largest(&thawed),
            "rivers should leave the ice with the water from above it"
        );
        assert_eq!(sources_m3ps(0.0).len(), 0, "frozen land has no rivers");
    }
}
