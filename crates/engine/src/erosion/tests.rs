//! Unit and physical-invariant tests for spherical hydraulic & thermal erosion.

use crate::d8::{d8_neighbor, precompute_row_d8_distances};
use crate::error::EngineError;
use crate::grid::{EARTH_RADIUS_M, Grid, lat_deg_for_row, lon_deg_for_col, to_f32};
use crate::noise::SphericalNoise;
use crate::terrain::{SyntheticWorldKind, generate_synthetic_world};

use super::{
    ErosionObserver, ErosionPreset, ErosionWeather, GlobalErosionConfig, NoopErosionObserver,
    SphericalD8Geometry, erode_global,
};

fn total_spherical_volume(grid: &Grid<f32>) -> f64 {
    let w = grid.width();
    let h = grid.height();
    let mut vol = 0.0_f64;
    for y in 0..h {
        let area = grid.cell_area_m2(y);
        let row = &grid.as_slice()[y * w..(y + 1) * w];
        for &v in row {
            vol += f64::from(v) * area;
        }
    }
    vol
}

/// Samples `elev_m(x_km, y_km)` on a `width × width/2` grid, with `(0, 0)` where the equator meets
/// the prime meridian, `x` eastward, and `y` northward.
fn island_grid(width: usize, elev_m: impl Fn(f64, f64) -> f64 + Sync) -> Grid<f32> {
    let km_per_deg = EARTH_RADIUS_M.to_radians() * 1.0e-3;
    let height = width / 2;
    Grid::from_par_fn(width, height, |x, y| {
        let lat_deg = lat_deg_for_row(y, height);
        let x_km = lon_deg_for_col(x, width) * km_per_deg * lat_deg.to_radians().cos();
        to_f32(elev_m(x_km, lat_deg * km_per_deg))
    })
    .expect("island grid")
}

fn eroded(before: &Grid<f32>, config: &GlobalErosionConfig) -> Grid<f32> {
    let mut after = before.clone();
    erode_global(&mut after, 0.0, config, None, &mut NoopErosionObserver).expect("erosion");
    after
}

/// Elevation change `after - before`, averaged onto a common `512×256` grid.
fn averaged_change(before: &Grid<f32>, after: &Grid<f32>) -> Grid<f32> {
    let mut change = after.clone();
    for (elev, &initial) in change.as_mut_slice().iter_mut().zip(before.as_slice()) {
        *elev -= initial;
    }
    change.downsample_area_weighted(512, 256).expect("average")
}

/// Area-weighted mean of `|value|` where `select(lat_deg, lon_deg)` holds.
fn mean_abs(grid: &Grid<f32>, select: impl Fn(f64, f64) -> bool) -> f64 {
    let (mut sum, mut area) = (0.0_f64, 0.0_f64);
    for y in 0..grid.height() {
        for x in 0..grid.width() {
            if select(grid.lat_deg(y), grid.lon_deg(x)) {
                sum += f64::from(grid.get(x, y).abs()) * grid.cell_area_m2(y);
                area += grid.cell_area_m2(y);
            }
        }
    }
    sum / area
}

fn assert_within(label: &str, coarse: f64, fine: f64, tolerance: f64) {
    assert!(
        (fine / coarse - 1.0).abs() < tolerance,
        "{label} must not depend on the grid: {coarse} at 1024x512, {fine} at 2048x1024"
    );
}

fn max_land_slope(grid: &Grid<f32>) -> f64 {
    let w = grid.width();
    let h = grid.height();
    let dists = precompute_row_d8_distances(grid);
    let s = grid.as_slice();
    let mut max_s = 0.0_f64;
    for y in 0..h {
        for x in 0..w {
            let h_i = s[y * w + x];
            if h_i < 0.0 {
                continue;
            }
            for (dir, &d) in dists[y].iter().enumerate() {
                if let Some((nx, ny)) = d8_neighbor(x, y, dir, w, h) {
                    let h_n = s[ny * w + nx];
                    if h_n >= 0.0 {
                        max_s = max_s.max(f64::from((h_i - h_n).abs()) / d);
                    }
                }
            }
        }
    }
    max_s
}

