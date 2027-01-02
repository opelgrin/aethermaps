//! `realms-preview`: cities, routes, provinces, and realms of simulated worlds, with key figures.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use aether_engine::realms::{
    City, NO_PROVINCE, PoliticalMap, ProvinceFinder, RealmEdits, RealmSettings, RealmTimings,
    RealmWorld, RouteLevel, RouteWay, SiteKind, TravelConfig, generate_realms,
};
use aether_engine::{
    D8_OFFSETS, DEFAULT_EDIT_HEIGHT, DEFAULT_EDIT_WIDTH, Grid, PlanetParams, SimConfig,
    WorldElevation, WorldSimOptions,
};
use anyhow::{Context, Result, ensure};
use clap::Args;
use serde::Serialize;

use crate::atlas::realms::{RealmLayer, RealmMaps, View, render_realm_atlas, render_realm_map};
use crate::region_preview::PreviewWorld;
use crate::{WorldRun, run_world};

#[derive(Debug, Args)]
pub(crate) struct RealmsPreviewArgs {
    /// Output directory for maps and report.json.
    #[arg(long, default_value = "target/agent-reports/realms-preview")]
    out: PathBuf,
    /// Worlds to fill; without it, Earth, the three fantasy worlds, and a world of plates.
    #[arg(long = "world", value_enum)]
    worlds: Vec<PreviewWorld>,
    /// Seed of the worlds.
    #[arg(long)]
    world_seed: Option<u64>,
    /// Number of variations of each world.
    #[arg(long, default_value_t = 1)]
    seeds: u64,
    /// First variation.
    #[arg(long, default_value_t = 1)]
    first_seed: u64,
    /// Edit grid width; the height is half of it.
    #[arg(long, default_value_t = DEFAULT_EDIT_WIDTH)]
    edit_width: usize,
    /// Compare 1024, 2048, and 4096 columns.
    #[arg(long, conflicts_with = "edit_width")]
    resolutions: bool,
    /// Close-up as `lat,lon,width_deg`; may be repeated.
    #[arg(long = "view", allow_hyphen_values = true, value_parser = parse_view)]
    views: Vec<View>,
    /// Also write every layer as a map of this width.
    #[arg(long)]
    full: Option<u32>,
    #[command(flatten)]
    settings: SettingsArgs,
    /// Directory containing Earth reference fixtures.
    #[arg(long, default_value = "fixtures")]
    fixtures: PathBuf,
}

#[derive(Debug, Args)]
struct SettingsArgs {
    /// How many people the land feeds, relative to the default.
    #[arg(long, default_value_t = RealmSettings::default().population)]
    population: f32,
    /// Usual travel time between neighbouring cities on land (`days`).
    #[arg(long, default_value_t = RealmSettings::default().city_spacing_days)]
    city_spacing_days: f32,
    /// Number of realms.
    #[arg(long)]
    realms: Option<u32>,
    /// Share of the land in provinces that no realm claims.
    #[arg(long, default_value_t = RealmSettings::default().wilderness)]
    wilderness: f32,
}

