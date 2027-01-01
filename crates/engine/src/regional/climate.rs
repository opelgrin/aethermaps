//! Climate and biomes of a region.
//!
//! Every month's temperature and rain come from the world. Temperature then follows the fine
//! relief, and so does rain within each world cell. Classes follow by the rules of the world.

use std::borrow::Cow;

use rayon::prelude::*;

use crate::classification::{
    Biome, SeasonalStats, classify_biome_from_stats, classify_koppen_from_stats,
};
use crate::climate::{MONTHS_PER_YEAR, SimClimate, apply_lapse_rate_c, check_month};
use crate::climate_25d::moisture::OrographicBudget;
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};

use super::Region;
use super::patch::PatchLayout;
use super::snapshot::RegionSnapshot;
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
    /// Rain and snow (`mm/month`).
    pub(super) precip_mm: Vec<Vec<f32>>,
    pub(super) lapse_rate_c_per_m: f32,
}

impl ClimatePatch {
    pub(super) fn take(
        layout: &PatchLayout,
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
                (0..layout.len())
                    .into_par_iter()
                    .map(|i| {
                        world.climate.moisture.sample_precip_point_mm(
                            month,
                            layout.world_cell(i),
                            ground,
                            world.orographic_budget,
                        )
                    })
                    .collect()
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
        let source = site.source();
        let change = self.rain_change(source, elev_m);
        let mut stats = SeasonalStats::default();
        let (mut temp_sum_c, mut precip_sum_mm) = (0.0_f32, 0.0_f32);
        for month in 0..MONTHS_PER_YEAR {
            let temp_c = self.temp_c(month, source, elev_m);
            let precip_mm = to_f32(change * self.rain_mm(month, source));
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

    /// Temperature of a month (`°C`) at `elev_m`, with the weather of a place in the patch.
    fn temp_c(&self, month: usize, source: (f64, f64), elev_m: f32) -> f32 {
        let sealevel_c = self.sample_at(&self.climate.sealevel_temp_c[month], source);
        apply_lapse_rate_c(to_f32(sealevel_c), elev_m, self.climate.lapse_rate_c_per_m)
    }

    /// Rain of a month (`mm`) at the average height around a place in the patch.
    fn rain_mm(&self, month: usize, source: (f64, f64)) -> f64 {
        self.sample_at(&self.climate.precip_mm[month], source)
    }

    /// Rain at a height relative to rain at the average height around it. The change is
    /// proportional to the difference, so that it cancels out over a world cell.
    fn rain_change(&self, source: (f64, f64), elev_m: f32) -> f64 {
        let around_m = self.sample_at(&self.smooth_elevation_m, source).max(0.0);
        let above_m = f64::from(elev_m).max(0.0) - around_m;
        above_m
            .mul_add(RAIN_PER_M, 1.0)
            .clamp(RAIN_CHANGE.0, RAIN_CHANGE.1)
    }
}

/// What the climate of single months is calculated from. Twelve rasters of each kind would take
/// about ten times as much memory.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct MonthlyClimate {
    world: RegionSnapshot,
    /// Column and row of the patch whose weather every cell has.
    sources: Vec<[f32; 2]>,
}

impl MonthlyClimate {
    /// `sites` holds the cells of the finished map, row by row.
    pub(super) fn new<'a>(
        world: &RegionSnapshot,
        sites: impl IndexedParallelIterator<Item = &'a Site>,
    ) -> Self {
        Self {
            world: world.clone(),
            sources: sites
                .map(|site| [to_f32(site.source().0), to_f32(site.source().1)])
                .collect(),
        }
    }

    fn source(&self, cell: usize) -> (f64, f64) {
        let [x, y] = self.sources[cell];
        (f64::from(x), f64::from(y))
    }
}

