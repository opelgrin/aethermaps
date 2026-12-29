//! Invariants of finished terrain: gravity limits height, and every resolution shows one world.

use super::super::blank::tests::world_from_scratch;
use super::super::{Archetype, PlateEdit, PlateLayout, TectonicParams};
use super::*;
use crate::world_build::{WorldBuildObserver, WorldBuildProgress};

/// Terrain at three sizes, smallest first, with a history grid `h` cells high: coarser than usual to
/// keep tests quick.
fn relief(params: &TectonicParams, h: usize) -> [Grid<f32>; 3] {
    let mut observer = NoopWorldBuildObserver;
    let world = TectonicWorld::generate(params).expect("parameters are within bounds");
    let finest = world
        .build_finest(h, &mut Progress::new(&mut observer))
        .expect("valid dimensions");
    let averaged = |h: usize| world.averaged(&finest, h).expect("valid dimensions");
    [averaged(h / 2), averaged(h), finest]
}

fn ocean_share(map: &Grid<f32>) -> f64 {
    map.area_weighted_fraction(|e| e < 0.0)
}

/// Peak height and width above half of it, in cells, of a range of the given height (`m`) that
/// spreads for 10 Myr without uplift or erosion.
fn spread_range(height_m: f64) -> (f64, usize) {
    const H: usize = 128;
    const RANGE_CELLS: usize = 4;
    let world = TectonicWorld::generate(&Archetype::Dispersed.params()).expect("valid parameters");
    let idle = CrustSample {
        growing_km: 0.0,
        ..world.sample([1.0, 0.0, 0.0], 0.1)
    };
    let samples = vec![idle; 2 * H * H];
    let grid = Grid::new(2 * H, H, 0.0_f32).expect("valid dimensions");
    let height: Vec<f64> = (0..samples.len())
        .map(|i| {
            if i % (2 * H) < RANGE_CELLS {
                height_m
            } else {
                0.0
            }
        })
        .collect();
    let mut surface = Surface {
        crust_km: height
            .iter()
            .map(|e| world.sea_level_crust_km() + e / LAND_M_PER_KM)
            .collect(),
        elevation_m: height,
        sea_level_m: 0.0,
    };
    let mut sphere = Sphere::new(&grid);
    let mut crust_buf = vec![0.0; samples.len()];
    let mut spread_buf = vec![0.0; samples.len()];
    for _ in 0..20 {
        world.thicken(
            &mut surface,
            &samples,
            &mut sphere,
            &mut crust_buf,
            &mut spread_buf,
        );
    }
    let equator = &surface.elevation_m[H / 2 * 2 * H..(H / 2 + 1) * 2 * H];
    let peak = equator.iter().copied().fold(0.0, f64::max);
    let width = equator.iter().filter(|&&e| e > 0.5 * peak).count();
    (peak, width)
}

#[test]
fn gravity_spreads_high_ranges_and_spares_low_ones() {
    let (low_peak, low_width) = spread_range(2_000.0);
    assert!(low_peak > 1_950.0, "a 2 km range sank to {low_peak} m");
    assert_eq!(low_width, 4);

    let (high_peak, high_width) = spread_range(12_000.0);
    assert!(
        high_peak < 8_000.0,
        "a 12 km range still stands {high_peak} m"
    );
    assert!(high_width > low_width, "a 12 km range did not widen");
}

#[test]
fn eroded_crust_rebounds_by_its_buoyant_share() {
    let grid = Grid::new(64, 32, 0.0_f32).expect("valid dimensions");
    let n = grid.len();
    let mut surface = Surface {
        elevation_m: vec![1_000.0; n],
        crust_km: vec![40.0; n],
        sea_level_m: 0.0,
    };
    rebound(&mut surface, &mut vec![100.0; n], &mut Sphere::new(&grid));
    for (e, t) in surface.elevation_m.iter().zip(&surface.crust_km) {
        assert!((e - 1_084.85).abs() < 1.0e-6, "rebounded to {e} m");
        assert!((t - 39.9).abs() < 1.0e-9, "crust is {t} km");
    }
}

