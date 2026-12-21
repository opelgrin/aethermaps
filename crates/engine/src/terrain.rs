//! Deterministic procedural terrain generators and named synthetic fantasy test worlds.

use serde::{Deserialize, Serialize};

use crate::elevation::WorldElevation;
use crate::error::EngineError;
use crate::grid::{Grid, lat_deg_for_row, lon_deg_for_col};
use crate::noise::SphericalNoise;

/// Configuration for the general-purpose procedural Earth-like continent generator.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ProceduralTerrainConfig {
    /// Explicit RNG seed for deterministic terrain synthesis.
    pub seed: u64,
    /// Output grid width.
    pub width: usize,
    /// Output grid height.
    pub height: usize,
    /// Base spherical frequency of continental plates (`~1.5..3.0`).
    pub continent_freq: f64,
    /// Bias controlling land vs. ocean proportion (`-0.2..+0.2`; `0.0` ≈ ~32% land).
    pub land_bias: f64,
    /// Peak height scale for ridged mountain chains in meters.
    pub mountain_scale_m: f32,
}

impl Default for ProceduralTerrainConfig {
    fn default() -> Self {
        Self {
            seed: 2026,
            width: crate::DEFAULT_EDIT_WIDTH,
            height: crate::DEFAULT_EDIT_HEIGHT,
            continent_freq: 1.9,
            land_bias: -0.04,
            mountain_scale_m: 5_200.0,
        }
    }
}

/// One [`CustomTerrainParams`] field with its supported inclusive range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundedParam {
    /// Field name, identical to the serialized key.
    pub name: &'static str,
    /// Current value of the field.
    pub value: f32,
    /// Minimum allowed value.
    pub min: f32,
    /// Maximum allowed value.
    pub max: f32,
}

/// User-facing, intuitive parameters for customizable procedural world generation.
///
/// Uses geographic descriptors rather than raw noise settings. `ocean_fraction` is honored
/// directly via an area-weighted (`cos(lat)`) quantile threshold over the raw plate field so
/// changing seed, fragmentation, or latitude bias keeps the requested ocean share accurate.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomTerrainParams {
    /// Target area-weighted fraction of ocean (`0.25..=0.92`, default `0.70` ≈ Earth).
    pub ocean_fraction: f32,
    /// Landmass breakup (`0.0` = giant continents, `1.0` = scattered islands; default `0.35`).
    pub fragmentation: f32,
    /// Coastline warp & bay complexity (`0.0` = smooth, `1.0` = jagged/fjords; default `0.45`).
    pub coastline_ruggedness: f32,
    /// Peak mountain relief scale in meters (`1500.0..=8000.0`, default `5200.0`).
    pub mountain_height_m: f32,
    /// Fraction of land covered by mountain belts (`0.0` = rare ranges, `1.0` = alpine; default `0.45`).
    pub mountain_coverage: f32,
    /// Latitude distribution bias (`-1.0` = polar continents, `0.0` = uniform, `1.0` = equatorial belt).
    pub latitude_bias: f32,
    /// Continental shelf extent (`0.0` = steep drop-off, `1.0` = wide shallow seas; default `0.40`).
    pub shelf_width: f32,
}

impl Default for CustomTerrainParams {
    fn default() -> Self {
        Self {
            ocean_fraction: 0.70,
            fragmentation: 0.35,
            coastline_ruggedness: 0.45,
            mountain_height_m: 5_200.0,
            mountain_coverage: 0.45,
            latitude_bias: 0.0,
            shelf_width: 0.40,
        }
    }
}

impl CustomTerrainParams {
    /// Minimum allowed `ocean_fraction`.
    pub const MIN_OCEAN_FRACTION: f32 = 0.25;
    /// Maximum allowed `ocean_fraction`.
    pub const MAX_OCEAN_FRACTION: f32 = 0.92;
    /// Minimum allowed `mountain_height_m`.
    pub const MIN_MOUNTAIN_HEIGHT_M: f32 = 1_500.0;
    /// Maximum allowed `mountain_height_m`.
    pub const MAX_MOUNTAIN_HEIGHT_M: f32 = 8_000.0;

