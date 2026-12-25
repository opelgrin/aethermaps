//! `tectonics-preview`: contact sheets and shape metrics for plate-tectonic layouts.

use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use aether_engine::tectonics::{Archetype, LayoutMaps, Province, TectonicParams, TectonicWorld};
use aether_engine::{DEFAULT_EDIT_HEIGHT, DEFAULT_EDIT_WIDTH, Grid};
use anyhow::{Context, Result, ensure};
use clap::Args;
use serde::Serialize;

use crate::atlas::tectonics::{
    LayoutView, SheetKind, SheetPanel, render_pole_sheet, render_resolution_sheet, render_sheet,
};

mod climate;
mod relief;

/// Smallest share of the globe that counts as a continent (Australia covers about 1.5%).
const CONTINENT_MIN_FRACTION: f64 = 0.01;

#[derive(Debug, Args)]
pub(crate) struct TectonicsPreviewArgs {
    /// Output directory for contact sheets, layouts, and report.json.
    #[arg(long, default_value = "target/agent-reports/tectonics-preview")]
    out: PathBuf,
    /// Archetype slug, or `all`.
    #[arg(long, default_value = "all")]
    archetype: String,
    /// Number of consecutive layout seeds per archetype.
    #[arg(long, default_value_t = 12)]
    seeds: u64,
    /// First layout seed.
    #[arg(long, default_value_t = 1)]
    first_seed: u64,
    /// Raster width.
    #[arg(long, default_value_t = DEFAULT_EDIT_WIDTH)]
    width: usize,
    /// Raster height.
    #[arg(long, default_value_t = DEFAULT_EDIT_HEIGHT)]
    height: usize,
    /// Override the archetype's ocean share.
    #[arg(long)]
    ocean: Option<f32>,
    /// Also build finished terrain (mountains, rivers, flooding) for every seed.
    #[arg(long)]
    relief: bool,
    /// Also simulate the climate of the first seed (and of a noise world) and write atlases.
    #[arg(long)]
    climate: bool,
    /// Also compare the first seed at 1024, 2048, and 4096 columns.
    #[arg(long)]
    resolutions: bool,
}

