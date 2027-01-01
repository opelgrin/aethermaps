use std::sync::OnceLock;

use super::*;
use crate::climate::{NoopObserver, SimClimate, SimConfig};
use crate::climate_25d::moisture::OrographicBudget;
use crate::climate_25d::simulate_climate;
use crate::hydrology::{
    HydrologyConfig, HydrologyMaps, WaterBalanceGrids, route_hydrology_from_water_balance,
};
use crate::noise::SphericalNoise;
use crate::{Biome, KoppenClass, PlanetParams, WorldElevation};

/// World with a mountain range, wide enough for a few main rivers.
struct World {
    elevation_m: Grid<f32>,
    hydrology: HydrologyMaps,
    climate: SimClimate,
    orographic_budget: OrographicBudget,
}

impl World {
    fn climate(&self) -> WorldClimate<'_> {
        WorldClimate {
            climate: &self.climate,
            surface_elevation_m: &self.elevation_m,
            orographic_budget: &self.orographic_budget,
        }
    }
}

const WORLD: (usize, usize) = (1024, 512);

/// Continent around the date line and one around the north pole.
fn world() -> &'static World {
    static WORLD_CELL: OnceLock<World> = OnceLock::new();
    WORLD_CELL.get_or_init(|| {
        let noise = SphericalNoise::new(5);
        let (w, h) = WORLD;
        let shape = Grid::from_par_fn(w, h, |_, _| 0.0_f32).expect("grid");
        let elevation_m = Grid::from_par_fn(w, h, |x, y| {
            let (lat, lon) = (shape.lat_rad(y), shape.lon_rad(x));
            let p = SphericalNoise::unit_sphere(lat, lon);
            let rough = noise.fbm_sphere(p, 6.0, 4, 2.0, 0.5);
            let west = 1.0
                - (lat.to_degrees() / 25.0).powi(2)
                - ((lon.to_degrees().abs() - 180.0) / 35.0).powi(2);
            let north = (lat.to_degrees() - 78.0) / 12.0;
            to_f32(1_500.0 * west.max(north).max(-1.0) + 500.0 * rough)
        })
        .expect("grid");
        let uniform = |value: f32| Grid::from_par_fn(w, h, |_, _| value).expect("grid");
        let water = WaterBalanceGrids {
            annual_precip_mm: uniform(1_200.0),
            annual_pet_mm: uniform(600.0),
            annual_runoff_mm: uniform(600.0),
            mean_soil_moisture: uniform(0.5),
            open_water: None,
        };
        let config = HydrologyConfig::default();
        let hydrology =
            route_hydrology_from_water_balance(&elevation_m, water, &config, Vec::new())
                .expect("hydrology");
        let climate = simulate_climate(
            &WorldElevation::new(elevation_m.clone()).expect("elevation"),
            &PlanetParams::default(),
            &SimConfig::new(72, 36),
            &mut NoopObserver,
        )
        .expect("climate");
        let orographic_budget = climate
            .moisture
            .orographic_budget(&elevation_m)
            .expect("budget");
        World {
            elevation_m,
            hydrology,
            climate,
            orographic_budget,
        }
    })
}

fn frame(center_lat_deg: f64, center_lon_deg: f64, km: f64) -> RegionFrame {
    RegionFrame {
        center_lat_deg,
        center_lon_deg,
        width_km: km,
        height_km: km,
    }
}

fn snapshot(frame: RegionFrame) -> RegionSnapshot {
    snapshot_with_budget(frame, 250_000)
}

fn snapshot_with_budget(frame: RegionFrame, working_cells: usize) -> RegionSnapshot {
    let world = world();
    with_test_working_cells(working_cells, || {
        RegionSnapshot::take(
            frame,
            RegionDetail::Draft,
            &world.elevation_m,
            &world.hydrology,
            &world.climate(),
        )
        .expect("snapshot")
    })
}

struct BuiltRegion {
    snapshot: RegionSnapshot,
    region: Region,
    terrain: RegionTerrain,
}

fn base_region() -> &'static BuiltRegion {
    static REGION: OnceLock<BuiltRegion> = OnceLock::new();
    REGION.get_or_init(|| {
        let snapshot = snapshot_with_budget(
            frame(3.0, 179.0, 420.0),
            RegionDetail::Draft.max_working_cells(),
        );
        let (region, terrain) =
            build_region(&snapshot, RegionSettings::default(), |_| Ok(())).expect("build region");
        BuiltRegion {
            snapshot,
            region,
            terrain,
        }
    })
}