    /// Every field with its supported range, in declaration order.
    #[must_use]
    pub fn bounded_fields(&self) -> [BoundedParam; 7] {
        // Destructured so that adding a field without bounds fails to compile.
        let Self {
            ocean_fraction,
            fragmentation,
            coastline_ruggedness,
            mountain_height_m,
            mountain_coverage,
            latitude_bias,
            shelf_width,
        } = *self;
        let param = |name, value, min, max| BoundedParam {
            name,
            value,
            min,
            max,
        };
        [
            param(
                "ocean_fraction",
                ocean_fraction,
                Self::MIN_OCEAN_FRACTION,
                Self::MAX_OCEAN_FRACTION,
            ),
            param("fragmentation", fragmentation, 0.0, 1.0),
            param("coastline_ruggedness", coastline_ruggedness, 0.0, 1.0),
            param(
                "mountain_height_m",
                mountain_height_m,
                Self::MIN_MOUNTAIN_HEIGHT_M,
                Self::MAX_MOUNTAIN_HEIGHT_M,
            ),
            param("mountain_coverage", mountain_coverage, 0.0, 1.0),
            param("latitude_bias", latitude_bias, -1.0, 1.0),
            param("shelf_width", shelf_width, 0.0, 1.0),
        ]
    }

    /// Validates that all parameters are finite and within supported physical bounds.
    pub fn validate(&self) -> Result<(), EngineError> {
        for BoundedParam {
            name,
            value,
            min,
            max,
        } in self.bounded_fields()
        {
            if !value.is_finite() || value < min || value > max {
                return Err(EngineError::InvalidParameter {
                    name,
                    value,
                    min,
                    max,
                });
            }
        }
        Ok(())
    }
}

/// The three canonical synthetic fantasy test worlds used for visual and physical validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyntheticWorldKind {
    /// Pangea-like supercontinent spanning subtropics to high latitudes with a central/western mountain spine.
    Supercontinent,
    /// Equatorial & tropical volcanic archipelago with steep local relief.
    Archipelago,
    /// North-south continent split by a continuous high mountain wall across trade-wind and westerly belts.
    Cordillera,
}

impl SyntheticWorldKind {
    /// All three synthetic worlds in canonical validation order.
    pub const ALL: [Self; 3] = [Self::Supercontinent, Self::Archipelago, Self::Cordillera];

    /// Stable `snake_case` slug used in filenames (`fantasy_<name>_atlas.png`) and JSON reports.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Supercontinent => "supercontinent",
            Self::Archipelago => "archipelago",
            Self::Cordillera => "cordillera",
        }
    }

    /// Human-readable display title for visual atlas headers.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Supercontinent => "Fantasy: Supercontinent",
            Self::Archipelago => "Fantasy: Equatorial Archipelago",
            Self::Cordillera => "Fantasy: N-S Cordillera Continent",
        }
    }

    /// Default deterministic seed for reproducible validation atlases.
    #[must_use]
    pub const fn default_seed(self) -> u64 {
        match self {
            Self::Supercontinent => 10_001,
            Self::Archipelago => 20_002,
            Self::Cordillera => 30_003,
        }
    }
}

/// Generates a deterministic procedural world using domain-warped spherical FBM + ridged mountains.
pub fn generate_procedural_world(
    config: &ProceduralTerrainConfig,
) -> Result<WorldElevation, EngineError> {
    let continent_noise = SphericalNoise::new(config.seed);
    let ridge_noise = SphericalNoise::new(config.seed.wrapping_add(1_047_293));
    let detail_noise = SphericalNoise::new(config.seed.wrapping_add(7_368_787));

    world_from_sphere_fn(config.width, config.height, |_, _, xyz| {
        let plate = continent_noise.warped_fbm_sphere(xyz, config.continent_freq, 0.32, 6)
            + config.land_bias;
        let detail = detail_noise.fbm_sphere(xyz, config.continent_freq * 4.5, 4, 2.1, 0.48);

        if plate >= 0.0 {
            let inland = smoothstep(0.0, 0.45, plate);
            let ridge_band =
                ridge_noise.ridged_sphere(xyz, config.continent_freq * 2.2, 5, 2.1, 0.5);
            let belt_mask = smoothstep(0.32, 0.78, ridge_band);
            let base_land = 80.0 + 1_450.0 * plate.powf(0.85) + 260.0 * detail;
            let mountains =
                f64::from(config.mountain_scale_m) * inland * belt_mask * ridge_band.powf(1.3);
            (base_land + mountains).clamp(1.0, 8_200.0)
        } else {
            PROCEDURAL_OCEAN.depth_m(-plate, detail)
        }
    })
}

