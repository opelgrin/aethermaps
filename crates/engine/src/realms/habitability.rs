//! How many people the land can feed, from the monthly climate and the rivers.
//!
//! Everything follows continuous fields. Climate and biome classes would show their hard edges.

use rayon::prelude::*;

use crate::climate::{MONTHS_PER_YEAR, SECONDS_PER_YEAR, SimClimate};
use crate::edit_products::{LandMonth, map_land_months};
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::math::smoothstep;
use crate::params::PlanetParams;

use super::grid::StepKind;
use super::ground::{Ground, relief_scale};

/// Mean temperature (`°C`) at which crops begin to grow, and from which they grow fully.
const CROP_WARMTH_C: (f64, f64) = (5.0, 16.0);
/// Mean temperature (`°C`) above which heat stress reduces crop yields, and where it peaks.
const CROP_HEAT_C: (f64, f64) = (25.0, 35.0);
/// Share of crop growth lost at extreme heat.
const CROP_HEAT_LOSS: f64 = 0.65;
/// Ratio of actual to potential evaporation at which crops wither, and at which they lack nothing.
const CROP_WATER: (f64, f64) = (0.35, 0.8);
/// Share of level land under the plough. The rest is fallow, pasture, and woodland.
const FARMED_SHARE: f64 = 0.4;
/// Density that farmland approaches with ever longer seasons (`people/km²`).
const FARMING_LIMIT: f64 = 40.0;
/// Warm months at which grain crops begin to ripen, and at which a full summer harvest ripens.
const RIPENING_MONTHS: (f64, f64) = (2.8, 4.5);
/// Good crop-months that feed half of the farming limit.
const FARMING_MONTHS: f64 = 3.5;
/// Mean temperature (`°C`) at which tropical soil leaching begins, and at which it is full.
const LEACH_WARMTH_C: (f64, f64) = (16.0, 23.0);
/// Hot, wet months at which soils begin to lose their nutrients, and at which most are gone.
/// Temperate climates and short monsoon seasons stay below this range.
const WASHED_OUT_MONTHS: (f64, f64) = (4.0, 8.0);
/// Share of the harvest lost on soils that are washed out.
const WASHED_OUT_LOSS: f64 = 0.85;
/// People that herds feed where grass grows for half the year (`people/km²`).
const HERDING: f64 = 0.6;
/// Mean temperature (`°C`) at which grass begins to grow, and from which it grows fully.
const GRASS_WARMTH_C: (f64, f64) = (2.0, 12.0);

/// Relief (`m` over 40 km) at which fields become harder to find, and at which few are left.
const STEEP_M: (f64, f64) = (150.0, 1_200.0);
const STEEP_LOSS: f64 = 0.85;

/// Density on watered floodplains (`people/km²`).
const FLOODPLAIN: f64 = 200.0;
/// Width of the floodplain to either side of a river of `1 m³/s` (`m`). It grows with the square
/// root of discharge, as on regional maps.
const FLOOD_REACH_M: f64 = 150.0;
/// Discharge (`m³/s`) at which rivers begin to have a floodplain of their own, and from which it is
/// complete. The valleys of smaller streams are part of the land around them. Every cell drains
/// some water, so without this limit finer grids would feed more people.
const FLOODING_RIVER_M3PS: (f64, f64) = (100.0, 300.0);
/// Widest floodplain to either side that people can drain and water (`m`).
const WIDEST_FLOODPLAIN_M: f64 = 15_000.0;
/// Warm months at which floodplain crops begin to ripen, and at which a floodplain is used fully.
const FLOODPLAIN_MONTHS: (f64, f64) = (3.0, 6.5);
/// Share of a river that fields can take, and the length of the valley that shares it (`m`).
const IRRIGATED_SHARE: f64 = 0.3;
const SHARING_VALLEY_M: f64 = 1.0e6;

/// People fed by fishing along each kilometre of warm, ice-free shore.
const FISHING_PER_KM: f64 = 10.0;
/// Warmest month (`°C`) at which coastal fishing begins, and from which it is full.
const FISHING_WARMTH_C: (f64, f64) = (5.0, 12.0);

