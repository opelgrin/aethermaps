//! Border lines on small plain worlds.

use std::collections::BTreeMap;

use super::*;
use crate::classification::KoppenClass;
use crate::grid::wrap_lon_deg;
use crate::hydrology::{HydrologyMaps, HydrologyStats};
use crate::realms::RealmEdits;
use crate::realms::grid::{great_circle_km, unit_at};
use crate::realms::settlements::cell_at;
use crate::realms::tests::{H, Plain, W, continent, divide, even, generate_with_seed};
use crate::realms::travel::NOBODY;

/// Height of a raster cell (`km`).
const CELL_KM: f64 = 20_015.0 / H as f64;

fn raster(ground: &Ground, owners: &[u32]) -> Grid<u16> {
    Grid::from_fn(W, H, |x, y| {
        let owner = owners[ground.grid.geom.cell_at(y * W + x).0];
        if owner == NOBODY {
            NO_PROVINCE
        } else {
            u16::try_from(owner).unwrap()
        }
    })
    .unwrap()
}

fn index(i: usize) -> u32 {
    u32::try_from(i).unwrap()
}

fn draw_cities(ground: &Ground, places: &[(f64, f64)]) -> (Grid<u16>, Vec<Border>) {
    let owners = raster(ground, &divide(ground, even(), places));
    let cities = places
        .iter()
        .map(|&(lat, lon)| cell_at(&ground.grid, lat, lon))
        .collect();
    let borders = draw(ground, &owners, &cities, index);
    (owners, borders)
}

fn place([lat, lon]: [f32; 2]) -> (f64, f64) {
    (f64::from(lat), f64::from(lon))
}