#[test]
fn pure_thermal_erosion_conserves_spherical_volume_and_reduces_max_slope() {
    // Steep conical massif (peak ~7,800 m, 1.6° flanks > 0.8° talus) on a flat 100 m plain.
    let mut grid = island_grid(1024, |x_km, y_km| {
        100.0 + (270.0 - x_km.hypot(y_km)).max(0.0) * 28.5
    });
    let vol_before = total_spherical_volume(&grid);
    let slope_before = max_land_slope(&grid);

    let cfg = GlobalErosionConfig {
        iterations: 20,
        hydraulic_strength: 0.0,
        thermal_strength: 0.90,
        talus_angle_deg: 0.8,
        deposition_fraction: 0.0,
        uplift_preservation: 0.0,
        protect_ocean: true,
        wear_coasts: false,
        use_simulated_weather: false,
        seed: 7,
    };
    let summary = erode_global(&mut grid, 0.0, &cfg, None, &mut NoopErosionObserver)
        .expect("thermal erosion succeeds");

    let vol_after = total_spherical_volume(&grid);
    let slope_after = max_land_slope(&grid);

    assert!(grid.is_all_finite());
    assert!(
        summary.max_incision_m > 200.0,
        "expected thermal peak slump > 200 m, got {}",
        summary.max_incision_m
    );
    assert!(
        summary.max_deposition_m > 30.0,
        "expected thermal talus apron deposition > 30 m, got {}",
        summary.max_deposition_m
    );
    assert!(
        slope_after < slope_before * 0.85,
        "expected thermal erosion to reduce max slope: {slope_before} -> {slope_after}"
    );
    let rel_vol_err = (vol_after - vol_before).abs() / vol_before.abs().max(1.0);
    assert!(
        rel_vol_err < 1.0e-5,
        "thermal erosion must conserve spherical volume (rel err {rel_vol_err})"
    );
}

#[test]
fn thermal_creep_spreads_equally_far_at_every_resolution() {
    let cfg = GlobalErosionConfig {
        iterations: 4,
        hydraulic_strength: 0.0,
        thermal_strength: 0.8,
        talus_angle_deg: 0.8,
        protect_ocean: true,
        ..GlobalErosionConfig::default()
    };
    let [coarse, fine] = [1024, 2048].map(|width| {
        let cone = island_grid(width, |x_km, y_km| {
            // Smooth enough for both grids: neither can hold a sharp peak or foot.
            let from_peak = (x_km.hypot(y_km) / 500.0).min(1.0) * std::f64::consts::PI;
            100.0 + 4_000.0 * (1.0 + from_peak.cos())
        });
        mean_abs(&averaged_change(&cone, &eroded(&cone, &cfg)), |_, _| true)
    });
    assert_within("thermal creep", coarse, fine, 0.10);
}

/// A straight river collects two planar flanks: total discharge controls the river, discharge per
/// unit contour width controls the flanks, and both must erode alike on every grid.
#[test]
fn incision_of_rivers_and_planar_slopes_is_resolution_invariant() {
    let cfg = GlobalErosionConfig {
        iterations: 5,
        thermal_strength: 0.0,
        deposition_fraction: 0.0,
        uplift_preservation: 0.0,
        ..GlobalErosionConfig::default()
    };
    // Off the equator so that one row of cells, not two, is lowest on both grids.
    let river_y_km = 13.0;
    let [coarse, fine] = [1024, 2048].map(|width| {
        let valley = island_grid(width, |x_km, y_km| {
            let across_km = (y_km - river_y_km).abs();
            if x_km.abs() > 1_600.0 || across_km > 1_200.0 {
                return -3_000.0;
            }
            let upstream = (1_600.0 - x_km) / 3_200.0;
            10.0 + 1_200.0 * upstream * upstream + 1.2 * across_km
        });
        let after = eroded(&valley, &cfg);
        let flanks = mean_abs(&averaged_change(&valley, &after), |lat, lon| {
            (3.0..9.0).contains(&lat.abs()) && lon.abs() < 9.0
        });

        let river_m = [-8.0, -4.0, 0.0].map(|lon_deg| {
            let (x, _) = after.nearest_cell(0.0, lon_deg);
            let rows = width / 4 - width / 512..width / 4 + width / 512;
            rows.map(|y| *after.get(x, y)).fold(f32::INFINITY, f32::min)
        });
        (flanks, f64::from(river_m.iter().sum::<f32>()))
    });
    assert_within("lowering of planar flanks", coarse.0, fine.0, 0.05);
    assert_within("river profile", coarse.1, fine.1, 0.10);
}

/// Hilly continent of 35° radius around the pole, or the same land around `(0° N, 0° E)`.
fn continent(at_pole: bool) -> Grid<f32> {
    let noise = SphericalNoise::new(11);
    let (w, h) = (512, 256);
    Grid::from_par_fn(w, h, |x, y| {
        let p = SphericalNoise::unit_sphere(
            lat_deg_for_row(y, h).to_radians(),
            lon_deg_for_col(x, w).to_radians(),
        );
        // `p[0]` always points from the center of the continent.
        let p = if at_pole { [p[2], p[0], p[1]] } else { p };
        let inland_deg = 35.0 - p[0].clamp(-1.0, 1.0).acos().to_degrees();
        to_f32(if inland_deg < 0.0 {
            -3_000.0
        } else {
            60.0 * inland_deg + 900.0 * (1.0 + noise.fbm_sphere(p, 5.0, 4, 2.0, 0.5))
        })
    })
    .expect("continent")
}