fn wide_region() -> &'static Region {
    static REGION: OnceLock<Region> = OnceLock::new();
    REGION.get_or_init(|| region(frame(3.0, 179.0, 1_020.0), 0))
}

fn polar_region() -> &'static (RegionSnapshot, Region) {
    static REGION: OnceLock<(RegionSnapshot, Region)> = OnceLock::new();
    REGION.get_or_init(|| {
        let snapshot = snapshot(frame(88.0, 20.0, 1_100.0));
        let region =
            generate_region(&snapshot, RegionSettings::default(), |_| Ok(())).expect("region");
        (snapshot, region)
    })
}

fn cold_region() -> &'static Region {
    static REGION: OnceLock<Region> = OnceLock::new();
    REGION.get_or_init(|| region_in(400.0, 500.0, 100.0))
}

fn region(frame: RegionFrame, variation: u64) -> Region {
    let settings = RegionSettings {
        variation,
        ..RegionSettings::default()
    };
    generate_region(&snapshot(frame), settings, |_| Ok(())).expect("region")
}

fn check_region_agrees(snapshot: &RegionSnapshot, region: &Region) {
    assert!(region.elevation_m.as_slice().iter().all(|e| e.is_finite()));
    let checks = region.check(snapshot);
    assert!(checks.land_cells > 20, "{} land cells", checks.land_cells);
    assert!(checks.elevation_error_p95_m < 15.0, "{checks:?}");
    assert!(checks.misplaced_coast_share < 0.01, "{checks:?}");
    assert!((checks.region_land_share - checks.world_land_share).abs() < 0.05);
    let main: Vec<_> = checks
        .rivers
        .iter()
        .filter(|r| r.world_m3ps >= 600.0)
        .collect();
    let off = main
        .iter()
        .filter(|r| (r.region_m3ps / r.world_m3ps - 1.0).abs() > 0.05)
        .count();
    assert!(
        10 * off <= main.len(),
        "{off} of {} rivers are off",
        main.len()
    );
}

#[test]
fn regions_agree_with_the_world_across_the_date_line_and_at_a_pole() {
    let dateline_snapshot = snapshot(frame(3.0, 179.0, 1_100.0));
    let dateline_region =
        generate_region(&dateline_snapshot, RegionSettings::default(), |_| Ok(())).expect("region");
    check_region_agrees(&dateline_snapshot, &dateline_region);

    let (polar_snapshot, polar_region) = polar_region();
    check_region_agrees(polar_snapshot, polar_region);
}

#[test]
fn overlapping_regions_share_coasts_and_main_rivers() {
    let first = &base_region().region;
    let second_snapshot = snapshot_with_budget(
        frame(4.0, -179.5, 600.0),
        RegionDetail::Draft.max_working_cells(),
    );
    let second = generate_region(
        &second_snapshot,
        RegionSettings {
            variation: 2,
            ..RegionSettings::default()
        },
        |_| Ok(()),
    )
    .expect("region");
    let overlap = first.check_overlap(&second, 600.0, 4_000.0);
    assert!(overlap.cells > 100_000);
    assert!(overlap.coast_mismatch_share < 0.005, "{overlap:?}");
    assert!(overlap.river_mismatch_share < 0.05, "{overlap:?}");
}

#[test]
fn equal_settings_give_equal_regions_and_variations_differ() {
    let snap = snapshot_with_budget(frame(3.0, 179.0, 420.0), 100_000);
    let first = generate_region(&snap, RegionSettings::default(), |_| Ok(())).expect("region");
    let same = generate_region(&snap, RegionSettings::default(), |_| Ok(())).expect("region");
    assert_eq!(first, same);
    let varied = generate_region(
        &snap,
        RegionSettings {
            variation: 2,
            ..RegionSettings::default()
        },
        |_| Ok(()),
    )
    .expect("region");
    assert_ne!(first.elevation_m, varied.elevation_m);
}

/// Region in an even climate.
fn region_in(pet_mm: f32, runoff_mm: f32, lake_loss_mm: f32) -> Region {
    let mut snapshot = snapshot(frame(3.0, 179.0, 420.0));
    snapshot.pet_mm.fill(pet_mm);
    snapshot.runoff_mm.fill(runoff_mm);
    snapshot.lake_loss_mm.fill(lake_loss_mm);
    generate_region(&snapshot, RegionSettings::default(), |_| Ok(())).expect("region")
}

