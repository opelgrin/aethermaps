//! High-resolution (`2048×1024` / `4096×2048`) benchmark & peak-RSS profiling harness.
//!
//! Spawns each benchmark phase in an isolated subprocess (wrapped with `/usr/bin/time` on
//! macOS/Linux when available) so `peak_rss_mb` reflects each stage's true high-water mark rather
//! than one shared process peak.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use aether_engine::{
    BrushFalloff, BrushKind, BrushLock, BrushStroke, BundleEncoding, BundleResolution,
    ExportFormat, ExportMonthlyLayer, ExportOverlayConfig, ExportRequest, HydrologyConfig, LayerId,
    NoopObserver, PlanetParams, SimConfig, SyntheticWorldKind, WorldState,
    generate_synthetic_world, simulate_climate, stream_edit_climate,
};
use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, ValueEnum};
use serde::{Deserialize, Serialize};

/// CLI arguments for `aether-cli bench`.
#[derive(Debug, Clone, Args)]
pub(crate) struct BenchArgs {
    /// Comma-separated edit-grid resolutions `WxH` to benchmark (e.g. `2048x1024,4096x2048`).
    #[arg(long, default_value = "2048x1024,4096x2048")]
    pub resolutions: String,
    /// Climate simulation grid width.
    #[arg(long, default_value_t = 180)]
    pub sim_width: usize,
    /// Climate simulation grid height.
    #[arg(long, default_value_t = 90)]
    pub sim_height: usize,
    /// Output path for the JSON benchmark report.
    #[arg(long, default_value = "target/agent-reports/bench.json")]
    pub out: PathBuf,
    /// Optional previous benchmark JSON report to print deltas against.
    #[arg(long)]
    pub compare: Option<PathBuf>,
    /// Internal worker flag: run one isolated phase and emit a single JSON line to stdout.
    #[arg(long, value_enum, hide = true)]
    pub phase: Option<BenchPhase>,
    /// Internal worker width (used with `--phase`).
    #[arg(long, hide = true)]
    pub phase_width: Option<usize>,
    /// Internal worker height (used with `--phase`).
    #[arg(long, hide = true)]
    pub phase_height: Option<usize>,
}

/// Isolated benchmark phases executed in separate subprocesses for accurate per-phase peak RSS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BenchPhase {
    StreamEdit,
    RouteHydro,
    WorldSim,
    BrushUndo,
    IpcLayers,
    ProjectIo,
    Exports,
}

impl BenchPhase {
    const ALL: [Self; 7] = [
        Self::StreamEdit,
        Self::RouteHydro,
        Self::WorldSim,
        Self::BrushUndo,
        Self::IpcLayers,
        Self::ProjectIo,
        Self::Exports,
    ];

    const fn cli_name(self) -> &'static str {
        match self {
            Self::StreamEdit => "stream-edit",
            Self::RouteHydro => "route-hydro",
            Self::WorldSim => "world-sim",
            Self::BrushUndo => "brush-undo",
            Self::IpcLayers => "ipc-layers",
            Self::ProjectIo => "project-io",
            Self::Exports => "exports",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::StreamEdit => "stream_edit",
            Self::RouteHydro => "route_hydro",
            Self::WorldSim => "world_sim",
            Self::BrushUndo => "brush_undo",
            Self::IpcLayers => "ipc_layers",
            Self::ProjectIo => "project_io",
            Self::Exports => "exports",
        }
    }
}

/// Top-level JSON report emitted by `aether-cli bench`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct BenchReport {
    pub schema_version: u32,
    pub sim_width: usize,
    pub sim_height: usize,
    pub runs: Vec<ResolutionBenchReport>,
}

/// All phase results for one `(edit_width, edit_height)` resolution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ResolutionBenchReport {
    pub edit_width: usize,
    pub edit_height: usize,
    pub phases: Vec<PhaseReport>,
}

/// Measured timings and peak RSS for a single isolated phase subprocess.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PhaseReport {
    pub phase: String,
    pub peak_rss_mb: Option<f64>,
    pub metrics_ms: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sizes_mb: BTreeMap<String, f64>,
}

#[derive(Debug, Serialize, Deserialize)]
struct WorkerOutput {
    metrics_ms: BTreeMap<String, f64>,
    sizes_mb: BTreeMap<String, f64>,
}

