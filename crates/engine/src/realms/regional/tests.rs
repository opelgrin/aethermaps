use std::sync::OnceLock;

use crate::WorldElevation;
use crate::climate::{NoopObserver, SimClimate, SimConfig};
use crate::climate_25d::moisture::OrographicBudget;
use crate::climate_25d::simulate_climate;
use crate::grid::{Grid, to_f32};
use crate::hydrology::{
    HydrologyConfig, HydrologyMaps, WaterBalanceGrids, route_hydrology_from_water_balance,
};
use crate::noise::SphericalNoise;
use crate::params::PlanetParams;
use crate::realms::travel::Travel;
use crate::realms::{
    Border, City, Province, Realm, RealmEdits, RealmSettings, RealmWorld, Route, RouteLevel,
    RouteWay, SavedRealms, SiteKind, WaterSpan, WaterSpanKind, generate_realms,
};
use crate::regional::{
    Cover, Region, RegionDetail, RegionFrame, RegionSettings, RegionSnapshot, WorldClimate,
    generate_region, with_test_working_cells,
};

use super::*;

struct TestWorld {
    elevation_m: Grid<f32>,
    hydrology: HydrologyMaps,
    climate: SimClimate,
    orographic_budget: OrographicBudget,
    realms: SavedRealms,
    world_density: Grid<f32>,
}

fn test_world() -> &'static TestWorld {
    static CELL: OnceLock<TestWorld> = OnceLock::new();
    CELL.get_or_init(|| {
        let noise = SphericalNoise::new(11);
        let (w, h) = (256, 128);
        let shape = Grid::from_par_fn(w, h, |_, _| 0.0_f32).expect("grid");
        let elevation_m = Grid::from_par_fn(w, h, |x, y| {
            let (lat, lon) = (shape.lat_rad(y), shape.lon_rad(x));
            let p = SphericalNoise::unit_sphere(lat, lon);
            let rough = noise.fbm_sphere(p, 5.0, 4, 2.0, 0.5);
            let continent = 1.0
                - ((lat.to_degrees() - 28.0) / 26.0).powi(2)
                - ((lon.to_degrees() - 10.0) / 36.0).powi(2);
            to_f32(1_100.0 * continent.max(-1.0) + 260.0 * rough)
        })
        .expect("grid");
        let uniform = |v: f32| Grid::from_par_fn(w, h, |_, _| v).expect("grid");
        let water = WaterBalanceGrids {
            annual_precip_mm: uniform(1_100.0),
            annual_pet_mm: uniform(650.0),
            annual_runoff_mm: uniform(450.0),
            mean_soil_moisture: uniform(0.55),
            open_water: None,
        };
        let hydrology = route_hydrology_from_water_balance(
            &elevation_m,
            water,
            &HydrologyConfig::default(),
            Vec::new(),
        )
        .expect("hydrology");
        let params = PlanetParams::default();
        let climate = simulate_climate(
            &WorldElevation::new(elevation_m.clone()).expect("elev"),
            &params,
            &SimConfig::new(72, 36),
            &mut NoopObserver,
        )
        .expect("climate");
        let orographic_budget = climate
            .moisture
            .orographic_budget(&elevation_m)
            .expect("budget");
        let realm_world = RealmWorld {
            elevation_m: &elevation_m,
            surface_elevation_m: &elevation_m,
            hydrology: &hydrology,
            climate: &climate,
            params: &params,
        };
        let settings = RealmSettings::default();
        let map = generate_realms(&realm_world, &settings, &RealmEdits::default()).expect("realms");
        let world_density = map.people_per_km2.clone();
        let next_ids = crate::realms::RealmIdCounters {
            city: map.cities.iter().map(|c| c.id + 1).max().unwrap_or(0),
            province: map.provinces.iter().map(|p| p.id + 1).max().unwrap_or(0),
            realm: map.realms.iter().map(|r| r.id + 1).max().unwrap_or(0),
        };
        let realms = SavedRealms::from_generated(
            settings,
            RealmEdits::default(),
            "test-hash".to_owned(),
            next_ids,
            map,
            1,
        );
        TestWorld {
            elevation_m,
            hydrology,
            climate,
            orographic_budget,
            realms,
            world_density,
        }
    })
}

fn build_test_region(frame: RegionFrame, working_cells: usize, variation: u64) -> Region {
    let w = test_world();
    let wc = WorldClimate {
        climate: &w.climate,
        surface_elevation_m: &w.elevation_m,
        orographic_budget: &w.orographic_budget,
    };
    let snap = with_test_working_cells(working_cells, || {
        RegionSnapshot::take(
            frame,
            RegionDetail::Draft,
            &w.elevation_m,
            &w.hydrology,
            &wc,
        )
        .expect("snapshot")
    });
    generate_region(
        &snap,
        RegionSettings {
            variation,
            ..RegionSettings::default()
        },
        |_| Ok(()),
    )
    .expect("region")
}

#[test]
fn population_conservation_and_buildability_hold() {
    let w = test_world();
    let city = w
        .realms
        .cities
        .iter()
        .max_by(|a, b| a.population.total_cmp(&b.population))
        .expect("city");
    let frame = RegionFrame {
        center_lat_deg: city.lat_deg,
        center_lon_deg: city.lon_deg,
        width_km: 420.0,
        height_km: 320.0,
    };
    let region = build_test_region(frame, 80_000, 1);
    let params = PlanetParams::default();

    let (map, _) = generate_regional_realms(
        &region,
        &params,
        &w.realms,
        &w.world_density,
        None,
        RegionalRealmSettings::default(),
        &RegionalEdits::default(),
        0,
        &mut |_| Ok(()),
    )
    .expect("regional realms");

    assert!(
        !map.projected.cities.is_empty(),
        "expected at least one projected world city"
    );
    assert!(
        !map.settlements.is_empty(),
        "expected regional towns or villages"
    );

    // Invariant 1: strict conservation per province inside the frame.
    assert_province_budgets_conserved(&map.budgets);

    // Invariant 2: zero regional settlements on water, marsh, or pan.
    let proj = region.projection();
    let fw = region.elevation_m.width();
    for s in &map.settlements {
        let (e, n) = proj.lat_lon_to_map(s.lat_deg, s.lon_deg);
        let (fx, fy) = fine::cell_clamped(&region, e, n);
        let cov = Cover::from_id(region.cover.as_slice()[fy * fw + fx]).unwrap_or(Cover::Land);
        assert!(
            !matches!(
                cov,
                Cover::Sea | Cover::Lake | Cover::ClosedLake | Cover::Marsh | Cover::Pan
            ),
            "settlement {} on unbuildable cover {cov:?}",
            s.name
        );
    }

    // Multi-cell urban footprints match physical target area on fine buildable terrain.
    let fine_region = build_test_region(
        RegionFrame {
            center_lat_deg: city.lat_deg,
            center_lon_deg: city.lon_deg,
            width_km: 120.0,
            height_km: 120.0,
        },
        80_000,
        1,
    );
    let mut big_world = w.realms.clone();
    if let Some(c) = big_world.cities.iter_mut().find(|c| c.id == city.id) {
        c.population = 350_000.0;
    }
    let projected_big =
        project_world_features(&fine_region, &params, &big_world, None).expect("project big");
    let fp = projected_big
        .cities
        .iter()
        .find(|c| c.city_id == city.id)
        .and_then(|c| c.footprint.as_ref())
        .expect("350k city should produce a multi-cell urban footprint");
    assert!(fp.cell_count >= 4, "got {}", fp.cell_count);
    // Broad physical sanity bounds for a 350k pre-industrial urban footprint.
    let density = 350_000.0 / fp.area_km2;
    assert!(
        fp.area_km2.is_finite() && (2_000.0..=40_000.0).contains(&density),
        "unexpected urban footprint area {:.1} km² ({density:.0} people/km²)",
        fp.area_km2
    );
    assert!(!fp.rings_m.is_empty(), "expected smoothed footprint rings");
}

fn assert_province_budgets_conserved(budgets: &[ProvinceBudget]) {
    for budget in budgets {
        let world_local = (budget.world_city_population - budget.world_trade_population).max(0.0);
        let remaining_rural = (budget.in_frame_population - world_local).max(0.0);
        let regional_local = (budget.regional_town_population + budget.regional_village_population
            - budget.regional_trade_population)
            .max(0.0);
        assert!(
            regional_local <= remaining_rural + 1e-3,
            "nucleated towns+villages (local food share) exceeded remaining rural pool: {budget:?}"
        );
        assert!(budget.dispersed_rural_population >= -1e-6);
        if world_local <= budget.in_frame_population {
            let sum = budget.world_city_population
                + budget.regional_town_population
                + budget.regional_village_population
                + budget.dispersed_rural_population;
            let expected = budget.in_frame_population
                + budget.world_trade_population
                + budget.regional_trade_population;
            assert!(
                (sum - expected).abs() <= 1e-2,
                "population conservation failed: sum={sum}, expected={expected}, budget={budget:?}"
            );
        }
    }
}

#[test]
fn overlapping_regions_agree_on_world_city_and_footprint() {
    let w = test_world();
    let city = w
        .realms
        .cities
        .iter()
        .max_by(|a, b| a.population.total_cmp(&b.population))
        .expect("city");
    let frame_a = RegionFrame {
        center_lat_deg: city.lat_deg,
        center_lon_deg: city.lon_deg,
        width_km: 320.0,
        height_km: 280.0,
    };
    let frame_b = RegionFrame {
        center_lat_deg: city.lat_deg + 0.45,
        center_lon_deg: city.lon_deg - 0.55,
        width_km: 320.0,
        height_km: 280.0,
    };
    let reg_a = build_test_region(frame_a, 80_000, 1);
    let reg_b = build_test_region(frame_b, 80_000, 99);
    let params = PlanetParams::default();

    let proj_a = project_world_features(&reg_a, &params, &w.realms, None).expect("proj a");
    let proj_b = project_world_features(&reg_b, &params, &w.realms, None).expect("proj b");
    let ca = proj_a
        .cities
        .iter()
        .find(|c| c.city_id == city.id)
        .expect("city in a");
    let cb = proj_b
        .cities
        .iter()
        .find(|c| c.city_id == city.id)
        .expect("city in b");

    let dist_km = super::super::grid::great_circle_km(
        unit_at((ca.snapped_lat_deg, ca.snapped_lon_deg)),
        unit_at((cb.snapped_lat_deg, cb.snapped_lon_deg)),
    );
    assert!(
        dist_km <= 4.0,
        "overlapping regions snapped city {} by {dist_km:.2} km apart",
        city.id
    );
}