fn share(region: &Region, cover: Cover) -> f64 {
    let cells = region.cover.as_slice();
    let covered: u32 = cells.iter().map(|&c| u32::from(c == cover.id())).sum();
    f64::from(covered) / cells.len() as f64
}

#[test]
fn climate_shapes_lakes() {
    let cold = cold_region();
    let warm = region_in(1_500.0, 500.0, 1_000.0);
    let desert = region_in(1_800.0, 2.0, 2_000.0);
    let lakes = |region: &Region| share(region, Cover::Lake);
    assert!(lakes(cold) > 0.005, "{}", lakes(cold));
    assert!(lakes(cold) > 3.0 * lakes(&warm), "{}", lakes(&warm));
    assert!(share(&desert, Cover::Pan) > 0.001);
    assert!(share(&warm, Cover::Pan) < 0.0001);
    assert!(lakes(&desert) <= lakes(&warm));
    assert!(share(cold, Cover::Marsh) > 0.005);
    assert!(share(&desert, Cover::Marsh) <= 0.0);
}

/// Mean of a map over the land for which `keep` holds, given the height.
fn mean_over(region: &Region, map: &Grid<f32>, keep: impl Fn(f32) -> bool) -> f64 {
    let (mut sum, mut cells) = (0.0, 0_u32);
    for (&e, &value) in region.elevation_m.as_slice().iter().zip(map.as_slice()) {
        if e >= 0.0 && keep(e) {
            sum += f64::from(value);
            cells += 1;
        }
    }
    assert!(cells > 0, "no land to average");
    sum / f64::from(cells)
}

#[test]
fn climate_averages_agree_with_the_world_and_heights_are_colder() {
    let region = wide_region();
    let world = world();
    let (mut temp_c, mut precip_mm) = (region.annual_temp_c.clone(), region.annual_temp_c.clone());
    let w = temp_c.width();
    let (temp, moisture) = (&world.climate.temperature, &world.climate.moisture);
    let rows = temp_c.as_mut_slice().par_chunks_mut(w);
    let rows = rows.zip(precip_mm.as_mut_slice().par_chunks_mut(w));
    rows.enumerate().for_each(|(y, (temp_row, precip_row))| {
        for x in 0..w {
            let (lat, lon) = region.lat_lon_deg(x, y);
            let cell = world.elevation_m.nearest_cell(lat, lon);
            let elev_m = *world.elevation_m.get(cell.0, cell.1);
            temp_row[x] = (0..12)
                .map(|m| temp.sample_point_c(m, lat, lon, elev_m) / 12.0)
                .sum();
            precip_row[x] = (0..12)
                .map(|m| {
                    moisture
                        .sample_precip_point_mm(
                            m,
                            cell,
                            &world.elevation_m,
                            &world.orographic_budget,
                        )
                        .expect("rain")
                })
                .sum();
        }
    });
    let mean = |map: &Grid<f32>| mean_over(region, map, |_| true);
    assert!((mean(&region.annual_temp_c) - mean(&temp_c)).abs() < 0.3);
    let rain_ratio = mean(&region.annual_precip_mm) / mean(&precip_mm);
    assert!((rain_ratio - 1.0).abs() < 0.03, "{rain_ratio}");
    // Both sides are at least 300 m apart, which makes 1.95 °C.
    let middle_m = to_f32(mean(&region.elevation_m));
    let high = mean_over(region, &region.annual_temp_c, |e| e > middle_m + 150.0);
    let low = mean_over(region, &region.annual_temp_c, |e| e < middle_m - 150.0);
    assert!(high < low - 1.8, "{high} °C above {low} °C");
}

#[test]
fn rain_does_not_jump_at_coasts() {
    let region = region(frame(3.0, 150.0, 1_020.0), 0);
    let (w, rain_mm) = (region.elevation_m.width(), &region.annual_precip_mm);
    let is_sea = |x: usize, y: usize| *region.elevation_m.get(x, y) < 0.0;
    let (mut worst, mut coast) = (1.0_f32, 0_u32);
    for y in 0..region.elevation_m.height() {
        for x in 1..w {
            if is_sea(x, y) != is_sea(x - 1, y) {
                let ratio = rain_mm.get(x, y) / rain_mm.get(x - 1, y);
                worst = worst.max(ratio.max(1.0 / ratio));
                coast += 1;
            }
        }
    }
    assert!(coast > 100, "only {coast} cells on coasts");
    assert!(worst < 1.1, "rain changes by a factor of {worst}");
}

