//! Climate and rivers of finished plate-tectonic worlds, next to a noise world.

use std::path::Path;
use std::time::Instant;

use aether_engine::{
    CustomTerrainParams, Grid, PlanetParams, SimConfig, WorldElevation, WorldSimOptions,
    generate_procedural_world,
};
use anyhow::{Result, ensure};

use crate::atlas::{AtlasSummary, render_world_atlas};
use crate::{WorldRun, run_world, summarize_world};

/// Discharge (`m³/s`) from which a river counts as a main river (the Rhine carries about 2300).
const MAIN_RIVER_M3PS: f32 = 2_000.0;
/// Distance in reference cells within which a river counts as the same one.
const SAME_RIVER_CELLS: isize = 2;

/// Simulates one world at every edit resolution in `levels`, coarsest first, and writes the atlases.
/// Main rivers at finer resolutions are compared with the first one.
pub(crate) fn preview(slug: &str, seed: u64, levels: Vec<Grid<f32>>, out: &Path) -> Result<()> {
    if levels.is_empty() {
        return Ok(());
    }
    let mut runs = Vec::new();
    for level in levels {
        let name = format!("{slug}_{}", level.width());
        runs.push(simulate(&name, "tectonic", seed, level, out)?);
    }
    let coarse = &runs[0].hydro.discharge_m3ps;
    for finer in &runs[1..] {
        let fine = strongest(&finer.hydro.discharge_m3ps, coarse.width(), coarse.height())?;
        println!(
            "      main rivers also found at {} columns {:.0}%, and the other way round {:.0}%",
            finer.edit.width(),
            100.0 * shared_rivers(coarse, &fine),
            100.0 * shared_rivers(&fine, coarse),
        );
    }
    Ok(())
}

/// Writes the atlas of a noise world for comparison.
pub(crate) fn preview_noise(out: &Path) -> Result<()> {
    const SEED: u64 = 1;
    let noise = generate_procedural_world(1024, 512, SEED, &CustomTerrainParams::default())?;
    simulate("noise", "procedural", SEED, noise.effective_grid(0.0), out).map(|_| ())
}

fn simulate(
    name: &str,
    kind: &str,
    seed: u64,
    elevation_m: Grid<f32>,
    out: &Path,
) -> Result<WorldRun> {
    let options = WorldSimOptions::new(SimConfig::default());
    let world = WorldElevation::new(elevation_m)?;
    let run = run_world(Instant::now(), &world, &PlanetParams::default(), &options)?;
    let file = format!("{name}_atlas.png");
    let report = summarize_world(name, kind, Some(seed), &run, &file);
    render_world_atlas(
        &run,
        &AtlasSummary {
            title: name,
            subtitle: &format!("SEED={seed}"),
            report: &report,
        },
        None,
        &out.join(&file),
    )?;
    println!(
        "  {name:<18} land {:.1}% | mean {:.1} C | rain {:.0} mm/yr | {} biomes, {} climate classes | checks {}",
        report.land_fraction * 100.0,
        report.temp_mean_c,
        report.global_mean_precip_mm_yr,
        report.biome_class_count,
        report.koppen_class_count,
        if report.invariants_passed {
            "pass"
        } else {
            "FAIL"
        },
    );
    Ok(run)
}

/// Largest value of `fine` within each cell of a `w x h` grid.
fn strongest(fine: &Grid<f32>, w: usize, h: usize) -> Result<Grid<f32>> {
    let step = fine.width() / w;
    ensure!(
        step > 0 && fine.width() == w * step && fine.height() == h * step,
        "fine grid ({}x{}) must be an integer multiple of ({w}x{h})",
        fine.width(),
        fine.height()
    );
    Ok(Grid::from_par_fn(w, h, |x, y| {
        (0..step * step)
            .map(|k| *fine.get(step * x + k % step, step * y + k / step))
            .fold(0.0, f32::max)
    })?)
}

/// Share of main-river cells in `a` that have a river of at least half the size nearby in `b`.
fn shared_rivers(a: &Grid<f32>, b: &Grid<f32>) -> f64 {
    let (mut rivers, mut shared) = (0_u32, 0_u32);
    for (i, &flow) in a.as_slice().iter().enumerate() {
        if flow < MAIN_RIVER_M3PS {
            continue;
        }
        let (x, y) = ((i % a.width()).cast_signed(), (i / a.width()).cast_signed());
        let reach = -SAME_RIVER_CELLS..=SAME_RIVER_CELLS;
        let nearby = reach
            .clone()
            .flat_map(|dy| reach.clone().map(move |dx| (dx, dy)))
            .map(|(dx, dy)| *b.get_wrapped(x + dx, y + dy))
            .fold(0.0, f32::max);
        rivers += 1;
        shared += u32::from(nearby >= 0.5 * flow);
    }
    f64::from(shared) / f64::from(rivers.max(1))
}