fn parse_view(text: &str) -> Result<View, String> {
    let numbers: Vec<f64> = text
        .split(',')
        .map(|part| part.trim().parse::<f64>().map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    let [lat_deg, lon_deg, span_deg] = numbers[..] else {
        return Err("expected lat,lon,width_deg".to_string());
    };
    Ok(View::Flat {
        lat_deg,
        lon_deg,
        span_deg,
    })
}

/// Key figures of one political map.
#[derive(Debug, Serialize)]
struct RealmReport {
    name: String,
    /// Everyone that the land feeds, in provinces or not.
    people_million: f64,
    cities: usize,
    largest_city: f64,
    median_city: f64,
    sites: BTreeMap<SiteKind, usize>,
    routes: BTreeMap<String, usize>,
    /// Groups of cities without a route between them.
    networks: usize,
    /// Share of all cities in the largest group.
    largest_network_share: f64,
    provinces: usize,
    /// Mean and maximum number of cities inside one province.
    cities_per_province: (f64, usize),
    provinces_median_km2: f64,
    /// Share of dry land in provinces.
    provinced_land_share: f64,
    /// How often the two banks of a great river lie in different provinces, and how often two
    /// places equally far apart on any land do.
    divided: (f64, f64),
    realms: usize,
    /// Number of imperial overlords (realms with vassals) and total vassal realms.
    empires_and_vassals: (usize, usize),
    /// Provinces of the largest realm, and of the median one.
    realm_sizes: (usize, usize),
    /// Border lines, and their points.
    borders: (usize, usize),
    /// Length of the rivers that borders follow (`km`).
    borders_on_rivers_km: f64,
    /// Parallels where borders disagree on the province between them, and cities outside their
    /// province. Both must be zero.
    border_faults: (usize, usize),
    /// Boat legs with an endpoint that is not a port, and boat legs whose interior touches dry land.
    boat_faults: (usize, usize),
    timings: RealmTimings,
    /// Share of the 30 largest cities that are also among the 60 largest at the coarsest one.
    shared_cities: Option<f64>,
}

pub(crate) fn run(args: &RealmsPreviewArgs) -> Result<()> {
    ensure!(args.seeds > 0, "--seeds must be at least 1");
    fs::create_dir_all(&args.out)
        .with_context(|| format!("failed to create {}", args.out.display()))?;
    let worlds = if args.worlds.is_empty() {
        vec![
            PreviewWorld::Earth,
            PreviewWorld::Cordillera,
            PreviewWorld::Supercontinent,
            PreviewWorld::Archipelago,
            PreviewWorld::Plates,
        ]
    } else {
        args.worlds.clone()
    };
    let widths = if args.resolutions {
        vec![1_024, 2_048, 4_096]
    } else {
        vec![args.edit_width]
    };
    let mut reports = Vec::new();
    for world in worlds {
        let mut coarsest: BTreeMap<u64, Vec<City>> = BTreeMap::new();
        for &width in &widths {
            let run = simulate(world, width, args)?;
            for seed in args.first_seed..args.first_seed + args.seeds {
                let map = fill(&run, seed, &args.settings)?;
                let name = if widths.len() > 1 {
                    format!("{}_s{seed}_{width}", world.slug())
                } else {
                    format!("{}_s{seed}", world.slug())
                };
                let mut report = describe(&name, &run, &map);
                if let Some(cities) = coarsest.get(&seed) {
                    report.shared_cities = Some(shared_cities(&map.cities, cities));
                }
                print_report(&report, &run, &map, world);
                write_maps(&run, &map, &name, args)?;
                coarsest.entry(seed).or_insert(map.cities);
                reports.push(report);
            }
        }
    }
    let path = args.out.join("report.json");
    fs::write(&path, serde_json::to_vec_pretty(&reports)?)
        .with_context(|| format!("failed to write {}", path.display()))
}

fn simulate(world: PreviewWorld, width: usize, args: &RealmsPreviewArgs) -> Result<WorldRun> {
    let size = (width, width * DEFAULT_EDIT_HEIGHT / DEFAULT_EDIT_WIDTH);
    let mut elevation = world.load(args.world_seed, size, &args.fixtures)?;
    if elevation.width() != size.0 {
        // Earth comes in one size only.
        let source = elevation.sculpted_grid();
        let frame = Grid::new(size.0, size.1, 0_u8)?;
        elevation = WorldElevation::new(Grid::from_par_fn(size.0, size.1, |x, y| {
            source.sample_bicubic(frame.lat_deg(y), frame.lon_deg(x))
        })?)?;
    }
    let options = WorldSimOptions::new(SimConfig::default());
    run_world(
        Instant::now(),
        &elevation,
        &PlanetParams::default(),
        &options,
    )
}

fn fill(run: &WorldRun, seed: u64, args: &SettingsArgs) -> Result<PoliticalMap> {
    let settings = RealmSettings {
        population: args.population,
        city_spacing_days: args.city_spacing_days,
        realms: args.realms,
        wilderness: args.wilderness,
        seed,
    };
    let world = RealmWorld {
        elevation_m: &run.edit,
        surface_elevation_m: run.climate_elev_m(),
        hydrology: &run.hydro,
        climate: &run.climate,
        params: &PlanetParams::default(),
    };
    Ok(generate_realms(&world, &settings, &RealmEdits::default())?)
}

fn write_maps(
    run: &WorldRun,
    political: &PoliticalMap,
    name: &str,
    args: &RealmsPreviewArgs,
) -> Result<()> {
    let maps = RealmMaps {
        elevation_m: &run.edit,
        hydrology: &run.hydro,
        political,
    };
    let title = name.to_uppercase().replace('_', " ");
    render_realm_atlas(
        maps,
        1_024,
        &title,
        &args.out.join(format!("{name}_atlas.png")),
    )?;
    for (i, &view) in args.views.iter().enumerate() {
        for layer in [RealmLayer::Routes, RealmLayer::Realms] {
            let file = format!("{name}_view{}_{}.png", i + 1, layer.slug());
            render_realm_map(maps, layer, view, 1_600, &title, &args.out.join(file))?;
        }
    }
    if let Some(width) = args.full {
        for layer in RealmLayer::ALL {
            let path = args.out.join(format!("{name}_{}.png", layer.slug()));
            render_realm_map(maps, layer, View::WORLD, width, &title, &path)?;
        }
    }
    Ok(())
}

fn describe(name: &str, run: &WorldRun, map: &PoliticalMap) -> RealmReport {
    let mut sizes: Vec<f64> = map.cities.iter().map(|c| c.population).collect();
    sizes.sort_unstable_by(f64::total_cmp);
    let mut areas: Vec<f64> = map.provinces.iter().map(|p| p.area_km2).collect();
    areas.sort_unstable_by(f64::total_cmp);
    let mut realm_sizes: Vec<usize> = map
        .realms
        .iter()
        .map(|r| {
            map.provinces
                .iter()
                .filter(|p| p.realm == Some(r.id))
                .count()
        })
        .collect();
    realm_sizes.sort_unstable();
    let middle = |v: &[f64]| v.get(v.len() / 2).copied().unwrap_or(0.0);
    let mut sites = BTreeMap::new();
    for city in &map.cities {
        *sites.entry(city.site).or_default() += 1;
    }
    let mut routes = BTreeMap::new();
    for route in &map.routes {
        let label = match (route.way, route.level) {
            (RouteWay::Road, RouteLevel::Main) => "MainRoad",
            (RouteWay::Road, RouteLevel::Common) => "Road",
            (RouteWay::Road, RouteLevel::Minor) => "Track",
            (RouteWay::Boat, RouteLevel::Main) if route.is_pure_river() => "MainRiver",
            (RouteWay::Boat, _) if route.is_pure_river() => "River",
            (RouteWay::Boat, RouteLevel::Main) => "MainSea",
            (RouteWay::Boat, _) => "Sea",
        };
        *routes.entry(label.to_string()).or_default() += 1;
    }
    let networks = network_sizes(map);
    let (mut land_km2, mut provinced_km2) = (0.0, 0.0);
    for (i, &elev_m) in run.edit.as_slice().iter().enumerate() {
        if elev_m >= 0.0 && run.hydro.lake_mask.as_slice()[i] == 0 {
            let km2 = run.edit.cell_area_m2(i / run.edit.width()) * 1.0e-6;
            land_km2 += km2;
            if map.province_of.as_slice()[i] != NO_PROVINCE {
                provinced_km2 += km2;
            }
        }
    }
    let mut cities_in_prov: BTreeMap<u32, usize> = BTreeMap::new();
    for city in &map.cities {
        *cities_in_prov.entry(city.province).or_default() += 1;
    }
    let max_cities_in_prov = cities_in_prov.values().copied().max().unwrap_or(0);
    let mean_cities_in_prov = map.cities.len() as f64 / map.provinces.len().max(1) as f64;
    let vassals = map.realms.iter().filter(|r| r.overlord.is_some()).count();
    let empires: std::collections::BTreeSet<u32> =
        map.realms.iter().filter_map(|r| r.overlord).collect();
    RealmReport {
        name: name.to_string(),
        people_million: people_million(map, |_, _| true),
        cities: map.cities.len(),
        largest_city: sizes.last().copied().unwrap_or(0.0),
        median_city: middle(&sizes),
        sites,
        routes,
        networks: networks.len(),
        largest_network_share: networks.iter().max().copied().unwrap_or(0) as f64
            / map.cities.len().max(1) as f64,
        provinces: map.provinces.len(),
        cities_per_province: (mean_cities_in_prov, max_cities_in_prov),
        provinces_median_km2: middle(&areas),
        provinced_land_share: provinced_km2 / land_km2.max(1.0),
        divided: divided_shares(run, map),
        realms: map.realms.len(),
        empires_and_vassals: (empires.len(), vassals),
        realm_sizes: (
            realm_sizes.last().copied().unwrap_or(0),
            realm_sizes.get(realm_sizes.len() / 2).copied().unwrap_or(0),
        ),
        borders: (
            map.borders.len(),
            map.borders.iter().map(|b| b.line.len()).sum(),
        ),
        borders_on_rivers_km: borders_on_rivers_km(run, map),
        border_faults: border_faults(map),
        boat_faults: boat_faults(run, map),
        timings: map.timings,
        shared_cities: None,
    }
}

/// Length of the rivers that the app draws with another province right across the line (`km`).
fn borders_on_rivers_km(run: &WorldRun, map: &PoliticalMap) -> f64 {
    /// Distance from the river line at which the two banks are compared (`deg`), about 2 km.
    const OFFSET_DEG: f64 = 0.02;
    let finder = ProvinceFinder::new(&map.borders);
    let least_m3ps = TravelConfig::default().navigable_m3ps;
    let network = run
        .hydro
        .extract_river_polylines(&run.edit_classes.koppen, least_m3ps);
    let pairs = network.polylines.iter().flat_map(|p| p.vertices.windows(2));
    pairs
        .map(|pair| {
            let [a, b] = [pair[0], pair[1]].map(|v| (f64::from(v[1]), f64::from(v[0])));
            let middle = (f64::midpoint(a.0, b.0), f64::midpoint(a.1, b.1));
            let narrow = middle.0.to_radians().cos();
            let (north, east) = (b.0 - a.0, narrow * (b.1 - a.1));
            let deg = north.hypot(east).max(f64::MIN_POSITIVE);
            let bank = |side: f64| {
                let off = side * OFFSET_DEG / deg;
                finder.at(middle.0 - off * east, middle.1 + off * north / narrow)
            };
            if bank(1.0) == bank(-1.0) {
                0.0
            } else {
                deg.to_radians() * 6_371.0
            }
        })
        .sum()
}

/// Parallels where borders disagree on the province between them, and cities outside theirs.
fn border_faults(map: &PoliticalMap) -> (usize, usize) {
    let finder = ProvinceFinder::new(&map.borders);
    let rows = map.province_of.height();
    let torn = (0..rows).filter(|&y| !finder.row(map.province_of.lat_deg(y)).is_consistent());
    let lost = map
        .cities
        .iter()
        .filter(|c| finder.at(c.lat_deg, c.lon_deg) != Some(c.province));
    (torn.count(), lost.count())
}

fn boat_faults(run: &WorldRun, map: &PoliticalMap) -> (usize, usize) {
    let elev = run.edit.as_slice();
    let lakes = run.hydro.lake_mask.as_slice();
    let q = run.hydro.discharge_m3ps.as_slice();
    let nav = TravelConfig::default().navigable_m3ps;
    let (w, _) = (run.edit.width(), run.edit.height());
    let dy_m = run.edit.dy_m();
    let city_by_id: BTreeMap<u32, &City> = map.cities.iter().map(|c| (c.id, c)).collect();
    let mut non_port = 0;
    let mut dry_interior = 0;
    for route in map.routes.iter().filter(|r| r.way == RouteWay::Boat) {
        if route
            .cities
            .iter()
            .any(|id| !city_by_id.get(id).is_some_and(|c| c.is_port))
        {
            non_port += 1;
        }
        // Check interior vertices across merged polar column width so rivers inside merged
        // high-latitude travel cells are recognized accurately.
        let n = route.line.len();
        if n > 4 {
            let dry = route.line[2..n - 2].iter().any(|&[lat, lon]| {
                let (x, y) = run.edit.nearest_cell(f64::from(lat), f64::from(lon));
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "polar merge span is bounded by grid width"
                )]
                let half_span =
                    ((dy_m / run.edit.dx_m(y).max(1.0)).ceil() as isize).min((w / 2).cast_signed());
                let x0 = x.cast_signed();
                let mut found = false;
                for dx in -half_span..=half_span {
                    let wx = (x0 + dx).rem_euclid(w.cast_signed()).cast_unsigned();
                    let i = y * w + wx;
                    if elev[i] < 0.0 || lakes[i] != 0 || q[i] >= nav {
                        found = true;
                        break;
                    }
                }
                !found
            });
            if dry {
                dry_interior += 1;
            }
        }
    }
    (non_port, dry_interior)
}