#[test]
fn rivers_water_the_desert() {
    let mut snapshot = snapshot(frame(3.0, 179.0, 420.0));
    snapshot.pet_mm.fill(1_800.0);
    snapshot.runoff_mm.fill(2.0);
    snapshot
        .climate
        .sealevel_temp_c
        .iter_mut()
        .for_each(|month| month.fill(30.0));
    snapshot
        .climate
        .precip_mm
        .iter_mut()
        .for_each(|month| month.fill(2.0));
    let region = generate_region(&snapshot, RegionSettings::default(), |_| Ok(())).expect("region");
    let is = |i: usize, biome: Biome| region.biome.as_slice()[i] == biome.id();
    let land: Vec<usize> = (0..region.cover.as_slice().len())
        .filter(|&i| region.cover.as_slice()[i] == Cover::Land.id())
        .collect();
    assert!(
        land.iter()
            .all(|&i| is(i, Biome::HotDesert) || is(i, Biome::Savanna))
    );
    let green = land.iter().filter(|&&i| is(i, Biome::Savanna)).count();
    assert!(
        green > 0 && 5 * green < land.len(),
        "{green} of {}",
        land.len()
    );
    let river = |i: &&usize| region.discharge_m3ps.as_slice()[**i] > 600.0;
    assert!(land.iter().filter(river).all(|&i| is(i, Biome::Savanna)));
}

#[test]
fn all_land_drains() {
    let region = cold_region();
    let (w, h) = (region.cover.width(), region.cover.height());
    let height = |x: usize, y: usize| *region.elevation_m.get(x, y);
    let trapped = (1..h - 1)
        .flat_map(|y| (1..w - 1).map(move |x| (x, y)))
        .filter(|&(x, y)| region.cover_at(x, y).has_rivers())
        .filter(|&(x, y)| {
            (0..9).all(|k| k == 4 || height(x + k % 3 - 1, y + k / 3 - 1) > height(x, y))
        })
        .count();
    assert_eq!(trapped, 0);
}

#[test]
fn covers_match_heights() {
    let region = wide_region();
    for (&cover, &e) in region
        .cover
        .as_slice()
        .iter()
        .zip(region.elevation_m.as_slice())
    {
        assert_eq!(cover == Cover::Sea.id(), e < 0.0, "cover {cover} at {e} m");
    }
}

#[test]
fn progress_can_stop_the_work() {
    let snapshot = snapshot(frame(3.0, 179.0, 420.0));
    let mut calls = 0;
    let result = generate_region(&snapshot, RegionSettings::default(), |_| {
        calls += 1;
        Err(EngineError::Cancelled)
    });
    assert!(result.is_err());
    assert_eq!(calls, 1);
}

#[test]
fn months_add_up_to_the_year() {
    let region = &base_region().region;
    let (w, h) = (region.elevation_m.width(), region.elevation_m.height());
    let sum = |month_raster: &dyn Fn(usize) -> Grid<f32>| {
        (0..12).fold(vec![0.0_f32; w * h], |mut sum, month| {
            for (total, value) in sum.iter_mut().zip(month_raster(month).as_slice()) {
                *total += value;
            }
            sum
        })
    };
    let rain_mm = sum(&|month| region.month_precip_mm(month).expect("rain"));
    let temp_c = sum(&|month| region.month_temp_c(month).expect("temperature"));
    for cell in 0..w * h {
        let annual_mm = region.annual_precip_mm.as_slice()[cell];
        assert!((rain_mm[cell] - annual_mm).abs() < 1.0e-3 * annual_mm.max(1.0));
        assert!((temp_c[cell] / 12.0 - region.annual_temp_c.as_slice()[cell]).abs() < 1.0e-2);
    }
    let (x, y) = (w / 3, h / 2);
    let (temps_c, rains_mm) = region.months_at(x, y);
    assert_eq!(temps_c[6], *region.month_temp_c(6).expect("July").get(x, y));
    assert_eq!(
        rains_mm[6],
        *region.month_precip_mm(6).expect("July").get(x, y)
    );
    assert!(region.month_temp_c(12).is_err());
}

#[test]
fn cells_are_found_by_place() {
    let region = &polar_region().1;
    let (w, h) = (region.elevation_m.width(), region.elevation_m.height());
    for (x, y) in [(0, 0), (w - 1, h - 1), (w / 2, 10), (7, h / 2)] {
        let (lat, lon) = region.lat_lon_deg(x, y);
        assert_eq!(region.nearest_cell(lat, lon), (x, y));
    }
    let (_, y) = region.nearest_cell(-10.0, 20.0);
    assert_eq!(y, h - 1, "places outside are at the edge");
}