pub(crate) fn run_bench(args: &BenchArgs) -> Result<()> {
    if let Some(phase) = args.phase {
        let w = args
            .phase_width
            .ok_or_else(|| anyhow!("--phase-width required with --phase"))?;
        let h = args
            .phase_height
            .ok_or_else(|| anyhow!("--phase-height required with --phase"))?;
        let output = run_worker_phase(phase, w, h, args.sim_width, args.sim_height)?;
        println!("{}", serde_json::to_string(&output)?);
        return Ok(());
    }

    let resolutions = parse_resolutions(&args.resolutions)?;
    let exe = std::env::current_exe().context("failed to locate current aether-cli binary")?;
    let mut runs = Vec::with_capacity(resolutions.len());

    for (w, h) in resolutions {
        let mut phases = Vec::with_capacity(BenchPhase::ALL.len());
        for phase in BenchPhase::ALL {
            let phase_report =
                spawn_phase_subprocess(&exe, phase, w, h, args.sim_width, args.sim_height)?;
            phases.push(phase_report);
        }
        runs.push(ResolutionBenchReport {
            edit_width: w,
            edit_height: h,
            phases,
        });
    }

    let report = BenchReport {
        schema_version: 1,
        sim_width: args.sim_width,
        sim_height: args.sim_height,
        runs,
    };

    if let Some(parent) = args.out.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    fs::write(&args.out, serde_json::to_string_pretty(&report)?)
        .with_context(|| format!("failed to write {}", args.out.display()))?;

    let baseline = match &args.compare {
        Some(path) => {
            let raw = fs::read_to_string(path)
                .with_context(|| format!("failed to read baseline {}", path.display()))?;
            let parsed: BenchReport = serde_json::from_str(&raw)
                .with_context(|| format!("invalid baseline JSON {}", path.display()))?;
            Some(parsed)
        }
        None => None,
    };

    print_summary(&report, baseline.as_ref(), &args.out);
    Ok(())
}

fn parse_resolutions(spec: &str) -> Result<Vec<(usize, usize)>> {
    let mut out = Vec::new();
    for item in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (ws, hs) = item
            .split_once(['x', 'X'])
            .ok_or_else(|| anyhow!("invalid resolution `{item}` (expected WxH)"))?;
        let w: usize = ws
            .parse()
            .with_context(|| format!("invalid width in `{item}`"))?;
        let h: usize = hs
            .parse()
            .with_context(|| format!("invalid height in `{item}`"))?;
        if w == 0 || h == 0 {
            bail!("resolution dimensions must be positive: `{item}`");
        }
        out.push((w, h));
    }
    if out.is_empty() {
        bail!("--resolutions must specify at least one WxH pair");
    }
    Ok(out)
}