fn synth_two_province_world(
    borders: Vec<Border>,
    west_ll: (f64, f64),
    east_ll: (f64, f64),
) -> SavedRealms {
    let make_city =
        |id, (lat_deg, lon_deg), name: &str, population, province, site, is_port| City {
            id,
            lat_deg,
            lon_deg,
            name: name.to_owned(),
            population,
            trade_population: 0.0,
            province,
            site,
            people_nearby: 2_000_000.0,
            is_port,
            is_fixed: true,
            is_flooded: false,
        };
    let make_prov = |id, name: &str| Province {
        id,
        capital: id,
        name: name.to_owned(),
        realm: Some(id),
        area_km2: 100_000.0,
        population: 2_000_000.0,
    };
    let make_realm = |id, name: &str, color| Realm {
        id,
        capital: id,
        name: name.to_owned(),
        overlord: None,
        color,
    };
    SavedRealms {
        settings: RealmSettings::default(),
        edits: RealmEdits::default(),
        input_hash: "synth".to_owned(),
        outdated: false,
        next_ids: crate::realms::RealmIdCounters::default(),
        cities: vec![
            make_city(1, west_ll, "Westburg", 250_000.0, 1, SiteKind::River, true),
            make_city(2, east_ll, "Farhaven", 80_000.0, 2, SiteKind::Plain, false),
        ],
        provinces: vec![make_prov(1, "Westmark"), make_prov(2, "Eastmark")],
        realms: vec![make_realm(1, "Westria", 0), make_realm(2, "Eastria", 1)],
        routes: vec![Route {
            cities: [1, 2],
            way: RouteWay::Road,
            level: RouteLevel::Main,
            days: 3.5,
            traffic: 100.0,
            water_spans: Vec::new(),
            line: vec![
                [to_f32(west_ll.0), to_f32(west_ll.1)],
                [to_f32(east_ll.0), to_f32(east_ll.1)],
            ],
        }],
        borders,
        revision: 1,
    }
}

/// Provinces 1 and 2, which meet at 10° E.
fn two_province_borders() -> Vec<Border> {
    vec![
        Border {
            provinces: [None, Some(1)],
            line: vec![[15.0, 10.0], [15.0, 0.0], [40.0, 0.0], [40.0, 10.0]],
        },
        Border {
            provinces: [Some(1), Some(2)],
            line: vec![[15.0, 10.0], [40.0, 10.0]],
        },
        Border {
            provinces: [Some(2), None],
            line: vec![[15.0, 10.0], [15.0, 20.0], [40.0, 20.0], [40.0, 10.0]],
        },
    ]
}

fn build_border_river_fixture() -> (Region, SavedRealms) {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 260.0,
        height_km: 220.0,
    };
    let mut region = build_test_region(frame, 60_000, 1);
    region.rivers.clear();
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());

    let borders = two_province_borders();
    let finder = super::super::ProvinceFinder::new(&borders);
    let proj = region.projection();
    let mut prov_fine = vec![0_u32; fw * fh];
    for y in 0..fh {
        for x in 0..fw {
            let idx = y * fw + x;
            let (e, n) = fine::center_m(&region, x, y);
            let (lat, lon) = lat_lon_deg_at(region.unbent_unit(proj.to_globe(e, n)));
            prov_fine[idx] = finder.at(lat, lon).unwrap_or(0);
            region.elevation_m.as_mut_slice()[idx] = 80.0;
            region.cover.as_mut_slice()[idx] = Cover::Land.id();
            region.discharge_m3ps.as_mut_slice()[idx] = 1.0;
        }
    }
    let mut border_mid: Option<(usize, usize)> = None;
    let mut river_pts = Vec::new();
    for y in 0..fh {
        for x in 1..fw - 1 {
            let idx = y * fw + x;
            let p = prov_fine[idx];
            if p != 0 && (prov_fine[idx - 1] != p || prov_fine[idx + 1] != p) {
                for dx in -2_isize..=2 {
                    let nx = (x.cast_signed() + dx)
                        .clamp(0, fw.cast_signed() - 1)
                        .cast_unsigned();
                    region.discharge_m3ps.as_mut_slice()[y * fw + nx] = 1_200.0;
                }
                if p == 1 {
                    let (re, rn) = fine::center_m(&region, x, y);
                    river_pts.push([to_f32(re), to_f32(rn), 1_200.0]);
                }
                if y == fh / 2 && p == 1 && border_mid.is_none() {
                    border_mid = Some((x.saturating_sub(2), y));
                }
            }
        }
    }
    if river_pts.len() >= 2 {
        region.rivers = vec![crate::regional::RiverLine { points: river_pts }];
    }
    let (wx, wy) = border_mid.expect("border river crossing at mid-row");
    let (we, wn) = fine::center_m(&region, wx, wy);
    let west_ll = lat_lon_deg_at(region.unbent_unit(proj.to_globe(we, wn)));
    let (ee, en) = fine::center_m(&region, (fw - 4).min(wx + fw / 3), wy);
    let east_ll = lat_lon_deg_at(region.unbent_unit(proj.to_globe(ee, en)));
    (region, synth_two_province_world(borders, west_ll, east_ll))
}

#[test]
fn border_river_city_stays_on_bank_and_allows_opposite_bank_twin_town() {
    let (region, synth_world) = build_border_river_fixture();
    let density = Grid::from_fn(64, 32, |_, _| 25.0_f32).expect("density");

    let (map, _) = generate_regional_realms(
        &region,
        &PlanetParams::default(),
        &synth_world,
        &density,
        None,
        RegionalRealmSettings::default(),
        &RegionalEdits::default(),
        0,
        &mut |_| Ok(()),
    )
    .expect("generate border river");

    let westburg = map
        .projected
        .cities
        .iter()
        .find(|c| c.city_id == 1)
        .expect("westburg");
    assert_eq!(westburg.province, 1);

    let east_towns: Vec<_> = map
        .settlements
        .iter()
        .filter(|s| s.tier == SettlementTier::Town && s.province == Some(2))
        .collect();
    assert!(
        !east_towns.is_empty(),
        "expected opposite-bank regional town in province 2; settlements: {:?}",
        map.settlements
    );
    let near_twin = east_towns.iter().any(|t| {
        let km = super::super::grid::great_circle_km(
            unit_at((westburg.snapped_lat_deg, westburg.snapped_lon_deg)),
            unit_at((t.lat_deg, t.lon_deg)),
        );
        km < 30.0
    });
    assert!(
        near_twin,
        "expected twin town on opposite bank within 30 km of Westburg ({:.4}, {:.4}); all_towns={:?}",
        westburg.snapped_lat_deg,
        westburg.snapped_lon_deg,
        map.settlements
            .iter()
            .filter(|s| s.tier == SettlementTier::Town)
            .collect::<Vec<_>>()
    );
}

#[test]
fn detail_stability_and_determinism_hold() {
    let w = test_world();
    let city = w
        .realms
        .cities
        .iter()
        .max_by(|a, b| a.population.total_cmp(&b.population))
        .expect("city");
    let frame = RegionFrame {
        center_lat_deg: city.lat_deg,
        center_lon_deg: city.lon_deg,
        width_km: 360.0,
        height_km: 280.0,
    };
    let reg_coarse = build_test_region(frame, 40_000, 1);
    let reg_finer = build_test_region(frame, 120_000, 1);
    let params = PlanetParams::default();

    let (m1, _) = generate_regional_realms(
        &reg_coarse,
        &params,
        &w.realms,
        &w.world_density,
        None,
        RegionalRealmSettings::default(),
        &RegionalEdits::default(),
        0,
        &mut |_| Ok(()),
    )
    .expect("run 1");
    let (m2, _) = generate_regional_realms(
        &reg_coarse,
        &params,
        &w.realms,
        &w.world_density,
        None,
        RegionalRealmSettings::default(),
        &RegionalEdits::default(),
        0,
        &mut |_| Ok(()),
    )
    .expect("run 2");
    assert_eq!(m1.settlements, m2.settlements, "determinism failed");
    assert_eq!(m1.routes, m2.routes, "route determinism failed");

    let (m_finer, _) = generate_regional_realms(
        &reg_finer,
        &params,
        &w.realms,
        &w.world_density,
        None,
        RegionalRealmSettings::default(),
        &RegionalEdits::default(),
        0,
        &mut |_| Ok(()),
    )
    .expect("finer");
    let c1 = m1.settlements.len().max(1) as f64;
    let c2 = m_finer.settlements.len().max(1) as f64;
    let ratio = (c1 / c2).max(c2 / c1);
    assert!(
        ratio < 2.2,
        "settlement count shifted too much across detail tiers: {c1} vs {c2}"
    );
}

