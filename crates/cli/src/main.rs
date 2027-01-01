mod atlas;
mod bench;
mod fixtures;
mod font;
mod palette;
mod palette_ts;
mod realms_preview;
mod region_preview;
mod report;
mod serve_dev;
mod tectonics_preview;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use aether_engine::{
    Biome, BundleEncoding, BundleResolution, ClassificationMaps, DEFAULT_EDIT_HEIGHT,
    DEFAULT_EDIT_WIDTH, DEFAULT_SIM_HEIGHT, DEFAULT_SIM_WIDTH, EditProducts, ErosionPreset,
    ErosionWeather, ExportFormat, ExportMonthlyLayer, ExportOverlayConfig, ExportRequest,
    GeoCropBounds, Grid, HydrologyConfig, HydrologyMaps, KoppenClass, LayerId, NoopErosionObserver,
    NoopObserver, PlanetParams, SEAWATER_FREEZING_C, SimClimate, SimConfig, SimObserver,
    SimProgress, SimStage, SyntheticWorldKind, WorldElevation, WorldSimOptions, WorldSimulation,
    WorldState, classify_sim_grid, erode_global, generate_procedural_world,
    generate_synthetic_world, koppen_agreement, simulate_world,
};
use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::atlas::{
    AtlasSummary, EarthOverlayRefs, render_diff_png, render_erosion_comparison_png,
    render_world_atlas,
};
use crate::fixtures::{EarthFixtures, OceanSstContrast};
use crate::report::{
    DiffReport, ImageDiffReport, KoppenAgreementReport, LandmarkClimateReport, MonsoonCheckReport,
    OceanSstContrastReport, ValidationReport, WorldDiff, WorldReport,
};
use crate::serve_dev::{DevWorldPreset, ServeDevConfig, run_serve_dev};

#[derive(Debug, Default, Clone, Copy)]
#[expect(
    clippy::struct_field_names,
    reason = "explicit physical unit suffix (_ms) per repo convention"
)]
struct StageTimings {
    ocean_ms: f64,
    atmosphere_ms: f64,
    temperature_ms: f64,
    moisture_ms: f64,
}

/// All per-world products of one simulate → classify → hydrology pipeline run.
pub(crate) struct WorldRun {
    pub edit: Grid<f32>,
    lake_filled_elev_m: Option<Grid<f32>>,
    pub climate: SimClimate,
    pub sim_classes: ClassificationMaps,
    pub edit_classes: ClassificationMaps,
    pub hydro: HydrologyMaps,
    timings: StageTimings,
    /// Wall time since `start` (includes loading/generating the world).
    elapsed_ms: f64,
    classification_ms: f64,
    hydrology_ms: f64,
    lake_resolve_ms: f64,
}

impl WorldRun {
    /// Elevation (`m`) to downscale `climate` over: water surface on lakes, terrain elsewhere.
    pub(crate) fn climate_elev_m(&self) -> &Grid<f32> {
        self.lake_filled_elev_m.as_ref().unwrap_or(&self.edit)
    }
}

/// Runs the engine's full world simulation on `world`, timing each part; `start` marks when the
/// world began loading so `elapsed_ms` covers the whole world.
fn run_world(
    start: Instant,
    world: &WorldElevation,
    params: &PlanetParams,
    options: &WorldSimOptions,
) -> Result<WorldRun> {
    let mut timer = StageTimerObserver::new();
    let edit = world.effective_grid(params.sea_level_offset_m);
    let WorldSimulation {
        climate,
        edit_products:
            EditProducts {
                classification: edit_classes,
                hydrology: hydro,
                orographic_budget: _,
            },
        lake_filled_elev_m,
        downscaled_months: _,
        timings: sim_timings,
    } = simulate_world(world, &edit, params, options, &mut timer)?;
    let timings = timer.finish();

    let cls_start = Instant::now();
    let sim_classes = classify_sim_grid(&climate)?;
    let sim_classification_ms = cls_start.elapsed().as_secs_f64() * 1_000.0;

    Ok(WorldRun {
        edit,
        lake_filled_elev_m,
        climate,
        sim_classes,
        edit_classes,
        hydro,
        timings,
        elapsed_ms: start.elapsed().as_secs_f64() * 1_000.0,
        classification_ms: sim_classification_ms + sim_timings.edit_pass_ms,
        hydrology_ms: sim_timings.routing_ms,
        lake_resolve_ms: sim_timings.lake_resolve_ms,
    })
}

struct StageTimerObserver {
    current: Option<(SimStage, Instant)>,
    timings: StageTimings,
}

impl StageTimerObserver {
    fn new() -> Self {
        Self {
            current: None,
            timings: StageTimings::default(),
        }
    }

    fn record_current(&mut self, now: Instant) {
        if let Some((stage, start)) = self.current.take() {
            let ms = now.duration_since(start).as_secs_f64() * 1_000.0;
            match stage {
                SimStage::OceanGyresAndSst => self.timings.ocean_ms += ms,
                SimStage::SurfacePressureAndWinds => self.timings.atmosphere_ms += ms,
                SimStage::SurfaceTemperature => self.timings.temperature_ms += ms,
                SimStage::MoistureAndPrecipitation => self.timings.moisture_ms += ms,
                SimStage::HydrologyAndBiomes => {}
            }
        }
    }

    fn finish(mut self) -> StageTimings {
        self.record_current(Instant::now());
        self.timings
    }
}

impl SimObserver for StageTimerObserver {
    fn on_progress(&mut self, progress: SimProgress) {
        let now = Instant::now();
        match self.current {
            Some((stage, _)) if stage == progress.stage => {}
            _ => {
                self.record_current(now);
                self.current = Some((progress.stage, now));
            }
        }
    }
}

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
        /// Skip feeding emergent lakes back into the climate (for before/after comparison).
        #[arg(long, default_value_t = false)]
        no_lake_feedback: bool,
        /// Barrier length (km) that a 1000 m³/s lake outlet cuts through; 0 keeps every barrier.
        #[arg(long, default_value_t = HydrologyConfig::default().outlet_retreat_km)]
        outlet_retreat_km: f64,
        /// Deepest gorge (m) a lake outlet can cut.
        #[arg(long, default_value_t = HydrologyConfig::default().max_outlet_incision_m)]
        max_outlet_incision_m: f32,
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
    /// Serve the real Rust `WorldState` over localhost binary HTTP endpoints for UI dev & Playwright.
    ServeDev(ServeDevConfig),
    /// Generate the UI's `palette.generated.ts` and `engine.generated.ts` (`--check` verifies them).
    PaletteTs {
        /// Output path of the palette module; `engine.generated.ts` is written beside it.
        #[arg(long, default_value = palette_ts::DEFAULT_OUT)]
        out: PathBuf,
        /// Fail instead of writing when the file on disk is stale.
        #[arg(long)]
        check: bool,
    },
    /// Headless Creator & Game-Dev Export Pack sharing the exact `crates/engine` pipeline as the UI.
    Export(CliExportArgs),
    /// Run isolated high-res (`2048×1024`, `4096×2048`) timing & peak-RSS benchmarks.
    Bench(bench::BenchArgs),
    /// Render before/after hydraulic & thermal erosion comparison PNGs for visual inspection.
    ErodePreview {
        /// Output directory for erosion comparison PNGs.
        #[arg(long, default_value = "target/agent-reports/erosion-preview")]
        out: PathBuf,
        /// Edit grid width.
        #[arg(long, default_value_t = DEFAULT_EDIT_WIDTH)]
        edit_width: usize,
        /// Edit grid height.
        #[arg(long, default_value_t = DEFAULT_EDIT_HEIGHT)]
        edit_height: usize,
    },
    /// Render plate-tectonic layouts (plates, provinces, coastlines) as contact sheets + metrics.
    TectonicsPreview(tectonics_preview::TectonicsPreviewArgs),
    /// Generate regional maps and render them beside the world they were made from.
    RegionPreview(region_preview::RegionPreviewArgs),
    /// Place cities, routes, provinces, and realms in simulated worlds and render them.
    RealmsPreview(realms_preview::RealmsPreviewArgs),
}