fn spawn_phase_subprocess(
    exe: &Path,
    phase: BenchPhase,
    w: usize,
    h: usize,
    sim_w: usize,
    sim_h: usize,
) -> Result<PhaseReport> {
    let child_args = [
        "bench".to_string(),
        "--phase".to_string(),
        phase.cli_name().to_string(),
        "--phase-width".to_string(),
        w.to_string(),
        "--phase-height".to_string(),
        h.to_string(),
        "--sim-width".to_string(),
        sim_w.to_string(),
        "--sim-height".to_string(),
        sim_h.to_string(),
    ];

    let time_bin = Path::new("/usr/bin/time");
    let use_time = time_bin.exists() && (cfg!(target_os = "macos") || cfg!(target_os = "linux"));

    let output = if use_time {
        let mut cmd = Command::new(time_bin);
        if cfg!(target_os = "macos") {
            cmd.arg("-l");
        } else {
            cmd.arg("-v");
        }
        cmd.arg(exe)
            .args(&child_args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .with_context(|| format!("failed to run /usr/bin/time for phase {}", phase.label()))?
    } else {
        Command::new(exe)
            .args(&child_args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .with_context(|| format!("failed to spawn worker for phase {}", phase.label()))?
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "benchmark phase `{}` ({w}x{h}) failed ({}): {stderr}",
            phase.label(),
            output.status
        );
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let json_line = stdout
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .ok_or_else(|| anyhow!("empty stdout from benchmark phase `{}`", phase.label()))?;
    let worker: WorkerOutput = serde_json::from_str(json_line).with_context(|| {
        format!(
            "failed to parse JSON from phase `{}`: {json_line}",
            phase.label()
        )
    })?;

    let stderr = String::from_utf8_lossy(&output.stderr);
    let peak_rss_mb = parse_peak_rss_mb(&stderr);

    Ok(PhaseReport {
        phase: phase.label().to_string(),
        peak_rss_mb,
        metrics_ms: worker.metrics_ms,
        sizes_mb: worker.sizes_mb,
    })
}

/// Parses peak RSS in megabytes (`1024^2` bytes) from macOS `/usr/bin/time -l` or Linux
/// `/usr/bin/time -v` stderr output.
fn parse_peak_rss_mb(stderr: &str) -> Option<f64> {
    for line in stderr.lines() {
        let trimmed = line.trim();
        // macOS `/usr/bin/time -l`: "<bytes>  maximum resident set size"
        if let Some(rest) = trimmed.strip_suffix("maximum resident set size")
            && let Ok(bytes) = rest.trim().parse::<u64>()
        {
            return Some(bytes as f64 / (1024.0 * 1024.0));
        }
        // Linux `/usr/bin/time -v`: "Maximum resident set size (kbytes): <kb>"
        if let Some(rest) = trimmed.strip_prefix("Maximum resident set size (kbytes):")
            && let Ok(kbytes) = rest.trim().parse::<u64>()
        {
            return Some(kbytes as f64 / 1024.0);
        }
    }
    None
}

fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1_000.0
}

fn median_ms(samples: &mut [f64]) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

fn run_worker_phase(
    phase: BenchPhase,
    w: usize,
    h: usize,
    sim_w: usize,
    sim_h: usize,
) -> Result<WorkerOutput> {
    let params = PlanetParams::default();
    let sim_cfg = SimConfig::new(sim_w, sim_h);
    let kind = SyntheticWorldKind::Supercontinent;
    let seed = kind.default_seed();

    let mut metrics_ms = BTreeMap::new();
    let mut sizes_mb = BTreeMap::new();

    match phase {
        BenchPhase::StreamEdit => {
            let t0 = Instant::now();
            let world = generate_synthetic_world(kind, w, h, seed)?;
            metrics_ms.insert("terrain_gen".into(), elapsed_ms(t0));

            let t1 = Instant::now();
            let sim = simulate_climate(&world, &params, &sim_cfg, &mut NoopObserver)?;
            metrics_ms.insert("sim_climate".into(), elapsed_ms(t1));

            let edit = world.effective_grid(params.sea_level_offset_m);
            drop(world);

            let t2 = Instant::now();
            let pass = stream_edit_climate(&sim, &edit, &params, &HydrologyConfig::default())?;
            metrics_ms.insert("stream_edit_climate".into(), elapsed_ms(t2));
            std::hint::black_box(pass);
        }
        BenchPhase::RouteHydro => {
            let world = generate_synthetic_world(kind, w, h, seed)?;
            let sim = simulate_climate(&world, &params, &sim_cfg, &mut NoopObserver)?;
            let edit = world.effective_grid(params.sea_level_offset_m);
            drop(world);

            let t0 = Instant::now();
            let pass = stream_edit_climate(&sim, &edit, &params, &HydrologyConfig::default())?;
            metrics_ms.insert("stream_edit_climate".into(), elapsed_ms(t0));

            let t1 = Instant::now();
            let products = pass.route_hydrology(&edit)?;
            metrics_ms.insert("route_hydrology".into(), elapsed_ms(t1));

            let t2 = Instant::now();
            let rivers = products.hydrology.extract_river_polylines(600.0);
            metrics_ms.insert("extract_rivers".into(), elapsed_ms(t2));
            std::hint::black_box((products, rivers));
        }
        BenchPhase::WorldSim => {
            let mut ws = WorldState::new_synthetic(kind, w, h, Some(seed))?;
            let t0 = Instant::now();
            let summary = ws.run_simulation(params, Some(sim_cfg), &mut NoopObserver)?;
            metrics_ms.insert("run_simulation".into(), elapsed_ms(t0));
            std::hint::black_box((ws, summary));
        }
        BenchPhase::BrushUndo => {
            let mut ws = WorldState::new_synthetic(kind, w, h, Some(seed))?;
            let cases: &[(&str, BrushKind, f32)] = &[
                ("raise_400km", BrushKind::Raise, 400.0),
                ("raise_1500km", BrushKind::Raise, 1500.0),
                ("raise_4000km", BrushKind::Raise, 4000.0),
                ("smooth_1500km", BrushKind::Smooth, 1500.0),
                ("ridge_1500km", BrushKind::MountainRidge, 1500.0),
            ];
            let mut stroke_id = 1_u64;
            for &(label, bkind, radius_km) in cases {
                let mut samples = [0.0_f64; 3];
                for sample in &mut samples {
                    let t0 = Instant::now();
                    let wire = ws.apply_brush_wire_bytes(BrushStroke {
                        kind: bkind,
                        lat_deg: 0.0,
                        lon_deg: 0.0,
                        radius_km,
                        strength: 0.5,
                        falloff: BrushFalloff::Smooth,
                        target_elevation_m: None,
                        lock: BrushLock::None,
                        stroke_id: Some(stroke_id),
                        seed: Some(42),
                        erosion_mode: aether_engine::ErosionBrushMode::Combined,
                    })?;
                    *sample = elapsed_ms(t0);
                    std::hint::black_box(wire);
                    stroke_id += 1;
                }
                metrics_ms.insert(label.into(), median_ms(&mut samples));
            }
            let t_undo = Instant::now();
            let u = ws.undo_patch();
            metrics_ms.insert("undo_patch".into(), elapsed_ms(t_undo));
            let t_redo = Instant::now();
            let r = ws.redo_patch();
            metrics_ms.insert("redo_patch".into(), elapsed_ms(t_redo));
            std::hint::black_box((u, r));

            // Exercise 64 distinct large strokes so peak RSS reflects a full Undo stack.
            let t64 = Instant::now();
            for i in 0..64_u64 {
                let lon = -160.0 + (i as f64) * 5.0;
                let lat = -40.0 + ((i % 9) as f64) * 10.0;
                let patch = ws.apply_brush_patch(BrushStroke {
                    kind: BrushKind::Raise,
                    lat_deg: lat,
                    lon_deg: lon,
                    radius_km: 1500.0,
                    strength: 0.3,
                    falloff: BrushFalloff::Smooth,
                    target_elevation_m: None,
                    lock: BrushLock::None,
                    stroke_id: Some(stroke_id + i),
                    seed: None,
                    erosion_mode: aether_engine::ErosionBrushMode::Combined,
                })?;
                std::hint::black_box(patch);
            }
            metrics_ms.insert("undo_64_large_strokes".into(), elapsed_ms(t64));
            std::hint::black_box(ws);
        }
        BenchPhase::IpcLayers => {
            let mut ws = WorldState::new_synthetic(kind, w, h, Some(seed))?;
            ws.run_simulation(params, Some(sim_cfg), &mut NoopObserver)?;

            // Cold monthly downscales (measured once before cache hit).
            for (label, layer, month) in [
                ("temp_m0_cold_wire", LayerId::Temperature, Some(0)),
                ("precip_m0_cold_wire", LayerId::Precipitation, Some(0)),
            ] {
                let t0 = Instant::now();
                let wire = ws.layer_wire_bytes(layer, month)?;
                metrics_ms.insert(label.into(), elapsed_ms(t0));
                sizes_mb.insert(label.into(), wire.len() as f64 / (1024.0 * 1024.0));
                std::hint::black_box(wire);
            }

            // Warm / cached layers (median of 3).
            for (label, layer, month) in [
                ("elevation_wire", LayerId::Elevation, None),
                ("biome_wire", LayerId::Biome, None),
                ("precip_m0_warm_wire", LayerId::Precipitation, Some(0)),
            ] {
                let mut samples = [0.0_f64; 3];
                let mut wire_len = 0_usize;
                for sample in &mut samples {
                    let t0 = Instant::now();
                    let wire = ws.layer_wire_bytes(layer, month)?;
                    *sample = elapsed_ms(t0);
                    wire_len = wire.len();
                    std::hint::black_box(wire);
                }
                metrics_ms.insert(label.into(), median_ms(&mut samples));
                sizes_mb.insert(label.into(), wire_len as f64 / (1024.0 * 1024.0));
            }
        }
        BenchPhase::ProjectIo => {
            let mut ws = WorldState::new_synthetic(kind, w, h, Some(seed))?;
            let path = std::env::temp_dir().join(format!(
                "aether_bench_{w}x{h}_{}.aether",
                std::process::id()
            ));

            let t_save = Instant::now();
            let saved_bytes = ws.save_project_path(&path)?;
            metrics_ms.insert("save_aether".into(), elapsed_ms(t_save));
            sizes_mb.insert("aether_file".into(), saved_bytes as f64 / (1024.0 * 1024.0));

            let t_load = Instant::now();
            let meta = ws.load_project_path(&path)?;
            metrics_ms.insert("load_aether".into(), elapsed_ms(t_load));

            let _ = fs::remove_file(&path);
            std::hint::black_box(meta);
        }
        BenchPhase::Exports => {
            let mut ws = WorldState::new_synthetic(kind, w, h, Some(seed))?;
            ws.run_simulation(params, Some(sim_cfg), &mut NoopObserver)?;

            let base_dir = std::env::temp_dir()
                .join(format!("aether_bench_exp_{w}x{h}_{}", std::process::id()));
            fs::create_dir_all(&base_dir)?;

            let reqs: Vec<(&str, ExportRequest)> = vec![
                (
                    "png_biome",
                    ExportRequest {
                        format: ExportFormat::PngRender,
                        destination_path: base_dir.join("biome.png").display().to_string(),
                        layer: Some(LayerId::Biome),
                        month: None,
                        include_monthly_sequence: false,
                        overlays: ExportOverlayConfig::default(),
                        crop: None,
                        bundle_encoding: BundleEncoding::RawBinary,
                        bundle_resolution: BundleResolution::EditGrid,
                        as_zip: false,
                        include_rivers_json: false,
                        monthly_layers: Vec::new(),
                    },
                ),
                (
                    "heightmap16",
                    ExportRequest {
                        format: ExportFormat::Heightmap16Bit,
                        destination_path: base_dir.join("heightmap.png").display().to_string(),
                        layer: None,
                        month: None,
                        include_monthly_sequence: false,
                        overlays: ExportOverlayConfig::default(),
                        crop: None,
                        bundle_encoding: BundleEncoding::RawBinary,
                        bundle_resolution: BundleResolution::EditGrid,
                        as_zip: false,
                        include_rivers_json: false,
                        monthly_layers: Vec::new(),
                    },
                ),
                (
                    "masks_dir",
                    ExportRequest {
                        format: ExportFormat::CategoricalMasks,
                        destination_path: base_dir.join("masks").display().to_string(),
                        layer: None,
                        month: None,
                        include_monthly_sequence: false,
                        overlays: ExportOverlayConfig::default(),
                        crop: None,
                        bundle_encoding: BundleEncoding::RawBinary,
                        bundle_resolution: BundleResolution::EditGrid,
                        as_zip: false,
                        include_rivers_json: false,
                        monthly_layers: Vec::new(),
                    },
                ),
                (
                    "bundle_static_raw_zip",
                    ExportRequest {
                        format: ExportFormat::GameDataBundle,
                        destination_path: base_dir
                            .join("bundle_static_raw.zip")
                            .display()
                            .to_string(),
                        layer: None,
                        month: None,
                        include_monthly_sequence: false,
                        overlays: ExportOverlayConfig::default(),
                        crop: None,
                        bundle_encoding: BundleEncoding::RawBinary,
                        bundle_resolution: BundleResolution::EditGrid,
                        as_zip: true,
                        include_rivers_json: true,
                        monthly_layers: Vec::new(),
                    },
                ),
                (
                    "bundle_static_raw_dir",
                    ExportRequest {
                        format: ExportFormat::GameDataBundle,
                        destination_path: base_dir
                            .join("bundle_static_raw_dir")
                            .display()
                            .to_string(),
                        layer: None,
                        month: None,
                        include_monthly_sequence: false,
                        overlays: ExportOverlayConfig::default(),
                        crop: None,
                        bundle_encoding: BundleEncoding::RawBinary,
                        bundle_resolution: BundleResolution::EditGrid,
                        as_zip: false,
                        include_rivers_json: true,
                        monthly_layers: Vec::new(),
                    },
                ),
                (
                    "bundle_monthly_raw_dir",
                    ExportRequest {
                        format: ExportFormat::GameDataBundle,
                        destination_path: base_dir
                            .join("bundle_monthly_raw_dir")
                            .display()
                            .to_string(),
                        layer: None,
                        month: None,
                        include_monthly_sequence: false,
                        overlays: ExportOverlayConfig::default(),
                        crop: None,
                        bundle_encoding: BundleEncoding::RawBinary,
                        bundle_resolution: BundleResolution::EditGrid,
                        as_zip: false,
                        include_rivers_json: false,
                        monthly_layers: vec![
                            ExportMonthlyLayer::Temperature,
                            ExportMonthlyLayer::Precipitation,
                            ExportMonthlyLayer::SoilMoisture,
                            ExportMonthlyLayer::Runoff,
                        ],
                    },
                ),
            ];

            for (label, req) in reqs {
                let t0 = Instant::now();
                let rep = ws.export_file(&req)?;
                metrics_ms.insert(label.into(), elapsed_ms(t0));
                sizes_mb.insert(label.into(), rep.total_bytes as f64 / (1024.0 * 1024.0));
            }

            let _ = fs::remove_dir_all(&base_dir);
        }
    }

    Ok(WorkerOutput {
        metrics_ms,
        sizes_mb,
    })
}

fn find_baseline_phase<'a>(
    baseline: Option<&'a BenchReport>,
    w: usize,
    h: usize,
    phase: &str,
) -> Option<&'a PhaseReport> {
    baseline?
        .runs
        .iter()
        .find(|r| r.edit_width == w && r.edit_height == h)?
        .phases
        .iter()
        .find(|p| p.phase == phase)
}

