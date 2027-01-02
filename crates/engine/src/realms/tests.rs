//! Travel, provinces, and realms on small plain worlds.

use std::collections::{BTreeMap, BTreeSet};

use super::grid::{StepKind, great_circle_km};
use super::provinces::Division;
use super::settlements::cell_at;
use super::travel::{Direction, NOBODY, Search, Travel};
use super::*;
use crate::hydrology::FLOW_DIR_SINK;

pub(super) const W: usize = 1024;
pub(super) const H: usize = 512;

/// A world without climate, given as rasters.
pub(super) struct Plain {
    pub(super) elevation_m: Grid<f32>,
    pub(super) discharge_m3ps: Grid<f32>,
    pub(super) flow_dir: Grid<u8>,
    pub(super) lake_mask: Grid<u8>,
    pub(super) drag: Grid<f32>,
    pub(super) ice_share: Grid<f32>,
}

impl Plain {
    /// World with the given height (`m`) at each latitude and longitude (`deg`).
    pub(super) fn new(elevation_m: impl Fn(f64, f64) -> f32 + Sync) -> Self {
        let blank = Grid::new(W, H, 0.0_f32).unwrap();
        Self {
            elevation_m: Grid::from_par_fn(W, H, |x, y| {
                elevation_m(blank.lat_deg(y), blank.lon_deg(x))
            })
            .unwrap(),
            discharge_m3ps: blank,
            flow_dir: Grid::new(W, H, FLOW_DIR_SINK).unwrap(),
            lake_mask: Grid::new(W, H, 0).unwrap(),
            drag: Grid::new(W, H, 1.0).unwrap(),
            ice_share: Grid::new(4, 2, 0.0).unwrap(),
        }
    }

    /// Adds a river that flows south along the meridian at `lon_deg`.
    pub(super) fn with_river(
        mut self,
        lon_deg: f64,
        (north, south): (f64, f64),
        discharge: f32,
    ) -> Self {
        let (x, first) = self.elevation_m.nearest_cell(north, lon_deg);
        let last = self.elevation_m.nearest_cell(south, lon_deg).1;
        for y in first..=last {
            *self.discharge_m3ps.get_mut(x, y) = discharge;
            *self.flow_dir.get_mut(x, y) = 4;
        }
        self
    }

    pub(super) fn ground(&self) -> Ground {
        Ground::new(&GroundRasters {
            elevation_m: &self.elevation_m,
            discharge_m3ps: &self.discharge_m3ps,
            flow_dir: &self.flow_dir,
            lake_mask: &self.lake_mask,
            drag: &self.drag,
            ice_share: &self.ice_share,
        })
        .unwrap()
    }
}

/// Travel without random differences.
pub(super) fn even() -> TravelConfig {
    TravelConfig {
        unevenness: 0.0,
        ..TravelConfig::default()
    }
}

/// Provinces of cities at the given places.
pub(super) fn divide(ground: &Ground, cfg: TravelConfig, cities: &[(f64, f64)]) -> Vec<u32> {
    let travel = Travel::new(ground, cfg);
    let cells: Vec<usize> = cities
        .iter()
        .map(|&(lat, lon)| cell_at(&ground.grid, lat, lon))
        .collect();
    Division::new(&travel, &cells).owners(&travel, &cells)
}

fn owner_at(ground: &Ground, owners: &[u32], lat: f64, lon: f64) -> u32 {
    owners[cell_at(&ground.grid, lat, lon)]
}

#[test]
fn cities_near_the_poles_stand_on_dry_ground() {
    // Every other column is sea. Cells near the poles merge several columns.
    let mut raster = Plain::new(|_, _| 50.0);
    let sea = (0..H).flat_map(|y| (0..W).step_by(2).map(move |x| (x, y)));
    sea.for_each(|(x, y)| *raster.elevation_m.get_mut(x, y) = -5.0);
    let ground = raster.ground();
    let mut merged = 0;
    for cell in (0..ground.grid.len()).filter(|&c| !ground.water[c]) {
        let (lat, lon) = ground.city_lat_lon_deg(cell);
        let (x, y) = raster.elevation_m.nearest_cell(lat, lon);
        assert!(*raster.elevation_m.get(x, y) > 0.0, "{lat} {lon}");
        assert_eq!(cell_at(&ground.grid, lat, lon), cell);
        merged += usize::from(ground.grid.geom.raster_span(cell).len() > 1);
    }
    assert!(merged > 100);
}