#[derive(Debug, Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "CLI boolean flags map directly to export overlay and archive options"
)]
struct CliExportArgs {
    /// Optional `.aether` project file to load (if omitted, generates `--world` preset).
    #[arg(long)]
    project: Option<PathBuf>,
    /// Preset world to generate when `--project` is omitted.
    #[arg(long, value_enum, default_value_t = DevWorldPreset::Cordillera)]
    world: DevWorldPreset,
    /// Output file or directory path (`.zip` extension automatically archives multi-file exports).
    #[arg(long)]
    out: PathBuf,
    /// Export format (`png-render`, `heightmap-16bit`, `categorical-masks`, `game-data-bundle`).
    #[arg(long, value_enum, default_value_t = CliExportFormat::GameDataBundle)]
    format: CliExportFormat,
    /// Display layer for `png-render` (e.g. `elevation`, `biome`, `koppen`, `temperature`, `precipitation`).
    #[arg(long)]
    layer: Option<String>,
    /// Optional single month (`0..11`) for `png-render`.
    #[arg(long)]
    month: Option<usize>,
    /// Emit all 12 months (`01_jan.png`..`12_dec.png`) for `png-render`.
    #[arg(long, default_value_t = false)]
    monthly_sequence: bool,
    /// Disable hillshade on `png-render`.
    #[arg(long, default_value_t = false)]
    no_hillshade: bool,
    /// Disable coastlines on `png-render`.
    #[arg(long, default_value_t = false)]
    no_coastlines: bool,
    /// Disable lake overlay on `png-render`.
    #[arg(long, default_value_t = false)]
    no_lakes: bool,
    /// Disable river overlay on `png-render`.
    #[arg(long, default_value_t = false)]
    no_rivers: bool,
    /// Disable legend footer bar on `png-render`.
    #[arg(long, default_value_t = false)]
    no_legend: bool,
    /// Optional saved bookmark name from `.aether` whose regional crop should be exported.
    #[arg(long)]
    bookmark: Option<String>,
    /// Optional explicit regional crop `lat_min,lat_max,lon_min,lon_max` (degrees).
    #[arg(long)]
    crop: Option<String>,
    /// Encoding for `game-data-bundle` (`raw-binary` or `png-16bit`).
    #[arg(long, value_enum, default_value_t = CliBundleEncoding::RawBinary)]
    encoding: CliBundleEncoding,
    /// Resolution for monthly layers in `game-data-bundle` (`edit-grid` or `sim-grid`).
    #[arg(long, value_enum, default_value_t = CliBundleResolution::EditGrid)]
    bundle_res: CliBundleResolution,
    /// Archive multi-file exports into a `.zip` file.
    #[arg(long, default_value_t = false)]
    zip: bool,
    /// Comma-separated monthly layers for `game-data-bundle` (e.g. `temperature,precipitation,wind_u,wind_v`).
    #[arg(long, value_delimiter = ',')]
    monthly: Vec<String>,
    /// Optional simulation grid width override.
    #[arg(long)]
    sim_width: Option<usize>,
    /// Optional simulation grid height override.
    #[arg(long)]
    sim_height: Option<usize>,
    /// Edit grid width when generating a preset world without `--project`.
    #[arg(long, default_value_t = DEFAULT_EDIT_WIDTH)]
    edit_width: usize,
    /// Edit grid height when generating a preset world without `--project`.
    #[arg(long, default_value_t = DEFAULT_EDIT_HEIGHT)]
    edit_height: usize,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliExportFormat {
    PngRender,
    Heightmap16Bit,
    CategoricalMasks,
    GameDataBundle,
}

impl From<CliExportFormat> for ExportFormat {
    fn from(value: CliExportFormat) -> Self {
        match value {
            CliExportFormat::PngRender => Self::PngRender,
            CliExportFormat::Heightmap16Bit => Self::Heightmap16Bit,
            CliExportFormat::CategoricalMasks => Self::CategoricalMasks,
            CliExportFormat::GameDataBundle => Self::GameDataBundle,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliBundleEncoding {
    RawBinary,
    Png16Bit,
}

impl From<CliBundleEncoding> for BundleEncoding {
    fn from(value: CliBundleEncoding) -> Self {
        match value {
            CliBundleEncoding::RawBinary => Self::RawBinary,
            CliBundleEncoding::Png16Bit => Self::Png16Bit,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliBundleResolution {
    EditGrid,
    SimGrid,
}

impl From<CliBundleResolution> for BundleResolution {
    fn from(value: CliBundleResolution) -> Self {
        match value {
            CliBundleResolution::EditGrid => Self::EditGrid,
            CliBundleResolution::SimGrid => Self::SimGrid,
        }
    }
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
            no_lake_feedback,
            outlet_retreat_km,
            max_outlet_incision_m,
        } => {
            let mut options = WorldSimOptions::new(SimConfig::new(sim_width, sim_height));
            options.lake_feedback = !no_lake_feedback;
            options.hydrology.outlet_retreat_km = outlet_retreat_km;
            options.hydrology.max_outlet_incision_m = max_outlet_incision_m;
            run_validate(&out, &fixtures, &options, (edit_width, edit_height))
        }
        Command::Diff { dir_a, dir_b, out } => {
            let out_dir = out.unwrap_or_else(|| dir_b.join("diff"));
            run_diff(&dir_a, &dir_b, &out_dir)
        }
        Command::ServeDev(cfg) => run_serve_dev(&cfg),
        Command::PaletteTs { out, check } => palette_ts::run(&out, check),
        Command::Export(args) => run_cli_export(&args),
        Command::Bench(args) => bench::run_bench(&args),
        Command::ErodePreview {
            out,
            edit_width,
            edit_height,
        } => run_erode_preview(&out, edit_width, edit_height),
        Command::TectonicsPreview(args) => tectonics_preview::run(&args),
        Command::RegionPreview(args) => region_preview::run(&args),
        Command::RealmsPreview(args) => realms_preview::run(&args),
    }
}

fn run_erode_preview(out_dir: &Path, edit_width: usize, edit_height: usize) -> Result<()> {
    fs::create_dir_all(out_dir)
        .with_context(|| format!("failed to create {}", out_dir.display()))?;
    let params = PlanetParams::default();
    let sim_cfg = SimConfig::default();

    let worlds: Vec<(&str, WorldElevation)> = vec![
        (
            "cordillera",
            generate_synthetic_world(
                SyntheticWorldKind::Cordillera,
                edit_width,
                edit_height,
                SyntheticWorldKind::Cordillera.default_seed(),
            )?,
        ),
        (
            "procedural",
            generate_procedural_world(
                edit_width,
                edit_height,
                42,
                &aether_engine::CustomTerrainParams::default(),
            )?,
        ),
    ];

    for (slug, world) in worlds {
        let before_run = run_world(
            Instant::now(),
            &world,
            &params,
            &WorldSimOptions::new(sim_cfg),
        )?;
        let weather = ErosionWeather::new(
            &before_run.hydro.annual_runoff_mm,
            &before_run.climate.atmosphere,
        );
        for (preset_slug, preset, use_weather) in [
            ("mature_weather", ErosionPreset::Mature, true),
            ("alpine_weather", ErosionPreset::Alpine, true),
            ("ancient_uniform", ErosionPreset::Ancient, false),
        ] {
            let mut eroded_grid = world.sculpted_grid().clone();
            let mut cfg = preset.config();
            cfg.use_simulated_weather = use_weather;
            let summary = erode_global(
                &mut eroded_grid,
                params.sea_level_offset_m,
                &cfg,
                Some(&weather),
                &mut NoopErosionObserver,
            )?;
            let eroded_world = WorldElevation::new(eroded_grid)?;
            let after_run = run_world(
                Instant::now(),
                &eroded_world,
                &params,
                &WorldSimOptions::new(sim_cfg),
            )?;

            let title = format!(
                "EROSION PREVIEW: {} / {} ({}X{})",
                slug.to_uppercase(),
                preset_slug.to_uppercase(),
                edit_width,
                edit_height
            );
            let subtitle = format!(
                "ITERS={} | TIME={:.0}MS | MEAN |DH|={:.1}M | MAX CUT={:.0}M | MAX DEP={:.0}M | WEATHER={}",
                summary.iterations,
                summary.elapsed_ms,
                summary.mean_abs_delta_m,
                summary.max_incision_m,
                summary.max_deposition_m,
                if summary.used_simulated_weather {
                    "SIM"
                } else {
                    "UNIFORM"
                }
            );
            let out_png = out_dir.join(format!("{slug}_{preset_slug}.png"));
            render_erosion_comparison_png(&title, &subtitle, &before_run, &after_run, &out_png)?;
            println!(
                "wrote {} ({:.0} ms erosion, mean |dh|={:.1} m, cut={:.0} m, dep={:.0} m)",
                out_png.display(),
                summary.elapsed_ms,
                summary.mean_abs_delta_m,
                summary.max_incision_m,
                summary.max_deposition_m
            );
        }
    }
    Ok(())
}

fn parse_crop_arg(raw: &str) -> Result<GeoCropBounds> {
    let parts: Vec<f64> = raw
        .split(',')
        .map(|s| s.trim().parse::<f64>())
        .collect::<std::result::Result<Vec<_>, _>>()
        .with_context(|| {
            format!("invalid --crop `{raw}` (expected lat_min,lat_max,lon_min,lon_max)")
        })?;
    if parts.len() != 4 {
        bail!("--crop requires 4 comma-separated numbers: lat_min,lat_max,lon_min,lon_max");
    }
    let bounds = GeoCropBounds {
        lat_min_deg: parts[0],
        lat_max_deg: parts[1],
        lon_min_deg: parts[2],
        lon_max_deg: parts[3],
    };
    bounds.validate()?;
    Ok(bounds)
}

fn parse_monthly_layer(name: &str) -> Result<ExportMonthlyLayer> {
    match name.trim().to_ascii_lowercase().as_str() {
        "temperature" | "temp" => Ok(ExportMonthlyLayer::Temperature),
        "precipitation" | "precip" => Ok(ExportMonthlyLayer::Precipitation),
        "soil_moisture" | "soil" => Ok(ExportMonthlyLayer::SoilMoisture),
        "runoff" => Ok(ExportMonthlyLayer::Runoff),
        "wind_u" => Ok(ExportMonthlyLayer::WindU),
        "wind_v" => Ok(ExportMonthlyLayer::WindV),
        "sst" => Ok(ExportMonthlyLayer::Sst),
        "sea_ice_mask" | "sea_ice" => Ok(ExportMonthlyLayer::SeaIceMask),
        "ocean_current_u" => Ok(ExportMonthlyLayer::OceanCurrentU),
        "ocean_current_v" => Ok(ExportMonthlyLayer::OceanCurrentV),
        other => bail!("unknown monthly export layer `{other}`"),
    }
}

fn run_cli_export(args: &CliExportArgs) -> Result<()> {
    let mut state = if let Some(proj_path) = &args.project {
        let mut ws = WorldState::new_default_demo()?;
        ws.load_project_path(proj_path)
            .with_context(|| format!("failed to load project `{}`", proj_path.display()))?;
        ws
    } else {
        serve_dev::build_initial_world(
            args.world,
            args.edit_width,
            args.edit_height,
            None,
            Path::new("fixtures"),
        )?
    };

    let parsed_layer = match &args.layer {
        Some(raw) => Some(raw.parse::<LayerId>()?),
        None => None,
    };

    let format: ExportFormat = args.format.into();
    let needs_sim = match format {
        ExportFormat::Heightmap16Bit => false,
        ExportFormat::PngRender => {
            parsed_layer != Some(LayerId::Elevation) || args.monthly_sequence
        }
        ExportFormat::CategoricalMasks | ExportFormat::GameDataBundle => true,
    };

    let meta = state.meta();
    let sim_cfg = SimConfig::from_optional(args.sim_width, args.sim_height)
        .context("--sim-width and --sim-height must both be set (and valid) or both omitted")?;

    if needs_sim {
        let summary = state.run_simulation(meta.params, sim_cfg, &mut NoopObserver)?;
        println!(
            "Simulated `{}` ({}x{} edit, {}x{} sim) in {:.0} ms",
            meta.name,
            summary.edit_width,
            summary.edit_height,
            summary.sim_width,
            summary.sim_height,
            summary.elapsed_ms
        );
    }

    let crop = if let Some(raw_crop) = &args.crop {
        Some(parse_crop_arg(raw_crop)?)
    } else if let Some(bm_name) = &args.bookmark {
        let bm = state
            .meta()
            .bookmarks
            .into_iter()
            .find(|b| b.name.eq_ignore_ascii_case(bm_name))
            .with_context(|| format!("bookmark `{bm_name}` not found in project"))?;
        bm.crop_bounds
    } else {
        None
    };

    let monthly_layers = args
        .monthly
        .iter()
        .filter(|s| !s.trim().is_empty())
        .map(|s| parse_monthly_layer(s))
        .collect::<Result<Vec<_>>>()?;

    let req = ExportRequest {
        format,
        destination_path: args.out.display().to_string(),
        layer: parsed_layer,
        month: args.month,
        include_monthly_sequence: args.monthly_sequence,
        overlays: ExportOverlayConfig {
            hillshade: !args.no_hillshade,
            coastlines: !args.no_coastlines,
            lakes: !args.no_lakes,
            rivers: !args.no_rivers,
            include_legend: !args.no_legend,
        },
        crop,
        bundle_encoding: args.encoding.into(),
        bundle_resolution: args.bundle_res.into(),
        as_zip: args.zip,
        include_rivers_json: true,
        monthly_layers,
    };

    let report = state.export_file(&req)?;
    println!(
        "Exported {:?} -> {} ({} file(s), {} bytes)",
        report.format,
        report.output_path,
        report.files_written.len(),
        report.total_bytes
    );
    Ok(())
}

struct EarthValidationOutput {
    world_report: WorldReport,
    landmarks: Vec<LandmarkClimateReport>,
    sst_contrasts: Vec<OceanSstContrastReport>,
    monsoon_checks: Vec<MonsoonCheckReport>,
    koppen_score: Option<KoppenAgreementReport>,
}

fn evaluate_earth_landmarks(
    earth: &EarthFixtures,
    earth_run: &WorldRun,
) -> Result<Vec<LandmarkClimateReport>> {
    let earth_climate = &earth_run.climate;
    let earth_edit = &earth_run.edit;
    let earth_edit_classes = &earth_run.edit_classes;
    let encoding = &earth.reference.koppen_encoding;
    let earth_precip_annual_edit = &earth_run.hydro.annual_precip_mm;
    let earth_precip_jan_edit = earth_climate
        .moisture
        .downscale_precip_month_mm(0, earth_run.climate_elev_m())?;
    let earth_precip_jul_edit = earth_climate
        .moisture
        .downscale_precip_month_mm(6, earth_run.climate_elev_m())?;

    Ok(earth
        .reference
        .landmarks
        .iter()
        .map(|lm| {
            let edit_elevation_m = earth_edit.sample_bilinear(lm.lat, lm.lon);
            let air_elevation_m = earth_run.climate_elev_m().sample_bilinear(lm.lat, lm.lon);
            let (sx, sy) = earth_climate.sim_elevation_m.nearest_cell(lm.lat, lm.lon);
            let sim_elevation_m = *earth_climate.sim_elevation_m.get(sx, sy);
            let (ex, ey) = earth_edit.nearest_cell(lm.lat, lm.lon);
            let t_jan_c =
                earth_climate
                    .temperature
                    .sample_point_c(0, lm.lat, lm.lon, air_elevation_m);
            let t_jul_c =
                earth_climate
                    .temperature
                    .sample_point_c(6, lm.lat, lm.lon, air_elevation_m);
            let t_mean_f64: f64 = (0..aether_engine::MONTHS_PER_YEAR)
                .map(|m| {
                    f64::from(earth_climate.temperature.sample_point_c(
                        m,
                        lm.lat,
                        lm.lon,
                        air_elevation_m,
                    ))
                })
                .sum::<f64>()
                / aether_engine::MONTHS_PER_YEAR as f64;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "mean landmark temperature stored in f32"
            )]
            let t_mean_c = t_mean_f64 as f32;
            let p_annual_mm = earth_precip_annual_edit.sample_bilinear(lm.lat, lm.lon);
            let p_jan_mm = earth_precip_jan_edit.sample_bilinear(lm.lat, lm.lon);
            let p_jul_mm = earth_precip_jul_edit.sample_bilinear(lm.lat, lm.lon);

            let mod_k = KoppenClass::from_id(*earth_edit_classes.koppen.get(ex, ey))
                .unwrap_or(KoppenClass::Ocean);
            let mod_b =
                Biome::from_id(*earth_edit_classes.biome.get(ex, ey)).unwrap_or(Biome::Ocean);
            let ref_k = encoding
                .class_ids
                .get(&lm.koppen_ref)
                .and_then(|&id| KoppenClass::from_id(id))
                .unwrap_or(KoppenClass::Ocean);

            LandmarkClimateReport {
                name: lm.name.clone(),
                lat: lm.lat,
                lon: lm.lon,
                edit_elevation_m,
                sim_elevation_m,
                sim_is_land: sim_elevation_m >= 0.0,
                ref_is_land_180x90: lm.is_land_180x90,
                t_jan_c,
                t_jul_c,
                t_mean_c,
                ref_t_jan_c: lm.t_jan_c,
                ref_t_jul_c: lm.t_jul_c,
                ref_t_mean_c: lm.t_mean_c,
                t_mean_err_c: t_mean_f64 - lm.t_mean_c,
                p_annual_mm,
                p_jan_mm,
                p_jul_mm,
                ref_p_annual_mm: lm.p_annual_mm,
                ref_p_jan_mm: lm.p_jan_mm,
                ref_p_jul_mm: lm.p_jul_mm,
                koppen_ref: lm.koppen_ref.clone(),
                zone_ref: lm.zone_ref.clone(),
                koppen_modeled: mod_k.code().to_string(),
                zone_modeled: mod_k.zone().code().to_string(),
                biome_modeled: mod_b.code().to_string(),
                koppen_tolerant_match: mod_k.is_tolerant_match(ref_k),
            }
        })
        .collect())
}

fn validate_earth_world(
    fixtures_dir: &Path,
    out_dir: &Path,
    params: &PlanetParams,
    options: &WorldSimOptions,
) -> Result<EarthValidationOutput> {
    let sim_config = &options.sim_config;
    let earth_start = Instant::now();
    let earth = EarthFixtures::load(fixtures_dir)?;
    let earth_run = run_world(earth_start, &earth.elevation, params, options)?;

    let at_reference_grid = sim_config.sim_width == earth.koppen.width()
        && sim_config.sim_height == earth.koppen.height();
    let koppen_score = if at_reference_grid {
        let agree = koppen_agreement(&earth_run.sim_classes.koppen, &earth.koppen)?;
        Some(KoppenAgreementReport {
            compared_land_cells: agree.compared_land_cells,
            exact_koppen_area_pct: agree.exact_koppen_area_frac * 100.0,
            exact_zone_area_pct: agree.exact_zone_area_frac * 100.0,
            tolerant_koppen_area_pct: agree.tolerant_koppen_area_frac * 100.0,
            exact_koppen_cell_pct: agree.exact_koppen_cell_frac * 100.0,
            tolerant_koppen_cell_pct: agree.tolerant_koppen_cell_frac * 100.0,
            passes_freeze_gate: agree.tolerant_koppen_area_frac >= 0.70,
        })
    } else {
        None
    };

    let world_report = summarize_world("earth", "fixture", None, &earth_run, "earth_atlas.png");
    let earth_title = format!(
        "EARTH REFERENCE (FIXTURE {}X{}, SIM {}X{})",
        earth.elevation.width(),
        earth.elevation.height(),
        sim_config.sim_width,
        sim_config.sim_height
    );
    let land_ids = |ids: &BTreeMap<String, u8>| ids.values().filter(|&&id| id != 0).count();
    let encoding = &earth.reference.koppen_encoding;
    render_world_atlas(
        &earth_run,
        &AtlasSummary {
            title: &earth_title,
            subtitle: "STAGE 1.5: OCEAN + WINDS + TEMP + PRECIP + BIOMES + PRIORITY-FLOOD HYDROLOGY",
            report: &world_report,
        },
        Some(EarthOverlayRefs {
            koppen: &earth.koppen,
            koppen_class_count: land_ids(&encoding.class_ids),
            landmarks: &earth.reference.landmarks,
            sst_contrasts: &earth.reference.ocean_sst_contrasts,
            koppen_score: koppen_score.as_ref(),
        }),
        &out_dir.join(&world_report.atlas_file),
    )?;

    let landmarks = evaluate_earth_landmarks(&earth, &earth_run)?;
    let sst_contrasts =
        evaluate_sst_contrasts(&earth_run.climate, &earth.reference.ocean_sst_contrasts);
    let monsoon_checks = evaluate_monsoon_checks(&earth_run.climate);

    Ok(EarthValidationOutput {
        world_report,
        landmarks,
        sst_contrasts,
        monsoon_checks,
        koppen_score,
    })
}

fn print_validation_summary(report: &ValidationReport, out_dir: &Path) {
    println!(
        "validate complete in {:.1} ms (invariants_passed={}) -> {}",
        report.total_elapsed_ms,
        report.all_invariants_passed,
        out_dir.display()
    );
    for w in &report.worlds {
        println!(
            "  - {:<15} {:>6.1} ms (ocn {:>3.0}, atm {:>3.0}, tmp {:>3.0}, moi {:>3.0}, lak {:>3.0}, cls {:>2.0}, hyd {:>2.0}) | T={:>4.1}C (dTeq={:>3.1}) | P={:>4.0} (L:{:>4.0}/O:{:>4.0}, max {:>5.0}) | W_eq={:>3.1}/{:>3.1}/{:>3.1} | Qmax={:>7.0} m3/s | L={}/{} | {}",
            w.name,
            w.elapsed_ms,
            w.ocean_elapsed_ms,
            w.atmosphere_elapsed_ms,
            w.temperature_elapsed_ms,
            w.moisture_elapsed_ms,
            w.lake_resolve_elapsed_ms,
            w.classification_elapsed_ms,
            w.hydrology_elapsed_ms,
            w.temp_mean_c,
            w.eq_land_temp_swing_c,
            w.global_mean_precip_mm_yr,
            w.land_mean_precip_mm_yr,
            w.ocean_mean_precip_mm_yr,
            w.edit_precip_max_mm_yr,
            w.eq_land_wind_mps,
            w.eq_land_transport_wind_mps,
            w.eq_ocean_wind_mps,
            w.max_discharge_m3ps,
            w.freshwater_lake_count,
            w.endorheic_lake_count,
            w.atlas_file
        );
    }
    if let Some(score) = &report.earth_koppen_score {
        let status = if score.passes_freeze_gate {
            "PASS"
        } else {
            "BELOW GATE"
        };
        println!(
            "  Earth Koppen-Geiger agreement ({} land cells): tolerant={:.1}% [{}] | zone={:.1}% | exact={:.1}% (unweighted tol={:.1}%)",
            score.compared_land_cells,
            score.tolerant_koppen_area_pct,
            status,
            score.exact_zone_area_pct,
            score.exact_koppen_area_pct,
            score.tolerant_koppen_cell_pct
        );
    }
    println!("  Earth landmark climate (modeled vs ref):");
    for lm in &report.earth_landmarks {
        let tag = if lm.koppen_tolerant_match {
            "OK"
        } else {
            "DIFF"
        };
        println!(
            "    - {:<22} T={:>5.1}({:>5.1})C | P={:>4.0}({:>4.0}) mm | K={:<3}({:<3}) [{:>4}] | {}",
            lm.name,
            lm.t_mean_c,
            lm.ref_t_mean_c,
            lm.p_annual_mm,
            lm.ref_p_annual_mm,
            lm.koppen_modeled,
            lm.koppen_ref,
            tag,
            lm.biome_modeled
        );
    }
}

fn run_validate(
    out_dir: &Path,
    fixtures_dir: &Path,
    options: &WorldSimOptions,
    (edit_width, edit_height): (usize, usize),
) -> Result<()> {
    let total_start = Instant::now();
    fs::create_dir_all(out_dir)
        .with_context(|| format!("failed to create output dir {}", out_dir.display()))?;

    let params = PlanetParams::default();
    params.validate()?;
    options.sim_config.validate()?;
    let SimConfig {
        sim_width,
        sim_height,
    } = options.sim_config;

    let mut worlds = Vec::with_capacity(4);
    let earth_out = validate_earth_world(fixtures_dir, out_dir, &params, options)?;
    worlds.push(earth_out.world_report);

    for kind in SyntheticWorldKind::ALL {
        let seed = kind.default_seed();
        let w_start = Instant::now();
        let world = generate_synthetic_world(kind, edit_width, edit_height, seed)?;
        let run = run_world(w_start, &world, &params, options)?;

        let slug = kind.slug();
        let atlas_file = format!("fantasy_{slug}_atlas.png");
        let report = summarize_world(slug, "synthetic", Some(seed), &run, &atlas_file);

        let subtitle = format!(
            "STAGE 1.5 BIOMES + PRIORITY-FLOOD HYDROLOGY (SEED={seed}) | EDIT={edit_width}X{edit_height} | SIM={sim_width}X{sim_height}"
        );
        render_world_atlas(
            &run,
            &AtlasSummary {
                title: kind.display_name(),
                subtitle: &subtitle,
                report: &report,
            },
            None,
            &out_dir.join(&atlas_file),
        )?;

        worlds.push(report);
    }

    let total_elapsed_ms = total_start.elapsed().as_secs_f64() * 1_000.0;
    let all_invariants_passed = worlds.iter().all(|w| w.invariants_passed);

    let report = ValidationReport {
        schema_version: 11,
        phase: "phase-1.5".to_string(),
        sim_width,
        sim_height,
        synthetic_edit_width: edit_width,
        synthetic_edit_height: edit_height,
        total_elapsed_ms,
        all_invariants_passed,
        worlds,
        earth_landmarks: earth_out.landmarks,
        earth_ocean_sst_contrasts: earth_out.sst_contrasts,
        earth_monsoon_checks: earth_out.monsoon_checks,
        earth_koppen_score: earth_out.koppen_score,
    };

    let report_path = out_dir.join("report.json");
    let json = serde_json::to_string_pretty(&report)?;
    fs::write(&report_path, json)
        .with_context(|| format!("failed to write {}", report_path.display()))?;

    print_validation_summary(&report, out_dir);

    if !all_invariants_passed {
        bail!(
            "one or more world invariants failed; inspect {}",
            report_path.display()
        );
    }
    Ok(())
}

/// Evaluates all Earth cross-ocean SST contrast pairs against modeled annual mean SST.
fn evaluate_sst_contrasts(
    climate: &SimClimate,
    contrasts: &[OceanSstContrast],
) -> Vec<OceanSstContrastReport> {
    let mean_sst = climate.ocean.annual_mean_sst_c();
    contrasts
        .iter()
        .map(|pair| {
            let sst_a = sample_nearest_ocean(
                &mean_sst,
                &climate.ocean_mask,
                pair.point_a.lat,
                pair.point_a.lon,
            );
            let sst_b = sample_nearest_ocean(
                &mean_sst,
                &climate.ocean_mask,
                pair.point_b.lat,
                pair.point_b.lon,
            );
            let modeled_delta_c = sst_a - sst_b;
            let sign_matches = (f64::from(modeled_delta_c) * pair.delta_mean_c) > 0.0;
            OceanSstContrastReport {
                pair: pair.pair.clone(),
                point_a_name: pair.point_a.name.clone(),
                point_b_name: pair.point_b.name.clone(),
                point_a_sst_mean_c: sst_a,
                point_b_sst_mean_c: sst_b,
                modeled_delta_c,
                ref_delta_c: pair.delta_mean_c,
                sign_matches,
            }
        })
        .collect()
}

/// Samples `field` at `(lat, lon)` from the nearest ocean cell (expanding up to 2 cells if a
/// coastal coordinate rounds onto a land cell at coarse sim resolution).
fn sample_nearest_ocean(field: &Grid<f32>, ocean_mask: &Grid<u8>, lat: f64, lon: f64) -> f32 {
    let (cx, cy) = field.nearest_cell(lat, lon);
    if *ocean_mask.get(cx, cy) != 0 {
        return *field.get(cx, cy);
    }
    #[expect(clippy::cast_possible_wrap, reason = "grid coordinates fit in isize")]
    let (icx, icy) = (cx as isize, cy as isize);
    for radius in 1_isize..=2 {
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let x = field.wrap_x(icx + dx);
                let y = field.clamp_y(icy + dy);
                if *ocean_mask.get(x, y) != 0 {
                    return *field.get(x, y);
                }
            }
        }
    }
    *field.get(cx, cy)
}

/// Evaluates seasonal Jan-vs-Jul monsoon wind reversal in key Earth monsoon corridors.
fn evaluate_monsoon_checks(climate: &SimClimate) -> Vec<MonsoonCheckReport> {
    const CHECKS: [(&str, f64, f64); 3] = [
        ("india_arabian_sea", 15.0, 70.0),
        ("india_pune", 18.5, 74.5),
        ("east_asia_south_china", 22.0, 114.0),
    ];

    let atm = &climate.atmosphere;
    CHECKS
        .iter()
        .map(|&(region, lat, lon)| {
            let u_jan = atm.wind_u_monthly_mps[0].sample_bilinear(lat, lon);
            let v_jan = atm.wind_v_monthly_mps[0].sample_bilinear(lat, lon);
            let u_jul = atm.wind_u_monthly_mps[6].sample_bilinear(lat, lon);
            let v_jul = atm.wind_v_monthly_mps[6].sample_bilinear(lat, lon);
            let p_jan_hpa = atm.pressure_monthly_pa[0].sample_bilinear(lat, lon) * 0.01;
            let p_jul_hpa = atm.pressure_monthly_pa[6].sample_bilinear(lat, lon) * 0.01;

            let mag_jan = u_jan.hypot(v_jan);
            let mag_jul = u_jul.hypot(v_jul);
            let reversal_angle_deg = if mag_jan > 1.0e-3 && mag_jul > 1.0e-3 {
                let cos_a =
                    ((u_jan * u_jul + v_jan * v_jul) / (mag_jan * mag_jul)).clamp(-1.0, 1.0);
                cos_a.acos().to_degrees()
            } else {
                0.0
            };

            MonsoonCheckReport {
                region: region.to_string(),
                lat,
                lon,
                u_jan_mps: u_jan,
                v_jan_mps: v_jan,
                u_jul_mps: u_jul,
                v_jul_mps: v_jul,
                p_jan_hpa,
                p_jul_hpa,
                reversal_angle_deg,
                reverses_seasonally: reversal_angle_deg >= 90.0 && p_jul_hpa < p_jan_hpa,
            }
        })
        .collect()
}

struct OceanSummaryStats {
    sst_min_c: f32,
    sst_max_c: f32,
    sst_mean_c: f64,
    max_ocean_speed_mps: f32,
    sst_above_freeze: bool,
}

fn compute_ocean_stats(climate: &SimClimate) -> OceanSummaryStats {
    let annual_sst = climate.ocean.annual_mean_sst_c();
    let mut sst_min_c = f32::INFINITY;
    let mut sst_max_c = f32::NEG_INFINITY;
    let mut sst_area_sum = 0.0_f64;
    let mut ocean_area_sum = 0.0_f64;
    let mut max_ocean_speed_mps = 0.0_f32;
    let mut sst_above_freeze = true;

    for month in &climate.ocean.sst_monthly_c {
        for (&t, &m) in month
            .as_slice()
            .iter()
            .zip(climate.ocean_mask.as_slice().iter())
        {
            if m != 0 {
                if t < SEAWATER_FREEZING_C - 1.0e-4 {
                    sst_above_freeze = false;
                }
                sst_min_c = sst_min_c.min(t);
                sst_max_c = sst_max_c.max(t);
            }
        }
    }
    for y in 0..annual_sst.height() {
        let area = annual_sst.cell_area_m2(y);
        for x in 0..annual_sst.width() {
            if *climate.ocean_mask.get(x, y) != 0 {
                sst_area_sum += f64::from(*annual_sst.get(x, y)) * area;
                ocean_area_sum += area;
                let u = *climate.ocean.current_u_mps.get(x, y);
                let v = *climate.ocean.current_v_mps.get(x, y);
                max_ocean_speed_mps = max_ocean_speed_mps.max(u.hypot(v));
            }
        }
    }
    let sst_mean_c = if ocean_area_sum > 0.0 {
        sst_area_sum / ocean_area_sum
    } else {
        0.0
    };
    if !sst_min_c.is_finite() {
        sst_min_c = 0.0;
        sst_max_c = 0.0;
    }
    OceanSummaryStats {
        sst_min_c,
        sst_max_c,
        sst_mean_c,
        max_ocean_speed_mps,
        sst_above_freeze,
    }
}

struct AtmosphereTempStats {
    pressure_min_hpa: f32,
    pressure_max_hpa: f32,
    max_wind_speed_mps: f32,
    eq_land_wind_mps: f64,
    eq_land_transport_wind_mps: f64,
    eq_ocean_wind_mps: f64,
    midlat_land_wind_mps: f64,
    midlat_ocean_wind_mps: f64,
    temp_min_c: f32,
    temp_max_c: f32,
    temp_mean_c: f64,
    eq_land_temp_swing_c: f64,
}

/// Equatorial `(min, max)` absolute-latitude band (`deg`) of the wind summary metrics.
const EQUATORIAL_BAND_DEG: (f64, f64) = (0.0, 5.0);
/// Equatorial absolute-latitude cap (`deg`) of the annual land temperature swing metric.
const EQUATORIAL_SWING_MAX_LAT_DEG: f64 = 4.0;
/// Mid-latitude `(min, max)` absolute-latitude band (`deg`) of the wind summary metrics.
const MIDLATITUDE_BAND_DEG: (f64, f64) = (35.0, 55.0);

/// Area-weighted mean annual sea-level temperature swing (`max_m - min_m`, `°C`) over land
/// within `|lat| <= max_abs_lat_deg`.
fn equatorial_land_temp_swing_c(
    sea_level_months_c: &[Grid<f32>; aether_engine::MONTHS_PER_YEAR],
    ocean_mask: &Grid<u8>,
    max_abs_lat_deg: f64,
) -> f64 {
    let g0 = &sea_level_months_c[0];
    let mut sum = 0.0_f64;
    let mut weight = 0.0_f64;
    for y in 0..g0.height() {
        if g0.lat_deg(y).abs() > max_abs_lat_deg {
            continue;
        }
        let area = g0.cell_area_m2(y);
        for x in 0..g0.width() {
            if *ocean_mask.get(x, y) != 0 {
                continue;
            }
            let mut t_min = f32::INFINITY;
            let mut t_max = f32::NEG_INFINITY;
            for month in sea_level_months_c {
                let t = *month.get(x, y);
                t_min = t_min.min(t);
                t_max = t_max.max(t);
            }
            sum += f64::from(t_max - t_min) * area;
            weight += area;
        }
    }
    if weight > 0.0 { sum / weight } else { 0.0 }
}

/// Area-weighted Jan/Jul mean wind speed (`m/s`) over the ocean or land cells of a latitude band.
fn band_wind_mean_mps(
    u_months: &[Grid<f32>; aether_engine::MONTHS_PER_YEAR],
    v_months: &[Grid<f32>; aether_engine::MONTHS_PER_YEAR],
    ocean_mask: &Grid<u8>,
    want_ocean: bool,
    (abs_lat_min, abs_lat_max): (f64, f64),
) -> f64 {
    let mut sum = 0.0_f64;
    let mut weight = 0.0_f64;
    for m in [0_usize, 6] {
        let u = &u_months[m];
        let v = &v_months[m];
        for y in 0..u.height() {
            let abs_lat = u.lat_deg(y).abs();
            if !(abs_lat_min..=abs_lat_max).contains(&abs_lat) {
                continue;
            }
            let area = u.cell_area_m2(y);
            for x in 0..u.width() {
                let is_ocean = *ocean_mask.get(x, y) != 0;
                if is_ocean == want_ocean {
                    let speed = f64::from(*u.get(x, y)).hypot(f64::from(*v.get(x, y)));
                    sum += speed * area;
                    weight += area;
                }
            }
        }
    }
    if weight > 0.0 { sum / weight } else { 0.0 }
}

fn compute_atmosphere_temp_stats(climate: &SimClimate) -> AtmosphereTempStats {
    let mut pressure_min_hpa = f32::INFINITY;
    let mut pressure_max_hpa = f32::NEG_INFINITY;
    let mut max_wind_speed_mps = 0.0_f32;
    for m in 0..aether_engine::MONTHS_PER_YEAR {
        let (pmin, pmax) = climate.atmosphere.pressure_monthly_pa[m].min_max();
        pressure_min_hpa = pressure_min_hpa.min(pmin * 0.01);
        pressure_max_hpa = pressure_max_hpa.max(pmax * 0.01);
        for (&u, &v) in climate.atmosphere.wind_u_monthly_mps[m]
            .as_slice()
            .iter()
            .zip(climate.atmosphere.wind_v_monthly_mps[m].as_slice().iter())
        {
            max_wind_speed_mps = max_wind_speed_mps.max(u.hypot(v));
        }
    }

    let mut temp_min_c = f32::INFINITY;
    let mut temp_max_c = f32::NEG_INFINITY;
    for month in &climate.temperature.surface_temp_monthly_c {
        let (tmin, tmax) = month.min_max();
        temp_min_c = temp_min_c.min(tmin);
        temp_max_c = temp_max_c.max(tmax);
    }
    let temp_mean_c = climate
        .temperature
        .annual_mean_surface_temp_c()
        .area_weighted_mean();

    let surface_wind_mps = |want_ocean, band_deg| {
        band_wind_mean_mps(
            &climate.atmosphere.wind_u_monthly_mps,
            &climate.atmosphere.wind_v_monthly_mps,
            &climate.ocean_mask,
            want_ocean,
            band_deg,
        )
    };

    AtmosphereTempStats {
        pressure_min_hpa,
        pressure_max_hpa,
        max_wind_speed_mps,
        eq_land_wind_mps: surface_wind_mps(false, EQUATORIAL_BAND_DEG),
        eq_land_transport_wind_mps: band_wind_mean_mps(
            &climate.moisture.transport_wind_u_monthly_mps,
            &climate.moisture.transport_wind_v_monthly_mps,
            &climate.ocean_mask,
            false,
            EQUATORIAL_BAND_DEG,
        ),
        eq_ocean_wind_mps: surface_wind_mps(true, EQUATORIAL_BAND_DEG),
        midlat_land_wind_mps: surface_wind_mps(false, MIDLATITUDE_BAND_DEG),
        midlat_ocean_wind_mps: surface_wind_mps(true, MIDLATITUDE_BAND_DEG),
        temp_min_c,
        temp_max_c,
        temp_mean_c,
        eq_land_temp_swing_c: equatorial_land_temp_swing_c(
            &climate.temperature.sealevel_temp_monthly_c,
            &climate.ocean_mask,
            EQUATORIAL_SWING_MAX_LAT_DEG,
        ),
    }
}

/// Summarizes one world from its effective edit grid and simulated climate state.
fn summarize_world(
    name: &str,
    kind: &str,
    seed: Option<u64>,
    run: &WorldRun,
    atlas_file: &str,
) -> WorldReport {
    let WorldRun {
        edit: edit_grid,
        climate,
        sim_classes,
        edit_classes,
        hydro: hydrology,
        timings,
        ..
    } = run;
    let sim_grid = &climate.sim_elevation_m;
    let (min_elevation_m, max_elevation_m) = edit_grid.min_max();
    let mean_elevation_m = edit_grid.area_weighted_mean();
    let sim_mean_elevation_m = sim_grid.area_weighted_mean();
    let land_fraction = edit_grid.area_weighted_fraction(|v| v >= 0.0);
    let sim_land_fraction = sim_grid.area_weighted_fraction(|v| v >= 0.0);

    let ocean = compute_ocean_stats(climate);
    let atm = compute_atmosphere_temp_stats(climate);

    let precip = compute_precip_stats(climate, &hydrology.annual_precip_mm, edit_grid);

    let koppen_class_count = count_distinct_land_ids(&edit_classes.koppen);
    let biome_class_count = count_distinct_land_ids(&edit_classes.biome);
    let classes_valid = sim_classes.is_valid_for(sim_grid.width(), sim_grid.height())
        && edit_classes.is_valid_for(edit_grid.width(), edit_grid.height());
    let hydro_valid = hydrology.is_valid_for(edit_grid.width(), edit_grid.height());

    let all_finite = edit_grid.is_all_finite() && climate.is_valid();
    let invariants_passed = all_finite
        && classes_valid
        && hydro_valid
        && (land_fraction - sim_land_fraction).abs() < 0.03
        && min_elevation_m >= -12_000.0
        && max_elevation_m <= 12_000.0
        && land_fraction > 0.01
        && land_fraction < 0.99
        && ocean.sst_above_freeze
        && ocean.sst_max_c <= 45.0
        && ocean.max_ocean_speed_mps < 5.0
        && atm.pressure_min_hpa >= 880.0
        && atm.pressure_max_hpa <= 1_100.0
        && atm.max_wind_speed_mps < 40.0
        && atm.temp_min_c >= -90.0
        && atm.temp_max_c <= 60.0
        && precip.min_mm_yr >= 0.0
        && (600.0..=1_400.0).contains(&precip.global_mean_mm_yr);

    WorldReport {
        name: name.to_string(),
        kind: kind.to_string(),
        seed,
        edit_width: edit_grid.width(),
        edit_height: edit_grid.height(),
        sim_width: sim_grid.width(),
        sim_height: sim_grid.height(),
        elapsed_ms: run.elapsed_ms,
        ocean_elapsed_ms: timings.ocean_ms,
        atmosphere_elapsed_ms: timings.atmosphere_ms,
        temperature_elapsed_ms: timings.temperature_ms,
        moisture_elapsed_ms: timings.moisture_ms,
        classification_elapsed_ms: run.classification_ms,
        hydrology_elapsed_ms: run.hydrology_ms,
        lake_resolve_elapsed_ms: run.lake_resolve_ms,
        min_elevation_m,
        max_elevation_m,
        mean_elevation_m,
        sim_mean_elevation_m,
        land_fraction,
        sim_land_fraction,
        sst_min_c: ocean.sst_min_c,
        sst_max_c: ocean.sst_max_c,
        sst_mean_c: ocean.sst_mean_c,
        max_ocean_speed_mps: ocean.max_ocean_speed_mps,
        pressure_min_hpa: atm.pressure_min_hpa,
        pressure_max_hpa: atm.pressure_max_hpa,
        max_wind_speed_mps: atm.max_wind_speed_mps,
        eq_land_wind_mps: atm.eq_land_wind_mps,
        eq_land_transport_wind_mps: atm.eq_land_transport_wind_mps,
        eq_ocean_wind_mps: atm.eq_ocean_wind_mps,
        midlat_land_wind_mps: atm.midlat_land_wind_mps,
        midlat_ocean_wind_mps: atm.midlat_ocean_wind_mps,
        temp_min_c: atm.temp_min_c,
        temp_max_c: atm.temp_max_c,
        temp_mean_c: atm.temp_mean_c,
        eq_land_temp_swing_c: atm.eq_land_temp_swing_c,
        global_mean_precip_mm_yr: precip.global_mean_mm_yr,
        land_mean_precip_mm_yr: precip.land_mean_mm_yr,
        ocean_mean_precip_mm_yr: precip.ocean_mean_mm_yr,
        precip_max_mm_yr: precip.max_mm_yr,
        edit_precip_max_mm_yr: precip.edit_max_mm_yr,
        edit_land_mean_precip_mm_yr: precip.edit_land_mean_mm_yr,
        koppen_class_count,
        biome_class_count,
        freshwater_lake_count: hydrology.stats.freshwater_lake_count,
        endorheic_lake_count: hydrology.stats.endorheic_lake_count,
        max_discharge_m3ps: hydrology.stats.max_discharge_m3ps,
        total_runoff_m3ps: hydrology.stats.total_runoff_m3ps,
        ocean_outflow_m3ps: hydrology.stats.ocean_outflow_m3ps,
        lake_evap_m3ps: hydrology.stats.lake_evap_m3ps,
        all_finite,
        invariants_passed,
        atlas_file: atlas_file.to_string(),
    }
}

/// Annual rain on the sim grid, and as downscaled onto the edit grid.
#[expect(
    clippy::struct_field_names,
    reason = "every field carries its physical unit"
)]
struct PrecipStats {
    global_mean_mm_yr: f64,
    land_mean_mm_yr: f64,
    ocean_mean_mm_yr: f64,
    min_mm_yr: f32,
    max_mm_yr: f32,
    edit_max_mm_yr: f32,
    edit_land_mean_mm_yr: f64,
}