/// Shares of great rivers and of all land with another province on either side at a fixed
/// physical offset (~40 km to each side) so the diagnostic stays comparable across resolutions.
fn divided_shares(run: &WorldRun, map: &PoliticalMap) -> (f64, f64) {
    /// Discharge of a great river (`m³/s`); the Rhine carries about 2300.
    const GREAT_RIVER_M3PS: f32 = 2_000.0;
    /// Half-width across which the two banks are compared (`km`).
    const OFFSET_KM: f64 = 40.0;
    let (w, h) = (run.edit.width(), run.edit.height());
    let cell_km = std::f64::consts::PI * 6_371.0 / h as f64;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "40 km is only a handful of cells at every edit resolution"
    )]
    let reach = (OFFSET_KM / cell_km).round().max(1.0) as isize;
    let mut counts = [(0_u32, 0_u32); 2];
    let margin = reach.cast_unsigned();
    for y in margin..h.saturating_sub(margin) {
        for x in 0..w {
            let flow = *run.hydro.flow_dir.get(x, y);
            if usize::from(flow) >= D8_OFFSETS.len() {
                continue;
            }
            // A quarter turn from the way the water flows.
            let (dx, dy) = D8_OFFSETS[usize::from(flow + 2) % D8_OFFSETS.len()];
            let side = |sign: isize| {
                let at = (
                    x.cast_signed() + sign * reach * dx,
                    y.cast_signed() + sign * reach * dy,
                );
                *map.province_of.get_wrapped(at.0, at.1)
            };
            let (left, right) = (side(-1), side(1));
            if left == NO_PROVINCE || right == NO_PROVINCE {
                continue;
            }
            let is_river = *run.hydro.discharge_m3ps.get(x, y) >= GREAT_RIVER_M3PS;
            for (count, counts_here) in counts.iter_mut().zip([is_river, true]) {
                count.0 += u32::from(counts_here && left != right);
                count.1 += u32::from(counts_here);
            }
        }
    }
    let [river, land] = counts.map(|(divided, all)| f64::from(divided) / f64::from(all.max(1)));
    (river, land)
}