/// Generates a deterministic customizable procedural world driven by user-friendly geographic
/// parameters ([`CustomTerrainParams`]).
///
/// Runs in two passes over the grid:
/// 1. Evaluates the raw continental plate field (including fragmentation, coastline warp, and
///    latitude bias) and computes an area-weighted (`cos(lat)`) quantile threshold for
///    `params.ocean_fraction`.
/// 2. Evaluates final land elevation (mountain height + coverage) and ocean bathymetry
///    (continental shelf width) relative to the exact sea-level cutoff.
pub fn generate_custom_world(
    width: usize,
    height: usize,
    seed: u64,
    params: &CustomTerrainParams,
) -> Result<WorldElevation, EngineError> {
    params.validate()?;

    let continent_noise = SphericalNoise::new(seed);
    let island_noise = SphericalNoise::new(seed.wrapping_add(4_219_307));
    let ridge_noise = SphericalNoise::new(seed.wrapping_add(1_047_293));
    let detail_noise = SphericalNoise::new(seed.wrapping_add(7_368_787));

    let frag = f64::from(params.fragmentation);
    let rugged = f64::from(params.coastline_ruggedness);
    let coverage = f64::from(params.mountain_coverage);
    let lat_bias = f64::from(params.latitude_bias);
    let shelf = f64::from(params.shelf_width);

    // Low fragmentation yields 1-2 giant continents; high fragmentation yields scattered archipelagos.
    let continent_freq = 1.05 + 3.55 * frag.powf(1.2);
    let island_mix = 0.22 * ((frag - 0.35) / 0.65).clamp(0.0, 1.0);
    let warp_strength = 0.06 + 0.64 * rugged;
    let coast_detail_amp = 0.015 + 0.165 * rugged;
    let elev_detail_m = 100.0 + 320.0 * rugged;

    // Pass 1: raw plate field (stored compactly as f32).
    let plates = grid_from_sphere_fn(width, height, |_, _, lat_deg, _, xyz| {
        let sin_lat = lat_deg.to_radians().sin();
        // Zero-mean spherical Legendre polynomial P2: -0.5 at equator, +1.0 at poles.
        // Positive `latitude_bias` favors equatorial land; negative favors polar continents.
        let p2 = 0.5 * (3.0 * sin_lat * sin_lat - 1.0);
        let lat_offset = -lat_bias * 0.52 * p2;

        let macro_plate = continent_noise.warped_fbm_sphere(xyz, continent_freq, warp_strength, 6);
        let island_term = if island_mix > 0.0 {
            island_mix * island_noise.fbm_sphere(xyz, 7.5 + 3.0 * frag, 4, 2.05, 0.5)
        } else {
            0.0
        };
        let coast_detail =
            coast_detail_amp * detail_noise.fbm_sphere(xyz, continent_freq * 4.2, 4, 2.1, 0.48);

        macro_plate + island_term + coast_detail + lat_offset
    })?;

    let sea_cutoff = area_weighted_quantile(&plates, f64::from(params.ocean_fraction));

    let ridge_edge0 = 0.60 + (0.05 - 0.60) * coverage;
    let ridge_edge1 = (ridge_edge0 + 0.34).min(0.98);
    let mountain_scale = f64::from(params.mountain_height_m);
    let plateau_scale = 0.55 + 0.45 * (mountain_scale / 5_200.0).clamp(0.25, 1.5);
    let shelf_edge = 0.015 + 0.22 * shelf;
    let slope_start = (shelf_edge * 0.65).min(0.14);
    let ocean_profile = OceanProfile {
        shelf_m: -120.0 - 90.0 * shelf,
        shelf_edge,
        slope_start,
        slope_end: slope_start + 0.28 + 0.22 * shelf,
        abyss_m: -4_600.0,
        detail_m: 260.0 + 140.0 * rugged,
        floor_m: -6_000.0,
    };

    // Pass 2: convert shifted plate field into physical elevation (m).
    let grid = grid_from_sphere_fn(width, height, |x, y, _, _, xyz| {
        let mask = f64::from(*plates.get(x, y)) - sea_cutoff;
        let detail = detail_noise.fbm_sphere(xyz, continent_freq * 4.5, 4, 2.1, 0.48);

        if mask >= 0.0 {
            let inland = smoothstep(0.0, 0.42, mask);
            let ridge_band = ridge_noise.ridged_sphere(xyz, continent_freq * 2.2, 5, 2.1, 0.5);
            let belt_mask = smoothstep(ridge_edge0, ridge_edge1, ridge_band);
            let base_land =
                (65.0 + 1_350.0 * mask.powf(0.85)) * plateau_scale + elev_detail_m * detail;
            let mountains = mountain_scale * inland * belt_mask * ridge_band.powf(1.25);
            (base_land + mountains).clamp(1.0, 8_600.0)
        } else {
            ocean_profile.depth_m(-mask, detail)
        }
    })?;

    WorldElevation::new(grid)
}