#[test]
fn only_small_hollows_silt_up() {
    let mut grid = Grid::new(256, 128, 100.0_f32).expect("valid dimensions");
    *grid.get_mut(200, 64) = -30.0;
    for y in 40..80 {
        for x in 0..60 {
            *grid.get_mut(x, y) = -30.0;
        }
    }
    silt_up_hollows(&mut grid, 0.0);
    assert!(*grid.get(200, 64) > 0.0, "a pond of one cell is still wet");
    assert!(*grid.get(30, 60) < 0.0, "the sea was filled in");
}

#[test]
fn rivers_drain_to_the_shores_of_the_finished_map() {
    const H: usize = 128;
    let gaps_m = Archetype::ALL.map(|archetype| {
        let world = TectonicWorld::generate(&archetype.params()).expect("valid parameters");
        let samples = world.sample_grid(2 * H, H);
        let base = world.elevation_grid(&samples, 2 * H, H).expect("valid");
        let surface = world
            .run_history(
                &samples,
                &base,
                &mut Progress::new(&mut NoopWorldBuildObserver),
            )
            .expect("not cancelled");
        world.flooded_sea_level(&surface.elevation_m, &base) - surface.sea_level_m
    });
    // The last ice age lowers the shelves a little; a sea fixed at the start ends 21 m off.
    let mean_m = gaps_m.iter().map(|g| g.abs()).sum::<f64>() / gaps_m.len() as f64;
    assert!(mean_m < 8.0, "the sea moved by {gaps_m:?} m at the end");
}

#[test]
fn finer_terrain_averages_to_the_coarse_map_and_adds_detail() {
    let params = Archetype::Colliding.params();
    let levels = relief(&params, 256);
    let [_, coarse, fine] = &levels;
    for map in &levels {
        let share = ocean_share(map);
        assert!(
            (share - f64::from(params.ocean_fraction)).abs() < 0.005,
            "asked for {} ocean, got {share}",
            params.ocean_fraction
        );
        assert!(map.as_slice().iter().all(|e| e.is_finite()));
    }

    let (w, h) = (coarse.width(), coarse.height());
    let averaged = fine
        .downsample_elevation_for_sim(w, h, 0.0)
        .expect("valid dimensions");
    let (mut moved, mut land, mut error2, mut detail2) = (0.0, 0.0, 0.0, 0.0);
    for y in 0..h {
        let area = averaged.cell_area_m2(y) / averaged.cell_area_m2(h / 2);
        for x in 0..w {
            let (a, c) = (*averaged.get(x, y), *coarse.get(x, y));
            if (a >= 0.0) != (c >= 0.0) {
                moved += area;
            } else if c >= 0.0 {
                land += area;
                error2 += area * f64::from(a - c).powi(2);
                let within = f64::from(*fine.get(2 * x, 2 * y) - a);
                detail2 += area * within * within;
            }
        }
    }
    let error_m = (error2 / land).sqrt();
    let detail_m = (detail2 / land).sqrt();
    assert!(
        moved / land < 0.02,
        "{} of land changed sides",
        moved / land
    );
    assert!(error_m < 20.0, "averages differ by {error_m} m");
    assert!(detail_m > 2.0 * error_m, "only {detail_m} m of new detail");
}

#[test]
fn detail_returns_only_where_the_history_left_relief() {
    const H: usize = 128;
    let world = TectonicWorld::generate(&Archetype::EarthLike.params()).expect("valid parameters");
    let crust = |h: usize| {
        let samples = world.sample_grid(2 * h, h);
        world.elevation_grid(&samples, 2 * h, h).expect("valid")
    };
    let (own, fine) = (crust(H), crust(2 * H));
    let level = Grid::new(2 * H, H, 100.0_f32).expect("valid dimensions");
    let bumps_m = |coarse: &Grid<f32>| {
        let target = world.bend_courses(coarse, &own, &fine).expect("valid");
        let bends: f64 = target
            .windows(3)
            .map(|e| (e[1] - f64::midpoint(e[0], e[2])).powi(2))
            .sum();
        (bends / target.len() as f64).sqrt()
    };
    let (standing, worn) = (bumps_m(&own), bumps_m(&level));
    assert!(
        worn < 0.1 * standing,
        "level ground got {worn} m of bumps, untouched crust {standing} m"
    );
}

#[test]
fn the_same_layout_gives_the_same_terrain() {
    let params = Archetype::Oceanic.params();
    assert_eq!(relief(&params, 128), relief(&params, 128));
}

