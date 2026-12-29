//! Invariants of tectonic layouts: exact ocean share, no seams, and one world at every resolution.

use std::sync::OnceLock;

use super::random::Rng;
use super::sphere::{add_scaled, unit};
use super::*;

/// Band limit (`rad`) of a `1024 x 512` raster.
pub(super) const FINE: f64 = 2.0 * std::f64::consts::PI / 512.0;
/// Crust thickness change (`km`) that the steepest natural slope stays below over 10 cm.
pub(super) const MAX_JUMP_KM: f64 = 0.001;
/// The same for height, including the sea floor's ridges and trenches (`m`). A jump of
/// [`MAX_JUMP_KM`] in thickness exceeds it on land and under water alike.
const MAX_JUMP_M: f64 = LAND_M_PER_KM * MAX_JUMP_KM;

fn world(archetype: Archetype, seed: u64) -> TectonicWorld {
    generate(TectonicParams {
        layout_seed: seed,
        detail_seed: seed,
        ..archetype.params()
    })
}

fn generate(params: TectonicParams) -> TectonicWorld {
    TectonicWorld::generate(&params).expect("parameters are within bounds")
}

/// `world(archetype, 1)`, built once for all tests: building takes longer than most checks.
///
/// Like every shared world here, it must be asked for outside of `rayon` loops: a worker that waits
/// for it could be the one that has to finish it.
fn seeded_world(archetype: Archetype) -> &'static TectonicWorld {
    static WORLDS: [OnceLock<TectonicWorld>; Archetype::ALL.len()] =
        [const { OnceLock::new() }; Archetype::ALL.len()];
    WORLDS[archetype as usize].get_or_init(|| world(archetype, 1))
}

/// The world of an archetype's own parameters, built once for all tests.
pub(super) fn default_world(archetype: Archetype) -> &'static TectonicWorld {
    static WORLDS: [OnceLock<TectonicWorld>; Archetype::ALL.len()] =
        [const { OnceLock::new() }; Archetype::ALL.len()];
    WORLDS[archetype as usize].get_or_init(|| generate(archetype.params()))
}

fn ocean_share(maps: &LayoutMaps) -> f64 {
    maps.base_elevation_m.area_weighted_fraction(|e| e < 0.0)
}

/// Generated layout whose globe is tilted, so that no edit gets away with ignoring that.
pub(super) fn tilted_layout() -> PlateLayout {
    static LAYOUT: OnceLock<PlateLayout> = OnceLock::new();
    let generate = || {
        PlateLayout::generate(&TectonicParams {
            globe_tilt_deg: 50.0,
            globe_tilt_lon_deg: 30.0,
            ..Archetype::EarthLike.params()
        })
        .expect("layout")
    };
    LAYOUT.get_or_init(generate).clone()
}

/// Sea level of [`tilted_layout`] (`km` of crust).
pub(super) fn tilted_sea_level_km() -> f64 {
    static LEVEL_KM: OnceLock<f64> = OnceLock::new();
    *LEVEL_KM.get_or_init(|| TectonicWorld::from_layout(tilted_layout()).sea_level_crust_km())
}

/// The layout after `edits`, each of which must leave a valid one.
pub(super) fn edited(layout: &PlateLayout, edits: &[PlateEdit]) -> PlateLayout {
    // Painting asks for the sea level, which takes far longer to find than the edit itself.
    let known_level_km = (*layout == tilted_layout()).then(tilted_sea_level_km);
    layout
        .edited_at(edits, known_level_km)
        .expect("valid edits")
}

pub(super) fn info(layout: &PlateLayout, id: u8) -> PlateInfo {
    let infos = layout.plate_infos();
    *infos.iter().find(|p| p.id == id).expect("plate exists")
}

pub(super) fn ocean_id(layout: &PlateLayout) -> u8 {
    let ocean = layout.plates.iter().find(|p| !p.ocean_caps.is_empty());
    ocean.expect("ocean plate").id
}

/// Thickness of the continents (`km`), before plate boundaries act on them.
pub(super) fn crust_km(layout: &PlateLayout) -> Vec<f64> {
    let (map, column) = (PlateMap::of(layout), CrustColumn::new(layout));
    let at = |p| crust_column(layout, &map, &column, p, 0.0, 0.03).thickness_km;
    let cells = SphereMesh::new(layout::LAYOUT_MESH_N).cells();
    cells.par_iter().map(|&(p, _)| at(p)).collect()
}