#[test]
fn edits_survive_seeds_and_archive_roundtrips() {
    let w = test_world();
    let city = w
        .realms
        .cities
        .iter()
        .max_by(|a, b| a.population.total_cmp(&b.population))
        .expect("city");
    let frame = RegionFrame {
        center_lat_deg: city.lat_deg,
        center_lon_deg: city.lon_deg,
        width_km: 360.0,
        height_km: 280.0,
    };
    let region = build_test_region(frame, 40_000, 1);
    let params = PlanetParams::default();

    let (m1, next1) = generate_regional_realms(
        &region,
        &params,
        &w.realms,
        &w.world_density,
        None,
        RegionalRealmSettings::default(),
        &RegionalEdits::default(),
        0,
        &mut |_| Ok(()),
    )
    .expect("run 1");

    let hash = world_realms_projection_hash(&w.realms);
    let mut saved = SavedRegionRealms::from_generated(
        RegionalRealmSettings::default(),
        RegionalEdits::default(),
        hash.clone(),
        next1,
        &m1,
        1,
    );
    let first_id = saved.settlements[0].id;
    let effect = apply_regional_edit(
        &mut saved,
        RegionalEdit::Rename {
            settlement: first_id,
            name: "Oakford".to_owned(),
        },
    )
    .expect("rename");
    assert_eq!(effect, RegionalEditEffect::InPlace);

    let (m_other_seed, _) = generate_regional_realms(
        &region,
        &params,
        &w.realms,
        &w.world_density,
        None,
        RegionalRealmSettings {
            seed: 42,
            ..RegionalRealmSettings::default()
        },
        &saved.edits,
        saved.next_id,
        &mut |_| Ok(()),
    )
    .expect("seed 42");
    let kept = m_other_seed
        .settlements
        .iter()
        .find(|s| s.id == first_id)
        .expect("renamed settlement survived seed change");
    assert_eq!(kept.name, "Oakford");
    assert!(kept.is_fixed);

    let (idx, bytes) = saved.to_archive();
    let restored = SavedRegionRealms::from_archive(idx, &bytes, Some(&hash)).expect("restore");
    assert_eq!(restored.settlements, saved.settlements);
    assert_eq!(restored.routes, saved.routes);
    assert_eq!(restored.edits, saved.edits);
    assert!(!restored.outdated);

    let mut renamed_world = w.realms.clone();
    renamed_world.cities[0].name = "New World Name".to_owned();
    assert_eq!(world_realms_projection_hash(&renamed_world), hash);
}

#[test]
fn fine_grid_city_footprint_spans_hundreds_of_cells_and_stops_at_water() {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 160.0,
        height_km: 160.0,
    };
    let mut region = build_test_region(frame, 180_000, 1);
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    // Force 100 m fine cells to verify multi-hundred-cell city footprint growth + water boundary.
    region.cell_m = 100.0;
    for y in 0..fh {
        for x in 0..fw {
            let idx = y * fw + x;
            region.elevation_m.as_mut_slice()[idx] = 25.0;
            // Eastern half beyond x = fw/2 + 12 is sea; footprint must never enter it.
            region.cover.as_mut_slice()[idx] = if x > fw / 2 + 12 {
                Cover::Sea.id()
            } else {
                Cover::Land.id()
            };
            region.discharge_m3ps.as_mut_slice()[idx] = 0.0;
        }
    }
    let empty_finder = super::super::ProvinceFinder::new(&[]);
    let (fp, cells) = footprint::grow_urban_footprint(
        &region,
        (fw / 2, fh / 2),
        250_000.0,
        None,
        &empty_finder,
        None,
        None,
    );
    let fp = fp.expect("250k city on 100 m grid must produce a large footprint");
    assert!(
        fp.cell_count >= 500,
        "expected >= 500 cells for 250k city on 100 m grid, got {}",
        fp.cell_count
    );
    assert!(
        cells.iter().all(|&(x, _)| x <= fw / 2 + 12),
        "footprint spilled onto sea cells"
    );
    assert!(
        !fp.rings_m.is_empty(),
        "expected non-empty smoothed footprint rings"
    );
}

#[test]
fn urban_footprint_spreads_along_entering_road() {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 160.0,
        height_km: 160.0,
    };
    let mut region = build_test_region(frame, 180_000, 1);
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    region.cell_m = 200.0;
    region.elevation_m.as_mut_slice().fill(25.0);
    region.cover.as_mut_slice().fill(Cover::Land.id());
    region.discharge_m3ps.as_mut_slice().fill(0.0);

    let half_w = 0.5 * fw as f32 * 200.0;
    let east_west_highway = ProjectedWorldRoute {
        cities: [1, 2],
        way: RouteWay::Road,
        level: RouteLevel::Main,
        days: 1.0,
        traffic: 100.0,
        water_spans: Vec::new(),
        line_m: vec![[-half_w, 0.0], [half_w, 0.0]],
    };
    let roads = footprint::RoadMask::from_routes(&region, &[east_west_highway], &[]);
    let empty_finder = super::super::ProvinceFinder::new(&[]);
    let (fp, cells) = footprint::grow_urban_footprint(
        &region,
        (fw / 2, fh / 2),
        120_000.0,
        None,
        &empty_finder,
        Some(&roads),
        None,
    );
    assert!(fp.is_some(), "expected road-biased urban footprint");
    let min_x = cells.iter().map(|&(x, _)| x).min().unwrap_or(0);
    let max_x = cells.iter().map(|&(x, _)| x).max().unwrap_or(0);
    let min_y = cells.iter().map(|&(_, y)| y).min().unwrap_or(0);
    let max_y = cells.iter().map(|&(_, y)| y).max().unwrap_or(0);
    let span_x = max_x - min_x;
    let span_y = max_y - min_y;
    assert!(
        span_x > span_y + 4,
        "footprint should ribbon along the east-west road: span_x={span_x}, span_y={span_y}"
    );
}

#[test]
fn regional_roads_avoid_mountain_ridge_via_low_pass() {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 120.0,
        height_km: 120.0,
    };
    let mut region = build_test_region(frame, 40_000, 1);
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    region.cover.as_mut_slice().fill(Cover::Land.id());
    region.discharge_m3ps.as_mut_slice().fill(0.0);
    // Tall north-south mountain ridge across the middle with a low pass near y = 80% down.
    let mid_x = fw as f64 * 0.5;
    let pass_y = fh as f64 * 0.80;
    for y in 0..fh {
        for x in 0..fw {
            let dx = (x as f64 - mid_x).abs();
            let ridge = (1.0 - dx / (fw as f64 * 0.14)).clamp(0.0, 1.0);
            let dy_pass = (y as f64 - pass_y).abs();
            let pass_cut = 1.0 - (1.0 - dy_pass / (fh as f64 * 0.10)).clamp(0.0, 1.0);
            let elev = 100.0 + 2_200.0 * ridge * ridge * pass_cut;
            region.elevation_m.as_mut_slice()[y * fw + x] = to_f32(elev);
        }
    }
    let surface = surface::RegionalSurface::build(&region, &PlanetParams::default(), None)
        .expect("regional surface");
    let travel = Travel::new(
        &surface.ground,
        TravelConfig::regional(surface.relief_reach_m),
    );
    let mut search = super::super::travel::Search::new(&travel);
    let tw = surface.ground.grid.geom.w;
    let th = surface.ground.grid.geom.h;
    let start = (th / 3) * tw + (tw / 4);
    let goal = (th / 3) * tw + (3 * tw / 4);
    assert!(
        search.run_to(
            &travel,
            start,
            goal,
            super::super::travel::Direction::RoundTrip,
            30.0
        ),
        "expected regional path across terrain"
    );
    let mut max_y_visited = 0_usize;
    let mut max_elev_m = 0.0_f32;
    let mut node = goal;
    loop {
        let c = travel.cell_of(node);
        max_y_visited = max_y_visited.max(c / tw);
        max_elev_m = max_elev_m.max(surface.ground.elevation_m[c]);
        if search.parent(node) == node {
            break;
        }
        node = search.parent(node);
    }
    assert!(
        max_y_visited > th / 2,
        "road should detour southward toward the low pass instead of cutting straight over the ridge (max_y={max_y_visited}, th={th})"
    );
    assert!(
        max_elev_m < 900.0,
        "road should stay well below the 2300 m ridge crest (max_elev_m={max_elev_m})"
    );
}

/// Regional settlements of a map, as they would be saved.
fn saved_from(map: &RegionalPoliticalMap, next_id: u32) -> SavedRegionRealms {
    SavedRegionRealms::from_generated(
        RegionalRealmSettings::default(),
        RegionalEdits::default(),
        String::new(),
        next_id,
        map,
        1,
    )
}

#[test]
fn keeping_settlements_keeps_their_populations() {
    let w = test_world();
    let city = w
        .realms
        .cities
        .iter()
        .max_by(|a, b| a.population.total_cmp(&b.population))
        .expect("city");
    let frame = RegionFrame {
        center_lat_deg: city.lat_deg,
        center_lon_deg: city.lon_deg,
        width_km: 360.0,
        height_km: 280.0,
    };
    let region = build_test_region(frame, 40_000, 1);
    let params = PlanetParams::default();
    let (map, next_id) = generate_regional_realms(
        &region,
        &params,
        &w.realms,
        &w.world_density,
        None,
        RegionalRealmSettings::default(),
        &RegionalEdits::default(),
        0,
        &mut |_| Ok(()),
    )
    .expect("generate");
    let recompute = |saved: &SavedRegionRealms| {
        recompute_regional_realms(
            &region,
            &params,
            &w.realms,
            &w.world_density,
            None,
            saved.settings,
            &edits_keeping_all(saved),
            saved.next_id,
            &mut |_| Ok(()),
        )
        .expect("recompute")
        .0
    };
    let mut saved = saved_from(&map, next_id);
    let is_town = |s: &&RegionalSettlement| s.tier == SettlementTier::Town;
    assert!(saved.settlements.iter().filter(is_town).count() >= 2);
    assert!(saved.settlements.iter().any(|s| !is_town(&s)));

    // Nothing was edited, so nobody moves.
    let same = recompute(&saved);
    assert_eq!(same.settlements.len(), map.settlements.len());
    for (before, after) in map.settlements.iter().zip(&same.settlements) {
        assert_eq!(before.id, after.id);
        assert!(
            (before.population - after.population).abs() <= 1e-6 * before.population,
            "{} went from {} to {} people without an edit",
            before.name,
            before.population,
            after.population
        );
        assert!(
            (before.trade_population - after.trade_population).abs() <= 1e-6 * before.population,
            "{} went from {} to {} people living off trade without an edit",
            before.name,
            before.trade_population,
            after.trade_population
        );
    }

    // Trade feeds every settlement with a route, not only the ports that it founded.
    for s in &map.settlements {
        let has_route = map
            .routes
            .iter()
            .any(|r| r.endpoints.contains(&RegionalEndpoint::Regional(s.id)));
        assert_eq!(has_route, s.trade_population > 0.0, "{s:?}");
    }
    assert_province_budgets_conserved(&map.budgets);

    // Without one town, its people go to others around it and no new ones appear.
    let gone = saved.settlements.iter().find(is_town).expect("town").id;
    apply_regional_edit(&mut saved, RegionalEdit::Remove { settlement: gone }).expect("remove");
    let fewer = recompute(&saved);
    let median_change = {
        let mut changes: Vec<f64> = map
            .settlements
            .iter()
            .filter_map(|s| {
                let after = fewer.settlements.iter().find(|o| o.id == s.id)?;
                Some((after.population / s.population - 1.0).abs())
            })
            .collect();
        changes.sort_by(f64::total_cmp);
        changes[changes.len() / 2]
    };
    assert!(
        median_change < 0.05,
        "one removed town changed the typical settlement by {:.0} %",
        100.0 * median_change
    );
}