fn compute_precip_stats(
    climate: &SimClimate,
    edit_annual_precip_mm: &Grid<f32>,
    edit_grid: &Grid<f32>,
) -> PrecipStats {
    let synoptic = climate.moisture.annual_precip_synoptic_mm();
    let (land_mean_mm_yr, ocean_mean_mm_yr) =
        split_land_ocean_area_mean(&synoptic, &climate.ocean_mask);
    let (min_mm_yr, max_mm_yr) = synoptic.min_max();
    let edit_ocean_mask = edit_grid.map(|&elev_m| u8::from(elev_m < 0.0));
    let (edit_land_mean_mm_yr, _) =
        split_land_ocean_area_mean(edit_annual_precip_mm, &edit_ocean_mask);
    PrecipStats {
        global_mean_mm_yr: synoptic.area_weighted_mean(),
        land_mean_mm_yr,
        ocean_mean_mm_yr,
        min_mm_yr,
        max_mm_yr,
        edit_max_mm_yr: edit_annual_precip_mm.min_max().1,
        edit_land_mean_mm_yr,
    }
}

fn split_land_ocean_area_mean(field: &Grid<f32>, ocean_mask: &Grid<u8>) -> (f64, f64) {
    let mut land_sum = 0.0_f64;
    let mut land_area = 0.0_f64;
    let mut ocean_sum = 0.0_f64;
    let mut ocean_area = 0.0_f64;
    for y in 0..field.height() {
        let area = field.cell_area_m2(y);
        for x in 0..field.width() {
            let val = f64::from(*field.get(x, y));
            if *ocean_mask.get(x, y) == 0 {
                land_sum += val * area;
                land_area += area;
            } else {
                ocean_sum += val * area;
                ocean_area += area;
            }
        }
    }
    let land_mean = if land_area > 0.0 {
        land_sum / land_area
    } else {
        0.0
    };
    let ocean_mean = if ocean_area > 0.0 {
        ocean_sum / ocean_area
    } else {
        0.0
    };
    (land_mean, ocean_mean)
}