/// Roughness around the center of [`continent`] relative to roughness away from it, measured
/// `8°..25°` from the center over a distance shorter than a cell.
fn streakiness(grid: &Grid<f32>, at_pole: bool) -> f64 {
    const STEP_RAD: f64 = 0.001;
    let elev_m = |distance: f64, azimuth: f64| {
        let (s, c) = distance.sin_cos();
        let p = [c, s * azimuth.cos(), s * azimuth.sin()];
        let [x, y, z] = if at_pole { [p[1], p[2], p[0]] } else { p };
        let (lat, lon) = (z.atan2(x.hypot(y)), y.atan2(x));
        f64::from(grid.sample_bilinear(lat.to_degrees(), lon.to_degrees()))
    };
    let (mut around, mut away) = (0.0, 0.0);
    for ring in 0..60 {
        let distance = (8.0 + 17.0 * f64::from(ring) / 60.0).to_radians();
        let turn = STEP_RAD / distance.sin();
        for i in 0..720 {
            let azimuth = f64::from(i).to_radians() * 0.5;
            around += (elev_m(distance, azimuth + turn) - elev_m(distance, azimuth - turn)).powi(2);
            away += (elev_m(distance + STEP_RAD, azimuth) - elev_m(distance - STEP_RAD, azimuth))
                .powi(2);
        }
    }
    (around / away).sqrt()
}

/// Raster cells are slivers near the poles; rivers must not carve one valley into each.
#[test]
fn erosion_carves_the_same_land_alike_at_the_pole_and_the_equator() {
    let cfg = ErosionPreset::Mature.config();
    let [pole, equator] =
        [true, false].map(|at_pole| streakiness(&eroded(&continent(at_pole), &cfg), at_pole));
    assert!(
        (pole / equator - 1.0).abs() < 0.15,
        "valleys point at the pole: streakiness {pole} there, {equator} at the equator"
    );
}

#[test]
fn merged_cells_are_square_and_neighbors_agree() {
    let grid = Grid::new(256, 128, 0.0_f32).expect("grid");
    let geom = SphericalD8Geometry::from_grid(&grid);
    let mut links = std::collections::HashMap::new();
    let mut area_m2 = 0.0;
    for cell in 0..geom.cell_count() {
        area_m2 += geom.cell_area_m2(cell);
        geom.for_each_neighbor(cell, |n, dist_m| {
            assert_ne!(cell, n);
            assert!(
                links.insert((cell, n), dist_m).is_none(),
                "{cell} meets {n} twice"
            );
        });
    }
    let sphere_m2 = 4.0 * std::f64::consts::PI * EARTH_RADIUS_M * EARTH_RADIUS_M;
    assert!((area_m2 / sphere_m2 - 1.0).abs() < 1.0e-3);
    for (&(a, b), &dist_m) in &links {
        let back_m = links.get(&(b, a)).expect("neighbors see each other");
        assert!((dist_m - back_m).abs() < 1.0e-6 * dist_m);
        assert!(
            dist_m > 0.65 * grid.dy_m() && dist_m < 2.0 * grid.dy_m(),
            "{dist_m} m apart"
        );
    }

    // Interpolating back to the raster keeps the total of every parallel.
    let field: Vec<f64> = (0..geom.cell_count())
        .map(|i| (i * i % 97) as f64)
        .collect();
    for y in 0..grid.height() {
        let row = y * grid.width()..(y + 1) * grid.width();
        let smooth: f64 = row.clone().map(|i| geom.interpolate(&field, i)).sum();
        let steps: f64 = row.map(|i| field[geom.cell_at(i).0]).sum();
        assert!((smooth - steps).abs() < 1.0e-6 * steps.max(1.0));
    }
}