/// Shape metrics of one world.
#[derive(Debug, Serialize)]
struct WorldMetrics {
    archetype: &'static str,
    seed: u64,
    ocean_fraction: f64,
    sea_level_crust_km: f64,
    plates: usize,
    /// Landmasses covering at least 1% of the globe.
    continents: usize,
    /// Smaller landmasses.
    islands: usize,
    /// Largest landmass as a share of all land.
    largest_share: f64,
    /// Water cut off from the main ocean, as a share of the globe.
    inland_sea_fraction: f64,
    /// Share of land in each province.
    province_shares: Vec<(&'static str, f64)>,
    layout_ms: f64,
    raster_ms: f64,
}

struct Rendered {
    world: TectonicWorld,
    maps: LayoutMaps,
    metrics: WorldMetrics,
}

pub(crate) fn run(args: &TectonicsPreviewArgs) -> Result<()> {
    ensure!(args.seeds > 0, "--seeds must be at least 1");
    fs::create_dir_all(&args.out)
        .with_context(|| format!("failed to create {}", args.out.display()))?;
    let archetypes: Vec<Archetype> = Archetype::ALL
        .into_iter()
        .filter(|a| args.archetype == "all" || args.archetype == a.slug())
        .collect();
    ensure!(
        !archetypes.is_empty(),
        "unknown archetype `{}`",
        args.archetype
    );

    if args.relief {
        relief::print_yardsticks()?;
    }
    if args.climate {
        climate::preview_noise(&args.out)?;
    }
    let mut report = Vec::new();
    for archetype in archetypes {
        let rendered = (args.first_seed..args.first_seed + args.seeds)
            .map(|seed| render(archetype, seed, args))
            .collect::<Result<Vec<_>>>()?;
        write_sheets(archetype, &rendered, args)?;
        for r in &rendered {
            print_metrics(&r.metrics);
        }
        if args.resolutions {
            compare_resolutions(archetype, &rendered[0].world, args)?;
        }
        let first = &rendered[0];
        let mut first_levels = None;
        if args.relief {
            let worlds: Vec<_> = rendered
                .iter()
                .map(|r| (r.metrics.seed, &r.world))
                .collect();
            first_levels = relief::preview(archetype.slug(), &worlds, args.resolutions, &args.out)?;
        }
        if args.climate {
            let mut levels = first_levels.map_or_else(|| first.world.build_relief(), Ok)?;
            levels.truncate(if args.resolutions { levels.len() } else { 1 });
            climate::preview(archetype.slug(), first.metrics.seed, levels, &args.out)?;
        }
        report.extend(rendered.into_iter().map(|r| r.metrics));
    }
    let path = args.out.join("report.json");
    fs::write(&path, serde_json::to_vec_pretty(&report)?)
        .with_context(|| format!("failed to write {}", path.display()))
}

fn render(archetype: Archetype, seed: u64, args: &TectonicsPreviewArgs) -> Result<Rendered> {
    let defaults = archetype.params();
    let params = TectonicParams {
        layout_seed: seed,
        detail_seed: seed,
        ocean_fraction: args.ocean.unwrap_or(defaults.ocean_fraction),
        ..defaults
    };
    let start = Instant::now();
    let world = TectonicWorld::generate(&params)?;
    let layout_ms = start.elapsed().as_secs_f64() * 1e3;
    let start = Instant::now();
    let maps = world.rasterize(args.width, args.height)?;
    let raster_ms = start.elapsed().as_secs_f64() * 1e3;
    let metrics = measure(archetype, seed, &world, &maps, (layout_ms, raster_ms));
    Ok(Rendered {
        world,
        maps,
        metrics,
    })
}

fn write_sheets(
    archetype: Archetype,
    rendered: &[Rendered],
    args: &TectonicsPreviewArgs,
) -> Result<()> {
    let slug = archetype.slug();
    let panels: Vec<SheetPanel<LayoutView<'_>>> = rendered
        .iter()
        .map(|r| {
            let m = &r.metrics;
            SheetPanel {
                content: LayoutView {
                    world: &r.world,
                    maps: &r.maps,
                },
                title: format!("SEED {}", m.seed),
                caption: format!(
                    "OCEAN {:.0}% | {} CONTINENTS | {} ISLANDS | LARGEST {:.0}% | INLAND SEA {:.1}%",
                    m.ocean_fraction * 100.0,
                    m.continents,
                    m.islands,
                    m.largest_share * 100.0,
                    m.inland_sea_fraction * 100.0
                ),
            }
        })
        .collect();
    for (kind, name) in [
        (SheetKind::Coasts, "coasts"),
        (SheetKind::Provinces, "provinces"),
        (SheetKind::Plates, "plates"),
    ] {
        let title = format!("{slug} / {name}");
        render_sheet(
            kind,
            &title,
            &panels,
            &args.out.join(format!("{slug}_{name}.png")),
        )?;
    }
    let poles = args.out.join(format!("{slug}_poles.png"));
    render_pole_sheet(&format!("{slug} / poles"), &panels, &poles)?;
    let layout = args.out.join(format!("{slug}_layout.json"));
    fs::write(
        &layout,
        serde_json::to_vec_pretty(rendered[0].world.layout())?,
    )
    .with_context(|| format!("failed to write {}", layout.display()))
}

fn print_metrics(m: &WorldMetrics) {
    println!(
        "{:<12} seed {:>3}  ocean {:.3}  sea-level crust {:.1} km  plates {:>2}  continents {:>2}  islands {:>3}  largest {:.2}  inland sea {:.3}  layout {:.0} ms  raster {:.0} ms",
        m.archetype,
        m.seed,
        m.ocean_fraction,
        m.sea_level_crust_km,
        m.plates,
        m.continents,
        m.islands,
        m.largest_share,
        m.inland_sea_fraction,
        m.layout_ms,
        m.raster_ms
    );
}

fn measure(
    archetype: Archetype,
    seed: u64,
    world: &TectonicWorld,
    maps: &LayoutMaps,
    (layout_ms, raster_ms): (f64, f64),
) -> WorldMetrics {
    let elev = &maps.base_elevation_m;
    let ocean_fraction = elev.area_weighted_fraction(|e| e < 0.0);
    let land = connected_areas(elev, |e| e >= 0.0);
    let water = connected_areas(elev, |e| e < 0.0);
    let land_total: f64 = land.iter().sum();
    let largest = land.first().copied().unwrap_or(0.0);
    let continents = land
        .iter()
        .filter(|&&a| a >= CONTINENT_MIN_FRACTION)
        .count();
    WorldMetrics {
        archetype: archetype.slug(),
        seed,
        ocean_fraction,
        sea_level_crust_km: world.sea_level_crust_km(),
        plates: world.layout().plates.len(),
        continents,
        islands: land.len() - continents,
        largest_share: largest / land_total.max(1e-9),
        inland_sea_fraction: water.iter().skip(1).sum(),
        province_shares: province_shares(maps),
        layout_ms,
        raster_ms,
    }
}

/// Areas of 8-connected regions matching `inside`, as shares of the globe, largest first.
fn connected_areas(grid: &Grid<f32>, inside: impl Fn(f32) -> bool) -> Vec<f64> {
    let (w, h) = (grid.width(), grid.height());
    let row_area: Vec<f64> = (0..h).map(|y| grid.cell_area_m2(y)).collect();
    let total: f64 = row_area.iter().sum::<f64>() * w as f64;
    let mut seen = vec![false; w * h];
    let mut areas = Vec::new();
    let mut stack = Vec::new();
    for start in 0..w * h {
        if seen[start] || !inside(grid.as_slice()[start]) {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let mut area = 0.0;
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            area += row_area[y];
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in [(x + w - 1) % w, x, (x + 1) % w] {
                    let n = ny * w + nx;
                    if !seen[n] && inside(grid.as_slice()[n]) {
                        seen[n] = true;
                        stack.push(n);
                    }
                }
            }
        }
        areas.push(area / total);
    }
    areas.sort_unstable_by(|a, b| b.total_cmp(a));
    areas
}

