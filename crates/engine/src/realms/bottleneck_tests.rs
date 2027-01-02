//! Synthetic physics tests for pure-mode routes, waterway continuity, trade sustenance,
//! Step B port & corridor bottlenecks, and edit/lock rules.

use std::collections::HashMap;

use super::settlements::cell_at;
use super::tests::{Plain, generate_with_seed};
use super::travel::Travel;
use super::*;
use crate::math::cell_u32;

/// Verifies every boat route connects two ports with no dry interior, and every road stays on land.
fn assert_pure_modes(ground: &Ground, map: &PoliticalMap) {
    let by_id: HashMap<u32, &City> = map.cities.iter().map(|c| (c.id, c)).collect();
    let sample_seg = |a: [f32; 2], b: [f32; 2], t: f64| -> (f64, f64) {
        let lat = f64::from(a[0]) + (f64::from(b[0]) - f64::from(a[0])) * t;
        let mut dlon = f64::from(b[1]) - f64::from(a[1]);
        if dlon > 180.0 {
            dlon -= 360.0;
        } else if dlon < -180.0 {
            dlon += 360.0;
        }
        let lon = (f64::from(a[1]) + dlon * t + 540.0) % 360.0 - 180.0;
        (lat, lon)
    };
    let is_long_segment = |a: [f32; 2], b: [f32; 2]| -> bool {
        let dlat = (f64::from(b[0]) - f64::from(a[0])).abs();
        let mut dlon = (f64::from(b[1]) - f64::from(a[1])).abs();
        if dlon > 180.0 {
            dlon = 360.0 - dlon;
        }
        // Adjacent 8-neighbor steps are 1 cell wide (0.35° on 1024×512); their midpoint sits on
        // the 4-cell corner and can round into an adjacent cell. Check interiors on multi-cell jumps.
        let cell_lat_deg = 180.0 / f64::from(u32::try_from(tests::H).expect("grid height"));
        let cell_lon_deg = 360.0 / f64::from(u32::try_from(tests::W).expect("grid width"));
        dlat > 1.5 * cell_lat_deg || dlon > 1.5 * cell_lon_deg
    };
    for route in &map.routes {
        assert!(route.line.len() >= 2, "degenerate route {:?}", route.cities);
        let n = route.line.len();
        match route.way {
            RouteWay::Boat => {
                for id in route.cities {
                    assert!(
                        by_id[&id].is_port,
                        "boat route endpoint {id} ({}) is not a port",
                        by_id[&id].name
                    );
                }
                assert!(
                    !route.water_spans.is_empty(),
                    "boat route {:?} missing water_spans",
                    route.cities
                );
                let is_navigable = |lat: f64, lon: f64| {
                    let cell = cell_at(&ground.grid, lat, lon);
                    ground.water[cell]
                        || ground.discharge_m3ps[cell] >= TravelConfig::default().navigable_m3ps
                };
                for seg in route
                    .line
                    .windows(2)
                    .filter(|s| is_long_segment(s[0], s[1]))
                {
                    for t in [0.25, 0.5, 0.75] {
                        let (lat, lon) = sample_seg(seg[0], seg[1], t);
                        assert!(
                            is_navigable(lat, lon),
                            "boat route {:?} segment sample ({lat:.2}, {lon:.2}) is dry land",
                            route.cities
                        );
                    }
                }
                for &[lat, lon] in &route.line[1..n - 1] {
                    assert!(
                        is_navigable(f64::from(lat), f64::from(lon)),
                        "boat route {:?} interior vertex ({lat:.2}, {lon:.2}) is dry land",
                        route.cities
                    );
                }
            }
            RouteWay::Road => {
                assert!(
                    route.water_spans.is_empty(),
                    "road route {:?} has water_spans",
                    route.cities
                );
                for seg in route
                    .line
                    .windows(2)
                    .filter(|s| is_long_segment(s[0], s[1]))
                {
                    for t in [0.25, 0.5, 0.75] {
                        let (lat, lon) = sample_seg(seg[0], seg[1], t);
                        let cell = cell_at(&ground.grid, lat, lon);
                        assert!(
                            !ground.water[cell],
                            "road route {:?} segment sample ({lat:.2}, {lon:.2}) enters open water",
                            route.cities
                        );
                    }
                }
                for &[lat, lon] in &route.line[1..n - 1] {
                    let cell = cell_at(&ground.grid, f64::from(lat), f64::from(lon));
                    assert!(
                        !ground.water[cell],
                        "road route {:?} interior vertex ({lat:.2}, {lon:.2}) enters open water",
                        route.cities
                    );
                }
            }
        }
    }
}