fn print_summary(report: &BenchReport, baseline: Option<&BenchReport>, out: &Path) {
    println!(
        "bench complete (sim={}x{}) -> {}",
        report.sim_width,
        report.sim_height,
        out.display()
    );
    for run in &report.runs {
        println!("\n=== Edit Grid {}x{} ===", run.edit_width, run.edit_height);
        for p in &run.phases {
            let base = find_baseline_phase(baseline, run.edit_width, run.edit_height, &p.phase);
            let rss_str = match (p.peak_rss_mb, base.and_then(|b| b.peak_rss_mb)) {
                (Some(cur), Some(old)) => {
                    let delta = cur - old;
                    let pct = if old > 0.0 { delta / old * 100.0 } else { 0.0 };
                    format!("{cur:>7.1} MiB ({delta:+.1} MiB / {pct:+.1}%)")
                }
                (Some(cur), None) => format!("{cur:>7.1} MiB"),
                (None, _) => "n/a".to_string(),
            };
            println!("  [{:<12}] peak_rss = {rss_str}", p.phase);
            for (k, &ms) in &p.metrics_ms {
                let delta_str = match base.and_then(|b| b.metrics_ms.get(k)) {
                    Some(&old) => {
                        let d = ms - old;
                        let pct = if old > 0.0 { d / old * 100.0 } else { 0.0 };
                        format!(" ({d:+.2} ms / {pct:+.1}%)")
                    }
                    None => String::new(),
                };
                println!("    - {k:<24} {ms:>8.2} ms{delta_str}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_resolutions_and_peak_rss_formats() {
        assert_eq!(
            parse_resolutions("2048x1024,4096x2048").expect("valid resolutions"),
            vec![(2048, 1024), (4096, 2048)]
        );
        assert!(parse_resolutions("").is_err());
        assert!(parse_resolutions("0x1024").is_err());

        let mac_stderr = "  1.04 real\n  1073741824  maximum resident set size\n";
        assert!((parse_peak_rss_mb(mac_stderr).expect("mac rss") - 1024.0).abs() < 1e-6);

        let linux_stderr = "\tMaximum resident set size (kbytes): 524288\n";
        assert!((parse_peak_rss_mb(linux_stderr).expect("linux rss") - 512.0).abs() < 1e-6);
    }
}
