//! Climate and biomes of a region.
//!
//! Every month's temperature and rain come from the world. Temperature then follows the fine
//! relief, and so does rain within each world cell. Classes follow by the rules of the world.

use crate::classification::{
    Biome, SeasonalStats, classify_biome_from_stats, classify_koppen_from_stats,
};
use crate::climate::{MONTHS_PER_YEAR, SimClimate, apply_lapse_rate_c};
use crate::climate_25d::moisture::OrographicBudget;
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};

use super::patch::PatchLayout;
use super::snapshot::{RegionSnapshot, spread_over_sea};
use super::terrain::Site;

/// Additional rain per metre above the average height of the surroundings (`1/m`): about 5% per
/// 100 m, as on middle-sized mountains. Larger slopes are part of the world's rain.
const RAIN_PER_M: f64 = 5.0e-4;
/// Least and greatest change of rain by height.
const RAIN_CHANGE: (f64, f64) = (0.6, 1.5);

/// Climate of the world and the terrain it was made for.
#[derive(Debug, Clone, Copy)]
pub struct WorldClimate<'a> {
    /// Simulated climate.
    pub climate: &'a SimClimate,
    /// Height of the ground, and surface of lakes, relative to sea level (`m`).
    pub surface_elevation_m: &'a Grid<f32>,
    /// Balance of rain on mountains over [`Self::surface_elevation_m`].
    pub orographic_budget: &'a OrographicBudget,
}

/// What grows in dry land where a river waters the ground.
const fn watered(biome: Biome) -> Biome {
    match biome {
        Biome::HotDesert | Biome::SubtropicalScrub => Biome::Savanna,
        Biome::ColdDesert => Biome::TemperateGrassland,
        Biome::TemperateGrassland => Biome::TemperateDeciduousForest,
        Biome::Savanna => Biome::TropicalSeasonalForest,
        _ => biome,
    }
}

/// Monthly climate of the world cells under a region.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ClimatePatch {
    /// Temperature at sea level (`°C`).
    pub(super) sealevel_temp_c: Vec<Vec<f32>>,
    /// Rain and snow (`mm/month`), continued over the sea near land.
    pub(super) precip_mm: Vec<Vec<f32>>,
    lapse_rate_c_per_m: f32,
}

impl ClimatePatch {
    pub(super) fn take(
        layout: &PatchLayout,
        elevation_m: &[f32],
        world: &WorldClimate<'_>,
    ) -> Result<Self, EngineError> {
        let temperature = &world.climate.temperature;
        let ground = world.surface_elevation_m;
        let sealevel_temp_c = temperature
            .sealevel_temp_monthly_c
            .iter()
            .map(|month| {
                (0..layout.len())
                    .map(|i| {
                        let (x, y) = layout.world_cell(i);
                        month.sample_bilinear(ground.lat_deg(y), ground.lon_deg(x))
                    })
                    .collect()
            })
            .collect();
        let precip_mm = (0..MONTHS_PER_YEAR)
            .map(|month| {
                let rain = (0..layout.len())
                    .map(|i| {
                        world.climate.moisture.sample_precip_point_mm(
                            month,
                            layout.world_cell(i),
                            ground,
                            world.orographic_budget,
                        )
                    })
                    .collect::<Result<Vec<f32>, _>>()?;
                Ok(spread_over_sea(layout, elevation_m, rain))
            })
            .collect::<Result<_, EngineError>>()?;
        Ok(Self {
            sealevel_temp_c,
            precip_mm,
            lapse_rate_c_per_m: temperature.lapse_rate_c_per_m,
        })
    }
}

/// Climate and classes of one cell.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct CellClimate {
    pub(super) koppen: u8,
    pub(super) biome: u8,
    /// Annual mean (`°C`).
    pub(super) temp_c: f32,
    /// Annual sum (`mm`).
    pub(super) precip_mm: f32,
}

impl RegionSnapshot {
    /// Climate at a site whose ground is `elev_m` high. `by_river` says whether a river waters it.
    /// The sea has a climate but no classes.
    pub(super) fn climate_at(&self, site: &Site, elev_m: f32, by_river: bool) -> CellClimate {
        let patch = &self.climate;
        let change = self.rain_change(site, elev_m);
        let mut stats = SeasonalStats::default();
        let (mut temp_sum_c, mut precip_sum_mm) = (0.0_f32, 0.0_f32);
        for (month, (sealevel_c, rain_mm)) in patch
            .sealevel_temp_c
            .iter()
            .zip(&patch.precip_mm)
            .enumerate()
        {
            let temp_c = apply_lapse_rate_c(
                to_f32(self.sample(sealevel_c, site)),
                elev_m,
                patch.lapse_rate_c_per_m,
            );
            let precip_mm = to_f32(change * self.sample(rain_mm, site));
            stats.push_month(month, temp_c, precip_mm);
            temp_sum_c += temp_c;
            precip_sum_mm += precip_mm;
        }
        let (koppen, biome) = if elev_m < 0.0 {
            (0, 0)
        } else {
            let koppen = classify_koppen_from_stats(&stats);
            let biome = classify_biome_from_stats(koppen, &stats, elev_m);
            let biome = if by_river { watered(biome) } else { biome };
            (koppen.id(), biome.id())
        };
        CellClimate {
            koppen,
            biome,
            temp_c: temp_sum_c / MONTHS_PER_YEAR as f32,
            precip_mm: precip_sum_mm,
        }
    }

    /// Rain at a height relative to rain at the average height around it. The change is
    /// proportional to the difference, so that it cancels out over a world cell.
    fn rain_change(&self, site: &Site, elev_m: f32) -> f64 {
        let around_m = self.sample(&self.smooth_elevation_m, site).max(0.0);
        let above_m = f64::from(elev_m).max(0.0) - around_m;
        above_m
            .mul_add(RAIN_PER_M, 1.0)
            .clamp(RAIN_CHANGE.0, RAIN_CHANGE.1)
    }
}