#[test]
fn a_lone_city_on_a_plain_rules_a_round_province() {
    let ground = Plain::new(|_, _| 10.0).ground();
    for (lat, lon) in [
        (0.0, 0.0),
        (20.0, 179.9),
        (45.0, 30.0),
        (69.0, -60.0),
        (89.9, 10.0),
        (-86.0, 180.0),
    ] {
        let owners = divide(&ground, even(), &[(lat, lon)]);
        let grid = &ground.grid;
        let center = grid.unit(cell_at(grid, lat, lon));
        let (mut nearest, mut farthest) = (f64::INFINITY, 0.0_f64);
        for (cell, &owner) in owners.iter().enumerate() {
            let km = great_circle_km(center, grid.unit(cell));
            if owner == NOBODY {
                nearest = nearest.min(km);
            } else {
                farthest = farthest.max(km);
            }
        }
        // Twenty days at 30 km per day, and up to a cell of rounding.
        assert!(nearest > 570.0, "{nearest} km at {lat}, {lon}");
        assert!(farthest < 610.0, "{farthest} km at {lat}, {lon}");
    }
}

#[test]
fn a_port_rules_the_middle_of_a_small_island_but_not_of_a_large_one() {
    // Slow land that the port reaches only along its coast within twenty days.
    for (radius_deg, middle) in [(2.0, 0), (5.0, NOBODY)] {
        let center_lon = 2.0 + radius_deg;
        let mut world = Plain::new(|lat, lon| {
            let on_island = lat.hypot(lon - center_lon) < radius_deg;
            if on_island || (lat.abs() < 1.0 && (-1.0..0.0).contains(&lon)) {
                50.0
            } else {
                -100.0
            }
        });
        world.drag = Grid::new(W, H, 4.0).unwrap();
        let ground = world.ground();
        let owners = divide(&ground, even(), &[(0.0, -0.2)]);
        assert_eq!(owner_at(&ground, &owners, 0.0, 2.4), 0, "coast");
        assert_eq!(
            owner_at(&ground, &owners, 0.0, center_lon),
            middle,
            "middle of an island of {radius_deg}°"
        );
    }
}

#[test]
fn coastal_waters_belong_to_the_city_that_rules_the_shore() {
    let ground = Plain::new(|_, lon| {
        if (-20.0..0.0).contains(&lon) {
            50.0
        } else {
            -100.0
        }
    })
    .ground();
    // Ships of the northern port reach the southern waters before anyone from the city inland.
    let owners = divide(&ground, even(), &[(3.0, -0.2), (0.0, -1.3)]);
    assert_eq!(owner_at(&ground, &owners, 0.0, -0.2), 1, "southern shore");
    assert_eq!(owner_at(&ground, &owners, 0.0, 0.3), 1, "southern waters");
    assert_eq!(owner_at(&ground, &owners, 3.0, 0.3), 0, "northern waters");
}

#[test]
fn cities_share_the_middle_of_a_lake_but_not_of_an_inland_sea() {
    let far_lon = 90.0;
    for (radius_deg, shared) in [(1.8, true), (4.0, false)] {
        let ground = Plain::new(|lat, lon| {
            let in_lake = |center_lon: f64| lat.hypot(lon - center_lon) < radius_deg;
            if in_lake(0.0) || in_lake(far_lon) {
                -100.0
            } else {
                50.0
            }
        })
        .ground();
        let shore = radius_deg + 0.4;
        let owners = divide(&ground, even(), &[(0.0, -shore), (0.0, shore)]);
        for (lon, city) in [(-0.6, 0), (0.6, 1)] {
            let expected = if shared { city } else { NOBODY };
            assert_eq!(
                owner_at(&ground, &owners, 0.0, lon),
                expected,
                "{lon}° from the middle of a lake of {radius_deg}°"
            );
        }
        assert_eq!(
            owner_at(&ground, &owners, 0.0, far_lon),
            NOBODY,
            "lake in the wilderness"
        );
    }
}

#[test]
fn ports_across_the_sea_keep_islands_but_no_shore_of_another_city() {
    // A port on an island, a smaller island behind it, and a slow inland city on the mainland.
    let world = |mainland_lat: f64| {
        Plain::new(move |lat, lon| {
            let mainland = lat.abs() < mainland_lat && (-5.0..0.0).contains(&lon);
            let islands =
                lat.abs() < 0.8 && ((2.0..3.0).contains(&lon) || (4.0..4.8).contains(&lon));
            if mainland || islands { 50.0 } else { -100.0 }
        })
        .ground()
    };
    let cities = [(0.0, 2.2), (0.0, -3.0)];
    let ground = world(3.0);
    let owners = divide(&ground, even(), &cities);
    assert_eq!(
        owner_at(&ground, &owners, 0.0, -0.2),
        1,
        "shore of the city"
    );
    assert_eq!(
        owner_at(&ground, &owners, 0.0, 4.4),
        0,
        "island without a city"
    );
    // On a long coast, most of what the port reaches borders on land that nobody rules.
    let ground = world(20.0);
    let owners = divide(&ground, even(), &cities);
    assert_eq!(
        owner_at(&ground, &owners, 0.0, -0.2),
        0,
        "shore of the wilderness"
    );
}