fn province_shares(maps: &LayoutMaps) -> Vec<(&'static str, f64)> {
    let mut areas = [0.0_f64; Province::ALL.len()];
    let grid = &maps.base_elevation_m;
    for (i, (&elev, &province)) in grid
        .as_slice()
        .iter()
        .zip(maps.province.as_slice())
        .enumerate()
    {
        if elev >= 0.0 {
            areas[usize::from(province)] += grid.cell_area_m2(i / grid.width());
        }
    }
    let total: f64 = areas.iter().sum::<f64>().max(1.0);
    Province::ALL
        .iter()
        .zip(areas)
        .map(|(p, a)| (p.display_name(), a / total))
        .collect()
}

/// Rasterizes one world at every edit resolution and reports how well they agree.
fn compare_resolutions(
    archetype: Archetype,
    world: &TectonicWorld,
    args: &TectonicsPreviewArgs,
) -> Result<()> {
    let mut levels: Vec<LayoutMaps> = Vec::new();
    for (w, h) in [(1024, 512), (2048, 1024), (4096, 2048)] {
        let start = Instant::now();
        let maps = world.rasterize(w, h)?;
        let ms = start.elapsed().as_secs_f64() * 1e3;
        let land = connected_areas(&maps.base_elevation_m, |e| e >= 0.0);
        let base = levels.first().unwrap_or(&maps);
        println!(
            "  {w}x{h}: ocean {:.4}, landmasses {}, coast {:.0} km, disagreement with 1024x512 {:.3}%, {ms:.0} ms",
            maps.base_elevation_m.area_weighted_fraction(|e| e < 0.0),
            land.len(),
            coast_length_km(&maps.base_elevation_m),
            100.0 * land_disagreement(&base.base_elevation_m, &maps.base_elevation_m),
        );
        levels.push(maps);
    }
    let centers = coastal_centers(&levels[0].base_elevation_m);
    let slug = archetype.slug();
    render_resolution_sheet(
        &format!("{slug} / resolutions"),
        &levels
            .iter()
            .map(|l| &l.base_elevation_m)
            .collect::<Vec<_>>(),
        &centers,
        &args.out.join(format!("{slug}_resolutions.png")),
    )
}

