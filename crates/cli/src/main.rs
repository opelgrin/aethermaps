mod atlas;
mod fixtures;
mod font;
mod palette;
mod report;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use aether_engine::{
    DEFAULT_EDIT_HEIGHT, DEFAULT_EDIT_WIDTH, DEFAULT_SIM_HEIGHT, DEFAULT_SIM_WIDTH, PlanetParams,
    SyntheticWorldKind, WorldElevation, generate_synthetic_world,
};
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

use crate::atlas::{AtlasSummary, EarthOverlayRefs, render_diff_png, render_world_atlas};
use crate::fixtures::EarthFixtures;
use crate::report::{
    DiffReport, ImageDiffReport, LandmarkElevationReport, ValidationReport, WorldDiff, WorldReport,
};

#[derive(Debug, Parser)]
#[command(
    name = "aether-cli",
    about = "Headless CLI for AetherMaps validation, visual atlases, and diff reports"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print engine configuration defaults.
    Info,
    /// Run Earth + 3 synthetic fantasy worlds and emit labeled PNG atlases + report.json.
    Validate {
        /// Output directory for atlases and report.json.
        #[arg(long, default_value = "target/agent-reports/current")]
        out: PathBuf,
        /// Directory containing Earth reference fixtures.
        #[arg(long, default_value = "fixtures")]
        fixtures: PathBuf,
        /// Climate simulation grid width.
        #[arg(long, default_value_t = DEFAULT_SIM_WIDTH)]
        sim_width: usize,
        /// Climate simulation grid height.
        #[arg(long, default_value_t = DEFAULT_SIM_HEIGHT)]
        sim_height: usize,
        /// Edit grid width for synthetic fantasy worlds (defaults to 512 to match Earth fixture).
        #[arg(long, default_value_t = 512)]
        edit_width: usize,
        /// Edit grid height for synthetic fantasy worlds (defaults to 256 to match Earth fixture).
        #[arg(long, default_value_t = 256)]
        edit_height: usize,
    },
    /// Compare two `validate` output directories (metrics + side-by-side PNG diff heatmaps).
    Diff {
        /// Baseline validation output directory.
        dir_a: PathBuf,
        /// Current validation output directory.
        dir_b: PathBuf,
        /// Output directory for `diff_report.json` and diff PNGs (defaults to `<dir_b>/diff`).
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Info => {
            println!(
                "aether-engine defaults: sim={DEFAULT_SIM_WIDTH}x{DEFAULT_SIM_HEIGHT}, edit={DEFAULT_EDIT_WIDTH}x{DEFAULT_EDIT_HEIGHT}"
            );
            Ok(())
        }
        Command::Validate {
            out,
            fixtures,
            sim_width,
            sim_height,
            edit_width,
            edit_height,
        } => run_validate(
            &out,
            &fixtures,
            sim_width,
            sim_height,
            edit_width,
            edit_height,
        ),
        Command::Diff { dir_a, dir_b, out } => {
            let out_dir = out.unwrap_or_else(|| dir_b.join("diff"));
            run_diff(&dir_a, &dir_b, &out_dir)
        }
    }
}