/// Largest jump in `f` along great circles, found by bisecting every step towards its steeper half
/// until it is about 10 cm long. A continuous field leaves next to nothing at that length.
pub(super) fn largest_jump(f: impl Fn(Vec3) -> f64 + Sync, circles: u64) -> f64 {
    const STEPS: u32 = 1500;
    const SHORTEST_RAD: f64 = 1.6e-8;
    (0..circles)
        .into_par_iter()
        .map(|circle| {
            let mut rng = Rng::new(circle, 0x7465_7374);
            let start = rng.point();
            let heading = rng.tangent(start);
            let value = |t: f64| {
                f(unit(add_scaled(
                    start.map(|c| c * t.cos()),
                    heading,
                    t.sin(),
                )))
            };
            let step = std::f64::consts::TAU / f64::from(STEPS);
            let mut worst = 0.0_f64;
            for i in 0..STEPS {
                let (mut lo, mut hi) = (f64::from(i) * step, f64::from(i + 1) * step);
                let (mut f_lo, mut f_hi) = (value(lo), value(hi));
                while hi - lo > SHORTEST_RAD && (f_hi - f_lo).abs() > worst {
                    let mid = f64::midpoint(lo, hi);
                    let f_mid = value(mid);
                    if (f_mid - f_lo).abs() > (f_hi - f_mid).abs() {
                        (hi, f_hi) = (mid, f_mid);
                    } else {
                        (lo, f_lo) = (mid, f_mid);
                    }
                }
                worst = worst.max((f_hi - f_lo).abs());
            }
            worst
        })
        .reduce(|| 0.0, f64::max)
}

#[test]
fn jump_finder_sees_a_step() {
    let jump = largest_jump(|p| if p[0] > 0.3 { 0.2 } else { 0.0 }, 4);
    assert!((jump - 0.2).abs() < 1.0e-9, "found {jump}");
}

#[test]
fn crust_has_no_seams() {
    for archetype in Archetype::ALL {
        let world = seeded_world(archetype);
        let jump = largest_jump(|p| world.elevation_m(&world.sample(p, FINE)), 24);
        assert!(jump < MAX_JUMP_M, "{archetype:?}: {jump} m jump");
    }
}

#[test]
fn opening_rifts_have_no_seams() {
    let layout = PlateLayout::generate(&Archetype::EarthLike.params()).expect("layout");
    let find = |layout: &PlateLayout, id: u8| {
        let infos = layout.plate_infos();
        *infos.iter().find(|p| p.id == id).expect("plate")
    };
    let whole = find(&layout, 0);
    let split = PlateEdit::SplitPlate {
        plate: 0,
        from_lat_deg: whole.lat_deg - 5.0,
        from_lon_deg: whole.lon_deg,
        to_lat_deg: whole.lat_deg + 5.0,
        to_lon_deg: whole.lon_deg + 3.0,
    };
    let parted = layout.edited(&[split]).expect("split");
    let new = parted.plates.last().expect("plates").id;
    let half = find(&parted, new);
    // Still whole, stretched, and about to let the sea in.
    for shift_deg in [0.0, 0.5, 2.0, 5.0] {
        let edit = PlateEdit::Move {
            plate: new,
            lat_deg: half.lat_deg + shift_deg,
            lon_deg: half.lon_deg + shift_deg,
        };
        let world = TectonicWorld::from_layout(parted.edited(&[edit]).expect("move"));
        let jump = largest_jump(|p| world.sample(p, FINE).thickness_km, 48);
        assert!(jump < MAX_JUMP_KM, "{shift_deg} deg apart: {jump} km jump");
    }
}

#[test]
fn volcanic_islands_have_thinner_crust_than_continents() {
    let world = seeded_world(Archetype::Oceanic);
    let mut rng = Rng::new(3, 3);
    let thickest = (0..40_000)
        .map(|_| world.sample(rng.point(), FINE))
        .filter(|s| s.province == Province::Volcanic && s.growing_km == 0.0)
        .map(|s| s.thickness_km)
        .fold(0.0, f64::max);
    assert!(
        (25.0..42.0).contains(&thickest),
        "island crust reaches {thickest} km"
    );
}

#[test]
fn ocean_share_matches_the_request() {
    let requests = [0.45, 0.55, 0.60, 0.70, 0.80, 0.90];
    for (archetype, ocean_fraction) in Archetype::ALL.into_iter().zip(requests) {
        let maps = generate(TectonicParams {
            ocean_fraction,
            ..archetype.params()
        })
        .rasterize(360, 180)
        .expect("valid dimensions");
        let share = ocean_share(&maps);
        assert!(
            (share - f64::from(ocean_fraction)).abs() < 0.01,
            "{archetype:?}: asked for {ocean_fraction}, got {share}"
        );
    }
}

