//! Unit and physical-invariant tests for spherical hydraulic & thermal erosion.

use crate::error::EngineError;
use crate::grid::Grid;
use crate::terrain::{SyntheticWorldKind, generate_synthetic_world};

use super::global::{d8_neighbor, precompute_row_d8_distances};
use super::{
    ErosionObserver, ErosionPreset, GlobalErosionConfig, NoopErosionObserver, erode_global,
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

fn max_land_slope(grid: &Grid<f32>) -> f64 {
    let w = grid.width();
    let h = grid.height();
    let dists = precompute_row_d8_distances(w, h);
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
    let mut grid = Grid::new(512, 256, 100.0_f32).expect("grid");
    // Build a steep conical massif (`dy_m ≈ 78 km`, peak ~7,300 m -> ~2.6° slope > 0.8° talus).
    for y in 118..138 {
        for x in 246..266 {
            let dx = (x as f32 - 256.0).abs();
            let dy = (y as f32 - 128.0).abs();
            let r = dx.hypot(dy);
            if r < 3.5 {
                *grid.get_mut(x, y) = 100.0 + (3.5 - r) * 2_200.0;
            }
        }
    }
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
        use_simulated_rain: false,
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
    assert!(!sa.used_simulated_rain);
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
        use_simulated_rain: true,
        seed: 42,
    };
    let summary = erode_global(
        &mut wet_dry,
        0.0,
        &cfg,
        Some(&rain),
        &mut NoopErosionObserver,
    )
    .expect("rain-weighted erosion");
    assert!(summary.used_simulated_rain);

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

    let cfg = ErosionPreset::Mature.config();
    erode_global(&mut g_prime, 0.0, &cfg, None, &mut NoopErosionObserver).expect("prime");
    erode_global(&mut g_anti, 0.0, &cfg, None, &mut NoopErosionObserver).expect("anti");

    for y in 0..h {
        for x in 0..w {
            let shifted_x = (x + w / 2) % w;
            let a = *g_prime.get(shifted_x, y);
            let b = *g_anti.get(x, y);
            assert!(
                (a - b).abs() < 1.0e-3,
                "longitude periodicity broken at ({x}, {y}): {a} vs {b}"
            );
        }
    }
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