fn count_distinct_land_ids(grid: &Grid<u8>) -> usize {
    let mut seen = [false; 256];
    for &id in grid.as_slice() {
        if id != 0 {
            seen[usize::from(id)] = true;
        }
    }
    seen.into_iter().filter(|&v| v).count()
}

fn load_report(dir: &Path) -> Result<ValidationReport> {
    let path = dir.join("report.json");
    let text =
        fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("failed to parse {}", path.display()))
}

fn build_world_diff(wa: &WorldReport, wb: &WorldReport) -> WorldDiff {
    WorldDiff {
        name: wb.name.clone(),
        elapsed_ms_a: wa.elapsed_ms,
        elapsed_ms_b: wb.elapsed_ms,
        elapsed_delta_ms: wb.elapsed_ms - wa.elapsed_ms,
        ocean_elapsed_delta_ms: wb.ocean_elapsed_ms - wa.ocean_elapsed_ms,
        atmosphere_elapsed_delta_ms: wb.atmosphere_elapsed_ms - wa.atmosphere_elapsed_ms,
        temperature_elapsed_delta_ms: wb.temperature_elapsed_ms - wa.temperature_elapsed_ms,
        moisture_elapsed_delta_ms: wb.moisture_elapsed_ms - wa.moisture_elapsed_ms,
        classification_elapsed_delta_ms: wb.classification_elapsed_ms
            - wa.classification_elapsed_ms,
        hydrology_elapsed_delta_ms: wb.hydrology_elapsed_ms - wa.hydrology_elapsed_ms,
        land_fraction_delta: wb.land_fraction - wa.land_fraction,
        mean_elevation_delta_m: wb.mean_elevation_m - wa.mean_elevation_m,
        max_elevation_delta_m: wb.max_elevation_m - wa.max_elevation_m,
        min_elevation_delta_m: wb.min_elevation_m - wa.min_elevation_m,
        sst_mean_delta_c: wb.sst_mean_c - wa.sst_mean_c,
        max_wind_speed_delta_mps: wb.max_wind_speed_mps - wa.max_wind_speed_mps,
        temp_mean_delta_c: wb.temp_mean_c - wa.temp_mean_c,
        global_mean_precip_delta_mm_yr: wb.global_mean_precip_mm_yr - wa.global_mean_precip_mm_yr,
        edit_precip_max_delta_mm_yr: wb.edit_precip_max_mm_yr - wa.edit_precip_max_mm_yr,
        edit_land_mean_precip_delta_mm_yr: wb.edit_land_mean_precip_mm_yr
            - wa.edit_land_mean_precip_mm_yr,
        max_discharge_delta_m3ps: wb.max_discharge_m3ps - wa.max_discharge_m3ps,
        invariants_passed_a: wa.invariants_passed,
        invariants_passed_b: wb.invariants_passed,
    }
}