#[test]
fn a_ridge_between_two_cities_carries_their_border() {
    // The ridge is closer to the western city than the middle between the two.
    for (ridge_lon, slope) in [(-1.5, 0.0), (-1.0, 0.5)] {
        let ridge = move |lat: f64| ridge_lon + slope * lat;
        let ground = Plain::new(|lat, lon| {
            if (lon - ridge(lat)).abs() < 0.4 {
                3_000.0
            } else {
                50.0
            }
        })
        .ground();
        let owners = divide(&ground, even(), &[(0.0, -3.5), (0.0, 2.0)]);
        for lat in [-2.0, -1.0, 0.0, 1.0, 2.0] {
            assert_eq!(
                owner_at(&ground, &owners, lat, ridge(lat) - 0.9),
                0,
                "west at {lat}"
            );
            assert_eq!(
                owner_at(&ground, &owners, lat, ridge(lat) + 0.9),
                1,
                "east at {lat}"
            );
        }
    }
}

#[test]
fn a_great_river_divides_the_plain_beside_it() {
    let world = Plain::new(|_, _| 50.0).with_river(-0.5, (12.0, -12.0), 8_000.0);
    let ground = world.ground();
    let owners = divide(&ground, even(), &[(0.0, -3.0), (0.0, 2.6)]);
    for lat in [-1.5, 0.0, 1.5] {
        assert_eq!(owner_at(&ground, &owners, lat, -0.9), 0, "west at {lat}");
        assert_eq!(owner_at(&ground, &owners, lat, -0.1), 1, "east at {lat}");
    }
}

#[test]
fn boats_carry_a_province_along_its_river() {
    let world = Plain::new(|_, _| 50.0).with_river(0.0, (12.0, -12.0), 8_000.0);
    let ground = world.ground();
    let owners = divide(&ground, even(), &[(0.0, 0.0)]);
    assert_eq!(owner_at(&ground, &owners, 7.0, 0.0), 0);
    assert_eq!(owner_at(&ground, &owners, 0.0, 7.0), NOBODY);
}

#[test]
fn nobody_slips_through_the_corners_of_walls_and_rivers() {
    let travel_days = |ground: &Ground, a: (f64, f64), b: (f64, f64)| {
        let travel = Travel::new(ground, even());
        let mut search = Search::new(&travel);
        let [a, b] = [a, b].map(|(lat, lon)| cell_at(&ground.grid, lat, lon));
        search.run(&travel, [a], Direction::RoundTrip, 100.0, |_| true);
        search.days(b)
    };
    let open = travel_days(&Plain::new(|_, _| 50.0).ground(), (0.2, -2.0), (0.2, 2.0));

    // A diagonal river, one cell wide, that flows southeast around half the globe.
    let mut world = Plain::new(|_, _| 50.0);
    for i in 0..300 {
        let (x, y) = (W / 2 - 150 + i, H / 2 - 150 + i);
        *world.discharge_m3ps.get_mut(x, y) = 8_000.0;
        *world.flow_dir.get_mut(x, y) = 3;
    }
    let river = travel_days(&world.ground(), (0.2, -2.0), (0.2, 2.0));
    assert!(river > open + 0.95 && river < open + 1.2, "{open} {river}");

    // A diagonal strait, one cell wide.
    let mut world = Plain::new(|_, _| 50.0);
    for i in 0..300 {
        *world.elevation_m.get_mut(W / 2 - 150 + i, H / 2 - 150 + i) = -200.0;
    }
    let strait = travel_days(&world.ground(), (0.2, -2.0), (0.2, 2.0));
    assert!(strait > open + 0.8, "{open} {strait}");
}

#[test]
fn river_valleys_ease_travel_along_their_banks_without_weakening_crossings() {
    let travel_days = |ground: &Ground, a: (f64, f64), b: (f64, f64)| {
        let travel = Travel::new(ground, even());
        let mut search = Search::new(&travel);
        let [a, b] = [a, b].map(|(lat, lon)| cell_at(&ground.grid, lat, lon));
        search.run(&travel, [a], Direction::RoundTrip, 100.0, |_| true);
        search.days(b)
    };
    // Unnavigable river (`250 m³/s` < `300 m³/s` boat threshold) through dry land (`drag = 3.0`).
    let mut desert = Plain::new(|_, _| 50.0);
    desert.drag = Grid::new(W, H, 3.0).unwrap();
    let with_valley = Plain {
        drag: Grid::new(W, H, 3.0).unwrap(),
        ..Plain::new(|_, _| 50.0)
    }
    .with_river(0.0, (10.0, -10.0), 250.0);

    let open_along = travel_days(&desert.ground(), (4.0, 0.0), (-4.0, 0.0));
    let valley_along = travel_days(&with_valley.ground(), (4.0, 0.0), (-4.0, 0.0));
    assert!(
        valley_along < 0.65 * open_along,
        "valley corridor ({valley_along:.2} d) should be much faster than desert ({open_along:.2} d)"
    );

    // Crossing a great river perpendicularly still pays the full crossing delay.
    let open_across = travel_days(&Plain::new(|_, _| 50.0).ground(), (0.0, -2.0), (0.0, 2.0));
    let great_river = Plain::new(|_, _| 50.0).with_river(0.0, (10.0, -10.0), 8_000.0);
    let river_across = travel_days(&great_river.ground(), (0.0, -2.0), (0.0, 2.0));
    assert!(
        river_across > open_across + 0.95,
        "crossing ({river_across:.2} d) must keep full delay over open plain ({open_across:.2} d)"
    );
}

