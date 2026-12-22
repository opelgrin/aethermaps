use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use aether_engine::{Grid, WorldElevation};
use anyhow::{Context, Result, bail};
use image::{DynamicImage, ImageReader};
use serde::{Deserialize, Serialize};

use crate::era5::{Era5Climatology, Era5Encoding};

/// Parsed contents of `fixtures/earth_reference.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct EarthReference {
    pub elevation_file: String,
    pub elevation_encoding: ElevationEncoding,
    pub koppen_file: String,
    pub zone_file: String,
    pub koppen_encoding: KoppenEncoding,
    pub era5_climatology: Era5Encoding,
    pub landmarks: Vec<LandmarkRef>,
    pub ocean_sst_contrasts: Vec<OceanSstContrast>,
}

/// 16-bit PNG elevation encoding metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ElevationEncoding {
    pub width: usize,
    pub height: usize,
    pub bit_depth: u8,
    pub min_meters: f64,
    pub max_meters: f64,
    pub sea_level_meters: f64,
}

/// 8-bit categorical Köppen & zone encoding metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct KoppenEncoding {
    pub width: usize,
    pub height: usize,
    pub bit_depth: u8,
    pub class_ids: BTreeMap<String, u8>,
    pub zone_ids: BTreeMap<String, u8>,
}

/// Reference climate & geographic landmark for macro-plausibility checks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct LandmarkRef {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub role: String,
    pub t_jan_c: f64,
    pub t_jul_c: f64,
    pub t_mean_c: f64,
    pub p_annual_mm: f64,
    pub p_jan_mm: f64,
    pub p_jul_mm: f64,
    pub koppen_ref: String,
    pub zone_ref: String,
    pub is_land_180x90: bool,
}

/// Cross-ocean SST thermal contrast pair.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct OceanSstContrast {
    pub pair: String,
    pub point_a: SstPoint,
    pub point_b: SstPoint,
    pub delta_mean_c: f64,
}

/// Single ocean point in an SST contrast pair.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SstPoint {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub sst_jan_c: f64,
    pub sst_jul_c: f64,
    pub sst_mean_c: f64,
}

/// Loaded Earth elevation, Köppen/zone reference rasters, and metadata.
#[derive(Debug, Clone)]
pub(crate) struct EarthFixtures {
    pub reference: EarthReference,
    pub elevation: WorldElevation,
    pub koppen: Grid<u8>,
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "used in Stage 1.5 simplified climate zone validation"
        )
    )]
    pub zone: Grid<u8>,
    pub era5: Era5Climatology,
}

impl EarthFixtures {
    /// Loads all Earth fixtures from `fixtures_dir`.
    pub(crate) fn load(fixtures_dir: &Path) -> Result<Self> {
        let ref_path = fixtures_dir.join("earth_reference.json");
        let ref_text = fs::read_to_string(&ref_path)
            .with_context(|| format!("failed to read {}", ref_path.display()))?;
        let reference: EarthReference = serde_json::from_str(&ref_text)
            .with_context(|| format!("failed to parse {}", ref_path.display()))?;

        let elev_path = fixtures_dir.join(&reference.elevation_file);
        let elevation = load_elevation_png(&elev_path, &reference.elevation_encoding)?;

        let enc = &reference.koppen_encoding;
        let koppen = load_categorical_png(
            &fixtures_dir.join(&reference.koppen_file),
            enc.width,
            enc.height,
            &enc.class_ids,
        )?;
        let zone = load_categorical_png(
            &fixtures_dir.join(&reference.zone_file),
            enc.width,
            enc.height,
            &enc.zone_ids,
        )?;

        let era5 = Era5Climatology::load(fixtures_dir, &reference.era5_climatology)?;

        Ok(Self {
            reference,
            elevation,
            koppen,
            zone,
            era5,
        })
    }
}

fn load_elevation_png(path: &Path, encoding: &ElevationEncoding) -> Result<WorldElevation> {
    if encoding.bit_depth != 16 {
        bail!(
            "unsupported elevation bit depth {} in {}",
            encoding.bit_depth,
            path.display()
        );
    }

    let img = open_png(path, encoding.width, encoding.height)?.into_luma16();

    let span = encoding.max_meters - encoding.min_meters;
    let raw = img.into_raw();
    let meters: Vec<f32> = raw
        .into_iter()
        .map(|px| {
            let m = encoding.min_meters + (f64::from(px) / 65_535.0) * span;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "decoded elevation meters stored in f32"
            )]
            let val = m as f32;
            val
        })
        .collect();

    let grid = Grid::from_vec(encoding.width, encoding.height, meters)?;
    Ok(WorldElevation::new(grid)?)
}

fn load_categorical_png(
    path: &Path,
    width: usize,
    height: usize,
    class_ids: &BTreeMap<String, u8>,
) -> Result<Grid<u8>> {
    let max_class_id = class_ids.values().copied().max().unwrap_or(0);
    let raw = open_png(path, width, height)?.into_luma8().into_raw();
    if let Some(&bad) = raw.iter().find(|&&id| id > max_class_id) {
        bail!(
            "{} contains class ID {} exceeding maximum {}",
            path.display(),
            bad,
            max_class_id
        );
    }

    Ok(Grid::from_vec(width, height, raw)?)
}

/// Opens and decodes a PNG, checking it has the expected dimensions.
pub(crate) fn open_png(path: &Path, width: usize, height: usize) -> Result<DynamicImage> {
    let img = ImageReader::open(path)
        .with_context(|| format!("failed to open {}", path.display()))?
        .decode()
        .with_context(|| format!("failed to decode {}", path.display()))?;
    let (w, h) = (img.width() as usize, img.height() as usize);
    if (w, h) != (width, height) {
        bail!(
            "{} has dimensions {w}x{h}, expected {width}x{height}",
            path.display()
        );
    }
    Ok(img)
}

/// Repository `fixtures/` directory, for tests.
#[cfg(test)]
pub(crate) fn workspace_fixtures_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_real_earth_fixtures_and_respects_encoding_bounds() {
        let fixtures = EarthFixtures::load(&workspace_fixtures_dir()).unwrap();
        assert_eq!(fixtures.elevation.width(), 512);
        assert_eq!(fixtures.elevation.height(), 256);
        assert_eq!(fixtures.koppen.width(), 180);
        assert_eq!(fixtures.koppen.height(), 90);
        assert_eq!(fixtures.zone.width(), 180);
        assert_eq!(fixtures.zone.height(), 90);
        assert_eq!(fixtures.reference.landmarks.len(), 15);
        assert_eq!(fixtures.reference.ocean_sst_contrasts.len(), 4);

        let (min_m, max_m) = fixtures.elevation.sculpted_grid().min_max();
        assert!((-6_001.0..-3_000.0).contains(&min_m));
        assert!((4_000.0..=6_001.0).contains(&max_m));

        // Earth is roughly ~29% land by spherical area
        let land_frac = fixtures.elevation.land_fraction_area_weighted(0.0);
        assert!(
            (0.24..=0.35).contains(&land_frac),
            "unexpected Earth land fraction: {land_frac}"
        );

        // Engine KoppenClass::zone() mapping must match earth_zone_180x90.png on 100% of cells
        for (&k_id, &z_id) in fixtures
            .koppen
            .as_slice()
            .iter()
            .zip(fixtures.zone.as_slice().iter())
        {
            let k = aether_engine::KoppenClass::from_id(k_id).unwrap();
            assert_eq!(
                k.zone().id(),
                z_id,
                "KoppenClass::{k:?} zone mismatch against earth_zone_180x90.png"
            );
        }
    }
}