/// Ratio of rain to potential evaporation below which deserts slow travel, and at which most.
const DESERT_RAIN: (f64, f64) = (0.25, 0.04);
/// Warmest month (`°C`) below which cold land slows travel, and at which most.
const ICE_WARMTH_C: (f64, f64) = (8.0, 0.0);
/// Rain (`mm/yr`) from which forest slows travel, and at which most.
const FOREST_RAIN_MM: (f64, f64) = (1_500.0, 3_000.0);
/// How many times slower the climate makes travel at most: desert and ice, or dense forest.
const HARSH_DRAG: f64 = 3.0;
const FOREST_DRAG: f64 = 2.5;

/// What [`summarize`] would say about a cell without land.
pub(super) const SEA_SUMMARY: [f32; 5] = [0.0, 0.0, 0.0, 1.0, 0.0];

/// What the climate offers in each raster cell, before slopes and rivers.
pub(super) struct LandClimate {
    /// Density that rain-fed farming and herding support (`people/km²`).
    pub(super) rainfed_per_km2: Grid<f32>,
    /// Density that a floodplain would support here (`people/km²`).
    pub(super) floodplain_per_km2: Grid<f32>,
    /// Water that a floodplain needs from its river (`mm/yr`).
    pub(super) thirst_mm: Grid<f32>,
    /// How many times slower the climate makes travel.
    pub(super) drag: Grid<f32>,
    /// Share of coastal fishing that summer warmth allows (`0..=1`).
    pub(super) fishing_warmth: Grid<f32>,
}

impl LandClimate {
    /// Goes through the 12 months once; `surface_elev_m` is the terrain with lakes filled.
    pub(super) fn new(
        climate: &SimClimate,
        surface_elev_m: &Grid<f32>,
        params: &PlanetParams,
    ) -> Result<Self, EngineError> {
        let cells = map_land_months(climate, surface_elev_m, params, SEA_SUMMARY, summarize)?;
        Ok(Self::from_cells(&cells))
    }

    /// Takes what [`summarize`] says about each cell, and [`SEA_SUMMARY`] on water.
    pub(super) fn from_cells(cells: &Grid<[f32; 5]>) -> Self {
        Self {
            rainfed_per_km2: cells.map(|c| c[0]),
            floodplain_per_km2: cells.map(|c| c[1]),
            thirst_mm: cells.map(|c| c[2]),
            drag: cells.map(|c| c[3]),
            fishing_warmth: cells.map(|c| c[4]),
        }
    }
}

fn ramp((from, to): (f64, f64), x: f64) -> f64 {
    ((x - from) / (to - from)).clamp(0.0, 1.0)
}

