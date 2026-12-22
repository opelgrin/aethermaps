//! ERA5 1991–2020 monthly reference climatology and the regional Earth bias report.
//!
//! Köppen agreement and the global mean cannot see rain falling in the wrong place, so `validate`
//! also compares modeled fields with ERA5 region by region. The numbers are diagnostics, not a
//! gate: Earth is a macro sanity check, not a fitting target.

use std::path::Path;

use aether_engine::{Grid, MONTHS_PER_YEAR, SimClimate};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::fixtures::open_png;
use crate::report::{Era5BiasReport, Era5RegionReport};

/// Along-row distance (`km`) from the sea within which a land cell counts as coastal.
const COAST_KM: f64 = 300.0;
/// Along-row distance (`km`) from the sea to the west beyond which a cell is deep interior.
const INTERIOR_KM: f64 = 1_500.0;

/// `era5_climatology` entry of `fixtures/earth_reference.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Era5Encoding {
    pub file: String,
    pub width: usize,
    pub height: usize,
    /// Fields in stacking order, each holding 12 consecutive monthly tiles.
    pub fields: Vec<Era5FieldEncoding>,
}

/// 8-bit encoding of one stacked field: code `0` is no data, `1..=255` spans `[min, max]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Era5FieldEncoding {
    pub name: String,
    pub min: f32,
    pub max: f32,
    /// `true` when codes are spaced by the square root of the normalized value.
    #[serde(default)]
    pub sqrt: bool,
}

impl Era5FieldEncoding {
    fn decode(&self, code: u8) -> f32 {
        if code == 0 {
            return f32::NAN;
        }
        let frac = f32::from(code - 1) / 254.0;
        let frac = if self.sqrt { frac * frac } else { frac };
        self.min + frac * (self.max - self.min)
    }
}

type Monthly = [Grid<f32>; MONTHS_PER_YEAR];

/// Decoded monthly ERA5 fields on the `180×90` reference grid (`NaN` where there is no data).
#[derive(Debug, Clone)]
pub(crate) struct Era5Climatology {
    pub air_temperature_c: Monthly,
    pub precipitation_mm: Monthly,
    pub sea_surface_temperature_c: Monthly,
    pub sea_ice_fraction: Monthly,
    pub evaporation_mm: Monthly,
    pub precipitable_water_mm: Monthly,
}

impl Era5Climatology {
    pub(crate) fn load(fixtures_dir: &Path, encoding: &Era5Encoding) -> Result<Self> {
        let (w, h) = (encoding.width, encoding.height);
        let tiles = encoding.fields.len() * MONTHS_PER_YEAR;
        let path = fixtures_dir.join(&encoding.file);
        let codes = open_png(&path, w, h * tiles)?.into_luma8().into_raw();

        let field = |name: &str| -> Result<Monthly> {
            let index = encoding
                .fields
                .iter()
                .position(|f| f.name == name)
                .with_context(|| format!("ERA5 fixture has no field `{name}`"))?;
            let spec = &encoding.fields[index];
            let months = codes
                .chunks_exact(w * h)
                .skip(index * MONTHS_PER_YEAR)
                .take(MONTHS_PER_YEAR)
                .map(|tile| {
                    Grid::from_vec(w, h, tile.iter().map(|&code| spec.decode(code)).collect())
                })
                .collect::<Result<Vec<_>, _>>()?;
            let Ok(months) = Monthly::try_from(months) else {
                bail!("ERA5 field `{name}` does not have {MONTHS_PER_YEAR} months");
            };
            Ok(months)
        };

        Ok(Self {
            air_temperature_c: field("air_temperature_c")?,
            precipitation_mm: field("precipitation_mm")?,
            sea_surface_temperature_c: field("sea_surface_temperature_c")?,
            sea_ice_fraction: field("sea_ice_fraction")?,
            evaporation_mm: field("evaporation_mm")?,
            precipitable_water_mm: field("precipitable_water_mm")?,
        })
    }
}

/// Position of one reference land cell relative to the sea along its own latitude row.
struct LandCell {
    lat_deg: f64,
    lon_deg: f64,
    sea_to_west_km: f64,
    sea_to_east_km: f64,
}

impl LandCell {
    fn is_coastal(&self) -> bool {
        self.sea_to_west_km.min(self.sea_to_east_km) <= COAST_KM
    }

    fn is_northern_midlatitude(&self) -> bool {
        (35.0..62.0).contains(&self.lat_deg)
    }
}

type RegionTest = fn(&LandCell) -> bool;

/// Diagnostic regions. Fixed by the reference land mask, never by the model's own mask, so two
/// model versions are always compared over the same cells.
const REGIONS: [(&str, RegionTest); 8] = [
    ("all_land", |_| true),
    ("n_midlat_west_coast", |c| {
        c.is_northern_midlatitude() && c.sea_to_west_km <= COAST_KM
    }),
    ("n_midlat_east_coast", |c| {
        c.is_northern_midlatitude() && c.sea_to_east_km <= COAST_KM
    }),
    ("n_midlat_interior", |c| {
        c.is_northern_midlatitude() && c.sea_to_west_km > INTERIOR_KM && !c.is_coastal()
    }),
    ("russia_50_62n_30_95e", |c| {
        (50.0..62.0).contains(&c.lat_deg) && (30.0..95.0).contains(&c.lon_deg)
    }),
    ("subtropical_coast", |c| {
        (15.0..35.0).contains(&c.lat_deg.abs()) && c.is_coastal()
    }),
    ("subtropical_inland", |c| {
        (15.0..35.0).contains(&c.lat_deg.abs()) && !c.is_coastal()
    }),
    ("tropics", |c| c.lat_deg.abs() < 15.0),
];