#[test]
fn realm_fills_use_the_colour_classes_of_the_world_map() {
    let w = test_world();
    let mut world = w.realms.clone();
    let city = world
        .cities
        .iter()
        .max_by(|a, b| a.population.total_cmp(&b.population))
        .expect("city")
        .clone();
    let held = world.provinces.iter().find(|p| p.id == city.province);
    let realm_id = held.and_then(|p| p.realm).expect("held province");
    let frame = RegionFrame {
        center_lat_deg: city.lat_deg,
        center_lon_deg: city.lon_deg,
        width_km: 300.0,
        height_km: 300.0,
    };
    let region = build_test_region(frame, 20_000, 1);
    for overlord in [None, Some(realm_id.wrapping_add(1))] {
        let realm = world.realms.iter_mut().find(|r| r.id == realm_id);
        let realm = realm.expect("realm");
        realm.overlord = overlord;
        let class = crate::palette::realm_class(realm.color, overlord.is_some());
        let fills = regional_realm_fills(&region, &world, 61, 61).expect("fills");
        assert_eq!(*fills.get(30, 30), class, "overlord {overlord:?}");
        let known = 1..crate::palette::REALM_CLASS_COLORS.len();
        let all_known = fills.as_slice().iter().all(|&c| known.contains(&c.into()));
        assert!(all_known, "a fill has no colour in the palette");
    }
    world.provinces.iter_mut().for_each(|p| p.realm = None);
    let fills = regional_realm_fills(&region, &world, 8, 8).expect("fills");
    let unclaimed = |&c: &u8| c == UNCLAIMED_CLASS;
    assert!(fills.as_slice().iter().all(unclaimed));
}

#[test]
fn sea_routes_round_a_cape_instead_of_crossing_it() {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 200.0,
        height_km: 200.0,
    };
    let mut region = build_test_region(frame, 40_000, 1);
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    // Open sea with a cape that reaches from the north edge to 20 km past the middle.
    let is_cape = |x: usize, y: usize| x.abs_diff(fw / 2) < fw / 10 && y < 6 * fh / 10;
    for y in 0..fh {
        for x in 0..fw {
            let (elevation_m, cover) = if is_cape(x, y) {
                (60.0, Cover::Land)
            } else {
                (-80.0, Cover::Sea)
            };
            region.elevation_m.as_mut_slice()[y * fw + x] = elevation_m;
            region.cover.as_mut_slice()[y * fw + x] = cover.id();
            region.discharge_m3ps.as_mut_slice()[y * fw + x] = 0.0;
        }
    }
    let mut world = synth_two_province_world(Vec::new(), (28.0, 7.0), (28.0, 13.0));
    world.cities.clear();
    world.routes[0].way = RouteWay::Boat;
    world.routes[0].level = RouteLevel::Common;
    world.routes[0].water_spans = vec![WaterSpan {
        kind: WaterSpanKind::OpenWater,
        start: 0,
    }];
    // Like a coarse world route, this one goes straight on across the cape.
    world.routes[0].line = vec![[28.0, 7.0], [28.0, 10.0], [28.0, 13.0]];

    let projected = project_world_features(&region, &PlanetParams::default(), &world, None)
        .expect("project sea route");
    assert_eq!(projected.routes.len(), 1);
    let line = &projected.routes[0].line_m;
    for pair in line.windows(2) {
        for step in 0..=20 {
            let t = f64::from(step) / 20.0;
            let mix = |k: usize| {
                f64::from(pair[0][k]) + t * (f64::from(pair[1][k]) - f64::from(pair[0][k]))
            };
            let (x, y) = fine::cell_clamped(&region, mix(0), mix(1));
            assert!(!is_cape(x, y), "route crosses the cape at cell ({x}, {y})");
        }
    }
    // It still spans the map, and ends in the outermost cells.
    let (first, last) = (line[0], line[line.len() - 1]);
    let at = |p: [f32; 2]| fine::cell_clamped(&region, p[0].into(), p[1].into()).0;
    assert_eq!((at(first), at(last)), (0, fw - 1), "{first:?} to {last:?}");
}

#[test]
fn river_routes_follow_the_detailed_river_through_gorges() {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 200.0,
        height_km: 200.0,
    };
    let mut region = build_test_region(frame, 40_000, 1);
    region.rivers.clear();
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let cell_km = region.cell_m * 1.0e-3;
    // A river that flows east in wide bends. Sills across the land break its flow in coarse cells.
    let bed = |x: usize| {
        let km = x as f64 * cell_km;
        let bend_km = 18.0 * (km / 200.0 * std::f64::consts::TAU).sin();
        fh as f64 / 2.0 + bend_km / cell_km
    };
    for y in 0..fh {
        for x in 0..fw {
            let on_river = (y as f64 - bed(x)).abs() <= 1.5;
            let sill_m = if x % 6 == 0 { 60.0 } else { 0.0 };
            let i = y * fw + x;
            region.cover.as_mut_slice()[i] = Cover::Land.id();
            region.elevation_m.as_mut_slice()[i] = 50.0 + 0.5 * (fw - x) as f32 + sill_m;
            region.discharge_m3ps.as_mut_slice()[i] = if on_river { 2_000.0 } else { 0.0 };
        }
    }
    let mut world = synth_two_province_world(Vec::new(), (28.0, 7.0), (28.0, 13.0));
    world.cities.clear();
    world.routes[0].way = RouteWay::Boat;
    world.routes[0].level = RouteLevel::Common;
    world.routes[0].water_spans = vec![WaterSpan {
        kind: WaterSpanKind::River,
        start: 0,
    }];
    world.routes[0].line = vec![[28.0, 7.0], [28.0, 10.0], [28.0, 13.0]];

    let projected = project_world_features(&region, &PlanetParams::default(), &world, None)
        .expect("project river route");
    assert_eq!(projected.routes.len(), 1);
    let line = &projected.routes[0].line_m;
    let cells: Vec<(usize, usize)> = line
        .windows(2)
        .flat_map(|pair| {
            (0..8).map(|step| {
                let t = step as f32 / 8.0;
                let [e, n] = [0, 1].map(|k| pair[0][k] + t * (pair[1][k] - pair[0][k]));
                fine::cell_clamped(&region, e.into(), n.into())
            })
        })
        .collect();
    let beside = cells
        .iter()
        .filter(|&&(x, y)| (y as f64 - bed(x)).abs() > 3.0);
    assert!(
        20 * beside.count() <= cells.len(),
        "the route leaves the river: {cells:?}"
    );
    let span = cells
        .iter()
        .map(|c| c.0)
        .max()
        .zip(cells.iter().map(|c| c.0).min());
    assert!(
        span.is_some_and(|(east, west)| 10 * (east - west) >= 9 * fw),
        "river route span too short: {span:?} for fw={fw}, cells[..8]={:?}",
        &cells[..cells.len().min(8)]
    );
}

#[test]
fn roads_and_borders_reach_the_edges_and_names_stay_inside() {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 200.0,
        height_km: 200.0,
    };
    let mut region = build_test_region(frame, 40_000, 1);
    region.elevation_m.as_mut_slice().fill(50.0);
    region.cover.as_mut_slice().fill(Cover::Land.id());
    region.discharge_m3ps.as_mut_slice().fill(0.0);
    region.rivers.clear();
    let mut world = synth_two_province_world(two_province_borders(), (28.0, 7.0), (28.0, 13.0));
    world.cities.clear();
    world.routes[0].way = RouteWay::Road;
    world.routes[0].level = RouteLevel::Main;
    world.routes[0].water_spans.clear();
    // No point of this coarse road lies on the map.
    world.routes[0].line = vec![[28.3, 7.0], [27.9, 13.0]];
    let projected = project_world_features(&region, &PlanetParams::default(), &world, None)
        .expect("project plain");

    let half_m = 0.5 * to_f32(region.elevation_m.width() as f64 * region.cell_m);
    let is_at_edge = |p: [f32; 2]| (p[0].abs().max(p[1].abs()) - half_m).abs() < 1.0;
    let roads = projected.routes.iter().map(|r| &r.line_m);
    let borders = projected.borders.iter().map(|b| &b.line_m);
    assert_eq!((roads.len(), borders.len()), (1, 1));
    for line in roads.chain(borders) {
        assert!(is_at_edge(line[0]) && is_at_edge(line[line.len() - 1]));
        let inside = |p: &[f32; 2]| p[0].abs() <= half_m + 1.0 && p[1].abs() <= half_m + 1.0;
        assert!(line.iter().all(inside));
    }

    // The circle around each name stays inside its province and the map.
    assert_eq!(projected.province_names.len(), 2);
    let (finder, projection) = (world.finder(), region.projection());
    for name in &projected.province_names {
        let NameAnchor {
            lat_deg,
            lon_deg,
            radius_km,
        } = name.anchor;
        assert!(radius_km > 15.0, "{name:?}");
        let (east_m, north_m) = projection.lat_lon_to_map(lat_deg, lon_deg);
        for step in 0..16 {
            let (sin, cos) = (f64::from(step) * std::f64::consts::TAU / 16.0).sin_cos();
            // Distances along the eight directions of the grid are up to 8% too long.
            let reach_m = 0.9e3 * radius_km;
            let at = (east_m + reach_m * sin, north_m + reach_m * cos);
            assert!(at.0.abs().max(at.1.abs()) < f64::from(half_m), "{name:?}");
            let unbent = lat_lon_deg_at(region.unbent_unit(projection.to_globe(at.0, at.1)));
            assert_eq!(finder.at(unbent.0, unbent.1), Some(name.id), "{name:?}");
        }
    }
}

