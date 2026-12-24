//! Terrain sheets and height statistics for finished plate-tectonic worlds.

use std::fs;
use std::path::Path;
use std::time::Instant;

use aether_engine::tectonics::TectonicWorld;
use aether_engine::{CustomTerrainParams, Grid, generate_procedural_world};
use anyhow::{Context, Result};
use serde::Serialize;

use super::{coast_length_km, coastal_centers, land_disagreement};
use crate::atlas::tectonics::{
    ReliefPanel, render_relief_pole_sheet, render_relief_sheet, render_resolution_sheet,
};
use crate::fixtures::EarthFixtures;

/// Height statistics of one terrain.
#[derive(Debug, Serialize)]
pub(crate) struct ReliefStats {
    name: String,
    ocean_fraction: f64,
    peak_m: f32,
    /// Land heights that 50%, 90%, and 99% of the land lies below (`m`).
    land_percentiles_m: [f32; 3],
    /// Share of land below 200 m, and above 1000, 2000, and 4000 m.
    lowland: f64,
    above_1000_m: f64,
    above_2000_m: f64,
    above_4000_m: f64,
    deepest_m: f32,
    mean_ocean_depth_m: f64,
}

pub(crate) fn measure(name: String, elevation: &Grid<f32>) -> ReliefStats {
    let w = elevation.width();
    let cells = elevation.as_slice().iter().enumerate();
    let mut land: Vec<(f32, f64)> = Vec::new();
    let (mut ocean_area, mut depth_sum) = (0.0, 0.0);
    for (i, &e) in cells {
        let area = elevation.cell_area_m2(i / w);
        if e >= 0.0 {
            land.push((e, area));
        } else {
            ocean_area += area;
            depth_sum -= f64::from(e) * area;
        }
    }
    land.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let land_area: f64 = land.iter().map(|l| l.1).sum::<f64>().max(1.0);
    let share_above = |height: f32| {
        land.iter()
            .filter(|l| l.0 > height)
            .map(|l| l.1)
            .sum::<f64>()
            / land_area
    };
    let percentile = |q: f64| {
        let mut below = 0.0;
        land.iter()
            .find(|l| {
                below += l.1;
                below >= q * land_area
            })
            .map_or(0.0, |l| l.0)
    };
    let (deepest_m, peak_m) = elevation.min_max();
    ReliefStats {
        name,
        ocean_fraction: ocean_area / (ocean_area + land_area),
        peak_m,
        land_percentiles_m: [0.5, 0.9, 0.99].map(percentile),
        lowland: 1.0 - share_above(200.0),
        above_1000_m: share_above(1000.0),
        above_2000_m: share_above(2000.0),
        above_4000_m: share_above(4000.0),
        deepest_m,
        mean_ocean_depth_m: depth_sum / f64::max(ocean_area, 1.0),
    }
}

pub(crate) fn print(s: &ReliefStats) {
    let [median, p90, p99] = s.land_percentiles_m;
    println!(
        "  {:<18} ocean {:.3} peak {:>5.0} | land median {median:>4.0} p90 {p90:>4.0} p99 {p99:>4.0} | <200 m {:>2.0}% >1 km {:>2.0}% >2 km {:>4.1}% >4 km {:>4.2}% | ocean mean {:.0} deepest {:.0}",
        s.name,
        s.ocean_fraction,
        s.peak_m,
        s.lowland * 100.0,
        s.above_1000_m * 100.0,
        s.above_2000_m * 100.0,
        s.above_4000_m * 100.0,
        s.mean_ocean_depth_m,
        s.deepest_m,
    );
}

/// Prints the same statistics for Earth and the noise generator.
pub(crate) fn print_yardsticks() -> Result<()> {
    let earth = EarthFixtures::load(Path::new("fixtures"))?;
    print(&measure(
        "Earth 512".into(),
        &earth.elevation.effective_grid(0.0),
    ));
    for seed in 1..=2 {
        let noise = generate_procedural_world(1024, 512, seed, &CustomTerrainParams::default())?;
        print(&measure(
            format!("noise {seed}"),
            &noise.effective_grid(0.0),
        ));
    }
    Ok(())
}