#[test]
fn finer_rasters_show_the_same_world_in_more_detail() {
    for archetype in Archetype::ALL {
        let world = world(archetype, 3);
        let [coarse, fine] = [(256, 128), (1024, 512)]
            .map(|(w, h)| world.rasterize(w, h).expect("valid dimensions"));
        assert!((ocean_share(&coarse) - ocean_share(&fine)).abs() < 0.004);

        let mut moved = 0.0;
        for y in 0..128 {
            let weight = lat_deg_for_row(y, 128).to_radians().cos();
            for x in 0..256 {
                let land = (0..16)
                    .filter(|i| *fine.base_elevation_m.get(4 * x + i % 4, 4 * y + i / 4) >= 0.0)
                    .count();
                let was_land = *coarse.base_elevation_m.get(x, y) >= 0.0;
                if (was_land && land < 8) || (!was_land && land > 8) {
                    moved += weight;
                }
            }
        }
        let total: f64 = (0..128)
            .map(|y| 256.0 * lat_deg_for_row(y, 128).to_radians().cos())
            .sum();
        assert!(moved / total < 0.02, "{archetype:?}: {}", moved / total);

        // Same coast measured with a finer ruler: more edges than mere cell splitting gives.
        let growth = coast_edges(&fine) as f64 / (4 * coast_edges(&coarse)) as f64;
        assert!(growth > 1.1, "{archetype:?}: coast grew only {growth}x");
    }
}

/// Land-water cell edges.
fn coast_edges(maps: &LayoutMaps) -> usize {
    let elev = &maps.base_elevation_m;
    let (w, h) = (elev.width(), elev.height());
    let land = |x: usize, y: usize| *elev.get(x % w, y) >= 0.0;
    (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| {
            usize::from(land(x, y) != land(x + 1, y))
                + usize::from(y + 1 < h && land(x, y) != land(x, y + 1))
        })
        .sum()
}

#[test]
fn the_same_parameters_give_the_same_world() {
    let [a, b] = [(); 2].map(|()| world(Archetype::Colliding, 5));
    assert_eq!(a.layout(), b.layout());
    assert_eq!(
        a.rasterize(180, 90).expect("valid dimensions"),
        b.rasterize(180, 90).expect("valid dimensions")
    );
    assert_ne!(a.layout(), world(Archetype::Colliding, 6).layout());
}

#[test]
fn detail_seed_keeps_the_continents() {
    let params = Archetype::Dispersed.params();
    let [a, b] = [1, 2].map(|detail_seed| {
        generate(TectonicParams {
            detail_seed,
            ..params
        })
    });
    assert_eq!(a.layout().cratons, b.layout().cratons);
    assert_eq!(a.layout().plates, b.layout().plates);
    let [a, b] = [a, b].map(|w| w.rasterize(360, 180).expect("valid dimensions"));
    let differing = a
        .base_elevation_m
        .as_slice()
        .iter()
        .zip(b.base_elevation_m.as_slice())
        .filter(|(a, b)| (**a >= 0.0) != (**b >= 0.0))
        .count();
    let share = differing as f64 / (360.0 * 180.0);
    assert!(share > 0.0 && share < 0.12, "{share} of cells changed side");
}

#[test]
fn tilting_the_globe_moves_the_world_without_changing_it() {
    let params = Archetype::Dispersed.params();
    let upright = generate(params);
    let tilted = generate(TectonicParams {
        globe_tilt_deg: 75.0,
        globe_tilt_lon_deg: -40.0,
        ..params
    });
    let mut rng = Rng::new(9, 9);
    for _ in 0..500 {
        let p = rng.point();
        let a = upright.sample(p, FINE).thickness_km;
        let b = tilted
            .sample(tilted.globe_rotation().apply(p), FINE)
            .thickness_km;
        assert!((a - b).abs() < 1.0e-6, "{a} km became {b} km");
    }
}

#[test]
fn continents_have_varied_interiors() {
    for archetype in Archetype::ALL {
        let maps = seeded_world(archetype)
            .rasterize(360, 180)
            .expect("valid dimensions");
        let present = Province::ALL
            .iter()
            .filter(|&&p| {
                maps.province
                    .as_slice()
                    .iter()
                    .zip(maps.base_elevation_m.as_slice())
                    .any(|(&q, &e)| q == p as u8 && e >= 0.0)
            })
            .count();
        assert!(present >= 7, "{archetype:?} has only {present} provinces");
    }
}