#[test]
fn global_erosion_is_deterministic_finite_and_protects_ocean() {
    let world = generate_synthetic_world(
        SyntheticWorldKind::Cordillera,
        256,
        128,
        SyntheticWorldKind::Cordillera.default_seed(),
    )
    .expect("cordillera");
    let mut a = world.sculpted_grid().clone();
    let mut b = world.sculpted_grid().clone();
    let orig = world.sculpted_grid().clone();

    let cfg = ErosionPreset::Mature.config();
    let sa = erode_global(&mut a, 0.0, &cfg, None, &mut NoopErosionObserver).expect("run a");
    let sb = erode_global(&mut b, 0.0, &cfg, None, &mut NoopErosionObserver).expect("run b");

    assert!(a.is_all_finite());
    assert_eq!(
        a.as_slice(),
        b.as_slice(),
        "global erosion must be deterministic"
    );
    assert!(sa.mean_abs_delta_m > 5.0);
    assert!(sa.max_incision_m > 50.0);
    assert!(!sa.used_simulated_weather);
    assert!((sa.mean_abs_delta_m - sb.mean_abs_delta_m).abs() < 1.0e-9);

    // Ocean cells strictly unchanged when protect_ocean = true.
    for (&before, &after) in orig.as_slice().iter().zip(a.as_slice()) {
        if before < 0.0 {
            assert_eq!(
                before, after,
                "ocean cell modified under protect_ocean=true"
            );
        }
    }
}

#[test]
fn climate_rain_weighting_carves_wet_side_deeper_than_dry_side() {
    // Symmetric east-west ridge across the equator surrounded by ocean.
    let mut wet_dry = Grid::new(128, 64, -1_000.0_f32).expect("grid");
    let mut rain = Grid::new(128, 64, 0.0_f32).expect("rain");
    for y in 20..44 {
        for x in 44..84 {
            let dist_ridge = (x as f32 - 64.0).abs();
            let dist_y = (y as f32 - 32.0).abs();
            let h = (3_600.0 - dist_ridge * 165.0 - dist_y * 40.0).max(50.0);
            *wet_dry.get_mut(x, y) = h;
            // West flank receives heavy rain (2500 mm/yr); east flank is arid (50 mm/yr).
            *rain.get_mut(x, y) = if x < 64 { 2_500.0 } else { 50.0 };
        }
    }
    let before = wet_dry.clone();
    let cfg = GlobalErosionConfig {
        iterations: 14,
        hydraulic_strength: 0.70,
        thermal_strength: 0.0,
        talus_angle_deg: 3.0,
        deposition_fraction: 0.0,
        uplift_preservation: 0.0,
        protect_ocean: true,
        wear_coasts: false,
        use_simulated_weather: true,
        seed: 42,
    };
    let calm = || std::array::from_fn(|_| Grid::new(16, 8, 0.0_f32).expect("wind"));
    let weather = ErosionWeather {
        runoff_mm: rain,
        wind_u_monthly_mps: calm(),
        wind_v_monthly_mps: calm(),
    };
    let summary = erode_global(
        &mut wet_dry,
        0.0,
        &cfg,
        Some(&weather),
        &mut NoopErosionObserver,
    )
    .expect("rain-weighted erosion");
    assert!(summary.used_simulated_weather);

    let mut west_incision = 0.0_f64;
    let mut east_incision = 0.0_f64;
    for y in 22..42 {
        for x in 46..63 {
            west_incision += f64::from(*before.get(x, y) - *wet_dry.get(x, y));
        }
        for x in 65..82 {
            east_incision += f64::from(*before.get(x, y) - *wet_dry.get(x, y));
        }
    }
    assert!(
        west_incision > east_incision * 1.4,
        "expected wet flank incision ({west_incision}) >> dry flank ({east_incision})"
    );
}

#[test]
fn antimeridian_erosion_is_longitudinally_periodic() {
    // Place identical islands centered at lon = 0° and lon = ±180°.
    let w = 128;
    let h = 64;
    let mut g_prime = Grid::new(w, h, -800.0_f32).expect("grid");
    let mut g_anti = Grid::new(w, h, -800.0_f32).expect("grid");

    for y in 22..42 {
        for dx in -12_isize..=12 {
            let r = (dx as f32).hypot(y as f32 - 32.0);
            if r < 11.0 {
                let elev = 100.0 + (11.0 - r) * 320.0;
                let x_prime = (64 + dx).cast_unsigned();
                let x_anti = (dx.rem_euclid(w.cast_signed())).cast_unsigned();
                *g_prime.get_mut(x_prime, y) = elev;
                *g_anti.get_mut(x_anti, y) = elev;
            }
        }
    }

    // Rivers that share a bank take turns in raster order, so copies of the island may settle
    // sediment a little differently. Everything else must match exactly.
    for (deposition_fraction, tolerance_m) in [(0.0, 1.0e-3), (0.35, 2.0)] {
        let cfg = GlobalErosionConfig {
            deposition_fraction,
            ..ErosionPreset::Mature.config()
        };
        let [prime, anti] = [&g_prime, &g_anti].map(|island| eroded(island, &cfg));
        for y in 0..h {
            for x in 0..w {
                let a = *prime.get((x + w / 2) % w, y);
                let b = *anti.get(x, y);
                assert!(
                    (a - b).abs() < tolerance_m,
                    "longitude periodicity broken at ({x}, {y}): {a} vs {b}"
                );
            }
        }
    }
}