/// Number of cities in each group that routes connect.
fn network_sizes(map: &PoliticalMap) -> Vec<usize> {
    let index: BTreeMap<u32, usize> = map.cities.iter().map(|c| c.id).zip(0..).collect();
    let mut near = vec![Vec::new(); map.cities.len()];
    for route in &map.routes {
        let [a, b] = route.cities.map(|id| index[&id]);
        near[a].push(b);
        near[b].push(a);
    }
    let mut seen = vec![false; near.len()];
    let mut sizes = Vec::new();
    for start in 0..near.len() {
        let mut stack = vec![start];
        let mut size = 0;
        while let Some(city) = stack.pop() {
            if !std::mem::replace(&mut seen[city], true) {
                size += 1;
                stack.extend(&near[city]);
            }
        }
        if size > 0 {
            sizes.push(size);
        }
    }
    sizes
}

/// People (millions) in the places that `inside` accepts by latitude and longitude.
fn people_million(map: &PoliticalMap, inside: impl Fn(f64, f64) -> bool) -> f64 {
    let grid = &map.people_per_km2;
    let mut total = 0.0;
    for y in 0..grid.height() {
        let km2 = grid.cell_area_m2(y) * 1.0e-6;
        for x in 0..grid.width() {
            if inside(grid.lat_deg(y), grid.lon_deg(x)) {
                total += f64::from(*grid.get(x, y)) * km2;
            }
        }
    }
    total * 1.0e-6
}

