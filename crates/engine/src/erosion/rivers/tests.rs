//! Invariants of rivers and the sediment they carry.

use super::*;
use crate::grid::Grid;

const H: usize = 64;
const STEP: ErosionStep = ErosionStep {
    sea_level_m: 0.0,
    duration_myr: 0.5,
};

/// Rivers in uniform soft rock on `2H x H` cells.
fn rivers() -> Rivers {
    rivers_on(H)
}

/// [`rivers`] on `2h x h` cells.
fn rivers_on(h: usize) -> Rivers {
    let geom = SphericalD8Geometry::from_grid(&Grid::new(2 * h, h, 0.0_f32).expect("grid"));
    let rock = vec![SOFT_ROCK_PER_MYR; geom.cell_count()];
    Rivers::new(geom, rock, 0.0, SETTLING)
}

fn coasts_of(rivers: &Rivers) -> Coasts {
    Coasts::new(&rivers.geom, WAVE_CUT_M, None)
}

/// A continent on one side of the globe that rises towards its middle, with uneven ground.
fn continent(rivers: &Rivers) -> Vec<f64> {
    let raster: Vec<f64> = (0..2 * H * H)
        .map(|i| {
            let (x, y) = ((i % (2 * H)) as f64, (i / (2 * H)) as f64);
            let inland = 1.0 - ((x - 64.0).hypot(y - 32.0) / 26.0);
            1_500.0 * inland + 60.0 * (1.7 * x + 0.3 * y).sin() * (1.1 * y).cos()
        })
        .collect();
    rivers.geom.merge(&raster)
}

fn volume_m3(rivers: &Rivers, thickness_m: impl Iterator<Item = f64>) -> f64 {
    thickness_m
        .enumerate()
        .map(|(cell, t)| t * rivers.geom.cell_area_m2(cell))
        .sum()
}

/// A river cell at the equator, 100 m high, with all its neighbours at `beside_m`.
fn one_river(beside_m: f64) -> (Rivers, usize, Vec<f64>) {
    let mut rivers = rivers();
    let (u, _) = rivers.geom.cell_at(H / 2 * 2 * H + H);
    let mut elevation_m = vec![beside_m; rivers.geom.cell_count()];
    elevation_m[u] = 100.0;
    rivers.above_sea_m = elevation_m.iter().map(|&e| to_f32(e)).collect();
    rivers.flow.drainage_m2[u] = 1.0e12;
    (rivers, u, elevation_m)
}

#[test]
fn rock_leaves_the_land_only_through_the_sea() {
    let mut rivers = rivers();
    let before = continent(&rivers);
    let mut after = before.clone();
    let lost_m = rivers.erode_cells(&mut after, &coasts_of(&rivers), &STEP);
    let removed = volume_m3(&rivers, before.iter().zip(&after).map(|(b, a)| b - a));
    let reported = volume_m3(&rivers, lost_m.iter().copied());
    let moved = volume_m3(&rivers, lost_m.iter().map(|l| l.abs()));
    assert!(removed > 0.0, "nothing reached the sea");
    assert!(
        (removed - reported).abs() < 1.0e-4 * moved,
        "{removed} m³ left the land but {reported} m³ was reported"
    );
}

#[test]
fn rivers_wear_banks_only_with_energy_their_bed_leaves_them() {
    let load_m3 = 1.0e13;
    let taken = |load: f64, incised_m: f64| {
        let (rivers, u, mut elevation_m) = one_river(400.0);
        let mut lost_m = vec![0.0; elevation_m.len()];
        lost_m[u] = incised_m;
        let taken = rivers.widen_valley(u, load, &mut elevation_m, &mut lost_m, &STEP);
        assert!(elevation_m.iter().all(|&e| e >= 100.0), "cut below the bed");
        let missing = volume_m3(&rivers, elevation_m.iter().map(|e| 400.0 - e));
        let bed = 300.0 * rivers.geom.cell_area_m2(u);
        assert!((missing - bed - taken).abs() < 1.0e-6 * bed);
        taken
    };
    let shielded = taken(load_m3, 0.0);
    let cutting_down = taken(load_m3, 100.0);
    assert!(shielded > 0.0, "a loaded river left its banks alone");
    assert!(
        cutting_down < 0.1 * shielded,
        "a gorge widened by {cutting_down} m³, a plain by {shielded} m³"
    );
    assert_eq!(taken(0.0, 0.0), 0.0, "an idle river wore its banks");
}