fn run_validate(
    out_dir: &Path,
    fixtures_dir: &Path,
    sim_width: usize,
    sim_height: usize,
    edit_width: usize,
    edit_height: usize,
) -> Result<()> {
    let total_start = Instant::now();
    fs::create_dir_all(out_dir)
        .with_context(|| format!("failed to create output dir {}", out_dir.display()))?;

    let params = PlanetParams::default();
    params.validate()?;

    let mut worlds = Vec::with_capacity(4);

    // 1. Earth fixture world
    let earth_start = Instant::now();
    let earth = EarthFixtures::load(fixtures_dir)?;
    let earth_sim =
        earth
            .elevation
            .downsample_for_sim(sim_width, sim_height, params.sea_level_offset_m)?;
    let earth_elapsed_ms = earth_start.elapsed().as_secs_f64() * 1_000.0;
    let earth_report = summarize_world(
        "earth",
        "fixture",
        None,
        &earth.elevation,
        &earth_sim,
        params.sea_level_offset_m,
        earth_elapsed_ms,
        "earth_atlas.png",
    );

    let earth_atlas_path = out_dir.join(&earth_report.atlas_file);
    render_world_atlas(
        earth.elevation.sculpted_grid(),
        &earth_sim,
        &AtlasSummary {
            title: "EARTH REFERENCE (FIXTURE 512X256)",
            subtitle: "16-BIT ELEVATION + AREA-WEIGHTED SIM GRID + KOPPEN & ZONE REFS",
            min_m: earth_report.min_elevation_m,
            max_m: earth_report.max_elevation_m,
            mean_m: earth_report.mean_elevation_m,
            land_fraction: earth_report.land_fraction,
            sim_land_fraction: earth_report.sim_land_fraction,
        },
        Some(EarthOverlayRefs {
            koppen: &earth.koppen,
            zone: &earth.zone,
            landmarks: &earth.reference.landmarks,
        }),
        &earth_atlas_path,
    )?;

    let earth_landmarks = earth
        .reference
        .landmarks
        .iter()
        .map(|lm| {
            let edit_elevation_m = earth
                .elevation
                .sculpted_grid()
                .sample_bilinear(lm.lat, lm.lon);
            let (sx, sy) = earth_sim.nearest_cell(lm.lat, lm.lon);
            let sim_elevation_m = *earth_sim.get(sx, sy);
            LandmarkElevationReport {
                name: lm.name.clone(),
                lat: lm.lat,
                lon: lm.lon,
                edit_elevation_m,
                sim_elevation_m,
                sim_is_land: sim_elevation_m >= 0.0,
                ref_is_land_180x90: lm.is_land_180x90,
                koppen_ref: lm.koppen_ref.clone(),
                zone_ref: lm.zone_ref.clone(),
            }
        })
        .collect();

    worlds.push(earth_report);

    // 2. Three synthetic fantasy worlds
    for kind in SyntheticWorldKind::ALL {
        let seed = kind.default_seed();
        let w_start = Instant::now();
        let world = generate_synthetic_world(kind, edit_width, edit_height, seed)?;
        let sim = world.downsample_for_sim(sim_width, sim_height, params.sea_level_offset_m)?;
        let elapsed_ms = w_start.elapsed().as_secs_f64() * 1_000.0;

        let slug = kind.slug();
        let atlas_file = format!("fantasy_{slug}_atlas.png");
        let report = summarize_world(
            slug,
            "synthetic",
            Some(seed),
            &world,
            &sim,
            params.sea_level_offset_m,
            elapsed_ms,
            &atlas_file,
        );

        let subtitle = format!(
            "DETERMINISTIC 3D SPHERICAL TERRAIN (SEED={seed}) | EDIT={edit_width}X{edit_height} | SIM={sim_width}X{sim_height}"
        );
        render_world_atlas(
            world.sculpted_grid(),
            &sim,
            &AtlasSummary {
                title: kind.display_name(),
                subtitle: &subtitle,
                min_m: report.min_elevation_m,
                max_m: report.max_elevation_m,
                mean_m: report.mean_elevation_m,
                land_fraction: report.land_fraction,
                sim_land_fraction: report.sim_land_fraction,
            },
            None,
            &out_dir.join(&atlas_file),
        )?;

        worlds.push(report);
    }

    let total_elapsed_ms = total_start.elapsed().as_secs_f64() * 1_000.0;
    let all_invariants_passed = worlds.iter().all(|w| w.invariants_passed);

    let report = ValidationReport {
        schema_version: 1,
        phase: "phase-0".to_string(),
        sim_width,
        sim_height,
        synthetic_edit_width: edit_width,
        synthetic_edit_height: edit_height,
        total_elapsed_ms,
        all_invariants_passed,
        worlds,
        earth_landmarks,
    };

    let report_path = out_dir.join("report.json");
    let json = serde_json::to_string_pretty(&report)?;
    fs::write(&report_path, json)
        .with_context(|| format!("failed to write {}", report_path.display()))?;

    println!(
        "validate complete in {:.1} ms (invariants_passed={}) -> {}",
        total_elapsed_ms,
        all_invariants_passed,
        out_dir.display()
    );
    for w in &report.worlds {
        println!(
            "  - {:<15} {:>6.1} ms | land={:>5.1}% | elev=[{:>6.0}, {:>5.0}] m | {}",
            w.name,
            w.elapsed_ms,
            w.land_fraction * 100.0,
            w.min_elevation_m,
            w.max_elevation_m,
            w.atlas_file
        );
    }

    if !all_invariants_passed {
        bail!(
            "one or more world invariants failed; inspect {}",
            report_path.display()
        );
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "structured summary builder for validation report"
)]
fn summarize_world(
    name: &str,
    kind: &str,
    seed: Option<u64>,
    elevation: &WorldElevation,
    sim_grid: &aether_engine::Grid<f32>,
    sea_level_offset_m: f32,
    elapsed_ms: f64,
    atlas_file: &str,
) -> WorldReport {
    let edit_grid = elevation.sculpted_grid();
    let (min_elevation_m, max_elevation_m) = edit_grid.min_max();
    let mean_elevation_m = edit_grid.area_weighted_mean();
    let sim_mean_elevation_m = sim_grid.area_weighted_mean();
    let land_fraction = elevation.land_fraction_area_weighted(sea_level_offset_m);

    let sim_land_fraction = {
        let mut land_area = 0.0_f64;
        let mut total_area = 0.0_f64;
        for (y, row) in sim_grid.rows().enumerate() {
            let area = sim_grid.cell_area_m2(y);
            let n_land = row.iter().filter(|&&v| v >= 0.0).count();
            land_area += (n_land as f64) * area;
            total_area += (sim_grid.width() as f64) * area;
        }
        land_area / total_area
    };

    let all_finite = edit_grid.is_all_finite() && sim_grid.is_all_finite();
    let mean_conserved = (mean_elevation_m - sim_mean_elevation_m).abs() < 2.0;
    let bounded = min_elevation_m >= -12_000.0 && max_elevation_m <= 12_000.0;
    let has_both = land_fraction > 0.01 && land_fraction < 0.99;
    let invariants_passed = all_finite && mean_conserved && bounded && has_both;

    WorldReport {
        name: name.to_string(),
        kind: kind.to_string(),
        seed,
        edit_width: edit_grid.width(),
        edit_height: edit_grid.height(),
        sim_width: sim_grid.width(),
        sim_height: sim_grid.height(),
        elapsed_ms,
        min_elevation_m,
        max_elevation_m,
        mean_elevation_m,
        sim_mean_elevation_m,
        land_fraction,
        sim_land_fraction,
        all_finite,
        invariants_passed,
        atlas_file: atlas_file.to_string(),
    }
}