#[test]
fn river_lines_run_downstream_and_meet() {
    let region = &base_region().region;
    assert!(region.rivers.len() > 20, "{} rivers", region.rivers.len());
    let near = |a: [f32; 3], b: [f32; 3]| f64::from((a[0] - b[0]).hypot(a[1] - b[1]));
    let mut loose_ends = 0;
    for (i, river) in region.rivers.iter().enumerate() {
        assert!(river.points.len() >= 2);
        for pair in river.points.windows(2) {
            assert!(near(pair[0], pair[1]) < 5.0 * region.cell_m);
            assert!(pair[1][2] >= 0.98 * pair[0][2], "a river lost its water");
        }
        // Rivers end in one another, in a lake or the sea, or at the edge of the map.
        let mouth = river.points[river.points.len() - 1];
        let in_river = region.rivers.iter().enumerate().any(|(k, other)| {
            k != i
                && other
                    .points
                    .iter()
                    .any(|&p| near(p, mouth) < 2.0 * region.cell_m)
        });
        let ends_well = in_river || {
            let projection = Projection::new(region.frame.center_lat_deg, 179.0);
            let (east_m, north_m) = (f64::from(mouth[0]), f64::from(mouth[1]));
            let (lat, lon) = projection.map_to_lat_lon(east_m, north_m);
            let (x, y) = region.nearest_cell(lat, lon);
            let (w, h) = (region.cover.width(), region.cover.height());
            let edge = x < 2 || y < 2 || x + 2 >= w || y + 2 >= h;
            edge || !region.cover_at(x, y).has_rivers()
        };
        loose_ends += usize::from(!ends_well);
    }
    assert_eq!(loose_ends, 0, "of {} rivers", region.rivers.len());
}

/// Region with the same temperature at sea level all year.
fn region_at(sealevel_c: f32) -> Region {
    let mut snapshot = snapshot(frame(3.0, 179.0, 420.0));
    for month in &mut snapshot.climate.sealevel_temp_c {
        month.fill(sealevel_c);
    }
    generate_region(&snapshot, RegionSettings::default(), |_| Ok(())).expect("region")
}

#[test]
fn rivers_start_where_the_land_thaws() {
    // The ground is 1500 to 1600 m high, so 10 °C at sea level put the frost line in the middle.
    let (warm, cold) = (region_at(25.0), region_at(10.0));
    assert_eq!(
        warm.discharge_m3ps, cold.discharge_m3ps,
        "ice changes what is shown, not the water"
    );
    assert_eq!(warm.cover, cold.cover, "lakes stay");
    let frozen = |x: usize, y: usize| *cold.koppen.get(x, y) == KoppenClass::Ef.id();
    let (w, h) = (cold.koppen.width(), cold.koppen.height());
    let projection = Projection::new(cold.frame.center_lat_deg, cold.frame.center_lon_deg);
    let mut largest_source_m3ps = 0.0_f32;
    for river in &cold.rivers {
        // Lines from a lake start in the lake, beside the first cell of the river.
        let [east_m, north_m, discharge_m3ps] = river.points[0];
        let (lat, lon) = projection.map_to_lat_lon(f64::from(east_m), f64::from(north_m));
        let (x, y) = cold.nearest_cell(lat, lon);
        let thaws = (x.saturating_sub(1)..(x + 2).min(w))
            .flat_map(|x| (y.saturating_sub(1)..(y + 2).min(h)).map(move |y| (x, y)))
            .any(|(x, y)| !frozen(x, y));
        assert!(thaws, "a river starts on ice");
        largest_source_m3ps = largest_source_m3ps.max(discharge_m3ps);
    }
    assert_ne!(cold.rivers, warm.rivers);
    assert!(f64::from(largest_source_m3ps) > 10.0 * faintest_river_m3ps(cold.cell_m));
}

#[test]
fn reopen_region_matches_built_region_exactly() {
    let base = base_region();
    let reopened = reopen_region(&base.snapshot, &base.terrain).expect("reopen region");
    assert_eq!(reopened, base.region);
}