/// Computes the approximate area-weighted (`cos(lat)`) quantile of a row-major field in `O(N)` time
/// using a fixed-bin deterministic histogram.
fn area_weighted_quantile(field: &Grid<f32>, quantile: f64) -> f64 {
    const BINS: usize = 4096;

    let (width, height) = (field.width(), field.height());
    let values = field.as_slice();
    let (min_v, max_v) = field.min_max();
    let (min_v, max_v) = (f64::from(min_v), f64::from(max_v));

    let span = max_v - min_v;
    if !span.is_finite() || span <= 1e-6 {
        return min_v;
    }

    let mut bins = vec![0.0_f64; BINS];
    let mut total_weight = 0.0_f64;
    let inv_span = (BINS - 1) as f64 / span;

    for y in 0..height {
        let w = lat_deg_for_row(y, height).to_radians().cos().max(0.0);
        if w <= 0.0 {
            continue;
        }
        let row = &values[y * width..(y + 1) * width];
        for &v in row {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "bin index is clamped into 0..BINS"
            )]
            let idx = ((f64::from(v) - min_v) * inv_span).clamp(0.0, (BINS - 1) as f64) as usize;
            bins[idx] += w;
        }
        total_weight += w * width as f64;
    }

    let target = quantile.clamp(0.0, 1.0) * total_weight;
    let bin_width = span / BINS as f64;
    let mut cum = 0.0_f64;
    for (idx, &bw) in bins.iter().enumerate() {
        let next = cum + bw;
        if next >= target && bw > 0.0 {
            let frac = ((target - cum) / bw).clamp(0.0, 1.0);
            return min_v + (idx as f64 + frac) * bin_width;
        }
        cum = next;
    }

    max_v
}

/// Generates one of the three named synthetic fantasy test worlds at `(width, height)`.
pub fn generate_synthetic_world(
    kind: SyntheticWorldKind,
    width: usize,
    height: usize,
    seed: u64,
) -> Result<WorldElevation, EngineError> {
    let noise = TerrainNoise {
        base: SphericalNoise::new(seed),
        ridge: SphericalNoise::new(seed.wrapping_add(982_451)),
        detail: SphericalNoise::new(seed.wrapping_add(2_971_215)),
    };
    let eval: fn(f64, f64, [f64; 3], &TerrainNoise) -> f64 = match kind {
        SyntheticWorldKind::Supercontinent => eval_supercontinent,
        SyntheticWorldKind::Archipelago => eval_archipelago,
        SyntheticWorldKind::Cordillera => eval_cordillera,
    };
    world_from_sphere_fn(width, height, |lat_deg, lon_deg, xyz| {
        eval(lat_deg, lon_deg, xyz, &noise)
    })
}

/// Independent noise fields shared by the synthetic world evaluators.
#[derive(Debug, Clone, Copy)]
struct TerrainNoise {
    base: SphericalNoise,
    ridge: SphericalNoise,
    detail: SphericalNoise,
}

/// Builds a world by evaluating `elev_m(lat_deg, lon_deg, unit_xyz)` at every cell center.
fn world_from_sphere_fn<F>(
    width: usize,
    height: usize,
    elev_m: F,
) -> Result<WorldElevation, EngineError>
where
    F: Fn(f64, f64, [f64; 3]) -> f64 + Sync,
{
    let grid = grid_from_sphere_fn(width, height, |_, _, lat_deg, lon_deg, xyz| {
        elev_m(lat_deg, lon_deg, xyz)
    })?;
    WorldElevation::new(grid)
}

