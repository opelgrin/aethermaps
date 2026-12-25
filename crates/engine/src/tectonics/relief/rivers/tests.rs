//! Invariants of rivers and the sediment they carry.

use super::super::super::{Archetype, TectonicWorld};
use super::*;

const H: usize = 64;
const STEP: ErosionStep = ErosionStep {
    sea_level_m: 0.0,
    duration_myr: 0.5,
    deposit: true,
};

/// Rivers in uniform soft rock on `2H x H` cells.
fn rivers() -> Rivers {
    let world = TectonicWorld::generate(&Archetype::Dispersed.params()).expect("valid parameters");
    let soft = CrustSample {
        growing_km: 0.0,
        rock_strength: 0.0,
        ..world.sample([1.0, 0.0, 0.0], 0.1)
    };
    let grid = Grid::new(2 * H, H, 0.0_f32).expect("valid dimensions");
    let mut rivers = Rivers::new(&grid, &vec![soft; grid.len()], 0.0, 1, |_| [1.0, 0.0, 0.0]);
    rivers.erodibility.fill(SOFT_ROCK_PER_MYR);
    rivers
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
    let lost_m = rivers.erode_cells(&mut after, &STEP);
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
    let start = elevation_m.iter().copied().fold(0.0, f64::max);
    for _ in 0..40 {
        rivers.erode_cells(&mut elevation_m, &STEP);
        let peak = elevation_m.iter().copied().fold(0.0, f64::max);
        assert!(peak <= start, "sediment piled up to {peak} m");
    }
}