#[test]
fn river_lines_preserve_downstream_links_across_noisy_terrain() {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 120.0,
        height_km: 120.0,
    };
    let mut region = build_test_region(frame, 40_000, 1);
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let cell_m = region.cell_m;
    // Flat terrain with alternating sills that would break plain D8 elevation-drop receivers.
    for y in 0..fh {
        for x in 0..fw {
            let i = y * fw + x;
            region.cover.as_mut_slice()[i] = Cover::Land.id();
            region.elevation_m.as_mut_slice()[i] = 100.0 + if x % 3 == 0 { 40.0 } else { 0.0 };
            region.discharge_m3ps.as_mut_slice()[i] = 0.0;
        }
    }
    let half_w = 0.5 * fw as f64 * cell_m;
    let half_h = 0.5 * fh as f64 * cell_m;
    let mut pts = Vec::new();
    for x in (fw / 8)..(7 * fw / 8) {
        let east_m = -half_w + (x as f64 + 0.5) * cell_m;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "sin * 4.0 rounded fits safely in isize"
        )]
        let dy = ((x as f64 * 0.2).sin() * 4.0).round() as isize;
        let fy = (fh.cast_signed() / 2 + dy)
            .clamp(1, fh.cast_signed() - 2)
            .cast_unsigned();
        let north_m = half_h - (fy as f64 + 0.5) * cell_m;
        region.discharge_m3ps.as_mut_slice()[fy * fw + x] = 600.0;
        pts.push([to_f32(east_m), to_f32(north_m), 600.0]);
    }
    region.rivers = vec![crate::regional::RiverLine { points: pts }];

    let surface =
        surface::RegionalSurface::build(&region, &PlanetParams::default(), None).expect("surface");
    let grid = &surface.ground.grid;
    let mut linked_steps = 0_usize;
    let mut total_steps = 0_usize;
    for pair in region.rivers[0].points.windows(2) {
        let c0 = grid
            .cell_at_map(f64::from(pair[0][0]), f64::from(pair[0][1]))
            .expect("c0");
        let c1 = grid
            .cell_at_map(f64::from(pair[1][0]), f64::from(pair[1][1]))
            .expect("c1");
        if c0 != c1 {
            total_steps += 1;
            if surface.ground.linked(c0, c1) {
                linked_steps += 1;
            }
        }
    }
    assert!(total_steps > 20, "expected many coarse river steps");
    assert_eq!(
        linked_steps, total_steps,
        "river line topology broke: {linked_steps}/{total_steps} linked"
    );
}

#[test]
fn regional_roads_reuse_existing_bridge_instead_of_fording_parallel() {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 120.0,
        height_km: 120.0,
    };
    let mut region = build_test_region(frame, 40_000, 1);
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let mid_x = fw / 2;
    let bridge_y = fh / 2 + 8;
    for y in 0..fh {
        for x in 0..fw {
            let i = y * fw + x;
            region.cover.as_mut_slice()[i] = Cover::Land.id();
            region.elevation_m.as_mut_slice()[i] = 60.0;
            region.discharge_m3ps.as_mut_slice()[i] = if x == mid_x { 1_200.0 } else { 0.0 };
        }
    }
    let cell_m = region.cell_m;
    let half_w = 0.5 * fw as f64 * cell_m;
    let half_h = 0.5 * fh as f64 * cell_m;
    let pts = (1..fh - 1)
        .map(|y| {
            [
                to_f32(-half_w + (mid_x as f64 + 0.5) * cell_m),
                to_f32(half_h - (y as f64 + 0.5) * cell_m),
                1_200.0,
            ]
        })
        .collect();
    region.rivers = vec![crate::regional::RiverLine { points: pts }];

    let surface =
        surface::RegionalSurface::build(&region, &PlanetParams::default(), None).expect("surface");
    let mut travel = Travel::new(
        &surface.ground,
        TravelConfig::regional(surface.relief_reach_m),
    );
    let (tw, th) = (surface.ground.grid.geom.w, surface.ground.grid.geom.h);
    let br_y = (bridge_y / surface.stride).min(th - 1);
    let bridge: Vec<bool> = (0..tw * th).map(|cell| cell / tw == br_y).collect();
    let none = vec![false; tw * th];
    travel.mark_road_masks(&bridge, &none, &none);
    let start_y = (fh / 2) / surface.stride;
    let start = start_y * tw + (mid_x / surface.stride).saturating_sub(14);
    let goal = start_y * tw + (mid_x / surface.stride + 14).min(tw - 1);
    let mut search = super::super::travel::Search::new(&travel);
    assert!(search.run_to(
        &travel,
        start,
        goal,
        super::super::travel::Direction::RoundTrip,
        20.0
    ));
    let mut river_crossings_y = Vec::new();
    let mut node = goal;
    let river_x = mid_x / surface.stride;
    loop {
        let c = travel.cell_of(node);
        if c % tw == river_x {
            river_crossings_y.push(c / tw);
        }
        if search.parent(node) == node {
            break;
        }
        node = search.parent(node);
    }
    assert!(
        river_crossings_y.contains(&br_y),
        "expected path to detour to bridge row {br_y}, crossed river at rows {river_crossings_y:?}"
    );
}

#[test]
fn regional_habitability_scales_steep_relief_penalty() {
    let w = test_world();
    let city = w
        .realms
        .cities
        .iter()
        .max_by(|a, b| a.population.total_cmp(&b.population))
        .expect("city");
    let frame = RegionFrame {
        center_lat_deg: city.lat_deg,
        center_lon_deg: city.lon_deg,
        width_km: 80.0,
        height_km: 80.0,
    };
    let mut region = build_test_region(frame, 40_000, 1);
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    region.cover.as_mut_slice().fill(Cover::Land.id());
    region.discharge_m3ps.as_mut_slice().fill(0.0);
    region.rivers.clear();
    // Flat western half vs. steep 5% slope (250 m relief over 5 km reach).
    region.elevation_m.as_mut_slice().fill(100.0);
    let flat_surf =
        surface::RegionalSurface::build_for_population(&region, &PlanetParams::default(), None)
            .expect("flat");
    let cell_m = to_f32(region.cell_m);
    for y in 0..fh {
        for x in 0..fw {
            let elev = 100.0 + (x as f32) * cell_m * 0.08;
            region.elevation_m.as_mut_slice()[y * fw + x] = elev;
        }
    }
    let steep_surf =
        surface::RegionalSurface::build_for_population(&region, &PlanetParams::default(), None)
            .expect("steep");
    let mid = (steep_surf.ground.grid.geom.h / 2) * steep_surf.ground.grid.geom.w
        + steep_surf.ground.grid.geom.w / 2;
    let flat = flat_surf.raw_density[mid];
    let steep = steep_surf.raw_density[mid];
    assert!(
        flat > 0.0 && steep < 0.7 * flat,
        "expected scaled regional STEEP_M to strongly penalize steep 5 km relief: flat={flat}, steep={steep}, relief={}",
        steep_surf.ground.relief_m[mid]
    );
}

#[test]
fn smoothed_road_stays_off_river_bend_between_bank_points() {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 80.0,
        height_km: 80.0,
    };
    let mut region = build_test_region(frame, 20_000, 1);
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    region.cover.as_mut_slice().fill(Cover::Land.id());
    region.elevation_m.as_mut_slice().fill(50.0);
    region.discharge_m3ps.as_mut_slice().fill(0.0);
    region.rivers.clear();
    let (cx, cy) = (fw / 2, fh / 2);
    region.discharge_m3ps.as_mut_slice()[cy * fw + cx] = 300.0;
    let surface =
        surface::RegionalSurface::build(&region, &PlanetParams::default(), None).expect("surface");
    let (tw, th) = (surface.ground.grid.geom.w, surface.ground.grid.geom.h);
    let (rcx, rcy) = (cx / surface.stride, cy / surface.stride);
    let idx = |x: usize, y: usize| y.min(th - 1) * tw + x.min(tw - 1);
    // Bank path that curves around the north side of a river cell.
    let cells = vec![
        idx(rcx - 2, rcy),
        idx(rcx - 1, rcy - 1),
        idx(rcx, rcy - 1),
        idx(rcx + 1, rcy - 1),
        idx(rcx + 2, rcy),
    ];
    let grid = &surface.ground.grid;
    let start_m = grid.cell_center_m(cells[0]).expect("start");
    let end_m = grid.cell_center_m(*cells.last().unwrap()).expect("end");
    let line = trace::smooth_line_planar_fine(
        &region,
        &surface.ground,
        &trace::RiverLines::build(&region),
        &cells,
        &[],
        RouteWay::Road,
        [start_m, end_m],
    );
    for &[e, n] in &line {
        let c = grid
            .cell_at_map(f64::from(e), f64::from(n))
            .expect("in bounds");
        assert!(
            surface.ground.discharge_m3ps[c] < 15.0,
            "smoothed bank road cut across river cell {c} (q={})",
            surface.ground.discharge_m3ps[c]
        );
    }
}