/// A continent of `50 people/km²` with hills, about 60° wide, without rivers.
pub(super) fn continent() -> &'static (Ground, Vec<f32>) {
    static CONTINENT: std::sync::OnceLock<(Ground, Vec<f32>)> = std::sync::OnceLock::new();
    CONTINENT.get_or_init(|| {
        let ground = Plain::new(|lat, lon| {
            let coast = 1.0 - (lat / 22.0).powi(2) - (lon / 30.0).powi(2) + 0.2 * (lat + lon).sin();
            if coast < 0.0 {
                -100.0
            } else {
                to_f32(200.0 + 150.0 * (0.4 * lat).sin() * (0.5 * lon).cos())
            }
        })
        .ground();
        let density = populated(&ground, 50.0);
        (ground, density)
    })
}

pub(super) fn populated(ground: &Ground, people_per_km2: f32) -> Vec<f32> {
    let density = |&water: &bool| if water { 0.0 } else { people_per_km2 };
    ground.water.iter().map(density).collect()
}

pub(super) fn generate_with_seed(
    (ground, density): &(Ground, Vec<f32>),
    seed: u64,
    edits: &RealmEdits,
) -> PoliticalMap {
    let settings = RealmSettings {
        seed,
        ..RealmSettings::default()
    };
    let run = RunMode {
        existing: None,
        closed: None,
        id_floor: RealmIdCounters::default(),
    };
    generate(ground, density, &settings, edits, &run, &mut |_| Ok(()))
        .unwrap()
        .0
}

#[test]
fn a_great_river_through_a_desert_has_people_along_it_and_none_beyond() {
    let world = Plain::new(|lat, lon| {
        if lat.abs() < 20.0 && lon.abs() < 20.0 {
            50.0
        } else {
            -500.0
        }
    })
    .with_river(0.0, (12.0, -20.0), 3_000.0);
    let ground = world.ground();
    let raster = |value: f32| Grid::new(W, H, value).unwrap();
    let climate = LandClimate {
        rainfed_per_km2: raster(0.0),
        floodplain_per_km2: raster(200.0),
        thirst_mm: raster(2_000.0),
        drag: raster(3.0),
        fishing_warmth: raster(0.0),
    };
    let density = habitability::people_per_km2(&ground, &climate);
    for lat in [-15.0, -5.0, 5.0, 10.0] {
        assert!(
            density[cell_at(&ground.grid, lat, 0.0)] > 20.0,
            "river at {lat}"
        );
        for lon in [-10.0, -2.0, 2.0, 10.0] {
            let people = density[cell_at(&ground.grid, lat, lon)];
            assert!(people <= 0.0, "{people} at {lat}, {lon}");
        }
    }
    let map = generate_with_seed(&(ground, density), 1, &RealmEdits::default());
    assert!(map.cities.len() >= 5, "{} cities", map.cities.len());
    for city in &map.cities {
        assert!(
            city.lon_deg.abs() < 1.0,
            "city at {}, {}",
            city.lat_deg,
            city.lon_deg
        );
    }
}

#[test]
fn two_islands_within_reach_are_connected_by_sea() {
    let ground = Plain::new(|lat, lon| {
        if (lon.abs() - 3.5).hypot(lat) < 2.0 {
            50.0
        } else {
            -1_000.0
        }
    })
    .ground();
    let density = populated(&ground, 50.0);
    let map = generate_with_seed(&(ground, density), 1, &RealmEdits::default());
    let is_east = |id: u32| map.cities.iter().any(|c| c.id == id && c.lon_deg > 0.0);
    let between: Vec<&Route> = map
        .routes
        .iter()
        .filter(|r| is_east(r.cities[0]) != is_east(r.cities[1]))
        .collect();
    assert!(!between.is_empty(), "{:?}", map.cities);
    assert!(between.iter().all(|r| r.way == RouteWay::Boat));
}

#[test]
fn equal_input_gives_equal_output_and_seeds_differ() {
    let world = continent();
    let edits = RealmEdits::default();
    let map = generate_with_seed(world, 1, &edits);
    assert_eq!(map, generate_with_seed(world, 1, &edits));
    assert_ne!(map.cities, generate_with_seed(world, 2, &edits).cities);
}