/// Random number in `0..1` that depends on `seed` and `i` (`SplitMix64`).
fn hash_unit(seed: u64, i: u64) -> f64 {
    let mut z = (seed << 32 | i).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((z ^ (z >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
}

/// Checks what holds for all borders: they do not cross, they meet at their ends or close, and
/// they agree on the provinces between them.
fn assert_sound(borders: &[Border]) {
    assert_eq!(count_crossings(borders, H), 0, "crossings");
    let mut meetings: BTreeMap<[u32; 2], usize> = BTreeMap::new();
    for border in borders {
        assert_ne!(border.provinces[0], border.provinces[1]);
        assert!(border.line.len() >= 2);
        for end in [border.line[0], border.line[border.line.len() - 1]] {
            *meetings.entry(end.map(f32::to_bits)).or_default() += 1;
        }
    }
    for (end, count) in meetings {
        let end = end.map(f32::from_bits);
        assert!(count >= 2 || end[0].abs() >= 90.0, "loose end at {end:?}");
    }
    let finder = ProvinceFinder::new(borders);
    for y in 0..4 * H {
        let lat = 90.0 - (y as f64 + 0.5) * 180.0 / (4 * H) as f64;
        assert!(finder.row(lat).is_consistent(), "torn at latitude {lat}");
    }
}

/// Checks that raster cells away from all borders keep their province.
fn assert_keeps_provinces(owners: &Grid<u16>, borders: &[Border]) {
    let finder = ProvinceFinder::new(borders);
    for y in 1..H - 1 {
        let row = finder.row(owners.lat_deg(y));
        for x in 0..W {
            let owner = *owners.get(x, y);
            let is_inside = (0..9).all(|k| {
                let (dx, dy) = (k % 3 - 1, k / 3 - 1);
                *owners.get_wrapped(x.cast_signed() + dx, y.cast_signed() + dy) == owner
            });
            if is_inside {
                let expected = (owner != NO_PROVINCE).then(|| u32::from(owner));
                assert_eq!(row.at(owners.lon_deg(x)), expected, "at {x}, {y}");
            }
        }
    }
}

#[test]
fn a_lone_province_has_one_smooth_round_border() {
    let ground = Plain::new(|_, _| 10.0).ground();
    for (lat, lon) in [(0.0, 0.0), (20.0, 179.9), (45.0, 30.0), (69.0, -60.0)] {
        let (owners, borders) = draw_cities(&ground, &[(lat, lon)]);
        assert_sound(&borders);
        assert_keeps_provinces(&owners, &borders);
        assert_eq!(borders.len(), 1);
        let line = &borders[0].line;
        assert_eq!(line.first(), line.last());
        // Every turn of a circle with this few points is small, and that of a raster is 90°.
        let points: Vec<[f64; 3]> = line.iter().map(|&p| unit_at(place(p))).collect();
        for three in points.windows(3) {
            let ways = [0, 1].map(|i| [0, 1, 2].map(|k| three[i + 1][k] - three[i][k]));
            let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
            let norm = (dot(ways[0], ways[0]) * dot(ways[1], ways[1])).sqrt();
            let turn_deg = (dot(ways[0], ways[1]) / norm).acos().to_degrees();
            assert!(turn_deg < 40.0, "{turn_deg}° at {lat}, {lon}");
        }
    }
}

#[test]
fn a_province_around_a_pole_is_found_from_its_border() {
    let ground = Plain::new(|_, _| 10.0).ground();
    for lat in [89.9, -89.9] {
        let (owners, borders) = draw_cities(&ground, &[(lat, 10.0)]);
        assert_sound(&borders);
        assert_keeps_provinces(&owners, &borders);
        let finder = ProvinceFinder::new(&borders);
        assert_eq!(finder.at(lat, -120.0), Some(0));
        assert_eq!(finder.at(0.0, 0.0), None);
        assert_eq!(finder.at(-lat, 0.0), None);
    }
}

/// A plain with a winding river that flows south past the longitude 0, and its raster cells.
fn winding_river(discharge: f32) -> (Plain, Vec<(usize, usize)>) {
    let mut world = Plain::new(|_, _| 50.0);
    let mut x = W / 2;
    let mut cells = Vec::new();
    // Codes of the directions: south, southeast, and southwest.
    let ways = [4, 3, 3, 4, 3, 4, 4, 5, 5, 5, 4, 5];
    for (y, way) in (H / 2 - 36..H / 2 + 36).zip(ways.into_iter().cycle()) {
        cells.push((x, y));
        *world.discharge_m3ps.get_mut(x, y) = discharge;
        *world.flow_dir.get_mut(x, y) = way;
        match way {
            3 => x += 1,
            5 => x -= 1,
            _ => {}
        }
    }
    (world, cells)
}

/// The river lines that the app draws.
fn drawn_rivers(world: &Plain) -> Vec<(f64, f64)> {
    let blank = Grid::new(W, H, 0.0_f32).unwrap();
    let maps = HydrologyMaps {
        annual_precip_mm: blank.clone(),
        annual_pet_mm: blank.clone(),
        annual_runoff_mm: blank.clone(),
        mean_soil_moisture: blank.clone(),
        discharge_m3ps: world.discharge_m3ps.clone(),
        flow_dir: world.flow_dir.clone(),
        lake_mask: world.lake_mask.clone(),
        lake_depth_m: blank,
        lake_evap: Vec::new(),
        outlet_cuts: Vec::new(),
        stats: HydrologyStats {
            freshwater_lake_count: 0,
            endorheic_lake_count: 0,
            freshwater_lake_area_km2: 0.0,
            endorheic_lake_area_km2: 0.0,
            max_discharge_m3ps: 8_000.0,
            total_runoff_m3ps: 0.0,
            ocean_outflow_m3ps: 0.0,
            lake_evap_m3ps: 0.0,
        },
    };
    let koppen = Grid::new(W, H, KoppenClass::Cfb.id()).unwrap();
    let network = maps.extract_river_polylines(&koppen, 300.0);
    let points = network.polylines.iter().flat_map(|p| &p.vertices);
    points
        .map(|&[lon, lat, _]| (f64::from(lat), f64::from(lon)))
        .collect()
}

#[test]
fn borders_along_a_river_lie_on_the_river_that_the_app_draws() {
    let (world, cells) = winding_river(8_000.0);
    let ground = world.ground();
    // The river divides two provinces, and its own cells belong to either of them.
    let owners = painted(|x, y| {
        let river_x = cells[y + 36 - H / 2].0;
        u16::from(x > river_x || (x == river_x && hash_unit(5, y as u64) < 0.5))
    });
    let borders = draw(&ground, &owners, &HashSet::new(), index);
    assert_sound(&borders);
    assert_keeps_provinces(&owners, &borders);
    let between = borders
        .iter()
        .find(|b| b.provinces.iter().all(Option::is_some))
        .expect("the provinces touch");
    let river = drawn_rivers(&world);
    // Every point that the app draws is on the border, whichever bank the cells belong to.
    let points: Vec<_> = river.into_iter().filter(|p| p.0.abs() < 9.0).collect();
    assert!(points.len() >= 50);
    assert_on_borders(&points, std::slice::from_ref(between));
}

#[test]
fn borders_along_two_rivers_meet_where_the_rivers_join() {
    let (mut world, main) = winding_river(8_000.0);
    // A tributary from the east that joins at the row `H / 2`.
    let joined = main[36];
    for x in joined.0 + 1..joined.0 + 30 {
        *world.discharge_m3ps.get_mut(x, joined.1) = 3_000.0;
        *world.flow_dir.get_mut(x, joined.1) = 6;
    }
    let ground = world.ground();
    for seed in 0..20 {
        let coin = |x: usize, y: usize| hash_unit(seed, (y * W + x) as u64) < 0.5;
        let owners = painted(|x, y| {
            let river_x = main[y + 36 - H / 2].0;
            // Provinces hang together, so the cells where the rivers join belong to one of them.
            if [main[35], joined, main[37], (joined.0 + 1, joined.1)].contains(&(x, y)) {
                u16::try_from(seed % 3).unwrap()
            } else if x < river_x || (x == river_x && coin(x, y)) {
                0
            } else {
                1 + u16::from(y > joined.1 || (y == joined.1 && coin(x, y)))
            }
        });
        let borders = draw(&ground, &owners, &HashSet::new(), index);
        assert_sound(&borders);
        let between: Vec<Border> = borders
            .into_iter()
            .filter(|b| b.provinces.iter().all(Option::is_some))
            .collect();
        // The app draws the last point of a tributary in the middle of the cell where it joins.
        let center = (row_lat(joined.1), column_lon(joined.0));
        let points: Vec<_> = drawn_rivers(&world)
            .into_iter()
            .filter(|p| p.0.abs() < 9.0 && p.1 < column_lon(W / 2 + 25))
            .filter(|p| (p.0 - center.0).hypot(p.1 - center.1) > 1.0e-4)
            .collect();
        assert_on_borders(&points, &between);
    }
}

fn row_lat(y: usize) -> f64 {
    90.0 - (y as f64 + 0.5) * 180.0 / H as f64
}

fn column_lon(x: usize) -> f64 {
    (x as f64 + 0.5) * 360.0 / W as f64 - 180.0
}

/// Checks that places (`deg`) near the equator lie on border lines.
fn assert_on_borders(points: &[(f64, f64)], borders: &[Border]) {
    for &(lat, lon) in points {
        let pieces = borders.iter().flat_map(|b| b.line.windows(2));
        let off_deg = pieces.map(|pair| {
            let [a, b] = [place(pair[0]), place(pair[1])];
            let along = ((lat - a.0) * (b.0 - a.0) + (lon - a.1) * (b.1 - a.1))
                / ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2));
            let t = along.clamp(0.0, 1.0);
            (a.0 + t * (b.0 - a.0) - lat).hypot(a.1 + t * (b.1 - a.1) - lon)
        });
        let off_deg = off_deg.fold(f64::INFINITY, f64::min);
        assert!(
            off_deg < 0.05 * 180.0 / H as f64,
            "{off_deg}° at {lat}, {lon}"
        );
    }
}

#[test]
fn a_border_that_crosses_a_river_does_not_follow_it() {
    // The cities lie north and south of each other on the same bank.
    let (world, _) = winding_river(8_000.0);
    let ground = world.ground();
    let (_, borders) = draw_cities(&ground, &[(3.0, -1.5), (-3.0, -1.5)]);
    assert_sound(&borders);
    let between = borders
        .iter()
        .find(|b| b.provinces.iter().all(Option::is_some))
        .expect("the provinces touch");
    for &point in &between.line {
        assert!(place(point).0.abs() < 2.5, "{point:?}");
    }
}

/// A raster of the given provinces near the equator, and nobody elsewhere.
fn painted(province: impl Fn(usize, usize) -> u16) -> Grid<u16> {
    Grid::from_fn(W, H, |x, y| {
        if (W / 2 - 60..W / 2 + 60).contains(&x) && (H / 2 - 30..H / 2 + 30).contains(&y) {
            province(x, y)
        } else {
            NO_PROVINCE
        }
    })
    .unwrap()
}

#[test]
fn provinces_one_cell_wide_keep_their_land() {
    let (world, river) = winding_river(8_000.0);
    let ground = world.ground();
    let on_river = |x: usize, y: usize| river.contains(&(x, y));
    let worlds = [
        painted(|x, _| u16::try_from(x % 3).unwrap()),
        painted(|x, y| u16::try_from((x + y) % 4).unwrap()),
        painted(|x, y| u16::try_from((x + y / 2) % 5).unwrap()),
        // The river alone is a province, between two others.
        painted(|x, y| {
            if on_river(x, y) {
                2
            } else {
                u16::from(x > river[y + 36 - H / 2].0)
            }
        }),
    ];
    for (i, owners) in worlds.iter().enumerate() {
        let borders = draw(&ground, owners, &HashSet::new(), index);
        assert_sound(&borders);
        let finder = ProvinceFinder::new(&borders);
        let mut kept = (0, 0);
        for y in H / 2 - 28..H / 2 + 28 {
            let row = finder.row(owners.lat_deg(y));
            for x in W / 2 - 58..W / 2 + 58 {
                kept.0 +=
                    usize::from(row.at(owners.lon_deg(x)) == Some(u32::from(*owners.get(x, y))));
                kept.1 += 1;
            }
        }
        assert!(20 * kept.0 > 19 * kept.1, "world {i}: {kept:?}");
    }
}

#[test]
fn borders_never_cross_even_between_random_cells() {
    let (world, _) = winding_river(8_000.0);
    // Lakes and islands everywhere, and rivers in random directions.
    let mut world = Plain {
        elevation_m: Grid::from_fn(W, H, |x, y| {
            if hash_unit(1, (y * W + x) as u64) < 0.2 {
                -50.0
            } else {
                50.0
            }
        })
        .unwrap(),
        ..world
    };
    for i in (0..W * H).filter(|&i| hash_unit(2, i as u64) < 0.3) {
        let (x, y) = (i % W, i / W);
        *world.discharge_m3ps.get_mut(x, y) = 5_000.0;
        *world.flow_dir.get_mut(x, y) = 2 + u8::from(hash_unit(3, i as u64) < 0.5);
    }
    let ground = world.ground();
    for patch in [1, 3] {
        let owners = painted(|x, y| {
            let at = y / patch * W + x / patch;
            let chance = hash_unit(4, at as u64);
            let province = (0..4_u16).find(|&p| chance < 0.2 * f64::from(p + 1));
            province.unwrap_or(NO_PROVINCE)
        });
        assert_sound(&draw(&ground, &owners, &HashSet::new(), index));
    }
}

#[test]
fn borders_cross_coasts_only_where_the_raster_does() {
    let world = continent();
    let ground = &world.0;
    let map = generate_with_seed(&world, 1, &RealmEdits::default());
    assert_sound(&map.borders);
    let on_water = |at: (f64, f64)| ground.water[ground.grid.cell_containing(unit_at(at))];
    let mut coasts = 0;
    for border in &map.borders {
        for pair in border.line.windows(2) {
            let (a, b) = (place(pair[0]), place(pair[1]));
            let east = wrap_lon_deg(b.1 - a.1);
            let at = |t: f64| (a.0 + t * (b.0 - a.0), a.1 + t * east);
            let samples: Vec<bool> = (1..40).map(|k| on_water(at(f64::from(k) / 40.0))).collect();
            // Between two points there is only land or only water, except along the coast itself,
            // where the line lies between the two.
            if samples.windows(2).any(|s| s[0] != s[1]) {
                let along_raster = (a.0 - b.0).abs() < 1.0e-6 || east.abs() < 1.0e-6;
                assert!(along_raster, "{a:?} to {b:?}");
            }
            coasts += usize::from(on_water(at(-0.01)) != on_water(at(1.01)));
        }
    }
    assert!(coasts > 10, "{coasts}");
}

#[test]
fn every_city_lies_inside_the_borders_of_its_province() {
    let world = continent();
    for seed in 1..4 {
        let map = generate_with_seed(&world, seed, &RealmEdits::default());
        assert_sound(&map.borders);
        let finder = ProvinceFinder::new(&map.borders);
        for city in &map.cities {
            assert_eq!(finder.at(city.lat_deg, city.lon_deg), Some(city.province));
        }
    }
}

#[test]
fn smoothing_moves_borders_by_less_than_a_cell() {
    let ground = Plain::new(|_, _| 10.0).ground();
    let (owners, borders) = draw_cities(&ground, &[(0.0, -3.0), (1.5, 3.0), (4.0, -1.0)]);
    assert_keeps_provinces(&owners, &borders);
    let arcs = trace::trace(&owners, &ground.grid.geom);
    let corners: Vec<[f64; 3]> = arcs
        .iter()
        .flat_map(|a| &a.corners)
        .map(|&c| unit_at(trace::corner_lat_lon(c, W, H)))
        .collect();
    for &point in borders.iter().flat_map(|b| &b.line) {
        let here = unit_at(place(point));
        let km = corners.iter().map(|&c| great_circle_km(here, c));
        let km = km.fold(f64::INFINITY, f64::min);
        assert!(km < CELL_KM, "{km} km at {point:?}");
    }
}

#[test]
fn draw_retries_past_four_rounds_until_no_new_river_conflicts_appear() {
    let mut rounds = 0_u32;
    let final_round = draw_avoiding_conflicts(|avoid| {
        rounds += 1;
        let conflicts = if rounds <= 5 {
            vec![rounds]
        } else {
            Vec::new()
        };
        assert_eq!(avoid.len(), (rounds - 1) as usize);
        (rounds, conflicts)
    });
    assert_eq!(final_round, 6);
    assert_eq!(rounds, 6);

    // Stops immediately if conflicts contain no new rivers.
    let mut stuck_rounds = 0_u32;
    let stopped = draw_avoiding_conflicts(|_| {
        stuck_rounds += 1;
        (stuck_rounds, vec![42])
    });
    assert_eq!(stopped, 2);
}