#[test]
fn pure_modes_hold_on_continent_and_archipelago() {
    let world = tests::continent();
    let map = generate_with_seed(&world, 1, &RealmEdits::default());
    assert_pure_modes(&world.0, &map);

    let islands = Plain::new(|lat, lon| {
        if (lon.abs() - 3.5).hypot(lat) < 2.2 {
            50.0
        } else {
            -1_000.0
        }
    })
    .ground();
    let density = tests::populated(&islands, 50.0);
    let world = (islands, density);
    let island_map = generate_with_seed(&world, 1, &RealmEdits::default());
    assert!(!island_map.routes.is_empty(), "expected island routes");
    assert_pure_modes(&world.0, &island_map);
}

/// `people_per_km2` on the land where `is_fertile(lat, lon)`, and nobody elsewhere.
fn density_where(
    ground: &Ground,
    people_per_km2: f32,
    is_fertile: impl Fn(f64, f64) -> bool,
) -> Vec<f32> {
    (0..ground.grid.len())
        .map(|c| {
            let (lat, lon) = ground.grid.lat_lon_deg(c);
            if !ground.water[c] && is_fertile(lat, lon) {
                people_per_km2
            } else {
                0.0
            }
        })
        .collect()
}

/// Mainland at longitudes -10..0, sea at 0..2.2, and a rich island at 2.2..6. The coastal strip at
/// -2.2..0 is barren, so Step A places a city inland and one on the island port, leaving the
/// mainland coast empty until Step B discovers the bottleneck.
fn strait_world() -> (Ground, Vec<f32>) {
    let ground = Plain::new(|lat, lon| {
        let mainland = (-10.0..0.0).contains(&lon) && lat.abs() < 6.0;
        let island = (2.2..6.0).contains(&lon) && lat.abs() < 3.5;
        if mainland || island { 50.0 } else { -200.0 }
    })
    .ground();
    let density = density_where(&ground, 80.0, |lat, lon| {
        ((-7.5..-2.2).contains(&lon) && lat.abs() < 4.5)
            || ((2.2..5.5).contains(&lon) && lat.abs() < 3.0)
    });
    (ground, density)
}

#[test]
fn inland_city_behind_empty_coast_spawns_trade_port() {
    let map = generate_with_seed(&strait_world(), 1, &RealmEdits::default());
    let barren_ports: Vec<&City> = map
        .cities
        .iter()
        .filter(|c| c.is_port && c.lon_deg > -1.0 && c.lon_deg < 0.1 && c.trade_population > 0.0)
        .collect();
    assert!(
        !barren_ports.is_empty(),
        "expected Step B port on barren mainland coast; cities = {:?}",
        map.cities
            .iter()
            .map(|c| (c.lat_deg, c.lon_deg, c.is_port, c.trade_population, c.site))
            .collect::<Vec<_>>()
    );
    let port = barren_ports[0];
    assert!(
        map.routes
            .iter()
            .any(|r| r.way == RouteWay::Boat && r.cities.contains(&port.id))
    );
    assert!(
        map.routes
            .iter()
            .any(|r| r.way == RouteWay::Road && r.cities.contains(&port.id))
    );
}