/// Samples `f(x, y, lat_deg, lon_deg, unit_xyz)` at every cell center, rows in parallel.
fn grid_from_sphere_fn<F>(width: usize, height: usize, f: F) -> Result<Grid<f32>, EngineError>
where
    F: Fn(usize, usize, f64, f64, [f64; 3]) -> f64 + Sync,
{
    Grid::from_par_rows(width, height, 0.0_f32, |y, row| {
        let lat_deg = lat_deg_for_row(y, height);
        let lat_rad = lat_deg.to_radians();
        for (x, dst) in row.iter_mut().enumerate() {
            let lon_deg = lon_deg_for_col(x, width);
            let xyz = SphericalNoise::unit_sphere(lat_rad, lon_deg.to_radians());
            #[expect(
                clippy::cast_possible_truncation,
                reason = "noise-derived fields are stored compactly as f32"
            )]
            let val = f(x, y, lat_deg, lon_deg, xyz) as f32;
            *dst = val;
        }
    })
}

fn eval_supercontinent(lat_deg: f64, lon_deg: f64, xyz: [f64; 3], noise: &TerrainNoise) -> f64 {
    // Organic Pangea-like supercontinent spanning ~58S..64N and ~82W..80E with an eastern Tethys bay
    let lat_norm = (lat_deg - 4.0) / 62.0;
    let lon_norm = (lon_deg + 4.0) / 78.0;
    let warp_macro = noise.base.warped_fbm_sphere(xyz, 2.0, 0.42, 6);
    let warp_coast = noise.detail.fbm_sphere(xyz, 5.5, 4, 2.1, 0.5);
    let radial = lat_norm.hypot(lon_norm);

    // Deep eastern equatorial Tethys-like sea gulf so coastal monsoon geometry is unmistakable
    let gulf_dlat = (lat_deg - 3.0) / 16.0;
    let gulf_dlon = (lon_deg - 52.0) / 38.0;
    let gulf = (-0.5 * (gulf_dlat * gulf_dlat + gulf_dlon * gulf_dlon)).exp();

    let mask = 0.94 - radial + 0.46 * warp_macro + 0.14 * warp_coast - 0.62 * gulf;
    let detail = noise.detail.fbm_sphere(xyz, 8.0, 4, 2.0, 0.5);

    if mask >= 0.0 {
        let inland = smoothstep(0.0, 0.42, mask);
        // Meandering western-to-central tectonic spine with organic ridge modulation
        let spine_lon =
            -24.0 + 0.34 * lat_deg + 12.0 * noise.base.fbm_sphere(xyz, 2.2, 4, 2.0, 0.5);
        let spine_dist = (lon_deg - spine_lon).abs();
        let spine_env = (-0.5 * (spine_dist / 10.5).powi(2)).exp()
            * smoothstep(-48.0, -30.0, lat_deg)
            * (1.0 - smoothstep(38.0, 56.0, lat_deg));

        // Secondary northern highland massif
        let north_dist = ((lat_deg - 34.0) / 14.0).hypot((lon_deg - 24.0) / 22.0);
        let north_env = (-0.5 * north_dist * north_dist).exp();

        let ridge = noise.ridge.ridged_sphere(xyz, 5.8, 5, 2.15, 0.52);
        let ridge_sharp = ridge.powf(1.35);

        let plateau = 80.0 + 920.0 * inland + 260.0 * detail;
        let main_mountains =
            (1_600.0 + 4_200.0 * ridge_sharp) * spine_env * smoothstep(0.02, 0.18, mask);
        let north_highlands =
            (700.0 + 2_200.0 * ridge_sharp) * north_env * smoothstep(0.04, 0.22, mask);
        (plateau + main_mountains + north_highlands).clamp(2.0, 6_600.0)
    } else {
        DEFAULT_OCEAN.depth_m(-mask, detail)
    }
}