/// Steady wind blowing towards the east, everywhere and all year.
fn westerlies(terrain: &Grid<f32>) -> ErosionWeather {
    let wind = |mps: f32| std::array::from_fn(|_| Grid::new(16, 8, mps).expect("wind"));
    ErosionWeather {
        runoff_mm: terrain.map(|_| 500.0),
        wind_u_monthly_mps: wind(8.0),
        wind_v_monthly_mps: wind(0.0),
    }
}

/// Low continent, 6000 km wide, in a deep ocean.
fn lowland(width: usize) -> Grid<f32> {
    island_grid(width, |x_km, y_km| {
        if x_km.abs() < 3_000.0 && y_km.abs() < 2_000.0 {
            20.0
        } else {
            -3_000.0
        }
    })
}

/// Land area (`m²`) that became sea, west and east of the prime meridian.
fn drowned_m2(before: &Grid<f32>, after: &Grid<f32>) -> [f64; 2] {
    let mut area = [0.0; 2];
    for y in 0..before.height() {
        for x in 0..before.width() {
            if *before.get(x, y) >= 0.0 && *after.get(x, y) < 0.0 {
                area[usize::from(before.lon_deg(x) > 0.0)] += before.cell_area_m2(y);
            }
        }
    }
    area
}

const WAVES_ONLY: GlobalErosionConfig = GlobalErosionConfig {
    iterations: 20,
    hydraulic_strength: 1.0,
    thermal_strength: 0.0,
    talus_angle_deg: 3.0,
    deposition_fraction: 0.35,
    uplift_preservation: 0.0,
    protect_ocean: true,
    wear_coasts: true,
    use_simulated_weather: true,
    seed: 1,
};

#[test]
fn waves_wear_the_shore_that_faces_the_wind() {
    let before = lowland(512);
    let mut after = before.clone();
    let weather = westerlies(&before);
    erode_global(
        &mut after,
        0.0,
        &WAVES_ONLY,
        Some(&weather),
        &mut NoopErosionObserver,
    )
    .expect("erosion");
    let [windward, sheltered] = drowned_m2(&before, &after);
    assert!(
        windward > 2.0 * sheltered && windward > 0.0,
        "{windward} m² drowned to windward, {sheltered} m² in the lee"
    );
}

#[test]
fn shores_stay_in_place_without_waves() {
    let before = lowland(512);
    let still = GlobalErosionConfig {
        wear_coasts: false,
        ..WAVES_ONLY
    };
    let after = eroded(&before, &still);
    for (&before, &after) in before.as_slice().iter().zip(after.as_slice()) {
        assert_eq!(before >= 0.0, after >= 0.0, "{before} m became {after} m");
    }
}

/// Waves work on the edit grid where that is finer than the rivers' cells.
#[test]
fn waves_drown_as_much_land_at_every_size() {
    let [medium, large] = [2048, 4096].map(|width| {
        let before = lowland(width);
        let [west, east] = drowned_m2(&before, &eroded(&before, &WAVES_ONLY));
        west + east
    });
    assert!(
        (0.6..1.6).contains(&(large / medium)),
        "{medium} m² drowned at 2048 columns, {large} m² at 4096"
    );
}

#[test]
fn runoff_of_another_size_is_refused() {
    let mut terrain = lowland(256);
    let weather = westerlies(&lowland(128));
    let result = erode_global(
        &mut terrain,
        0.0,
        &WAVES_ONLY,
        Some(&weather),
        &mut NoopErosionObserver,
    );
    assert!(matches!(result, Err(EngineError::InvalidDimensions { .. })));
}

#[test]
fn cancellation_aborts_cleanly_without_modifying_grid() {
    struct CancelImmediately;
    impl ErosionObserver for CancelImmediately {
        fn is_cancelled(&self) -> bool {
            true
        }
    }
    let mut g = Grid::new(64, 32, 500.0_f32).expect("grid");
    let before = g.clone();
    let res = erode_global(
        &mut g,
        0.0,
        &GlobalErosionConfig::default(),
        None,
        &mut CancelImmediately,
    );
    assert_eq!(res, Err(EngineError::Cancelled));
    assert_eq!(g.as_slice(), before.as_slice());
}