#[test]
fn projected_world_road_stays_on_land_and_inside_corridor() {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 240.0,
        height_km: 240.0,
    };
    let mut region = build_test_region(frame, 40_000, 1);
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let mid_y = fh / 2;
    let half_w = 0.5 * fw as f64 * region.cell_m;
    let half_h = 0.5 * fh as f64 * region.cell_m;
    for y in 0..fh {
        for x in 0..fw {
            let i = y * fw + x;
            // Lake strip along the middle south of the road line: boats would be much faster than
            // foot, yet a projected land road must stay on dry land rather than boarding a boat.
            let in_lake = y > mid_y + 3 && y < mid_y + 18 && x > fw / 8 && x < 7 * fw / 8;
            region.cover.as_mut_slice()[i] = if in_lake {
                Cover::Lake.id()
            } else {
                Cover::Land.id()
            };
            region.elevation_m.as_mut_slice()[i] = if in_lake { 10.0 } else { 50.0 };
            region.discharge_m3ps.as_mut_slice()[i] = 0.0;
        }
    }
    region.rivers.clear();

    let mut world = synth_two_province_world(Vec::new(), (28.0, 9.0), (28.0, 11.0));
    world.cities.clear();
    world.routes[0].way = RouteWay::Road;
    world.routes[0].level = RouteLevel::Main;
    world.routes[0].water_spans.clear();
    world.routes[0].line = vec![[28.0, 8.5], [28.0, 11.5]];
    let projected = project_world_features(&region, &PlanetParams::default(), &world, None)
        .expect("project road");
    assert_eq!(projected.routes.len(), 1);
    let line = &projected.routes[0].line_m;
    assert!(line.iter().all(|&[e, n]| {
        let (fx, fy) = fine::cell_clamped(&region, f64::from(e), f64::from(n));
        let cov = Cover::from_id(region.cover.as_slice()[fy * fw + fx]).unwrap_or(Cover::Land);
        cov == Cover::Land
            && f64::from(e).abs() <= half_w + 1.0
            && f64::from(n).abs() <= half_h + 1.0
    }));
}

fn connect_two_coastal_towns(region: &Region, shore_y: usize) -> RouteWay {
    let mut surf = surface::RegionalSurface::build(region, &PlanetParams::default(), None)
        .expect("coastal surface");
    // Normalize climate drag to 1.0 (temperate ground, 30 km/day) to isolate coastal mode balance.
    surf.ground.drag.fill(1.0);
    let mut travel = Travel::new(&surf.ground, TravelConfig::regional(surf.relief_reach_m));
    let (tw, th) = (surf.ground.grid.geom.w, surf.ground.grid.geom.h);
    let (xa, xb) = (tw * 3 / 8, tw * 5 / 8);
    // Find the last dry cell directly bordering sea along column `xa` (and `xb`).
    let shore_cell = |x: usize| {
        let mut y = (shore_y / surf.stride).min(th - 2);
        while y > 0 && surf.ground.water[y * tw + x] {
            y -= 1;
        }
        while y + 1 < th && !surf.ground.water[(y + 1) * tw + x] {
            y += 1;
        }
        y * tw + x
    };
    let (ca, cb) = (shore_cell(xa), shore_cell(xb));
    travel.harbour[ca] = true;
    travel.harbour[cb] = true;
    let node = |cell| super::super::routes::PlaceNode {
        cell,
        population: 8_000.0,
        is_port: true,
        gate_way: None,
    };
    let links = super::super::routes::connect_network(
        &travel,
        &[node(ca), node(cb)],
        &[],
        &[],
        &[],
        super::super::routes::RouteConfig::regional_towns(),
    );
    assert_eq!(links.len(), 1);
    links[0].way
}

#[test]
fn regional_coastal_balance_uses_roads_on_flat_coast_and_boats_across_fjord() {
    // 1. Flat coast: two towns ~30 km apart right beside the sea prefer a coastal road
    //    because realistic port turnaround (~1.1 d round-trip) exceeds 30 km / 30 km/day (~1.0 d).
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 120.0,
        height_km: 80.0,
    };
    let mut flat_region = build_test_region(frame, 30_000, 1);
    let (fw, fh) = (
        flat_region.elevation_m.width(),
        flat_region.elevation_m.height(),
    );
    let shore_y = fh / 2;
    for y in 0..fh {
        for x in 0..fw {
            let i = y * fw + x;
            let sea = y > shore_y;
            flat_region.cover.as_mut_slice()[i] = if sea {
                Cover::Sea.id()
            } else {
                Cover::Land.id()
            };
            flat_region.elevation_m.as_mut_slice()[i] = if sea { -20.0 } else { 20.0 };
            flat_region.discharge_m3ps.as_mut_slice()[i] = 0.0;
        }
    }
    flat_region.rivers.clear();
    assert_eq!(
        connect_two_coastal_towns(&flat_region, shore_y),
        RouteWay::Road,
        "flat coastal towns ~30 km apart should connect by road, not boat"
    );

    // 2. Steep cliff fjord/bay between the same two towns: boat bypasses the 2200 m headland.
    let mut fjord_region = flat_region;
    for y in 0..=shore_y {
        for x in (fw * 45 / 100)..(fw * 55 / 100) {
            fjord_region.elevation_m.as_mut_slice()[y * fw + x] = 2_200.0;
        }
    }
    assert_eq!(
        connect_two_coastal_towns(&fjord_region, shore_y),
        RouteWay::Boat,
        "coastal towns separated by a steep fjord headland should connect by boat"
    );
}

#[test]
fn world_anchored_levels_keep_busy_highways_common_and_quiet_lanes_minor() {
    let make_link = super::super::routes::Link::road_for_test;
    let mut links = vec![
        make_link(0, 1, 50.0),
        make_link(1, 2, 48.0),
        make_link(2, 3, 45.0),
        make_link(3, 4, 42.0),
        make_link(4, 5, 0.2),
        make_link(5, 6, 0.1),
    ];
    let anchor = super::super::routes::LevelAnchor {
        road_floor: 20.0,
        boat_floor: 20.0,
    };
    super::super::routes::assign_regional_levels(
        &mut links,
        7,
        super::super::routes::RouteConfig::regional_villages(),
        anchor,
    );
    for l in &links[..4] {
        assert_eq!(
            l.level,
            RouteLevel::Common,
            "busy highway above world anchor should stay Common even when > 28% qualify"
        );
    }
    for l in &links[4..] {
        assert_eq!(
            l.level,
            RouteLevel::Minor,
            "quiet lane well below world anchor should remain Minor"
        );
    }
}

#[test]
fn virtual_external_city_gates_deduplicate_without_double_counting() {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 120.0,
        height_km: 120.0,
    };
    let mut region = build_test_region(frame, 20_000, 1);
    region.elevation_m.as_mut_slice().fill(50.0);
    region.cover.as_mut_slice().fill(Cover::Land.id());
    region.discharge_m3ps.as_mut_slice().fill(0.0);
    region.rivers.clear();

    let mut world = synth_two_province_world(Vec::new(), (28.0, 9.8), (28.0, 14.0));
    world.cities[1].population = 200_000.0;
    // Two separate road routes with distinct midpoints leaving the east edge far apart toward
    // the exact same external city (2).
    world.routes[0].line = vec![[28.0, 9.8], [26.8, 11.2], [28.0, 14.0]];
    world.routes.push(Route {
        cities: [1, 2],
        way: RouteWay::Road,
        level: RouteLevel::Common,
        days: 5.0,
        traffic: 50.0,
        water_spans: Vec::new(),
        line: vec![[28.0, 9.8], [29.2, 11.2], [28.0, 14.0]],
    });
    let surface =
        surface::RegionalSurface::build(&region, &PlanetParams::default(), None).expect("surface");
    let mut travel = Travel::new(
        &surface.ground,
        TravelConfig::regional(surface.relief_reach_m),
    );
    let projected = project::project_world(&region, &surface, &mut travel, &world);
    assert_eq!(projected.trace_fallbacks, 0);
    assert!(
        projected.gates.len() >= 2,
        "expected two projected edge gates toward external city 2"
    );
    let graph = placement::RegionalGraph::of_world(&surface, &projected, &world);
    assert_eq!(
        graph.external_pops.len(),
        1,
        "multiple gates to the same external world city must share one virtual node"
    );
    assert!(
        (graph.external_pops[0] - 200_000.0).abs() < 1e-6,
        "virtual external node must preserve external city population"
    );
    assert!(
        graph.virtual_edges.len() >= 2,
        "each distinct gate connects to the single virtual external node"
    );
}

#[test]
fn river_into_sea_world_route_projects_with_zero_fallbacks() {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 240.0,
        height_km: 160.0,
    };
    let mut region = build_test_region(frame, 40_000, 1);
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let mid_y = fh / 2;
    let sea_x = fw * 2 / 3;
    let cell_m = region.cell_m;
    let half_w = 0.5 * fw as f64 * cell_m;
    let half_h = 0.5 * fh as f64 * cell_m;
    let mut pts = Vec::new();
    for y in 0..fh {
        for x in 0..fw {
            let i = y * fw + x;
            let sea = x >= sea_x;
            region.cover.as_mut_slice()[i] = if sea {
                Cover::Sea.id()
            } else {
                Cover::Land.id()
            };
            region.elevation_m.as_mut_slice()[i] = if sea { -20.0 } else { 30.0 };
            region.discharge_m3ps.as_mut_slice()[i] =
                if !sea && y == mid_y { 1_500.0 } else { 0.0 };
        }
    }
    for x in 1..sea_x {
        pts.push([
            to_f32(-half_w + (x as f64 + 0.5) * cell_m),
            to_f32(half_h - (mid_y as f64 + 0.5) * cell_m),
            1_500.0,
        ]);
    }
    region.rivers = vec![crate::regional::RiverLine { points: pts }];

    let mut world = synth_two_province_world(Vec::new(), (28.0, 9.2), (28.0, 12.5));
    world.cities[0].is_port = true;
    world.cities[0].site = SiteKind::River;
    world.routes[0] = Route {
        cities: [1, 2],
        way: RouteWay::Boat,
        level: RouteLevel::Main,
        days: 2.0,
        traffic: 120.0,
        water_spans: vec![
            WaterSpan {
                kind: WaterSpanKind::River,
                start: 0,
            },
            WaterSpan {
                kind: WaterSpanKind::OpenWater,
                start: 1,
            },
        ],
        line: vec![[28.0, 9.2], [28.0, 10.6], [28.0, 12.5]],
    };
    let density = Grid::from_fn(64, 32, |_, _| 10.0_f32).expect("density");
    let (map, _) = generate_regional_realms(
        &region,
        &PlanetParams::default(),
        &world,
        &density,
        None,
        RegionalRealmSettings::default(),
        &RegionalEdits::default(),
        0,
        &mut |_| Ok(()),
    )
    .expect("generate regional");
    assert_eq!(map.trace_fallbacks, 0, "expected zero trace fallbacks");
    assert_eq!(map.projected.routes.len(), 1);
    let kinds: Vec<WaterSpanKind> = map.projected.routes[0]
        .water_spans
        .iter()
        .map(|s| s.kind)
        .collect();
    assert!(
        kinds.contains(&WaterSpanKind::River) && kinds.contains(&WaterSpanKind::OpenWater),
        "expected River -> OpenWater spans on projected river-mouth route, got {kinds:?}"
    );
}