/// Typical thickness (`km`) of the crust's bumps below about 1000 km wide in `province`.
fn unevenness_km(world: &TectonicWorld, province: Province) -> f64 {
    const BROAD: f64 = 0.16;
    const POINTS: u32 = 40_000;
    let mut rng = Rng::new(1, 0x6275_6d70);
    let (mut sum, mut count) = (0.0, 0.0);
    for _ in 0..POINTS {
        let p = rng.point();
        let fine = world.sample(p, FINE);
        if fine.province == province {
            sum += (fine.thickness_km - world.sample(p, BROAD).thickness_km).powi(2);
            count += 1.0;
        }
    }
    (sum / f64::max(count, 1.0)).sqrt()
}

#[test]
fn undisturbed_plains_are_calmer_than_worn_mountain_belts() {
    for archetype in Archetype::ALL {
        let world = seeded_world(archetype);
        let shield = unevenness_km(world, Province::Shield);
        let belt = unevenness_km(world, Province::AncientRange);
        assert!(shield > 0.0, "{archetype:?} has perfectly smooth shields");
        assert!(
            shield < 0.4 * belt,
            "{archetype:?}: shields vary by {shield} km, old belts by {belt} km"
        );
    }
}

#[test]
fn every_corner_of_the_controls_works() {
    let base = Archetype::Dispersed.params();
    let corners = [
        TectonicParams {
            ocean_fraction: 0.40,
            continent_count: 8,
            craton_count: 8,
            microcontinent_count: 12,
            drift_deg: 90.0,
            collision_count: 6,
            interior_rift_count: 6,
            ocean_plate_count: 10,
            hotspot_count: 24,
            tectonic_activity: 1.0,
            coastline_detail: 1.0,
            shelf_width: 1.0,
            ..base
        },
        TectonicParams {
            ocean_fraction: 0.92,
            continent_count: 1,
            craton_count: 28,
            microcontinent_count: 0,
            drift_deg: 0.0,
            collision_count: 0,
            interior_rift_count: 0,
            ocean_plate_count: 1,
            hotspot_count: 0,
            tectonic_activity: 0.0,
            coastline_detail: 0.0,
            shelf_width: 0.0,
            ..base
        },
    ];
    for params in corners {
        let world = generate(params);
        let maps = world.rasterize(360, 180).expect("valid dimensions");
        assert!(
            maps.base_elevation_m
                .as_slice()
                .iter()
                .all(|e| e.is_finite())
        );
        assert!((ocean_share(&maps) - f64::from(params.ocean_fraction)).abs() < 0.012);
        let jump = largest_jump(|p| world.sample(p, FINE).thickness_km, 8);
        assert!(jump < MAX_JUMP_KM, "{jump} km jump");
    }
}

#[test]
fn out_of_range_controls_are_rejected() {
    let params = Archetype::Dispersed.params();
    assert!(
        TectonicWorld::generate(&TectonicParams {
            ocean_fraction: 0.99,
            ..params
        })
        .is_err()
    );
    assert!(
        TectonicWorld::generate(&TectonicParams {
            continent_count: 0,
            ..params
        })
        .is_err()
    );
    assert!(params.validate().is_ok());
}

#[test]
fn fragment_bin_index_is_conservative_for_all_archetypes() {
    let mesh = SphereMesh::new(48);
    for archetype in Archetype::ALL {
        let world = default_world(archetype);
        let crust = world.plates.crust();
        for &(p, _) in &mesh.cells() {
            let mask = world
                .plates
                .candidate_fragments(p)
                .expect("archetypes stay well below 64 fragments");
            for (i, fragment) in world.layout.fragments.iter().enumerate() {
                if (mask & (1_u64 << i)) != 0 {
                    continue;
                }
                if world.plates.fragment_gap(i, p) > FINE_WARP_BOUND_RAD {
                    continue;
                }
                let q = fragment.rotation.apply_inverse(p);
                let coarse = crust.warp.coarse(q);
                let margin = crust.margin(i, coarse);
                assert!(
                    margin < -FINE_WARP_BOUND_RAD,
                    "{} fragment {i} missed at margin {margin}",
                    archetype.slug()
                );
            }
        }
    }
}