/// Distance (`km`) along row `y` from cell `x` to the nearest sea cell in direction `step`
/// (`-1` west, `+1` east); infinite when the whole row is land.
fn sea_distance_km(land: &Grid<bool>, x: usize, y: usize, step: isize) -> f64 {
    let w = land.width();
    let mut cx = x;
    for cells in 1..w {
        #[expect(
            clippy::cast_possible_wrap,
            reason = "grid coordinates and widths fit in isize"
        )]
        let next = cx as isize + step;
        cx = land.wrap_x(next);
        if !*land.get(cx, y) {
            return cells as f64 * land.dx_m(y) / 1_000.0;
        }
    }
    f64::INFINITY
}

fn annual(months: &Monthly, weight: f64) -> Vec<f64> {
    (0..months[0].as_slice().len())
        .map(|i| {
            weight
                * months
                    .iter()
                    .map(|m| f64::from(m.as_slice()[i]))
                    .sum::<f64>()
        })
        .collect()
}

/// Area-weighted sums over the cells where `select` holds.
struct AreaMean<'a> {
    area: &'a [f64],
    cells: Vec<usize>,
}

impl AreaMean<'_> {
    fn area_total(&self) -> f64 {
        self.cells.iter().map(|&i| self.area[i]).sum()
    }

    fn of(&self, value: impl Fn(usize) -> f64) -> f64 {
        self.cells
            .iter()
            .map(|&i| value(i) * self.area[i])
            .sum::<f64>()
            / self.area_total()
    }
}