#[test]
fn reopen_region_rejects_bad_terrain() {
    let base = base_region();
    let (snap, saved) = (&base.snapshot, &base.terrain);

    let mut bad_len = saved.clone();
    bad_len.elevation_m.pop();
    assert!(matches!(
        reopen_region(snap, &bad_len),
        Err(EngineError::BufferLengthMismatch { .. })
    ));

    let mut bad_nan = saved.clone();
    bad_nan.elevation_m[0] = f32::NAN;
    assert!(matches!(
        reopen_region(snap, &bad_nan),
        Err(EngineError::NonFiniteValue { .. })
    ));

    let mut bad_cover = saved.clone();
    bad_cover.cover[0] = u8::MAX;
    assert!(matches!(
        reopen_region(snap, &bad_cover),
        Err(EngineError::InvalidProject { .. })
    ));
}

#[test]
fn regions_with_very_long_rivers_survive_saving() {
    use crate::project::{decode_project_archive, encode_project_archive};
    use crate::world_state::{RegionMeta, RegionSpec, SavedRegion, WorldState};

    /// Points of all rivers near a region of a large, wet world.
    const POINTS: usize = 40_000;

    let base = base_region();
    let (mut snap, terrain) = (base.snapshot.clone(), base.terrain.clone());
    (snap.layout.world_w, snap.layout.world_h) = (8_192, 4_096);
    let points: usize = snap.rivers.iter().map(|river| river.points.len()).sum();
    snap.rivers = vec![snap.rivers; POINTS.div_ceil(points)].concat();

    let (cell_m, width, height) = snap.frame_meta();
    let meta = RegionMeta {
        id: "region-1".to_string(),
        spec: RegionSpec {
            name: "Delta".to_string(),
            frame: snap.frame,
            detail: RegionDetail::default(),
            settings: RegionSettings::default(),
            focus: None,
        },
        revision: 1,
        cell_m,
        width,
        height,
        outdated: false,
        realms_meta: None,
    };
    let saved = SavedRegion::from_archive(meta, snap, terrain, None).expect("saved region");
    let world = WorldState::new_procedural("Wet", 32, 16, 1).expect("world");
    let elevation = WorldElevation::new(Grid::from_par_fn(32, 16, |_, _| 1.0).expect("grid"));
    let bytes = encode_project_archive(
        &world.project_manifest(),
        &elevation.expect("elevation"),
        None,
        std::slice::from_ref(&saved),
        None,
    )
    .expect("save");
    let loaded = decode_project_archive(&bytes).expect("a saved project opens again");
    assert_eq!(loaded.regions, [saved]);
}

#[test]
fn snapshots_with_rivers_in_their_header_still_open() {
    let snap = snapshot(frame(3.0, 179.0, 420.0));
    let rivers: Vec<_> = snap
        .rivers
        .iter()
        .map(|river| {
            let points: Vec<_> = river
                .points
                .iter()
                .map(|p| {
                    serde_json::json!({
                        "source": p.source,
                        "bed_m": p.bed_m,
                        "discharge_m3ps": p.discharge_m3ps,
                        "course": format!("{:?}", p.course),
                    })
                })
                .collect();
            serde_json::json!({ "points": points, "ends_inland": river.ends_inland })
        })
        .collect();
    assert_ne!(rivers.len(), 0);
    let mut json = serde_json::to_value(snap.encode_header(0)).expect("header");
    let header = json.as_object_mut().expect("object");
    header.remove("river_bytes");
    header.insert("rivers".to_string(), rivers.into());
    let header: SnapshotHeader = serde_json::from_value(json).expect("old header");
    assert_eq!(header.expected_river_bytes().expect("size"), None);
    let opened = RegionSnapshot::from_archive(header, &snap.encode_rasters(), None);
    assert_eq!(opened.expect("snapshot"), snap);
}

#[test]
fn damaged_rivers_are_reported() {
    let snap = snapshot(frame(3.0, 179.0, 420.0));
    let (rasters, rivers) = (snap.encode_rasters(), snap.encode_rivers());
    let open = |rivers: &[u8]| {
        RegionSnapshot::from_archive(snap.encode_header(rivers.len()), &rasters, Some(rivers))
    };
    assert_eq!(open(&rivers).expect("snapshot"), snap);
    let mut not_a_number = rivers.clone();
    not_a_number[5..13].copy_from_slice(&f64::NAN.to_le_bytes());
    for damaged in [&rivers[..rivers.len() - 1], &not_a_number] {
        let result = open(damaged);
        assert!(matches!(result, Err(EngineError::InvalidProject { .. })));
    }
}