/// Share of the 30 largest cities in `fine` with one of the 60 largest in `coarse` within 150 km.
/// Any city would be too easy to find, since cities are only about twice as far apart.
fn shared_cities(fine: &[City], coarse: &[City]) -> f64 {
    let largest = |cities: &[City], count: usize| {
        let mut sorted = cities.to_vec();
        sorted.sort_unstable_by(|a, b| b.population.total_cmp(&a.population));
        sorted.truncate(count);
        sorted
    };
    let (fine, coarse) = (largest(fine, 30), largest(coarse, 60));
    let near = |a: &City, b: &City| {
        let [(sin_a, cos_a), (sin_b, cos_b)] =
            [a.lat_deg, b.lat_deg].map(|lat| lat.to_radians().sin_cos());
        let cos_lon = (a.lon_deg - b.lon_deg).to_radians().cos();
        let angle = (sin_a * sin_b + cos_a * cos_b * cos_lon).clamp(-1.0, 1.0);
        angle.acos() * 6_371.0 <= 150.0
    };
    let shared = fine.iter().filter(|a| coarse.iter().any(|b| near(a, b)));
    shared.count() as f64 / fine.len().max(1) as f64
}

fn print_report(report: &RealmReport, run: &WorldRun, map: &PoliticalMap, world: PreviewWorld) {
    let t = &report.timings;
    println!(
        "{} ({} columns): great rivers divide {:.0}% (land {:.0}%), {:.0} M people, {} cities (largest {:.0} k, median {:.0} k), {} networks (largest {:.0}%), {} provinces ({:.1} cities/prov, max {}, median {:.0} k km2 on {:.0}% of land), {} realms ({} empires, {} vassals; largest {}, median {})",
        report.name,
        run.edit.width(),
        100.0 * report.divided.0,
        100.0 * report.divided.1,
        report.people_million,
        report.cities,
        report.largest_city * 1.0e-3,
        report.median_city * 1.0e-3,
        report.networks,
        100.0 * report.largest_network_share,
        report.provinces,
        report.cities_per_province.0,
        report.cities_per_province.1,
        report.provinces_median_km2 * 1.0e-3,
        100.0 * report.provinced_land_share,
        report.realms,
        report.empires_and_vassals.0,
        report.empires_and_vassals.1,
        report.realm_sizes.0,
        report.realm_sizes.1,
    );
    println!("  {:?}\n  {:?}", report.sites, report.routes);
    println!(
        "  habitability {:.0} ms, settlements {:.0} ms, routes {:.0} ms, provinces {:.0} ms, realms {:.0} ms, borders {:.0} ms",
        t.habitability_ms, t.settlements_ms, t.routes_ms, t.provinces_ms, t.realms_ms, t.borders_ms
    );
    println!(
        "  {} border lines with {} points, {:.0} km on rivers; {} torn parallels, {} cities outside their province; {} non-port boat ends, {} dry boat interiors",
        report.borders.0,
        report.borders.1,
        report.borders_on_rivers_km,
        report.border_faults.0,
        report.border_faults.1,
        report.boat_faults.0,
        report.boat_faults.1
    );
    if let Some(shared) = report.shared_cities {
        println!(
            "  {:.0}% of the 30 largest cities also at 1024 columns",
            100.0 * shared
        );
    }
    if world == PreviewWorld::Earth {
        print_earth(map);
    }
}