fn run_diff(dir_a: &Path, dir_b: &Path, out_dir: &Path) -> Result<()> {
    let report_a: ValidationReport = serde_json::from_str(
        &fs::read_to_string(dir_a.join("report.json"))
            .with_context(|| format!("failed to read {}/report.json", dir_a.display()))?,
    )?;
    let report_b: ValidationReport = serde_json::from_str(
        &fs::read_to_string(dir_b.join("report.json"))
            .with_context(|| format!("failed to read {}/report.json", dir_b.display()))?,
    )?;

    fs::create_dir_all(out_dir)
        .with_context(|| format!("failed to create diff dir {}", out_dir.display()))?;

    let map_a: BTreeMap<&str, &WorldReport> = report_a
        .worlds
        .iter()
        .map(|w| (w.name.as_str(), w))
        .collect();

    let mut world_diffs = Vec::new();
    let mut image_diffs = Vec::new();

    for wb in &report_b.worlds {
        let Some(&wa) = map_a.get(wb.name.as_str()) else {
            continue;
        };
        world_diffs.push(WorldDiff {
            name: wb.name.clone(),
            elapsed_ms_a: wa.elapsed_ms,
            elapsed_ms_b: wb.elapsed_ms,
            elapsed_delta_ms: wb.elapsed_ms - wa.elapsed_ms,
            land_fraction_delta: wb.land_fraction - wa.land_fraction,
            mean_elevation_delta_m: wb.mean_elevation_m - wa.mean_elevation_m,
            max_elevation_delta_m: wb.max_elevation_m - wa.max_elevation_m,
            min_elevation_delta_m: wb.min_elevation_m - wa.min_elevation_m,
            invariants_passed_a: wa.invariants_passed,
            invariants_passed_b: wb.invariants_passed,
        });

        let img_a = dir_a.join(&wa.atlas_file);
        let img_b = dir_b.join(&wb.atlas_file);
        if img_a.exists() && img_b.exists() {
            let diff_png_file = format!("diff_{}", wb.atlas_file);
            let metrics = render_diff_png(&img_a, &img_b, &out_dir.join(&diff_png_file))?;
            image_diffs.push(ImageDiffReport {
                atlas_file: wb.atlas_file.clone(),
                diff_png_file,
                mean_abs_rgb_diff: metrics.mean_abs_rgb_diff,
                max_abs_rgb_diff: metrics.max_abs_rgb_diff,
                changed_pixel_fraction: metrics.changed_pixel_fraction,
            });
        }
    }

    let delta_ms = report_b.total_elapsed_ms - report_a.total_elapsed_ms;
    let delta_pct = if report_a.total_elapsed_ms > 0.0 {
        (delta_ms / report_a.total_elapsed_ms) * 100.0
    } else {
        0.0
    };

    let diff_report = DiffReport {
        dir_a: dir_a.display().to_string(),
        dir_b: dir_b.display().to_string(),
        total_elapsed_ms_a: report_a.total_elapsed_ms,
        total_elapsed_ms_b: report_b.total_elapsed_ms,
        total_elapsed_delta_ms: delta_ms,
        total_elapsed_delta_pct: delta_pct,
        all_invariants_passed_a: report_a.all_invariants_passed,
        all_invariants_passed_b: report_b.all_invariants_passed,
        worlds: world_diffs,
        images: image_diffs,
    };

    let diff_json_path = out_dir.join("diff_report.json");
    fs::write(&diff_json_path, serde_json::to_string_pretty(&diff_report)?)
        .with_context(|| format!("failed to write {}", diff_json_path.display()))?;

    println!(
        "diff complete -> {} (total {:+.1} ms / {:+.1}%)",
        out_dir.display(),
        delta_ms,
        delta_pct
    );
    for img in &diff_report.images {
        println!(
            "  - {:<34} mean_rgb_diff={:.3}, max_diff={}, changed={:.2}% -> {}",
            img.atlas_file,
            img.mean_abs_rgb_diff,
            img.max_abs_rgb_diff,
            img.changed_pixel_fraction * 100.0,
            img.diff_png_file
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("aether_cli_{tag}_{nanos}"))
    }

    #[test]
    fn validate_and_diff_produce_expected_reports_and_identical_self_diff() {
        let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("fixtures");
        let dir_a = temp_test_dir("run_a");
        let dir_b = temp_test_dir("run_b");
        let diff_dir = temp_test_dir("diff");

        run_validate(&dir_a, &fixtures, 90, 45, 128, 64).unwrap();
        run_validate(&dir_b, &fixtures, 90, 45, 128, 64).unwrap();
        run_diff(&dir_a, &dir_b, &diff_dir).unwrap();

        let report: ValidationReport =
            serde_json::from_str(&fs::read_to_string(dir_a.join("report.json")).unwrap()).unwrap();
        assert!(report.all_invariants_passed);
        assert_eq!(report.worlds.len(), 4);
        for w in &report.worlds {
            assert!(dir_a.join(&w.atlas_file).exists());
        }

        let diff: DiffReport =
            serde_json::from_str(&fs::read_to_string(diff_dir.join("diff_report.json")).unwrap())
                .unwrap();
        assert_eq!(diff.worlds.len(), 4);
        assert_eq!(diff.images.len(), 4);
        for w in &diff.worlds {
            assert!(w.mean_elevation_delta_m.abs() < 1e-9);
            assert!(w.land_fraction_delta.abs() < 1e-12);
        }
        for img in &diff.images {
            assert_eq!(
                img.max_abs_rgb_diff, 0,
                "atlas {} was not deterministic",
                img.atlas_file
            );
        }

        let _ = fs::remove_dir_all(&dir_a);
        let _ = fs::remove_dir_all(&dir_b);
        let _ = fs::remove_dir_all(&diff_dir);
    }
}