/// Builds terrain for every world, and for the first one at every edit resolution if asked.
pub(crate) fn preview(
    slug: &str,
    worlds: &[(u64, &TectonicWorld)],
    resolutions: bool,
    out: &Path,
) -> Result<()> {
    let mut terrains = Vec::new();
    let mut stats = Vec::new();
    for (i, (seed, world)) in worlds.iter().enumerate() {
        let start = Instant::now();
        let refinements = if resolutions && i == 0 { 2 } else { 0 };
        let levels = world.build_relief(refinements)?;
        let seconds = start.elapsed().as_secs_f64();
        if refinements > 0 {
            compare_levels(slug, &levels, out)?;
        }
        let stat = measure(
            format!("{slug} {seed} ({seconds:.1} s)"),
            &levels[0].elevation_m,
        );
        print(&stat);
        stats.push(stat);
        terrains.extend(levels.into_iter().take(1).map(|l| (*seed, l.elevation_m)));
    }
    let panels: Vec<ReliefPanel<'_>> = terrains
        .iter()
        .zip(&stats)
        .map(|((seed, elevation_m), s)| ReliefPanel {
            elevation_m,
            title: format!("SEED {seed}"),
            caption: format!(
                "PEAK {:.0} M | MEDIAN {:.0} M | {:.0}% BELOW 200 M | {:.1}% ABOVE 2 KM",
                s.peak_m,
                s.land_percentiles_m[0],
                s.lowland * 100.0,
                s.above_2000_m * 100.0
            ),
        })
        .collect();
    render_relief_sheet(
        &format!("{slug} / relief"),
        &panels,
        &out.join(format!("{slug}_relief.png")),
    )?;
    render_relief_pole_sheet(
        &format!("{slug} / relief at the poles"),
        &panels,
        &out.join(format!("{slug}_relief_poles.png")),
    )?;
    let path = out.join(format!("{slug}_relief.json"));
    fs::write(&path, serde_json::to_vec_pretty(&stats)?)
        .with_context(|| format!("failed to write {}", path.display()))
}

/// Reports how well finer terrain, averaged down, matches the coarsest level.
fn compare_levels(
    slug: &str,
    levels: &[aether_engine::tectonics::ReliefMaps],
    out: &Path,
) -> Result<()> {
    let reference = &levels[0].elevation_m;
    for level in levels {
        let grid = &level.elevation_m;
        let averaged =
            grid.downsample_elevation_for_sim(reference.width(), reference.height(), 0.0)?;
        let squares: Vec<f64> = averaged
            .as_slice()
            .iter()
            .zip(reference.as_slice())
            .filter(|&(&a, &b)| a >= 0.0 && b >= 0.0)
            .map(|(a, b)| f64::from(a - b).powi(2))
            .collect();
        let peak = (0..grid.len())
            .max_by(|&a, &b| grid.as_slice()[a].total_cmp(&grid.as_slice()[b]))
            .unwrap_or(0);
        print(&measure(format!("{slug} {}", grid.width()), grid));
        println!(
            "      coast {:.0} km, coastline disagreement {:.2}%, averaged land height differs by {:.1} m RMS, peak at {:.1} {:.1}",
            coast_length_km(grid),
            100.0 * land_disagreement(reference, grid),
            (squares.iter().sum::<f64>() / squares.len().max(1) as f64).sqrt(),
            grid.lat_deg(peak / grid.width()),
            grid.lon_deg(peak % grid.width()),
        );
    }
    render_resolution_sheet(
        &format!("{slug} / relief by resolution"),
        &levels.iter().map(|l| &l.elevation_m).collect::<Vec<_>>(),
        &coastal_centers(reference),
        &out.join(format!("{slug}_relief_resolutions.png")),
    )
}