fn eval_archipelago(lat_deg: f64, lon_deg: f64, xyz: [f64; 3], noise: &TerrainNoise) -> f64 {
    // Tropical/equatorial belt (mostly within +/-32 deg) with volcanic island arcs
    let lat_band = (-0.5 * (lat_deg / 21.0).powi(2)).exp();
    let cluster = noise.base.warped_fbm_sphere(xyz, 4.6, 0.24, 5);
    let arc_wave = (lon_deg.to_radians() * 3.0 + 0.8 * (lat_deg / 18.0).sin()).sin();

    // Combine organic volcanic ridges with an explicit equatorial island chain envelope
    let island_signal = (cluster + 0.20 * arc_wave) * lat_band - 0.14;
    let detail = noise.detail.fbm_sphere(xyz, 11.0, 4, 2.1, 0.5);

    if island_signal >= 0.0 {
        let peak_t = smoothstep(0.0, 0.32, island_signal);
        let volcanic = noise.ridge.ridged_sphere(xyz, 9.5, 5, 2.1, 0.52);
        let elev = 40.0 + 1_800.0 * peak_t + 2_900.0 * peak_t * volcanic + 220.0 * detail;
        elev.clamp(2.0, 5_200.0)
    } else {
        ARCHIPELAGO_OCEAN.depth_m(-island_signal, detail)
    }
}

fn eval_cordillera(lat_deg: f64, lon_deg: f64, xyz: [f64; 3], noise: &TerrainNoise) -> f64 {
    // Organic Americas-like N-S continent spanning ~58S..64N, widest in mid-latitudes and tapering toward poles
    let lat_norm = (lat_deg - 3.0) / 63.0;
    let lon_half_width =
        52.0 + 10.0 * (lat_deg.to_radians() * 2.2).cos() - 16.0 * (lat_deg.abs() / 65.0).powi(2);
    let lon_center = -4.0 + 8.0 * (lat_deg / 32.0).sin();
    let lon_norm = (lon_deg - lon_center) / lon_half_width;

    // Smooth superellipse (p=3) gives a natural north-south span without boxy corners or polar artifacts
    let radial = (lat_norm.abs().powi(3) + lon_norm.abs().powi(3)).cbrt();
    let coast_warp = noise.base.warped_fbm_sphere(xyz, 2.4, 0.36, 6);
    let coast_fine = noise.detail.fbm_sphere(xyz, 6.0, 4, 2.1, 0.5);

    let mask = 0.96 - radial + 0.34 * coast_warp + 0.11 * coast_fine;
    let detail = noise.detail.fbm_sphere(xyz, 8.0, 4, 2.0, 0.5);

    if mask >= 0.0 {
        let inland = smoothstep(0.0, 0.28, mask);
        // Continuous high north-south mountain cordillera crossing both trade-wind and westerly belts
        let wall_lon = lon_center - 8.0
            + 5.5 * (lat_deg / 22.0).sin()
            + 5.0 * noise.base.fbm_sphere(xyz, 2.6, 3, 2.0, 0.5);
        let wall_dist = (lon_deg - wall_lon).abs();
        let wall_profile = (-0.5 * (wall_dist / 5.8).powi(2)).exp();
        let foothills = (-0.5 * (wall_dist / 13.0).powi(2)).exp();
        let wall_lat_span =
            smoothstep(-54.0, -44.0, lat_deg) * (1.0 - smoothstep(48.0, 58.0, lat_deg));
        let ridge = noise.ridge.ridged_sphere(xyz, 7.0, 5, 2.15, 0.52);

        let lowlands = 70.0 + 420.0 * inland + 180.0 * detail;
        let crest = (2_750.0 + 3_500.0 * ridge.powf(1.2))
            * wall_profile
            * wall_lat_span
            * smoothstep(0.01, 0.10, mask);
        let piedmont = 850.0 * ridge * foothills * wall_lat_span * smoothstep(0.02, 0.16, mask);
        (lowlands + crest + piedmont).clamp(2.0, 6_600.0)
    } else {
        DEFAULT_OCEAN.depth_m(-mask, detail)
    }
}

/// Shelf + continental slope + abyssal plain depth profile as a function of the distance
/// `dist_out` (in land-mask units) beyond the coastline.
#[derive(Debug, Clone, Copy)]
struct OceanProfile {
    shelf_m: f64,
    shelf_edge: f64,
    slope_start: f64,
    slope_end: f64,
    abyss_m: f64,
    detail_m: f64,
    floor_m: f64,
}

const DEFAULT_OCEAN: OceanProfile = OceanProfile {
    shelf_m: -200.0,
    shelf_edge: 0.07,
    slope_start: 0.04,
    slope_end: 0.45,
    abyss_m: -4_400.0,
    detail_m: 260.0,
    floor_m: -5_800.0,
};

const PROCEDURAL_OCEAN: OceanProfile = OceanProfile {
    shelf_m: -180.0,
    shelf_edge: 0.08,
    slope_start: 0.0,
    slope_end: 0.42,
    abyss_m: -4_600.0,
    detail_m: 320.0,
    floor_m: -6_000.0,
};