#[test]
fn what_the_user_fixed_survives_every_seed() {
    let city = |id, lat_deg, lon_deg, name: &str| FixedCity {
        id,
        lat_deg,
        lon_deg,
        name: Some(name.to_owned()),
    };
    let province = |id, capital, name: &str| FixedProvince {
        id,
        capital,
        name: Some(name.to_owned()),
    };
    // Two of the cities are much closer than usual, and one province lies far from its realm.
    let edits = RealmEdits {
        cities: vec![
            city(12, 2.1, 3.3, "Alder"),
            city(3, 2.1, 4.4, "Birch"),
            city(40, -9.0, -17.0, "Cedar"),
            city(55, 11.0, -15.0, "Dusk"),
        ],
        provinces: vec![
            province(101, 12, "Aldervale"),
            province(102, 3, "Birchmarch"),
            province(103, 40, "Cedarreach"),
        ],
        realms: vec![
            FixedRealm {
                id: 7,
                capital: 12,
                name: Some("Aldermark".to_owned()),
                overlord: OverlordChoice::Independent,
                ..FixedRealm::default()
            },
            FixedRealm {
                id: 9,
                capital: 55,
                name: Some("Duskland".to_owned()),
                overlord: OverlordChoice::VassalOf(7),
                ..FixedRealm::default()
            },
        ],
        province_realms: BTreeMap::from([(102, None), (103, Some(7))]),
        ..RealmEdits::default()
    };
    let world = continent();
    for seed in 1..=4 {
        let map = generate_with_seed(world, seed, &edits);
        for fixed in &edits.cities {
            let city = map.cities.iter().find(|c| c.id == fixed.id).unwrap();
            assert_eq!((city.lat_deg, city.lon_deg), (fixed.lat_deg, fixed.lon_deg));
            assert_eq!(Some(&city.name), fixed.name.as_ref());
            assert!(city.is_fixed);
        }
        for fixed in &edits.provinces {
            let prov = map.provinces.iter().find(|p| p.id == fixed.id).unwrap();
            assert_eq!(prov.capital, fixed.capital);
            assert_eq!(Some(&prov.name), fixed.name.as_ref());
        }
        let realm = map.realms.iter().find(|r| r.id == 7).unwrap();
        assert_eq!(
            (realm.capital, realm.name.as_str(), realm.overlord),
            (12, "Aldermark", None)
        );
        let vassal = map.realms.iter().find(|r| r.id == 9).unwrap();
        assert_eq!(
            (vassal.capital, vassal.name.as_str(), vassal.overlord),
            (55, "Duskland", Some(7))
        );
        let realm_of = |prov_id: u32| {
            map.provinces
                .iter()
                .find(|p| p.id == prov_id)
                .unwrap()
                .realm
        };
        assert_eq!(
            [realm_of(101), realm_of(102), realm_of(103)],
            [Some(7), None, Some(7)]
        );

        let mut ids: Vec<u32> = map.cities.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), map.cities.len(), "two cities share an id");

        let mut pids: Vec<u32> = map.provinces.iter().map(|p| p.id).collect();
        pids.sort_unstable();
        pids.dedup();
        assert_eq!(pids.len(), map.provinces.len(), "two provinces share an id");
    }
}

#[test]
fn every_city_and_land_has_a_name_of_its_own() {
    let world = continent();
    let named = FixedCity {
        id: 1,
        lat_deg: 2.0,
        lon_deg: 3.0,
        name: Some("Alder".to_owned()),
    };
    // A city that the user moved but did not name.
    let unnamed = FixedCity {
        id: 2,
        lat_deg: -6.0,
        lon_deg: -8.0,
        name: None,
    };
    let edits = RealmEdits {
        cities: vec![named, unnamed],
        ..RealmEdits::default()
    };
    let map = generate_with_seed(world, 1, &edits);
    let cities = map.cities.iter().map(|c| &c.name);
    let provinces = map.provinces.iter().map(|p| &p.name);
    let names: Vec<&String> = cities
        .chain(provinces)
        .chain(map.realms.iter().map(|r| &r.name))
        .collect();
    let unique: HashSet<&String> = names.iter().copied().collect();
    assert_eq!(unique.len(), names.len(), "a name appears twice");
    assert!(names.iter().all(|name| !name.is_empty()));
}

/// Pairs of realm indices whose land touches.
fn neighbors_on_land(ground: &Ground, map: &PoliticalMap) -> BTreeSet<(usize, usize)> {
    let realm_at = |cell: usize| {
        let (lat, lon) = ground.grid.lat_lon_deg(cell);
        let (x, y) = map.province_of.nearest_cell(lat, lon);
        let province = usize::from(*map.province_of.get(x, y));
        let id = map.provinces.get(province)?.realm?;
        map.realms.iter().position(|r| r.id == id)
    };
    let mut pairs = BTreeSet::new();
    for cell in (0..ground.grid.len()).filter(|&c| !ground.water[c]) {
        ground.grid.for_each_step(cell, |step| {
            let to = step.to as usize;
            if step.kind == StepKind::Side
                && !ground.water[to]
                && let (Some(a), Some(b)) = (realm_at(cell), realm_at(to))
                && a < b
            {
                pairs.insert((a, b));
            }
        });
    }
    pairs
}