/// People in well-known parts of Earth, to compare with history.
fn print_earth(map: &PoliticalMap) {
    /// Name, south, north, west, and east (`deg`).
    const PLACES: [(&str, f64, f64, f64, f64); 14] = [
        ("india", 6.0, 32.0, 68.0, 91.0),
        ("china", 20.0, 42.0, 100.0, 123.0),
        ("southeast asia", -11.0, 20.0, 92.0, 155.0),
        ("europe", 36.0, 60.0, -10.0, 40.0),
        ("siberia", 50.0, 75.0, 60.0, 180.0),
        ("nile", 20.0, 31.5, 29.0, 34.0),
        ("sahara", 18.0, 28.0, -12.0, 28.0),
        ("africa south of it", -35.0, 18.0, -18.0, 52.0),
        ("congo", -5.0, 5.0, 15.0, 30.0),
        ("north america", 15.0, 75.0, -170.0, -55.0),
        ("south america", -56.0, 12.0, -82.0, -34.0),
        ("amazon", -10.0, 2.0, -72.0, -50.0),
        ("australia", -44.0, -11.0, 112.0, 154.0),
        ("antarctica", -90.0, -60.0, -180.0, 180.0),
    ];
    let shares = PLACES.map(|(name, south, north, west, east)| {
        let people = people_million(map, |lat, lon| {
            (south..north).contains(&lat) && (west..east).contains(&lon)
        });
        format!("{name} {people:.1}")
    });
    println!("  millions: {}", shares.join(", "));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_are_parsed() {
        assert!(matches!(
            parse_view("-12.5, 179, 40"),
            Ok(View::Flat {
                lat_deg,
                lon_deg,
                span_deg,
            }) if (lat_deg + 12.5).abs() < f64::EPSILON
                && (lon_deg - 179.0).abs() < f64::EPSILON
                && (span_deg - 40.0).abs() < f64::EPSILON
        ));
        for bad in ["1,2", "1,2,3,4", "bad,0,10"] {
            assert!(parse_view(bad).is_err(), "expected error for {bad:?}");
        }
    }
}