#[test]
fn narrow_isthmus_with_heavy_trade_gets_ports_on_both_seas() {
    // Two wide continents/islands on the west (lon -12..-2) and east (lon 2..12) separated by a
    // narrow north-south barren landmass across a thin isthmus (~80 km wide around lon -0.4..0.4,
    // wait: a land bridge from north to south with water on west AND east around lat 0).
    let ground = Plain::new(|lat, lon| {
        let west_sea = (-3.0..-0.4).contains(&lon) && lat.abs() < 10.0;
        let east_sea = (0.4..3.0).contains(&lon) && lat.abs() < 10.0;
        if west_sea || east_sea {
            -200.0
        } else if lon.abs() <= 12.0 && lat.abs() <= 12.0 {
            50.0
        } else {
            -200.0
        }
    })
    .ground();
    let density = density_where(&ground, 120.0, |lat, lon| {
        ((-7.0..-3.0).contains(&lon) || (3.0..7.0).contains(&lon)) && lat.abs() < 3.0
    });
    let map = generate_with_seed(&(ground, density), 1, &RealmEdits::default());
    let west_ports = map
        .cities
        .iter()
        .filter(|c| c.is_port && c.lon_deg < -0.1 && c.lon_deg > -0.8)
        .count();
    let east_ports = map
        .cities
        .iter()
        .filter(|c| c.is_port && c.lon_deg > 0.1 && c.lon_deg < 0.8)
        .count();
    assert!(
        west_ports >= 1 && east_ports >= 1,
        "expected ports on both shores of isthmus; got west={west_ports}, east={east_ports}, cities={:?}",
        map.cities
            .iter()
            .map(|c| (c.lat_deg, c.lon_deg, c.is_port, c.population))
            .collect::<Vec<_>>()
    );
}

#[test]
fn desert_corridor_spawns_trade_hub_between_rich_cities_only() {
    let run_corridor = |people_per_km2: f32| {
        // Two cities separated by ~7 deg (~780 km ≈ 26 days < TRADE_DAYS, > 1.5 * spacing_days)
        // of barren flat desert.
        let ground = Plain::new(|lat, lon| {
            if lat.abs() < 8.0 && lon.abs() < 12.0 {
                50.0
            } else {
                -200.0
            }
        })
        .ground();
        let density = density_where(&ground, people_per_km2, |lat, lon| {
            (lon.abs() - 3.5).abs() < 0.8 && lat.abs() < 1.2
        });
        let edits = RealmEdits {
            cities: vec![
                FixedCity {
                    id: 1,
                    lat_deg: 0.0,
                    lon_deg: -3.5,
                    name: Some("Westgate".to_owned()),
                },
                FixedCity {
                    id: 2,
                    lat_deg: 0.0,
                    lon_deg: 3.5,
                    name: Some("Eastgate".to_owned()),
                },
            ],
            ..RealmEdits::default()
        };
        generate_with_seed(&(ground, density), 1, &edits)
    };

    let rich_map = run_corridor(260.0);
    let mid_hubs: Vec<&City> = rich_map
        .cities
        .iter()
        .filter(|c| c.id != 1 && c.id != 2 && c.lon_deg.abs() < 2.5)
        .collect();
    assert!(
        !mid_hubs.is_empty(),
        "expected barren corridor hub between rich cities; cities={:?}",
        rich_map
            .cities
            .iter()
            .map(|c| (c.id, c.lat_deg, c.lon_deg, c.population, c.trade_population))
            .collect::<Vec<_>>()
    );
    assert!(mid_hubs[0].trade_population > 0.0);

    let weak_map = run_corridor(40.0);
    let weak_hubs = weak_map
        .cities
        .iter()
        .filter(|c| c.id != 1 && c.id != 2)
        .count();
    assert_eq!(weak_hubs, 0, "weak corridor should spawn no hub");
}

