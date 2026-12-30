use std::sync::OnceLock;

use super::*;
use crate::climate::{NoopObserver, SimClimate, SimConfig};
use crate::climate_25d::moisture::OrographicBudget;
use crate::climate_25d::simulate_climate;
use crate::hydrology::{
    HydrologyConfig, HydrologyMaps, WaterBalanceGrids, route_hydrology_from_water_balance,
};
use crate::noise::SphericalNoise;
use crate::{Biome, PlanetParams, WorldElevation};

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
    let world = world();
    RegionSnapshot::take(
        frame,
        &world.elevation_m,
        &world.hydrology,
        &world.climate(),
    )
    .expect("snapshot")
}

fn region(frame: RegionFrame, variation: u64) -> Region {
    let settings = RegionSettings {
        variation,
        ..RegionSettings::default()
    };
    generate_region(&snapshot(frame), settings, |_| Ok(())).expect("region")
}

#[test]
fn regions_agree_with_the_world_across_the_date_line_and_at_a_pole() {
    for frame in [frame(3.0, 179.0, 1_100.0), frame(88.0, 20.0, 1_100.0)] {
        let snapshot = snapshot(frame);
        let region =
            generate_region(&snapshot, RegionSettings::default(), |_| Ok(())).expect("region");
        assert!(region.elevation_m.as_slice().iter().all(|e| e.is_finite()));
        let checks = region.check(&snapshot);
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
}

#[test]
fn overlapping_regions_share_coasts_and_main_rivers() {
    let first = region(frame(3.0, 179.0, 420.0), 1);
    let second = region(frame(4.0, -179.5, 600.0), 2);
    let overlap = first.check_overlap(&second, 600.0, 4_000.0);
    assert!(overlap.cells > 100_000);
    assert!(overlap.coast_mismatch_share < 0.005, "{overlap:?}");
    assert!(overlap.river_mismatch_share < 0.05, "{overlap:?}");
}

#[test]
fn equal_settings_give_equal_regions_and_variations_differ() {
    let place = frame(3.0, 179.0, 420.0);
    let first = region(place, 1);
    assert_eq!(first, region(place, 1));
    assert_ne!(first.elevation_m, region(place, 2).elevation_m);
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
    let covered: u32 = cells.iter().map(|&c| u32::from(c == cover as u8)).sum();
    f64::from(covered) / cells.len() as f64
}

#[test]
fn climate_shapes_lakes() {
    let cold = region_in(400.0, 500.0, 100.0);
    let warm = region_in(1_500.0, 500.0, 1_000.0);
    let desert = region_in(1_800.0, 2.0, 2_000.0);
    let lakes = |region: &Region| share(region, Cover::Lake);
    assert!(lakes(&cold) > 0.005, "{}", lakes(&cold));
    assert!(lakes(&cold) > 3.0 * lakes(&warm), "{}", lakes(&warm));
    assert!(share(&desert, Cover::Pan) > 0.001);
    assert!(share(&warm, Cover::Pan) < 0.0001);
    assert!(lakes(&desert) <= lakes(&warm));
    assert!(share(&cold, Cover::Marsh) > 0.005);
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
    let region = region(frame(3.0, 179.0, 1_020.0), 0);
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
    let mean = |map: &Grid<f32>| mean_over(&region, map, |_| true);
    assert!((mean(&region.annual_temp_c) - mean(&temp_c)).abs() < 0.3);
    let rain_ratio = mean(&region.annual_precip_mm) / mean(&precip_mm);
    assert!((rain_ratio - 1.0).abs() < 0.03, "{rain_ratio}");
    // Both sides are at least 300 m apart, which makes 1.95 °C.
    let middle_m = to_f32(mean(&region.elevation_m));
    let high = mean_over(&region, &region.annual_temp_c, |e| e > middle_m + 150.0);
    let low = mean_over(&region, &region.annual_temp_c, |e| e < middle_m - 150.0);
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
        .filter(|&i| region.cover.as_slice()[i] == Cover::Land as u8)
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
    let region = region_in(400.0, 500.0, 100.0);
    let (w, h) = (region.cover.width(), region.cover.height());
    let height = |x: usize, y: usize| *region.elevation_m.get(x, y);
    let trapped = (1..h - 1)
        .flat_map(|y| (1..w - 1).map(move |x| (x, y)))
        .filter(|&(x, y)| Cover::has_rivers(*region.cover.get(x, y)))
        .filter(|&(x, y)| {
            (0..9).all(|k| k == 4 || height(x + k % 3 - 1, y + k / 3 - 1) > height(x, y))
        })
        .count();
    assert_eq!(trapped, 0);
}

#[test]
fn covers_match_heights() {
    let region = region(frame(3.0, 179.0, 1_020.0), 0);
    for (&cover, &e) in region
        .cover
        .as_slice()
        .iter()
        .zip(region.elevation_m.as_slice())
    {
        assert_eq!(cover == Cover::Sea as u8, e < 0.0, "cover {cover} at {e} m");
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