const ARCHIPELAGO_OCEAN: OceanProfile = OceanProfile {
    shelf_m: -160.0,
    shelf_edge: 0.05,
    slope_start: 0.0,
    slope_end: 0.35,
    abyss_m: -4_800.0,
    detail_m: 280.0,
    floor_m: -5_800.0,
};

impl OceanProfile {
    /// Ocean depth in meters (always `<= -5 m` so the cell stays ocean).
    fn depth_m(&self, dist_out: f64, detail: f64) -> f64 {
        let shelf = self.shelf_m * smoothstep(0.0, self.shelf_edge, dist_out);
        let slope = smoothstep(self.slope_start, self.slope_end, dist_out);
        let abyss = self.abyss_m * slope + self.detail_m * detail * slope;
        (shelf + abyss).clamp(self.floor_m, -5.0)
    }
}

#[inline]
pub(crate) fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn procedural_world_is_deterministic_finite_and_has_land_and_ocean() {
        let cfg = ProceduralTerrainConfig {
            width: 180,
            height: 90,
            ..ProceduralTerrainConfig::default()
        };
        let a = generate_procedural_world(&cfg).unwrap();
        let b = generate_procedural_world(&cfg).unwrap();
        assert_eq!(a, b);
        assert!(a.sculpted_grid().is_all_finite());

        let land_frac = a.land_fraction_area_weighted(0.0);
        assert!(
            (0.10..=0.70).contains(&land_frac),
            "unexpected procedural land fraction: {land_frac}"
        );
    }

    #[test]
    fn all_synthetic_worlds_meet_structural_invariants() {
        for kind in SyntheticWorldKind::ALL {
            let world = generate_synthetic_world(kind, 256, 128, kind.default_seed()).unwrap();
            assert!(world.sculpted_grid().is_all_finite());

            let (min_m, max_m) = world.sculpted_grid().min_max();
            assert!(min_m < -2_000.0, "{kind:?} lacks deep ocean: min={min_m}");
            assert!(
                max_m > 2_500.0,
                "{kind:?} lacks mountain relief: max={max_m}"
            );

            let land_frac = world.land_fraction_area_weighted(0.0);
            assert!(
                (0.03..=0.65).contains(&land_frac),
                "{kind:?} land fraction out of expected range: {land_frac}"
            );

            // Repeatability check
            let repeat = generate_synthetic_world(kind, 256, 128, kind.default_seed()).unwrap();
            assert_eq!(world, repeat);
        }
    }

    #[test]
    fn custom_world_honors_ocean_fraction_and_is_deterministic() {
        for target_ocean in [0.30_f32, 0.50, 0.70, 0.88] {
            let params = CustomTerrainParams {
                ocean_fraction: target_ocean,
                ..CustomTerrainParams::default()
            };
            let a = generate_custom_world(180, 90, 42_001, &params).unwrap();
            let b = generate_custom_world(180, 90, 42_001, &params).unwrap();
            assert_eq!(a, b);
            assert!(a.sculpted_grid().is_all_finite());

            let actual_ocean = 1.0 - a.land_fraction_area_weighted(0.0);
            assert!(
                (actual_ocean - f64::from(target_ocean)).abs() < 0.025,
                "target ocean={target_ocean}, actual={actual_ocean}"
            );
        }
    }

    #[test]
    fn custom_world_parameters_shift_terrain_monotonically() {
        // Peak height & coverage
        let low = generate_custom_world(
            180,
            90,
            7,
            &CustomTerrainParams {
                mountain_height_m: 1_800.0,
                mountain_coverage: 0.15,
                ..CustomTerrainParams::default()
            },
        )
        .unwrap();
        let high = generate_custom_world(
            180,
            90,
            7,
            &CustomTerrainParams {
                mountain_height_m: 7_800.0,
                mountain_coverage: 0.85,
                ..CustomTerrainParams::default()
            },
        )
        .unwrap();
        assert!(high.sculpted_grid().min_max().1 > low.sculpted_grid().min_max().1 + 1_500.0);

        let high_land_mean = |w: &WorldElevation| -> f64 {
            let (sum, n) = w
                .sculpted_grid()
                .as_slice()
                .iter()
                .filter(|&&v| v >= 0.0)
                .fold((0.0_f64, 0_usize), |(s, c), &v| (s + f64::from(v), c + 1));
            sum / n.max(1) as f64
        };
        assert!(high_land_mean(&high) > high_land_mean(&low) + 400.0);

        // Latitude bias: equatorial belt concentrates land near equator vs polar continents
        let polar = generate_custom_world(
            180,
            90,
            99,
            &CustomTerrainParams {
                latitude_bias: -0.9,
                ..CustomTerrainParams::default()
            },
        )
        .unwrap();
        let equatorial = generate_custom_world(
            180,
            90,
            99,
            &CustomTerrainParams {
                latitude_bias: 0.9,
                ..CustomTerrainParams::default()
            },
        )
        .unwrap();
        let equatorial_land_count = |w: &WorldElevation| -> usize {
            let g = w.sculpted_grid();
            (0..g.height())
                .filter(|&y| lat_deg_for_row(y, g.height()).abs() < 25.0)
                .map(|y| (0..g.width()).filter(|&x| *g.get(x, y) >= 0.0).count())
                .sum()
        };
        assert!(equatorial_land_count(&equatorial) > equatorial_land_count(&polar));

        // Continental shelf width increases shallow ocean cell count
        let narrow = generate_custom_world(
            180,
            90,
            13,
            &CustomTerrainParams {
                shelf_width: 0.0,
                ..CustomTerrainParams::default()
            },
        )
        .unwrap();
        let wide = generate_custom_world(
            180,
            90,
            13,
            &CustomTerrainParams {
                shelf_width: 1.0,
                ..CustomTerrainParams::default()
            },
        )
        .unwrap();
        let shallow_count = |w: &WorldElevation| -> usize {
            w.sculpted_grid()
                .as_slice()
                .iter()
                .filter(|&&v| (-300.0..0.0).contains(&v))
                .count()
        };
        assert!(shallow_count(&wide) > shallow_count(&narrow));

        // Fragmentation increases land/ocean coastline transitions
        let pangea = generate_custom_world(
            180,
            90,
            21,
            &CustomTerrainParams {
                fragmentation: 0.0,
                coastline_ruggedness: 0.25,
                ..CustomTerrainParams::default()
            },
        )
        .unwrap();
        let islands = generate_custom_world(
            180,
            90,
            21,
            &CustomTerrainParams {
                fragmentation: 1.0,
                coastline_ruggedness: 0.25,
                ..CustomTerrainParams::default()
            },
        )
        .unwrap();
        let transitions = |w: &WorldElevation| -> usize {
            let g = w.sculpted_grid();
            let mut count = 0;
            for y in 0..g.height() {
                for x in 0..g.width() {
                    let cur = *g.get(x, y) >= 0.0;
                    let nxt = *g.get((x + 1) % g.width(), y) >= 0.0;
                    if cur != nxt {
                        count += 1;
                    }
                }
            }
            count
        };
        assert!(transitions(&islands) > transitions(&pangea));
    }

    #[test]
    fn custom_params_reject_invalid_values() {
        assert!(CustomTerrainParams::default().validate().is_ok());
        assert!(
            CustomTerrainParams {
                ocean_fraction: 0.1,
                ..CustomTerrainParams::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            CustomTerrainParams {
                mountain_height_m: f32::NAN,
                ..CustomTerrainParams::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            CustomTerrainParams {
                latitude_bias: 1.5,
                ..CustomTerrainParams::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn cordillera_has_continuous_high_mountain_wall_across_trade_and_westerly_belts() {
        let world = generate_synthetic_world(
            SyntheticWorldKind::Cordillera,
            256,
            128,
            SyntheticWorldKind::Cordillera.default_seed(),
        )
        .unwrap();
        let grid = world.sculpted_grid();

        // Both trade-wind belt (lat ~ 15 deg) and westerly belt (lat ~ 42 deg) must have a tall barrier
        for lat in [-40.0_f64, -15.0, 15.0, 42.0] {
            let mut max_elev = f32::NEG_INFINITY;
            for lon_step in -30..=20 {
                let v = grid.sample_bilinear(lat, f64::from(lon_step));
                if v > max_elev {
                    max_elev = v;
                }
            }
            assert!(
                max_elev > 3_000.0,
                "cordillera missing high barrier at lat={lat}: max_elev={max_elev}"
            );
        }
    }
}