#[test]
fn neighbouring_domains_differ_in_color_and_vassals_follow_their_overlord() {
    let world = continent();
    for seed in 1..=4 {
        let map = generate_with_seed(world, seed, &RealmEdits::default());
        let overlord = |r: usize| {
            let id = map.realms[r].overlord;
            id.map_or(r, |id| map.realms.iter().position(|o| o.id == id).unwrap())
        };
        for r in 0..map.realms.len() {
            assert_eq!(map.realms[r].color, map.realms[overlord(r)].color);
        }
        for (a, b) in neighbors_on_land(&world.0, &map) {
            if overlord(a) != overlord(b) {
                assert_ne!(
                    map.realms[a].color, map.realms[b].color,
                    "seed {seed}: {} and {}",
                    map.realms[a].name, map.realms[b].name
                );
            }
        }
    }
}

#[test]
fn provinces_hold_the_people_and_land_inside_their_borders() {
    let world = continent();
    let map = generate_with_seed(world, 1, &RealmEdits::default());
    let grid = &world.0.grid;
    let (mut people, mut area_km2) = (
        vec![0.0; map.provinces.len()],
        vec![0.0; map.provinces.len()],
    );
    // Rows near the equator have no merged cells, so raster cells and travel cells are the same.
    for (i, &province) in map.province_of.as_slice().iter().enumerate() {
        let cell = grid.geom.cell_at(i).0;
        if province != NO_PROVINCE && !world.0.water[cell] {
            let cell_km2 = grid.area_km2(cell);
            area_km2[usize::from(province)] += cell_km2;
            people[usize::from(province)] += cell_km2 * f64::from(map.people_per_km2.as_slice()[i]);
        }
    }
    assert!(
        !map.provinces.is_empty() && map.provinces.len() < map.cities.len(),
        "prosperous continent should merge some neighbouring cities into multi-city provinces ({} provinces, {} cities)",
        map.provinces.len(),
        map.cities.len()
    );
    for (i, province) in map.provinces.iter().enumerate() {
        assert!(map.cities.iter().any(|c| c.id == province.capital));
        assert!((province.area_km2 - area_km2[i]).abs() < 1.0);
        let urban: f64 = map
            .cities
            .iter()
            .filter(|c| c.province == province.id)
            .map(|c| c.population)
            .sum();
        let trade: f64 = map
            .cities
            .iter()
            .filter(|c| c.province == province.id)
            .map(|c| c.trade_population)
            .sum();
        assert!(
            (province.population - (people[i] + trade)).abs() < 1.0,
            "province {} pop {} != rural {} + trade {}",
            province.id,
            province.population,
            people[i],
            trade
        );
        assert!(
            urban > 0.0 && urban <= province.population + 1.0e-6,
            "urban {urban} > province pop {}",
            province.population
        );
    }
    for city in &map.cities {
        assert!(
            map.provinces.iter().any(|p| p.id == city.province),
            "city {} references missing province {}",
            city.id,
            city.province
        );
    }
}

#[test]
fn overlords_never_form_cycles_even_when_user_edits_request_one() {
    let edits = RealmEdits {
        cities: vec![
            FixedCity {
                id: 1,
                lat_deg: 0.0,
                lon_deg: -10.0,
                name: None,
            },
            FixedCity {
                id: 2,
                lat_deg: 0.0,
                lon_deg: 10.0,
                name: None,
            },
        ],
        provinces: Vec::new(),
        realms: vec![
            FixedRealm {
                id: 10,
                capital: 1,
                name: None,
                overlord: OverlordChoice::VassalOf(20),
                ..FixedRealm::default()
            },
            FixedRealm {
                id: 20,
                capital: 2,
                name: None,
                overlord: OverlordChoice::VassalOf(10),
                ..FixedRealm::default()
            },
        ],
        ..RealmEdits::default()
    };
    let map = generate_with_seed(continent(), 1, &edits);
    let overlord_of: BTreeMap<u32, Option<u32>> =
        map.realms.iter().map(|r| (r.id, r.overlord)).collect();
    assert!(
        overlord_of.contains_key(&10) && overlord_of.contains_key(&20),
        "expected edited cycle pair realms 10 and 20 in map.realms"
    );
    for realm in &map.realms {
        let mut cursor = realm.overlord;
        let mut steps = 0;
        while let Some(next) = cursor {
            assert_ne!(next, realm.id, "overlord cycle on realm {}", realm.id);
            steps += 1;
            assert!(steps <= map.realms.len(), "overlord chain looped");
            cursor = overlord_of.get(&next).copied().flatten();
        }
    }
}