/// Total length of cell edges between land and water (`km`).
fn coast_length_km(grid: &Grid<f32>) -> f64 {
    let (w, h) = (grid.width(), grid.height());
    let land = |x: usize, y: usize| *grid.get(x % w, y) >= 0.0;
    let mut length_m = 0.0;
    for y in 0..h {
        for x in 0..w {
            if land(x, y) != land(x + 1, y) {
                length_m += grid.dy_m();
            }
            if y + 1 < h && land(x, y) != land(x, y + 1) {
                length_m += grid.dx_m(y);
            }
        }
    }
    length_m * 1e-3
}

/// Share of the globe where the majority of `fine` cells inside a `coarse` cell disagree with it.
fn land_disagreement(coarse: &Grid<f32>, fine: &Grid<f32>) -> f64 {
    let ratio = fine.width() / coarse.width();
    assert!(
        ratio > 0
            && fine.width() == coarse.width() * ratio
            && fine.height() == coarse.height() * ratio,
        "fine grid ({}x{}) must be an integer multiple of coarse grid ({}x{})",
        fine.width(),
        fine.height(),
        coarse.width(),
        coarse.height()
    );
    let (mut wrong, mut total) = (0.0, 0.0);
    for y in 0..coarse.height() {
        for x in 0..coarse.width() {
            let land = (0..ratio * ratio)
                .filter(|k| *fine.get(x * ratio + k % ratio, y * ratio + k / ratio) >= 0.0)
                .count();
            let area = coarse.cell_area_m2(y);
            total += area;
            if (2 * land >= ratio * ratio) != (*coarse.get(x, y) >= 0.0) {
                wrong += area;
            }
        }
    }
    wrong / total
}

/// Picks three well-separated spots with a long coastline for close-ups.
fn coastal_centers(grid: &Grid<f32>) -> Vec<(f64, f64)> {
    let block = (grid.width() / 32).max(1);
    let bx_count = grid.width() / block;
    let by_count = grid.height() / block;
    let by_start = (by_count / 8).min(by_count);
    let by_end = by_count.saturating_sub(by_start).max(by_start);
    let mut spots: Vec<(usize, f64, f64)> = Vec::new();
    for by in by_start..by_end {
        for bx in 0..bx_count {
            let edges = (0..block * block)
                .filter(|k| {
                    let (x, y) = (bx * block + k % block, by * block + k / block);
                    (*grid.get(x, y) >= 0.0) != (*grid.get((x + 1) % grid.width(), y) >= 0.0)
                })
                .count();
            let (x, y) = (bx * block + block / 2, by * block + block / 2);
            spots.push((edges, grid.lat_deg(y), grid.lon_deg(x)));
        }
    }
    spots.sort_unstable_by_key(|s| std::cmp::Reverse(s.0));
    let mut picked: Vec<(f64, f64)> = Vec::new();
    for (_, lat, lon) in spots {
        let far = |&(a, o): &(f64, f64)| (a - lat).abs() > 25.0 || (o - lon).abs() > 60.0;
        if picked.len() < 3 && picked.iter().all(far) {
            picked.push((lat, lon));
        }
    }
    picked
}