/// Compares the modeled Earth climate with ERA5. `annual_precip_edit_mm` is the downscaled
/// edit-grid precipitation the user sees; it is averaged back onto the reference grid.
pub(crate) fn evaluate_era5_bias(
    climate: &SimClimate,
    annual_precip_edit_mm: &Grid<f32>,
    era5: &Era5Climatology,
    reference_koppen: &Grid<u8>,
) -> Result<Era5BiasReport> {
    let (w, h) = (reference_koppen.width(), reference_koppen.height());
    ensure!(
        climate.ocean_mask.width() == w && climate.ocean_mask.height() == h,
        "ERA5 comparison needs the {w}x{h} reference sim grid"
    );
    let mean_weight = 1.0 / MONTHS_PER_YEAR as f64;

    let area: Vec<f64> = (0..w * h)
        .map(|i| reference_koppen.cell_area_m2(i / w))
        .collect();
    let land = reference_koppen.map(|&class| class != 0);
    let cells: Vec<(usize, LandCell)> = (0..w * h)
        .filter(|&i| land.as_slice()[i])
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let cell = LandCell {
                lat_deg: land.lat_deg(y),
                lon_deg: land.lon_deg(x),
                sea_to_west_km: sea_distance_km(&land, x, y, -1),
                sea_to_east_km: sea_distance_km(&land, x, y, 1),
            };
            (i, cell)
        })
        .collect();

    let precip = annual_precip_edit_mm.downsample_area_weighted(w, h)?;
    let precip = precip.as_slice();
    let evap = annual(&climate.moisture.evaporation_monthly_mm, 1.0);
    let temp = annual(&climate.temperature.surface_temp_monthly_c, mean_weight);
    let water = annual(&climate.moisture.precipitable_water_monthly_mm, mean_weight);
    let ref_precip = annual(&era5.precipitation_mm, 1.0);
    let ref_evap = annual(&era5.evaporation_mm, 1.0);
    let ref_temp = annual(&era5.air_temperature_c, mean_weight);
    let ref_water = annual(&era5.precipitable_water_mm, mean_weight);

    let regions = REGIONS
        .iter()
        .map(|&(name, contains)| {
            let mean = AreaMean {
                area: &area,
                cells: cells
                    .iter()
                    .filter(|(_, cell)| contains(cell))
                    .map(|&(i, _)| i)
                    .collect(),
            };
            let precip_mm = mean.of(|i| f64::from(precip[i]));
            let ref_precip_mm = mean.of(|i| ref_precip[i]);
            Era5RegionReport {
                region: name.to_string(),
                cells: mean.cells.len(),
                precip_mm,
                ref_precip_mm,
                precip_ratio: precip_mm / ref_precip_mm,
                evap_mm: mean.of(|i| evap[i]),
                ref_evap_mm: mean.of(|i| ref_evap[i]),
                temp_mean_c: mean.of(|i| temp[i]),
                ref_temp_mean_c: mean.of(|i| ref_temp[i]),
                precipitable_water_mm: mean.of(|i| water[i]),
                ref_precipitable_water_mm: mean.of(|i| ref_water[i]),
            }
        })
        .collect();

    let is_model_ocean = |i: usize| climate.ocean_mask.as_slice()[i] != 0;
    let sst = annual(&climate.ocean.sst_monthly_c, mean_weight);
    let ref_sst = annual(&era5.sea_surface_temperature_c, mean_weight);
    let ice = annual(&climate.ocean.sea_ice_fraction_monthly, mean_weight);
    let ref_ice = annual(&era5.sea_ice_fraction, mean_weight);
    let ocean = AreaMean {
        area: &area,
        cells: (0..w * h)
            .filter(|&i| !land.as_slice()[i] && is_model_ocean(i) && ref_sst[i].is_finite())
            .collect(),
    };
    let ocean_area_million_km2 = ocean.area_total() * 1.0e-12;

    Ok(Era5BiasReport {
        reference_land_cells: cells.len(),
        reference_land_cells_modeled_as_ocean: cells
            .iter()
            .filter(|&&(i, _)| is_model_ocean(i))
            .count(),
        regions,
        sst_bias_c: ocean.of(|i| sst[i] - ref_sst[i]),
        sst_rmse_c: ocean.of(|i| (sst[i] - ref_sst[i]).powi(2)).sqrt(),
        sea_ice_mean_area_million_km2: ocean.of(|i| ice[i]) * ocean_area_million_km2,
        ref_sea_ice_mean_area_million_km2: ocean.of(|i| ref_ice[i]) * ocean_area_million_km2,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{EarthFixtures, workspace_fixtures_dir};

    #[test]
    fn decodes_no_data_and_range_endpoints() {
        let linear = Era5FieldEncoding {
            name: "t".to_string(),
            min: -65.0,
            max: 45.0,
            sqrt: false,
        };
        assert!(linear.decode(0).is_nan());
        assert!((linear.decode(1) + 65.0).abs() < 1.0e-4);
        assert!((linear.decode(255) - 45.0).abs() < 1.0e-4);

        let sqrt = Era5FieldEncoding {
            sqrt: true,
            min: 0.0,
            max: 1_000.0,
            ..linear
        };
        // Half-way along the codes is a quarter of the way along a square-root range.
        assert!((sqrt.decode(128) - 250.0).abs() < 1.0e-3);
    }

    #[test]
    fn era5_fixture_is_physical_and_aligned_with_the_other_references() {
        let fixtures = EarthFixtures::load(&workspace_fixtures_dir()).unwrap();
        let era5 = &fixtures.era5;
        let precip = annual(&era5.precipitation_mm, 1.0);
        let evap = annual(&era5.evaporation_mm, 1.0);
        let temp = annual(&era5.air_temperature_c, 1.0 / 12.0);
        let koppen = &fixtures.koppen;
        let w = koppen.width();
        let globe = AreaMean {
            area: &(0..precip.len())
                .map(|i| koppen.cell_area_m2(i / w))
                .collect::<Vec<_>>(),
            cells: (0..precip.len()).collect(),
        };

        // Global rain and evaporation must balance over a climatology.
        let (p, e) = (globe.of(|i| precip[i]), globe.of(|i| evap[i]));
        assert!((950.0..1_200.0).contains(&p), "global precip {p:.0} mm/yr");
        assert!((p / e - 1.0).abs() < 0.03, "P={p:.0} vs E={e:.0} mm/yr");

        // Landmarks were sampled from the same climatology, so a flipped, shifted, or mis-stacked
        // fixture shows up as a large temperature mismatch at several of them.
        for lm in &fixtures.reference.landmarks {
            let (x, y) = koppen.nearest_cell(lm.lat, lm.lon);
            let t = temp[y * w + x];
            assert!(
                (t - lm.t_mean_c).abs() < 5.0,
                "{}: ERA5 cell {t:.1} C vs landmark {:.1} C",
                lm.name,
                lm.t_mean_c
            );
        }

        // Sea fields exist over open ocean and are masked over deep interiors.
        let sst = &era5.sea_surface_temperature_c[0];
        let ice = &era5.sea_ice_fraction[0];
        assert!((24.0..32.0).contains(&sst.sample_bilinear(0.0, -150.0)));
        assert!(sst.sample_bilinear(50.0, 80.0).is_nan());
        assert!(ice.sample_bilinear(85.0, 0.0) > 0.8);
        assert!(ice.sample_bilinear(0.0, -150.0) < 0.01);
    }

    #[test]
    fn sea_distance_wraps_across_the_antimeridian() {
        // Land everywhere except one sea column at the eastern edge.
        let land = Grid::from_fn(36, 18, |x, _| x != 35).unwrap();
        let cell_km = land.dx_m(9) / 1_000.0;
        assert!((sea_distance_km(&land, 0, 9, -1) - cell_km).abs() < 1.0e-6);
        assert!((sea_distance_km(&land, 0, 9, 1) - 35.0 * cell_km).abs() < 1.0e-6);

        let all_land = Grid::new(36, 18, true).unwrap();
        assert!(sea_distance_km(&all_land, 0, 9, 1).is_infinite());
    }
}