#[test]
fn polar_coasts_feed_nobody_and_tropical_rainforest_leaches_below_temperate_plains() {
    use crate::climate::MONTHS_PER_YEAR;
    use crate::edit_products::LandMonth;

    let uniform_months = |temp_c: f32, precip_mm: f64, pet_mm: f64, evap_mm: f64| {
        [LandMonth {
            temp_c,
            precip_mm,
            pet_mm,
            evap_mm,
        }; MONTHS_PER_YEAR]
    };
    let polar = habitability::summarize(&uniform_months(-8.0, 20.0, 0.0, 0.0));
    assert_eq!(polar[0], 0.0, "polar rainfed should be zero");
    assert_eq!(polar[1], 0.0, "polar floodplain should be zero");
    assert_eq!(polar[4], 0.0, "polar fishing warmth should be zero");

    // Subarctic: two brief 12 °C summer months, freezing the rest of the year.
    let mut subarctic = uniform_months(-15.0, 20.0, 0.0, 0.0);
    for month in &mut subarctic[5..7] {
        *month = LandMonth {
            temp_c: 12.0,
            precip_mm: 70.0,
            pet_mm: 60.0,
            evap_mm: 60.0,
        };
    }
    let subarctic_out = habitability::summarize(&subarctic);
    assert_eq!(
        subarctic_out[1], 0.0,
        "short subarctic summer should not ripen floodplain crops"
    );

    // Temperate plain: 6 warm moist months (10..19 °C), cool winter.
    let mut temperate = uniform_months(1.0, 60.0, 15.0, 15.0);
    for (i, temp_c) in [10.0, 14.0, 18.0, 19.0, 16.0, 11.0].into_iter().enumerate() {
        temperate[i + 3] = LandMonth {
            temp_c,
            precip_mm: 65.0,
            pet_mm: 75.0,
            evap_mm: 65.0,
        };
    }
    let temperate_out = habitability::summarize(&temperate);
    let rainforest_out = habitability::summarize(&uniform_months(27.0, 260.0, 130.0, 130.0));
    assert!(
        temperate_out[0] > rainforest_out[0] * 1.5,
        "temperate plain ({}) should outfeed leached rainforest ({})",
        temperate_out[0],
        rainforest_out[0]
    );
}

#[test]
fn rugged_terrain_allows_closer_cities_than_flat_plains() {
    use crate::noise::SphericalNoise;

    fn median_nearest_km(cities: &[City]) -> f64 {
        let mut dists: Vec<f64> = cities
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let ua =
                    SphericalNoise::unit_sphere(a.lat_deg.to_radians(), a.lon_deg.to_radians());
                cities
                    .iter()
                    .enumerate()
                    .filter(|&(j, _)| j != i)
                    .map(|(_, b)| {
                        great_circle_km(
                            ua,
                            SphericalNoise::unit_sphere(
                                b.lat_deg.to_radians(),
                                b.lon_deg.to_radians(),
                            ),
                        )
                    })
                    .fold(f64::INFINITY, f64::min)
            })
            .collect();
        dists.sort_unstable_by(f64::total_cmp);
        dists[dists.len() / 2]
    }

    // Broad hills (relief ~500 m over 40 km) everywhere on a small island.
    let hilly = Plain::new(|lat, lon| {
        if lat.hypot(lon) > 8.0 {
            -500.0
        } else {
            to_f32(600.0 + 450.0 * (lat * 4.5).sin() * (lon * 4.5).cos())
        }
    })
    .ground();
    let flat = Plain::new(|lat, lon| if lat.hypot(lon) > 8.0 { -500.0 } else { 50.0 }).ground();
    let hilly_density = populated(&hilly, 80.0);
    let flat_density = populated(&flat, 80.0);
    let hilly_map = generate_with_seed(&(hilly, hilly_density), 1, &RealmEdits::default());
    let flat_map = generate_with_seed(&(flat, flat_density), 1, &RealmEdits::default());
    let hilly_med = median_nearest_km(&hilly_map.cities);
    let flat_med = median_nearest_km(&flat_map.cities);
    assert!(
        hilly_med < 0.8 * flat_med,
        "hilly median spacing ({hilly_med:.0} km) should be tighter than flat median spacing ({flat_med:.0} km)"
    );
}