/// Rain-fed density, floodplain density, thirst, travel drag, and coastal fishing warmth.
pub(super) fn summarize(months: &[LandMonth; MONTHS_PER_YEAR]) -> [f32; 5] {
    let (mut crops, mut grass, mut warmth, mut soaked) = (0.0, 0.0, 0.0, 0.0);
    let (mut rain_mm, mut pet_mm, mut warmest_c) = (0.0, 0.0, f64::NEG_INFINITY);
    for month in months {
        let temp_c = f64::from(month.temp_c);
        let warm = ramp(CROP_WARMTH_C, temp_c);
        let crop_temp = warm * (1.0 - CROP_HEAT_LOSS * ramp(CROP_HEAT_C, temp_c));
        let watered = if month.pet_mm > 0.0 {
            month.evap_mm / month.pet_mm
        } else {
            0.0
        };
        crops += crop_temp * ramp(CROP_WATER, watered);
        grass += ramp(GRASS_WARMTH_C, temp_c) * watered;
        warmth += warm;
        // Heavy rain in tropical heat leaches soil nutrients when no dry or cool season intervenes.
        soaked += ramp(LEACH_WARMTH_C, temp_c)
            * ramp((0.8, 1.3), month.precip_mm / month.pet_mm.max(1.0));
        rain_mm += month.precip_mm;
        pet_mm += month.pet_mm;
        warmest_c = temp_c.max(warmest_c);
    }
    let washed_out = smoothstep(WASHED_OUT_MONTHS.0, WASHED_OUT_MONTHS.1, soaked);
    let fertile = 1.0 - WASHED_OUT_LOSS * washed_out;
    let ripens = smoothstep(RIPENING_MONTHS.0, RIPENING_MONTHS.1, warmth);
    let yields = ripens * crops.powi(2) / (crops.powi(2) + FARMING_MONTHS.powi(2));
    let farming = FARMED_SHARE * FARMING_LIMIT * fertile * yields;
    let herding = HERDING * smoothstep(1.5, 6.0, grass);
    let floodplain =
        FLOODPLAIN * smoothstep(FLOODPLAIN_MONTHS.0, FLOODPLAIN_MONTHS.1, warmth) * fertile;

    let forest = ramp(FOREST_RAIN_MM, rain_mm) * ramp(CROP_WARMTH_C, warmest_c);
    let harsh = if pet_mm > 0.0 {
        ramp(DESERT_RAIN, rain_mm / pet_mm).max(ramp(ICE_WARMTH_C, warmest_c))
    } else {
        1.0
    };
    let drag = (1.0 + (HARSH_DRAG - 1.0) * harsh).max(1.0 + (FOREST_DRAG - 1.0) * forest);
    let fishing_warmth = ramp(FISHING_WARMTH_C, warmest_c);
    [
        farming.max(herding),
        floodplain,
        (pet_mm - rain_mm).max(0.0),
        drag,
        fishing_warmth,
    ]
    .map(to_f32)
}

/// Density of the people that each land cell feeds (`people/km²`); zero on water.
pub(super) fn people_per_km2(ground: &Ground, climate: &LandClimate) -> Vec<f32> {
    let grid = &ground.grid;
    let merge = |raster: &Grid<f32>| grid.geom.merge::<f32>(raster.as_slice());
    let rainfed = merge(&climate.rainfed_per_km2);
    let floodplain = merge(&climate.floodplain_per_km2);
    let thirst_mm = merge(&climate.thirst_mm);
    let fishing_warmth = merge(&climate.fishing_warmth);
    let scale = relief_scale(ground.relief_reach_m);
    let steep_range = (STEEP_M.0 * scale, STEEP_M.1 * scale);
    (0..grid.len())
        .into_par_iter()
        .map(|cell| {
            if ground.water[cell] {
                return 0.0;
            }
            let steep = ramp(steep_range, f64::from(ground.relief_m[cell]));
            let on_slopes = 1.0 - STEEP_LOSS * steep;
            let area_km2 = grid.area_km2(cell);
            let (mut river_km, mut shore_km) = (0.0, 0.0);
            grid.for_each_step(cell, |step| {
                let to = step.to as usize;
                if ground.receiver[cell] == step.to {
                    river_km = f64::from(step.km);
                }
                if step.kind == StepKind::Side && ground.water[to] {
                    // The shared side is as long as the cell is wide across the step.
                    let open_water = 1.0 - f64::from(ground.ice_share[to]);
                    shore_km += open_water * area_km2 / f64::from(step.km);
                }
            });
            let discharge = f64::from(ground.discharge_m3ps[cell]);
            let reach_m = (FLOOD_REACH_M * discharge.sqrt()).min(WIDEST_FLOODPLAIN_M)
                * ramp(FLOODING_RIVER_M3PS, discharge);
            let flooded = (2.0 * reach_m * 1.0e-3 * river_km / area_km2).min(1.0);
            let need_m3 = 2.0 * reach_m * SHARING_VALLEY_M * thirst_mm[cell] * 1.0e-3;
            let supply_m3 = IRRIGATED_SHARE * discharge * SECONDS_PER_YEAR;
            let watered = (supply_m3 / need_m3.max(1.0)).min(1.0);
            let valley = (floodplain[cell] * watered).max(rainfed[cell]);
            let density = rainfed[cell] * (1.0 - flooded) + valley * flooded;
            let fishing = FISHING_PER_KM * fishing_warmth[cell] * shore_km / area_km2;
            to_f32(density * on_slopes + fishing)
        })
        .collect()
}
