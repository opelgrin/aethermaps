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
    let grid = Grid::from_par_rows(width, height, 0.0_f32, |y, row| {
        let lat_deg = lat_deg_for_row(y, height);
        let lat_rad = lat_deg.to_radians();
        for (x, dst) in row.iter_mut().enumerate() {
            let lon_deg = lon_deg_for_col(x, width);
            let xyz = SphericalNoise::unit_sphere(lat_rad, lon_deg.to_radians());
            #[expect(
                clippy::cast_possible_truncation,
                reason = "elevation stored in f32 meters"
            )]
            let val = elev_m(lat_deg, lon_deg, xyz) as f32;
            *dst = val;
        }
    })?;
    WorldElevation::new(grid)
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
fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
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