#[test]
fn wilderness_leaves_no_enclosed_single_province_hole() {
    let world = continent();
    let map = generate_with_seed(world, 1, &RealmEdits::default());
    let grid = &world.0.grid;
    let owners = &map.province_of;
    let (w, h) = (owners.width(), owners.height());
    let mut touches_empty = vec![false; map.provinces.len()];
    let mut land_neighbors: Vec<Vec<usize>> = vec![Vec::new(); map.provinces.len()];
    for y in 0..h {
        for x in 0..w {
            let p = *owners.get(x, y);
            let cell = grid.geom.cell_at(y * w + x).0;
            if p == NO_PROVINCE || world.0.water[cell] {
                continue;
            }
            let p = usize::from(p);
            for (dx, dy) in [(1_isize, 0_isize), (0, 1), (-1, 0), (0, -1)] {
                let ny = y.cast_signed() + dy;
                if ny < 0 || ny >= h.cast_signed() {
                    continue;
                }
                let nx = (x.cast_signed() + dx)
                    .rem_euclid(w.cast_signed())
                    .cast_unsigned();
                let ny = ny.cast_unsigned();
                let ncell = grid.geom.cell_at(ny * w + nx).0;
                if world.0.water[ncell] {
                    continue;
                }
                let np = *owners.get(nx, ny);
                if np == NO_PROVINCE {
                    touches_empty[p] = true;
                } else if usize::from(np) != p {
                    land_neighbors[p].push(usize::from(np));
                }
            }
        }
    }
    for (i, province) in map.provinces.iter().enumerate() {
        if province.realm.is_some() || touches_empty[i] || land_neighbors[i].is_empty() {
            continue;
        }
        assert!(
            land_neighbors[i]
                .iter()
                .any(|&n| map.provinces[n].realm.is_none()),
            "province {i} is an enclosed single-province wilderness hole"
        );
    }
}

#[test]
fn a_search_that_stopped_at_its_goal_leaves_nothing_to_the_next() {
    // Land on which cells that were queued but not reached are far from the second start.
    let raster = Plain::new(|_, _| 50.0);
    let ground = raster.ground();
    let travel = Travel::new(&ground, even());
    let [a, b, c, d] = [(0.0, 0.0), (0.0, 20.0), (3.0, 40.0), (-3.0, -10.0)]
        .map(|(lat, lon)| cell_at(&ground.grid, lat, lon));
    let route = |search: &mut Search, from: usize, to: usize| {
        assert!(search.run_to(&travel, from, to, Direction::RoundTrip, 500.0));
        let mut way = vec![to];
        while search.parent(way[way.len() - 1]) != way[way.len() - 1] {
            way.push(search.parent(way[way.len() - 1]));
        }
        (search.days(to).to_bits(), way)
    };
    let alone = route(&mut Search::new(&travel), c, d);
    let mut reused = Search::new(&travel);
    route(&mut reused, a, b);
    assert_eq!(route(&mut reused, c, d), alone);
}

#[test]
fn villages_in_a_ring_next_to_a_capital_form_loops_on_land() {
    // A 200k-person capital beside a ring of 400-person villages.
    // Population dampening (`alpha = 0.80`) lets tangential village-to-village links survive
    // instead of collapsing into a radial star tree.
    let raster = Plain::new(|_, _| 50.0);
    let ground = raster.ground();
    let travel = Travel::new(&ground, even());
    let at = |lat: f64, lon: f64| cell_at(&ground.grid, lat, lon);
    let mut places = vec![routes::PlaceNode {
        cell: at(0.0, 0.0),
        population: 200_000.0,
        is_port: false,
        gate_way: None,
    }];
    let count = 6_usize;
    let radius_deg = 2.0_f64;
    for i in 0..count {
        let angle = (i as f64) * std::f64::consts::TAU / (count as f64);
        places.push(routes::PlaceNode {
            cell: at(radius_deg * angle.sin(), radius_deg * angle.cos()),
            population: 400.0,
            is_port: false,
            gate_way: None,
        });
    }
    let links = routes::connect_network(
        &travel,
        &places,
        &[],
        &[],
        &[],
        routes::RouteConfig::regional_villages(),
    );
    assert!(
        links.len() > count,
        "expected loop-closing links beyond a {count}-edge star tree, got {} links",
        links.len()
    );
    assert!(
        links.iter().all(|l| l.way == RouteWay::Road),
        "all ring links should stay on land"
    );
}

#[test]
fn generated_political_map_outputs_are_finite_and_non_negative() {
    let map = generate_with_seed(continent(), 1, &RealmEdits::default());
    assert_ne!(map.cities.len(), 0);
    for c in &map.cities {
        assert!(
            c.lat_deg.is_finite()
                && c.lon_deg.is_finite()
                && c.population.is_finite()
                && c.population >= 0.0
                && c.trade_population.is_finite()
                && c.trade_population >= 0.0
                && c.people_nearby.is_finite()
                && c.people_nearby >= 0.0,
            "invalid city numeric field: {c:?}"
        );
    }
    for p in &map.provinces {
        assert!(
            p.population.is_finite()
                && p.population >= 0.0
                && p.area_km2.is_finite()
                && p.area_km2 >= 0.0,
            "invalid province numeric field: {p:?}"
        );
    }
    for r in &map.routes {
        assert!(
            r.days.is_finite() && r.days >= 0.0 && r.traffic.is_finite() && r.traffic >= 0.0,
            "invalid route numeric field: {r:?}"
        );
        assert!(
            r.line.iter().all(|p| p[0].is_finite() && p[1].is_finite()),
            "non-finite route coordinate"
        );
    }
    for b in &map.borders {
        assert!(
            b.line.iter().all(|p| p[0].is_finite() && p[1].is_finite()),
            "non-finite border coordinate"
        );
    }
}