#[test]
fn travel_cells_line_up_with_the_fine_cells_they_are_made_of() {
    let region = build_wide_river_region();
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    // At least one of these leaves fine columns over, which must not shift the travel cells.
    let strides = [2, 4, 7, 8];
    assert!(strides.iter().any(|s| fw % s != 0 && fh % s != 0));
    for stride in strides {
        let grid = surface::travel_grid(&region, stride);
        let (tw, th) = (fw / stride, fh / stride);
        for (fx, fy) in (0..th * stride).flat_map(|y| (0..tw * stride).map(move |x| (x, y))) {
            let (e, n) = fine::center_m(&region, fx, fy);
            let block = fy / stride * tw + fx / stride;
            assert_eq!(
                grid.cell_at_map(e, n),
                Some(block),
                "fine cell {fx},{fy} at stride {stride}"
            );
        }
    }
}

fn build_wide_river_region() -> Region {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 120.0,
        height_km: 120.0,
    };
    let mut region = build_test_region(frame, 40_000, 1);
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    // Force 100 m fine cells so a 10,000 m³/s river (800 m wide, half-width 400 m) spans 8 cells.
    region.cell_m = 100.0;
    region.elevation_m.as_mut_slice().fill(25.0);
    region.cover.as_mut_slice().fill(Cover::Land.id());
    region.discharge_m3ps.as_mut_slice().fill(0.0);
    let mid_x = fw / 2;
    let half_w = 0.5 * fw as f64 * region.cell_m;
    let half_h = 0.5 * fh as f64 * region.cell_m;
    let cx_m = -half_w + (mid_x as f64 + 0.5) * region.cell_m;
    let mut pts = Vec::new();
    for y in 0..fh {
        region.discharge_m3ps.as_mut_slice()[y * fw + mid_x] = 10_000.0;
        let north_m = half_h - (y as f64 + 0.5) * region.cell_m;
        pts.push([to_f32(cx_m), to_f32(north_m), 10_000.0]);
    }
    region.rivers = vec![crate::regional::RiverLine { points: pts }];
    region
}

#[test]
fn wide_river_places_ports_and_footprints_stay_on_dry_banks() {
    let expected_w = to_f32(crate::hydrology::RIVER_WIDTH_COEF_M * 100.0);
    assert!((crate::regional::river_width_m(10_000.0) - expected_w).abs() < 1e-3);
    assert!(
        (crate::regional::river_half_width_m(10_000.0)
            - 0.5 * crate::regional::river_width_m(10_000.0))
        .abs()
            < 1e-3
    );
    assert!(crate::regional::river_width_m(10_000.0) > crate::regional::river_width_m(1_000.0));

    let region = build_wide_river_region();
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let mid_x = fw / 2;
    let mid_y = fh / 2;
    let surface =
        surface::RegionalSurface::build(&region, &PlanetParams::default(), None).expect("surface");
    assert!(
        surface.banks.is_wetted(mid_x, mid_y),
        "river centerline must be inside wetted channel mask"
    );
    assert!(
        !surface.banks.is_wetted(mid_x + 6, mid_y),
        "bank 600 m from centerline must stay dry outside 400 m half-width"
    );

    // 1. World city aimed dead-center on the 800 m river snaps onto a dry bank just outside 400 m
    //    and remains a bank-aware river port.
    let mut world = synth_two_province_world(Vec::new(), (28.0, 10.0), (28.0, 14.0));
    world.cities[0].province = 1;
    world.cities[0].is_port = true;
    world.cities[0].site = SiteKind::River;
    world.routes.clear();
    let empty_finder = super::super::ProvinceFinder::new(&[]);
    let (sx, sy) = project::snap_world_city(
        &region,
        &surface.banks,
        &world.cities[0],
        (0.0, 0.0),
        &empty_finder,
    );
    assert!(
        !surface.banks.is_wetted(sx, sy),
        "world city snapped inside wetted channel ({sx}, {sy})"
    );
    let coarse = surface.coarse_cell(sx, sy);
    assert!(
        surface.is_port(coarse),
        "bank-side river city must stay a bank-aware river port"
    );

    // 2. Urban footprint leaves the entire wetted river free while bridging onto both dry banks.
    let (fp, cells) = footprint::grow_urban_footprint(
        &region,
        (sx, sy),
        120_000.0,
        None,
        &empty_finder,
        None,
        Some(&surface.banks),
    );
    assert!(fp.is_some(), "expected multi-cell urban footprint");
    assert!(
        cells.iter().all(|&(x, y)| !surface.banks.is_wetted(x, y)),
        "urban footprint claimed wetted river channel cells"
    );
    let has_west = cells.iter().any(|&(x, _)| x < mid_x);
    let has_east = cells.iter().any(|&(x, _)| x > mid_x);
    assert!(
        has_west && has_east,
        "interior wide river should allow urban footprint to bridge onto both banks"
    );

    // 3. Dry-bank cells bordering the river get the regional valley bonus while channel cells do not.
    let ch_coarse = surface.coarse_cell(mid_x, mid_y);
    assert_eq!(
        surface.coarse_bank_discharge[ch_coarse], 0.0,
        "channel cell itself should not hold the bank valley bonus"
    );
    assert!(
        surface.coarse_bank_discharge[ch_coarse + 1] > 0.0
            || surface.coarse_bank_discharge[ch_coarse.saturating_sub(1)] > 0.0,
        "dry bank cell beside the wide river should carry the valley bonus"
    );
}

#[test]
fn wide_river_road_stays_on_one_bank_and_crosses_straight_once() {
    let region = build_wide_river_region();
    let banks = banks::RiverBankIndex::build(&region);
    let fw = region.elevation_m.width();
    let mid_x = fw / 2;
    let half_w = 0.5 * fw as f64 * region.cell_m;
    let river_e = -half_w + (mid_x as f64 + 0.5) * region.cell_m;

    // 1. Both endpoints on the east bank, raw coarse path weaves through the 800 m channel.
    let same_bank = vec![
        ((river_e + 600.0, -3_000.0), false),
        ((river_e - 100.0, -1_500.0), false),
        ((river_e + 50.0, 0.0), false),
        ((river_e - 50.0, 1_500.0), false),
        ((river_e + 600.0, 3_000.0), false),
    ];
    let resolved_same = banks.keep_road_on_banks(&same_bank);
    for &((e, n), _) in &resolved_same {
        assert!(
            e >= river_e + 400.0,
            "same-bank road crossed inside or past the 400 m river half-width at ({e}, {n})"
        );
    }

    // 2. Start on west bank, end on east bank: crosses the centerline exactly once, straight.
    let opp_bank = vec![
        ((river_e - 600.0, -3_000.0), false),
        ((river_e - 100.0, -1_500.0), false),
        ((river_e + 100.0, 0.0), false),
        ((river_e - 100.0, 1_500.0), false),
        ((river_e + 600.0, 3_000.0), false),
    ];
    let resolved_opp = banks.keep_road_on_banks(&opp_bank);
    let crossings: Vec<_> = resolved_opp
        .windows(2)
        .filter(|pair| (pair[0].0.0 - river_e) * (pair[1].0.0 - river_e) < 0.0)
        .collect();
    assert_eq!(
        crossings.len(),
        1,
        "opposite-bank road must cross wide river exactly once, got {crossings:?}"
    );
    let (a, b) = (crossings[0][0].0, crossings[0][1].0);
    assert!(
        (a.1 - b.1).abs() < 1.0,
        "bridge crossing must run perpendicular to the north-south river: {a:?} -> {b:?}"
    );
}

fn build_mainland_island_fixture() -> (Region, SavedRealms) {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 360.0,
        height_km: 240.0,
    };
    let mut region = build_test_region(frame, 36_000, 1);
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    // Western mainland with a straight coast at x = fw * 0.45, open strait, and eastern island
    // from x = fw * 0.65..fw * 0.90. Rich inland mainland city sits behind an empty coast so
    // Step B port placement must found a connecting coastal port for the sea crossing.
    let mainland_coast_x = fw * 45 / 100;
    let island_west_x = fw * 65 / 100;
    let island_east_x = fw * 90 / 100;
    for y in 0..fh {
        for x in 0..fw {
            let i = y * fw + x;
            let on_mainland = x <= mainland_coast_x;
            let on_island = x >= island_west_x
                && x <= island_east_x
                && y >= fh * 20 / 100
                && y <= fh * 80 / 100;
            let land = on_mainland || on_island;
            region.cover.as_mut_slice()[i] = if land {
                Cover::Land.id()
            } else {
                Cover::Sea.id()
            };
            region.elevation_m.as_mut_slice()[i] = if land { 25.0 } else { -40.0 };
            region.discharge_m3ps.as_mut_slice()[i] = 0.0;
        }
    }
    region.rivers.clear();

    let proj = region.projection();
    let ll_at = |fx: usize, fy: usize| {
        let (e, n) = fine::center_m(&region, fx, fy);
        proj.map_to_lat_lon(e, n)
    };
    let west_ll = ll_at(fw * 18 / 100, fh / 2);
    let east_ll = ll_at(fw * 77 / 100, fh / 2);
    let mut world = synth_two_province_world(Vec::new(), west_ll, east_ll);
    world.cities[0].population = 400_000.0;
    world.cities[0].site = SiteKind::Plain;
    world.cities[0].is_port = false;
    world.cities[1].population = 250_000.0;
    world.cities[1].site = SiteKind::Coast;
    world.cities[1].is_port = true;
    world.routes.clear();
    (region, world)
}