#[test]
fn extreme_controls_give_sound_terrain() {
    let base = Archetype::Dispersed.params();
    let corners = [
        TectonicParams {
            ocean_fraction: 0.40,
            collision_count: 6,
            interior_rift_count: 6,
            tectonic_activity: 1.0,
            ..base
        },
        TectonicParams {
            ocean_fraction: 0.92,
            continent_count: 1,
            collision_count: 0,
            tectonic_activity: 0.0,
            ..base
        },
    ];
    for params in corners {
        let [map, ..] = relief(&params, 128);
        let (deepest, peak) = map.min_max();
        assert!(peak.is_finite() && peak < 10_000.0, "peak {peak} m");
        assert!(deepest.is_finite() && deepest > -13_000.0, "{deepest} m");
        assert!((ocean_share(&map) - f64::from(params.ocean_fraction)).abs() < 0.005);
    }
}

#[test]
fn nearly_empty_worlds_keep_their_sea_level() {
    let blank = PlateLayout::blank_ocean(4);
    let sea_level_km = TectonicWorld::from_layout(blank.clone()).sea_level_crust_km();
    let arcs = blank
        .edited(&[PlateEdit::AddOceanPlate {
            lat_deg: 0.0,
            lon_deg: 60.0,
            radius_km: 3_000.0,
        }])
        .expect("valid edit");
    let expected = [
        (blank, 0.0..=0.0),
        (arcs, 0.0..=0.01),
        (world_from_scratch(), 0.03..=0.12),
    ];
    for (layout, land) in expected {
        let mut world = TectonicWorld::from_layout_at(layout, Some(sea_level_km));
        world.adopt_ocean_share();
        let map = world
            .build_finest(128, &mut Progress::new(&mut NoopWorldBuildObserver))
            .expect("valid dimensions");
        let share = 1.0 - ocean_share(&map);
        assert!(land.contains(&share), "{share} is land, not {land:?}");
        let asked = 1.0 - f64::from(world.layout().params.ocean_fraction);
        assert!(
            (share - asked).abs() < 0.005,
            "{share} is land, not {asked}"
        );
        let (deepest, peak) = map.min_max();
        assert!(
            deepest > -13_000.0 && peak < 10_000.0,
            "{deepest}..{peak} m"
        );
    }
}

/// Records progress and cancels after `limit` updates.
struct Watcher {
    limit: usize,
    seen: Vec<WorldBuildProgress>,
}

impl WorldBuildObserver for Watcher {
    fn on_progress(&mut self, progress: WorldBuildProgress) {
        self.seen.push(progress);
    }

    fn is_cancelled(&self) -> bool {
        self.seen.len() >= self.limit
    }
}

#[test]
fn builds_report_steady_progress_and_stop_when_cancelled() {
    let world = TectonicWorld::generate(&Archetype::Oceanic.params()).expect("valid parameters");
    let build = |limit| {
        let mut watcher = Watcher {
            limit,
            seen: Vec::new(),
        };
        let mut progress = Progress::new(&mut watcher);
        progress.layout_done();
        let result = world.build_finest(64, &mut progress);
        (result, watcher.seen)
    };

    let (result, seen) = build(usize::MAX);
    assert!(result.is_ok());
    assert!(seen.windows(2).all(|w| w[0].fraction <= w[1].fraction));
    assert!(seen.windows(2).all(|w| w[0].step <= w[1].step));
    assert!(seen.iter().all(|p| (0.0..=1.0).contains(&p.fraction)));
    let last = seen.last().expect("progress was reported");
    assert!(last.fraction > 0.99, "stopped at {}", last.fraction);

    for limit in [1, 20, seen.len() - 1] {
        let (result, seen) = build(limit);
        assert_eq!(result, Err(EngineError::Cancelled));
        assert_eq!(seen.len(), limit, "the build went on after cancelling");
    }
}

#[test]
fn only_edit_sizes_are_built() {
    for width in [1024, 2048, 4096] {
        assert_eq!(TectonicWorld::check_edit_size(width, width / 2), Ok(()));
    }
    for (width, height) in [(512, 256), (1024, 1024), (1500, 750), (8192, 4096)] {
        assert_eq!(
            TectonicWorld::check_edit_size(width, height),
            Err(EngineError::InvalidDimensions { width, height })
        );
    }
}