fn print_diff_summary(diff_report: &DiffReport, out_dir: &Path) {
    println!(
        "diff complete -> {} (total {:+.1} ms / {:+.1}%)",
        out_dir.display(),
        diff_report.total_elapsed_delta_ms,
        diff_report.total_elapsed_delta_pct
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
}

fn run_diff(dir_a: &Path, dir_b: &Path, out_dir: &Path) -> Result<()> {
    let report_a = load_report(dir_a)?;
    let report_b = load_report(dir_b)?;

    fs::create_dir_all(out_dir)
        .with_context(|| format!("failed to create diff dir {}", out_dir.display()))?;

    let map_a: BTreeMap<&str, &WorldReport> = report_a
        .worlds
        .iter()
        .map(|w| (w.name.as_str(), w))
        .collect();
    let names_b: BTreeSet<&str> = report_b.worlds.iter().map(|w| w.name.as_str()).collect();
    let worlds_only_in_a: Vec<String> = map_a
        .keys()
        .filter(|name| !names_b.contains(*name))
        .map(|name| (*name).to_string())
        .collect();

    let mut world_diffs = Vec::new();
    let mut image_diffs = Vec::new();
    let mut worlds_only_in_b = Vec::new();
    let mut missing_atlases = Vec::new();

    for wb in &report_b.worlds {
        let Some(&wa) = map_a.get(wb.name.as_str()) else {
            worlds_only_in_b.push(wb.name.clone());
            continue;
        };
        world_diffs.push(build_world_diff(wa, wb));

        let (img_a, img_b) = (dir_a.join(&wa.atlas_file), dir_b.join(&wb.atlas_file));
        let mut atlases_present = true;
        for img in [&img_a, &img_b] {
            if !img.exists() {
                missing_atlases.push(img.display().to_string());
                atlases_present = false;
            }
        }
        if atlases_present {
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
        worlds_only_in_a,
        worlds_only_in_b,
        missing_atlases,
    };

    let diff_json_path = out_dir.join("diff_report.json");
    fs::write(&diff_json_path, serde_json::to_string_pretty(&diff_report)?)
        .with_context(|| format!("failed to write {}", diff_json_path.display()))?;

    print_diff_summary(&diff_report, out_dir);

    if !diff_report.is_complete() {
        for name in &diff_report.worlds_only_in_a {
            println!("  ! world `{name}` is in A but missing from B");
        }
        for name in &diff_report.worlds_only_in_b {
            println!("  ! world `{name}` is in B but missing from A");
        }
        for path in &diff_report.missing_atlases {
            println!("  ! atlas {path} is missing; image diff skipped");
        }
        bail!(
            "diff is incomplete: worlds or atlases missing from one run; inspect {}",
            diff_json_path.display()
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
    fn summary_invariants_hold_for_any_valid_sea_level_offset() {
        let world = generate_synthetic_world(
            SyntheticWorldKind::Supercontinent,
            128,
            64,
            SyntheticWorldKind::Supercontinent.default_seed(),
        )
        .unwrap();

        let mut prev_land_fraction = f64::INFINITY;
        let sim_cfg = SimConfig::new(72, 36);
        for offset_m in [
            aether_engine::params::MIN_SEA_LEVEL_OFFSET_M,
            0.0,
            aether_engine::params::MAX_SEA_LEVEL_OFFSET_M,
        ] {
            let params = PlanetParams {
                sea_level_offset_m: offset_m,
                ..PlanetParams::default()
            };
            let run = run_world(
                Instant::now(),
                &world,
                &params,
                &WorldSimOptions::new(sim_cfg),
            )
            .unwrap();
            let report = summarize_world("w", "synthetic", None, &run, "w.png");

            assert!(
                report.invariants_passed,
                "invariants failed at sea_level_offset_m={offset_m}: {report:?}"
            );
            assert!(
                (report.land_fraction - world.land_fraction_area_weighted(offset_m)).abs() < 1e-12
            );
            // Raising sea level must shrink land on both grids.
            assert!(report.land_fraction < prev_land_fraction);
            prev_land_fraction = report.land_fraction;
        }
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
        let options = WorldSimOptions::new(SimConfig::new(90, 45));

        run_validate(&dir_a, &fixtures, &options, (128, 64)).unwrap();
        run_validate(&dir_b, &fixtures, &options, (128, 64)).unwrap();
        run_diff(&dir_a, &dir_b, &diff_dir).unwrap();

        let report = load_report(&dir_a).unwrap();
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
        assert!(diff.is_complete());

        // Drop one world from B's report and delete another world's atlas from B: the diff must
        // record both and fail instead of silently comparing fewer worlds.
        let mut report_b = load_report(&dir_b).unwrap();
        let dropped = report_b.worlds.remove(0);
        let missing_atlas = dir_b.join(&report_b.worlds[0].atlas_file);
        fs::write(
            dir_b.join("report.json"),
            serde_json::to_string_pretty(&report_b).unwrap(),
        )
        .unwrap();
        fs::remove_file(&missing_atlas).unwrap();

        let incomplete_dir = temp_test_dir("diff_incomplete");
        assert!(run_diff(&dir_a, &dir_b, &incomplete_dir).is_err());
        let incomplete: DiffReport = serde_json::from_str(
            &fs::read_to_string(incomplete_dir.join("diff_report.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(incomplete.worlds_only_in_a, vec![dropped.name]);
        assert_eq!(incomplete.worlds_only_in_b, Vec::<String>::new());
        assert_eq!(
            incomplete.missing_atlases,
            vec![missing_atlas.display().to_string()]
        );
        assert_eq!(incomplete.images.len(), 2);

        let _ = fs::remove_dir_all(&incomplete_dir);
        let _ = fs::remove_dir_all(&dir_a);
        let _ = fs::remove_dir_all(&dir_b);
        let _ = fs::remove_dir_all(&diff_dir);
    }
}