impl Region {
    /// Mean temperature (`°C`) of a month counted from `0`, or of the year.
    pub fn temp_c(&self, month: Option<usize>) -> Result<Cow<'_, Grid<f32>>, EngineError> {
        month.map_or(Ok(Cow::Borrowed(&self.annual_temp_c)), |month| {
            self.month_temp_c(month).map(Cow::Owned)
        })
    }

    /// Rain and snow (`mm`) of a month counted from `0`, or of the year.
    pub fn precip_mm(&self, month: Option<usize>) -> Result<Cow<'_, Grid<f32>>, EngineError> {
        month.map_or(Ok(Cow::Borrowed(&self.annual_precip_mm)), |month| {
            self.month_precip_mm(month).map(Cow::Owned)
        })
    }

    /// Mean temperature of a month (`°C`), counted from `0`.
    pub fn month_temp_c(&self, month: usize) -> Result<Grid<f32>, EngineError> {
        self.month_raster(month, |cell| self.temp_at_c(month, cell))
    }

    /// Rain and snow of a month (`mm`), counted from `0`.
    pub fn month_precip_mm(&self, month: usize) -> Result<Grid<f32>, EngineError> {
        self.month_raster(month, |cell| self.precip_at_mm(month, cell))
    }

    /// Temperature (`°C`) and rain (`mm`) of every month in one cell.
    #[must_use]
    pub fn months_at(
        &self,
        x: usize,
        y: usize,
    ) -> ([f32; MONTHS_PER_YEAR], [f32; MONTHS_PER_YEAR]) {
        let cell = y * self.elevation_m.width() + x;
        (
            std::array::from_fn(|month| self.temp_at_c(month, cell)),
            std::array::from_fn(|month| self.precip_at_mm(month, cell)),
        )
    }

    fn month_raster(
        &self,
        month: usize,
        value: impl Fn(usize) -> f32 + Sync,
    ) -> Result<Grid<f32>, EngineError> {
        check_month(month)?;
        let (w, h) = (self.elevation_m.width(), self.elevation_m.height());
        Grid::from_par_fn(w, h, |x, y| value(y * w + x))
    }

    fn temp_at_c(&self, month: usize, cell: usize) -> f32 {
        let elev_m = self.elevation_m.as_slice()[cell];
        let monthly = &self.monthly;
        monthly.world.temp_c(month, monthly.source(cell), elev_m)
    }

    fn precip_at_mm(&self, month: usize, cell: usize) -> f32 {
        let elev_m = self.elevation_m.as_slice()[cell];
        let (world, source) = (&self.monthly.world, self.monthly.source(cell));
        to_f32(world.rain_change(source, elev_m) * world.rain_mm(month, source))
    }

    /// Projection of this region's flat equal-area grid.
    #[must_use]
    pub(crate) const fn projection(&self) -> super::Projection {
        self.monthly.world.projection
    }

    /// Physical height of one world edit cell (`m`) in the parent world.
    #[must_use]
    pub(crate) fn world_cell_m(&self) -> f64 {
        self.monthly.world.world_cell_rad * crate::grid::EARTH_RADIUS_M
    }

    /// Smooth invertible world-to-region bend (`Bends::bent`), evaluated at fixed world-anchored
    /// octaves so overlapping regions agree regardless of frame size or detail tier.
    #[must_use]
    pub(crate) fn bent_unit(&self, source: [f64; 3]) -> [f64; 3] {
        let world_cell_rad = self.monthly.world.world_cell_rad;
        let bends = super::warp::Bends::new(world_cell_rad);
        let octaves = bends.octaves(world_cell_rad / 16.0);
        bends.bent(source, octaves)
    }

    /// Inverse of [`Self::bent_unit`]: maps a bent globe point back to its smooth world position.
    #[must_use]
    pub(crate) fn unbent_unit(&self, bent: [f64; 3]) -> [f64; 3] {
        let world_cell_rad = self.monthly.world.world_cell_rad;
        let bends = super::warp::Bends::new(world_cell_rad);
        let octaves = bends.octaves(world_cell_rad / 16.0);
        bends.source(bent, octaves)
    }

    /// Maps a world `(lat_deg, lon_deg)` through [`Self::bent_unit`] onto this region's planar map
    /// (`m` east and north of the centre).
    #[must_use]
    pub(crate) fn bent_lat_lon_to_map(&self, lat_deg: f64, lon_deg: f64) -> (f64, f64) {
        let source =
            crate::noise::SphericalNoise::unit_sphere(lat_deg.to_radians(), lon_deg.to_radians());
        self.projection().to_map(self.bent_unit(source))
    }
}