#[test]
fn regional_step_b_spawns_trade_port_on_empty_coast() {
    let (region, world) = build_mainland_island_fixture();

    // Very sparse rural density so Step A places no automatic coastal town that would shadow
    // the Step B trade-born port.
    let density = Grid::from_fn(64, 32, |_, _| 0.1_f32).expect("density");
    let (map, next_id) = generate_regional_realms(
        &region,
        &PlanetParams::default(),
        &world,
        &density,
        None,
        RegionalRealmSettings::default(),
        &RegionalEdits::default(),
        0,
        &mut |_| Ok(()),
    )
    .expect("generate regional step b");

    let trade_ports: Vec<_> = map
        .settlements
        .iter()
        .filter(|s| s.is_port && s.trade_population > 0.0)
        .collect();
    assert!(
        !trade_ports.is_empty(),
        "expected Step B to spawn at least one trade-sustained port; settlements={:?}",
        map.settlements
    );
    let budget_trade: f64 = map
        .budgets
        .iter()
        .map(|b| b.regional_trade_population)
        .sum();
    assert!(
        budget_trade > 0.0,
        "expected ProvinceBudget.regional_trade_population > 0, got {budget_trade}"
    );

    let recompute = |saved: &SavedRegionRealms| {
        recompute_regional_realms(
            &region,
            &PlanetParams::default(),
            &world,
            &density,
            None,
            saved.settings,
            &edits_keeping_all(saved),
            saved.next_id,
            &mut |_| Ok(()),
        )
        .expect("recompute regional step b")
        .0
    };
    let ids = |settlements: &[RegionalSettlement]| -> Vec<u32> {
        settlements.iter().map(|s| s.id).collect()
    };

    // An update without edits keeps the port and those who live off its trade.
    let mut saved = saved_from(&map, next_id);
    let port = trade_ports[0];
    let same = recompute(&saved);
    assert_eq!(ids(&same.settlements), ids(&map.settlements));
    let kept = same.settlements.iter().find(|s| s.id == port.id);
    let kept_trade = kept.expect("port").trade_population;
    assert!(
        (kept_trade - port.trade_population).abs() <= 1e-6 * port.trade_population,
        "trade of the port went from {} to {kept_trade}",
        port.trade_population
    );

    // An update never founds settlements, so a removed port stays away.
    let remove = RegionalEdit::Remove {
        settlement: port.id,
    };
    apply_regional_edit(&mut saved, remove).expect("remove");
    let fewer = recompute(&saved);
    assert_eq!(ids(&fewer.settlements), ids(&saved.settlements));
}

#[test]
fn regional_port_spacing_subtracts_boarding_turnaround() {
    let region = build_wide_river_region();
    let fw = region.elevation_m.width();
    let mid_x = fw / 2;
    let mid_y = region.elevation_m.height() / 2;
    let surface =
        surface::RegionalSurface::build(&region, &PlanetParams::default(), None).expect("surface");
    let mut travel = Travel::new(
        &surface.ground,
        TravelConfig::regional(surface.relief_reach_m),
    );
    let a = surface.coarse_cell(mid_x, mid_y);
    let b = surface.coarse_cell(mid_x, (mid_y + 16).min(region.elevation_m.height() - 1));
    assert_ne!(a, b);
    let mut land = super::super::travel::Search::new(&travel);
    let mut water = super::super::travel::Search::new(&travel);
    // 0.19 d is smaller than 2 * river_boarding_days (0.50 d), yet the two river ports are only
    // ~1.6 km apart on the same channel so they must count as close both by land and by water.
    assert!(
        super::super::bottlenecks::within_land_and_water(
            &mut travel,
            a,
            b,
            0.19,
            &mut land,
            &mut water
        ),
        "same-river ports ~1.6 km apart must be treated as close even when max_days < 2 * boarding_days"
    );
}

#[test]
fn river_route_follows_fine_meander_polyline_without_chording() {
    let frame = RegionFrame {
        center_lat_deg: 28.0,
        center_lon_deg: 10.0,
        width_km: 120.0,
        height_km: 120.0,
    };
    let mut region = build_test_region(frame, 20_000, 1);
    region.cell_m = 500.0;
    region.elevation_m.as_mut_slice().fill(40.0);
    region.cover.as_mut_slice().fill(Cover::Land.id());
    region.discharge_m3ps.as_mut_slice().fill(0.0);
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let half_w = 0.5 * fw as f64 * region.cell_m;
    // Build a river with a deep northward meander loop between x = 35% and x = 65%.
    let mut pts = Vec::new();
    for i in 0..=80 {
        let t = f64::from(i) / 80.0;
        let east_m = -0.35 * half_w + t * (0.70 * half_w);
        let loop_amp = if t > 0.25 && t < 0.75 {
            let u = (t - 0.25) / 0.5;
            4_500.0 * (u * std::f64::consts::PI).sin()
        } else {
            0.0
        };
        let north_m = loop_amp;
        let (fx, fy) = fine::cell_clamped(&region, east_m, north_m);
        if fx < fw && fy < fh {
            region.discharge_m3ps.as_mut_slice()[fy * fw + fx] = 800.0;
        }
        pts.push([to_f32(east_m), to_f32(north_m), 800.0]);
    }
    region.rivers = vec![crate::regional::RiverLine { points: pts }];
    let surface =
        surface::RegionalSurface::build(&region, &PlanetParams::default(), None).expect("surface");
    let grid = &surface.ground.grid;
    let start_m = (-0.30 * half_w, 0.0);
    let end_m = (0.30 * half_w, 0.0);
    // Deliberately supply straight coarse cell centers on the chord; the fine polyline walk must
    // still follow the northward meander up past +3,500 m instead of chording across y = 0.
    let c0 = grid.cell_at_map(-0.30 * half_w, 0.0).expect("c0");
    let c1 = grid.cell_at_map(-0.18 * half_w, 200.0).expect("c1");
    let c2 = grid.cell_at_map(0.18 * half_w, 200.0).expect("c2");
    let c3 = grid.cell_at_map(0.30 * half_w, 0.0).expect("c3");
    let cells = [c0, c1, c2, c3];
    let kinds = vec![WaterSpanKind::River; cells.len() - 1];
    let rivers = trace::RiverLines::build(&region);
    let line = trace::smooth_line_planar_fine(
        &region,
        &surface.ground,
        &rivers,
        &cells,
        &kinds,
        RouteWay::Boat,
        [start_m, end_m],
    );
    let max_north = line.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
    assert!(
        max_north > 3_500.0,
        "river route chorded across meander instead of following fine polyline (max_north={max_north:.0} m, len={})",
        line.len()
    );
}

#[test]
fn regional_realms_outputs_are_finite_and_handle_antimeridian_and_ocean_regions() {
    let w = test_world();
    let frame = RegionFrame {
        center_lat_deg: 20.0,
        center_lon_deg: 179.9,
        width_km: 240.0,
        height_km: 180.0,
    };
    let mut region = build_test_region(frame, 12_000, 5);
    region.rivers.clear();
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    for i in 0..fw * fh {
        region.elevation_m.as_mut_slice()[i] = -200.0;
        region.cover.as_mut_slice()[i] = Cover::Sea.id();
        region.discharge_m3ps.as_mut_slice()[i] = 0.0;
    }
    let (ocean_map, _) = generate_regional_realms(
        &region,
        &PlanetParams::default(),
        &w.realms,
        &w.world_density,
        None,
        RegionalRealmSettings::default(),
        &RegionalEdits::default(),
        0,
        &mut |_| Ok(()),
    )
    .expect("ocean-only antimeridian region");
    assert_eq!(ocean_map.settlements.len(), 0);
    assert_eq!(ocean_map.routes.len(), 0);

    // Land frame across the antimeridian with finite, non-negative outputs.
    for i in 0..fw * fh {
        region.elevation_m.as_mut_slice()[i] = 60.0;
        region.cover.as_mut_slice()[i] = Cover::Land.id();
    }
    let (land_map, _) = generate_regional_realms(
        &region,
        &PlanetParams::default(),
        &w.realms,
        &w.world_density,
        None,
        RegionalRealmSettings::default(),
        &RegionalEdits::default(),
        0,
        &mut |_| Ok(()),
    )
    .expect("land antimeridian region");
    for s in &land_map.settlements {
        assert!(
            s.lat_deg.is_finite()
                && s.lon_deg.is_finite()
                && s.population.is_finite()
                && s.population >= 0.0
                && s.trade_population.is_finite()
                && s.trade_population >= 0.0
                && s.people_nearby.is_finite()
                && s.people_nearby >= 0.0,
            "invalid settlement numeric field: {s:?}"
        );
    }
    for r in &land_map.routes {
        assert!(
            r.days.is_finite() && r.days >= 0.0 && r.traffic.is_finite() && r.traffic >= 0.0,
            "invalid regional route numeric field: {r:?}"
        );
        assert!(
            r.line.iter().all(|p| p[0].is_finite() && p[1].is_finite()),
            "non-finite regional route coordinate"
        );
    }
}