#[test]
fn floods_cover_low_ground_no_higher_than_the_river() {
    for (load_m3, layer_m) in [(1.0e16, 1_000.0), (1.0e12, 1_000.0), (1.0e16, 5.0)] {
        let (rivers, u, mut elevation_m) = one_river(60.0);
        let mut lost_m = vec![0.0; elevation_m.len()];
        let left_m3 = rivers.flood_plain(u, load_m3, layer_m, &mut elevation_m, &mut lost_m);
        let highest = elevation_m.iter().copied().fold(0.0, f64::max);
        assert!(highest <= 100.0, "a plain stands at {highest} m");
        assert!(left_m3 > 0.0 && left_m3 <= load_m3 * (1.0 + 1.0e-12));
        let gained = -volume_m3(&rivers, lost_m.iter().copied());
        assert!((gained - left_m3).abs() < 1.0e-6 * left_m3);
    }
}

#[test]
fn rivers_never_bury_themselves_above_their_banks() {
    let mut rivers = rivers();
    let mut elevation_m = continent(&rivers);
    let coasts = coasts_of(&rivers);
    let start = elevation_m.iter().copied().fold(0.0, f64::max);
    for _ in 0..40 {
        rivers.erode_cells(&mut elevation_m, &coasts, &STEP);
        let peak = elevation_m.iter().copied().fold(0.0, f64::max);
        assert!(peak <= start, "sediment piled up to {peak} m");
    }
}

/// Rows of the coast tests, about 80 km each.
const FINE_H: usize = 256;
const EQUATOR: usize = FINE_H / 2;

/// Land with a straight ocean coast at column 200 and a closed sea, 240 km wide and 900 km long,
/// around column 221 at the equator.
fn coasts(rivers: &Rivers) -> Vec<f64> {
    let raster: Vec<f64> = (0..2 * FINE_H * FINE_H)
        .map(|i| match (i % (2 * FINE_H), i / (2 * FINE_H)) {
            (220..=222, y) if y.abs_diff(EQUATOR) < 6 => -30.0,
            (200..=300, _) => 30.0,
            _ => -4_000.0,
        })
        .collect();
    rivers.geom.merge(&raster)
}

#[test]
fn open_water_is_wide_on_oceans_and_narrow_in_closed_seas() {
    let rivers = rivers_on(FINE_H);
    let land = coasts(&rivers);
    let open_water = coasts_of(&rivers).open_water;
    let around = |x: usize| {
        let is_sea = |i: usize| land[rivers.geom.cell_at(i).0] < 0.0;
        open_water.around(&rivers.geom, EQUATOR * 2 * FINE_H + x, is_sea, None)
    };
    let (ocean, coast, closed) = (around(100), around(200), around(221));
    assert!((ocean - 2.0).abs() < 1.0e-9, "open ocean scores {ocean}");
    assert!(
        (0.8..1.2).contains(&coast),
        "a straight coast scores {coast}"
    );
    assert!(closed < 0.5 * coast, "a closed sea scores {closed}");
}

fn wear(rivers: &Rivers, coasts: &Coasts, elevation_m: &mut [f64], lost_m: &mut [f64]) {
    let (geom, rock) = (&rivers.geom, &rivers.erodibility);
    coasts.wear(geom, rock, elevation_m, lost_m, &STEP, false);
}

#[test]
fn waves_wear_open_shores_down_to_their_base_and_nothing_else() {
    let mut rivers = rivers_on(FINE_H);
    let cell = |rivers: &Rivers, x: usize, y: usize| rivers.geom.cell_at(y * 2 * FINE_H + x).0;
    let hard = cell(&rivers, 200, EQUATOR + 20);
    rivers.erodibility[hard] = HARD_ROCK_PER_MYR;
    let waves = coasts_of(&rivers);
    let before = coasts(&rivers);
    let mut after = before.clone();
    let mut lost_m = vec![0.0; before.len()];
    wear(&rivers, &waves, &mut after, &mut lost_m);
    for ((b, a), lost) in before.iter().zip(&after).zip(&lost_m) {
        assert!((b - a - lost).abs() < 1.0e-9);
    }
    let cut = |x: usize, y: usize| lost_m[cell(&rivers, x, y)];
    let ocean_shore = cut(200, EQUATOR);
    assert!(ocean_shore > 1.0, "the ocean only took {ocean_shore} m");
    assert!(
        cut(219, EQUATOR) < 0.5 * ocean_shore,
        "a closed sea wears as fast"
    );
    assert!(lost_m[hard] < 0.1 * ocean_shore, "hard rock wears as fast");
    assert_eq!(cut(250, EQUATOR), 0.0, "waves reached inland");
    assert_eq!(cut(100, EQUATOR), 0.0, "waves reached the deep sea floor");

    for _ in 0..100 {
        wear(&rivers, &waves, &mut after, &mut lost_m);
    }
    for (&before, &after) in before.iter().zip(&after) {
        assert!(after >= before.min(-40.0), "cut from {before} to {after} m");
    }
}