#[test]
fn boat_route_crosses_river_to_sea_to_river_with_all_spans() {
    // Two north-south continents separated by a narrow sea (lat -1..1).
    // Two great navigable rivers flow into the sea from the north (lon -1.5) and south (lon 1.5).
    let mut plain = Plain::new(|lat, lon| {
        if lat.abs() < 1.0 && lon.abs() < 8.0 {
            -200.0
        } else if lat.abs() < 10.0 && lon.abs() < 8.0 {
            50.0
        } else {
            -200.0
        }
    });
    // Northern river flows south to the sea at lon -1.5.
    let (xn, yn0) = plain.elevation_m.nearest_cell(5.0, -1.5);
    let (_, yn1) = plain.elevation_m.nearest_cell(0.5, -1.5);
    for y in yn0..=yn1 {
        *plain.discharge_m3ps.get_mut(xn, y) = 4_000.0;
        *plain.flow_dir.get_mut(xn, y) = 4; // South
    }
    // Southern river flows north to the sea at lon 1.5.
    let (xs, ys0) = plain.elevation_m.nearest_cell(-5.0, 1.5);
    let (_, ys1) = plain.elevation_m.nearest_cell(-0.5, 1.5);
    for y in ys1..=ys0 {
        *plain.discharge_m3ps.get_mut(xs, y) = 4_000.0;
        *plain.flow_dir.get_mut(xs, y) = 0; // North
    }
    let ground = plain.ground();
    let mut travel = Travel::new(&ground, tests::even());
    let a = cell_at(&ground.grid, 3.0, -1.5);
    let b = cell_at(&ground.grid, -3.0, 1.5);
    travel.harbour[a] = true;
    travel.harbour[b] = true;
    assert!(bottlenecks::is_port_cell(&travel, a));
    assert!(bottlenecks::is_port_cell(&travel, b));
    let candidates = routes::find_candidates(&travel, &[a, b], &[true, true]);
    let links = routes::connect(&travel, &[a, b], candidates, &[120_000.0, 120_000.0]);
    assert_eq!(links.len(), 1);
    let link = &links[0];
    assert_eq!(link.way, RouteWay::Boat);
    let assembled = stretches::assemble_routes(
        &ground,
        &links,
        &[a, b],
        |i| ground.grid.lat_lon_deg(if i == 0 { a } else { b }),
        |i| cell_u32(i + 1),
    );
    let kinds: Vec<WaterSpanKind> = assembled[0].water_spans.iter().map(|s| s.kind).collect();
    assert_eq!(
        kinds,
        vec![
            WaterSpanKind::River,
            WaterSpanKind::OpenWater,
            WaterSpanKind::River
        ],
        "expected river -> open_water -> river spans, got {kinds:?}"
    );
}

#[test]
fn recompute_keeps_removed_trade_port_absent() {
    let world = strait_world();
    let generated = generate_with_seed(&world, 1, &RealmEdits::default());
    let keep_edits = RealmEdits {
        cities: generated
            .cities
            .iter()
            .filter(|c| !(c.is_port && c.lon_deg > -1.0 && c.lon_deg < 0.1))
            .map(|c| FixedCity {
                id: c.id,
                lat_deg: c.lat_deg,
                lon_deg: c.lon_deg,
                name: Some(c.name.clone()),
            })
            .collect(),
        ..RealmEdits::default()
    };
    let count_before = keep_edits.cities.len();
    assert!(
        count_before < generated.cities.len(),
        "expected filter to remove at least one barren-coast trade port"
    );
    let run = RunMode {
        existing: Some(&HashSet::new()),
        closed: None,
        id_floor: RealmIdCounters::default(),
    };
    let recomputed = generate(
        &world.0,
        &world.1,
        &RealmSettings::default(),
        &keep_edits,
        &run,
        &mut |_| Ok(()),
    )
    .unwrap()
    .0;
    assert_eq!(recomputed.cities.len(), count_before);
}
