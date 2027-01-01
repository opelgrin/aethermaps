//! `region-preview`: regional maps next to the world they were made from, with agreement metrics.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use aether_engine::regional::{
    MAX_REGION_KM, OverlapCheck, Region, RegionChecks, RegionDetail, RegionFrame, RegionSettings,
    RegionSnapshot, WorldClimate, generate_region,
};
use aether_engine::tectonics::{TectonicParams, generate_tectonic_world};
use aether_engine::world_build::NoopWorldBuildObserver;
use aether_engine::{
    CustomTerrainParams, DEFAULT_EDIT_HEIGHT, DEFAULT_EDIT_WIDTH, Grid, HydrologyMaps,
    OrographicBudget, PlanetParams, SimConfig, SyntheticWorldKind, WorldElevation, WorldSimOptions,
    generate_procedural_world, generate_synthetic_world,
};
use anyhow::{Context, Result};
use clap::builder::{PossibleValuesParser, TypedValueParser};
use clap::{Args, ValueEnum};
use serde::Serialize;

use crate::atlas::regional::{Layer, WorldMaps, render_region_full, render_region_sheet};
use crate::fixtures::EarthFixtures;
use crate::{WorldRun, run_world};

#[derive(Debug, Args)]
pub(crate) struct RegionPreviewArgs {
    /// Output directory for map sheets and report.json.
    #[arg(long, default_value = "target/agent-reports/region-preview")]
    out: PathBuf,
    /// World to take regions from.
    #[arg(long, value_enum, default_value_t = PreviewWorld::Cordillera)]
    world: PreviewWorld,
    /// Seed of the world.
    #[arg(long)]
    seed: Option<u64>,
    /// Frame as `lat,lon,width_km,height_km`; may be repeated. Without it, a set of typical frames
    /// is chosen from the world.
    #[arg(long = "frame", allow_hyphen_values = true, value_parser = parse_frame)]
    frames: Vec<RegionFrame>,
    /// Seed of the small-scale relief.
    #[arg(long, default_value_t = 0)]
    variation: u64,
    /// Height of the added relief (1 = usual).
    #[arg(long, default_value_t = 1.0)]
    ruggedness: f32,
    /// Working-cell budget that determines the cell size.
    #[arg(long, value_parser = detail_parser(), default_value = RegionDetail::default().as_str())]
    detail: RegionDetail,
    /// Edit grid width of the world.
    #[arg(long, default_value_t = DEFAULT_EDIT_WIDTH)]
    edit_width: usize,
    /// Edit grid height of the world.
    #[arg(long, default_value_t = DEFAULT_EDIT_HEIGHT)]
    edit_height: usize,
    /// Directory containing Earth reference fixtures.
    #[arg(long, default_value = "fixtures")]
    fixtures: PathBuf,
    /// Also write every map at one pixel per cell.
    #[arg(long)]
    full: bool,
    /// Also build a region of another size and place that overlaps each frame, and compare the two.
    #[arg(long)]
    overlap: bool,
    /// Choose ordinary places (plain, desert, cold land, hills, mountains) instead of difficult ones.
    /// Maps are judged by eye on these. On Earth, they are places that people know.
    #[arg(long, conflicts_with = "frames")]
    gallery: bool,
}

/// Accepts the ids of [`RegionDetail`].
fn detail_parser() -> impl TypedValueParser<Value = RegionDetail> {
    PossibleValuesParser::new(RegionDetail::ALL.map(RegionDetail::as_str)).map(|id| {
        RegionDetail::ALL
            .into_iter()
            .find(|detail| detail.as_str() == id)
            .unwrap_or_default()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum PreviewWorld {
    Cordillera,
    Supercontinent,
    Archipelago,
    /// World built from plates.
    Plates,
    /// World built from noise.
    Procedural,
    /// Earth reference elevation (`512x256`).
    Earth,
}

#[derive(Debug, Serialize)]
struct RegionReport {
    name: String,
    frame: RegionFrame,
    cell_m: f64,
    build_ms: f64,
    checks: RegionChecks,
    /// Share of land that would have to change its biome to match the shares of the world.
    biome_difference: f64,
    overlap: Option<OverlapCheck>,
}

fn parse_frame(text: &str) -> Result<RegionFrame, String> {
    let numbers: Vec<f64> = text
        .split(',')
        .map(|part| part.trim().parse::<f64>().map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    let [center_lat_deg, center_lon_deg, width_km, height_km] = numbers[..] else {
        return Err("expected lat,lon,width_km,height_km".to_string());
    };
    let frame = RegionFrame {
        center_lat_deg,
        center_lon_deg,
        width_km,
        height_km,
    };
    frame.validate().map_err(|e| e.to_string())?;
    Ok(frame)
}

pub(crate) fn run(args: &RegionPreviewArgs) -> Result<()> {
    fs::create_dir_all(&args.out)
        .with_context(|| format!("failed to create {}", args.out.display()))?;
    let size = (args.edit_width, args.edit_height);
    let world = args.world.load(args.seed, size, &args.fixtures)?;
    let options = WorldSimOptions::new(SimConfig::default());
    let run = run_world(Instant::now(), &world, &PlanetParams::default(), &options)?;
    let frames = if args.gallery && args.world == PreviewWorld::Earth {
        known_places()
    } else if args.gallery {
        ordinary_places(&run.edit, &run.hydro)
    } else if args.frames.is_empty() {
        typical_frames(&run.edit, &run.hydro)
    } else {
        let named = |(i, &frame)| (format!("frame{}", i + 1), frame);
        args.frames.iter().enumerate().map(named).collect()
    };
    let slug = args.world.slug();
    let source = Source::new(run)?;
    let mut reports = Vec::new();
    for (name, frame) in frames {
        let name = format!("{slug}_{name}");
        reports.push(preview(args, &name, frame, &source)?);
    }
    let path = args.out.join(format!("{slug}_report.json"));
    fs::write(&path, serde_json::to_string_pretty(&reports)?)
        .with_context(|| format!("failed to write {}", path.display()))
}

impl PreviewWorld {
    /// Generates or loads this world. Earth keeps the size of its fixture.
    pub(crate) fn load(
        self,
        seed: Option<u64>,
        (w, h): (usize, usize),
        fixtures: &Path,
    ) -> Result<WorldElevation> {
        let synthetic = |kind: SyntheticWorldKind| {
            generate_synthetic_world(kind, w, h, seed.unwrap_or_else(|| kind.default_seed()))
        };
        Ok(match self {
            Self::Cordillera => synthetic(SyntheticWorldKind::Cordillera)?,
            Self::Supercontinent => synthetic(SyntheticWorldKind::Supercontinent)?,
            Self::Archipelago => synthetic(SyntheticWorldKind::Archipelago)?,
            Self::Procedural => {
                generate_procedural_world(w, h, seed.unwrap_or(1), &CustomTerrainParams::default())?
            }
            Self::Plates => {
                let mut params = TectonicParams::default();
                if let Some(seed) = seed {
                    params.layout_seed = seed;
                    params.detail_seed = seed;
                }
                generate_tectonic_world(&params, w, h, &mut NoopWorldBuildObserver)?.0
            }
            Self::Earth => EarthFixtures::load(fixtures)?.elevation,
        })
    }

    /// Name on the command line and in file names.
    pub(crate) fn slug(self) -> String {
        self.to_possible_value()
            .map_or_else(String::new, |v| v.get_name().to_string())
    }
}

fn preview(
    args: &RegionPreviewArgs,
    name: &str,
    frame: RegionFrame,
    source: &Source,
) -> Result<RegionReport> {
    let settings = RegionSettings {
        variation: args.variation,
        ruggedness: args.ruggedness,
    };
    let start = Instant::now();
    let snapshot = source.snapshot(frame, args.detail)?;
    let region = generate_region(&snapshot, settings, |_| Ok(()))?;
    let build_ms = start.elapsed().as_secs_f64() * 1.0e3;
    let checks = region.check(&snapshot);
    let biome_difference = source.biome_difference(&region);
    let summary = format!(
        "{:.0} x {:.0} KM | {} x {} ({:.0} M CELLS) | {:.1} S | HEIGHT OFF BY {:.0} M (P95 {:.0}) OVER {} CELLS | LAND {:.1}% (WORLD {:.1}%), {:.2}% MISPLACED | DISCHARGE OFF BY {:.1}% (P95 {:.1}%) AT {} POINTS | BIOMES DIFFER ON {:.1}%",
        frame.width_km,
        frame.height_km,
        region.elevation_m.width(),
        region.elevation_m.height(),
        region.cell_m,
        build_ms * 1.0e-3,
        checks.elevation_error_p50_m,
        checks.elevation_error_p95_m,
        checks.land_cells,
        100.0 * checks.region_land_share,
        100.0 * checks.world_land_share,
        100.0 * checks.misplaced_coast_share,
        100.0 * checks.discharge_error_p50,
        100.0 * checks.discharge_error_p95,
        checks.rivers.len(),
        100.0 * biome_difference,
    );
    println!(
        "{name} ({:.1}, {:.1})\n  {}",
        frame.center_lat_deg,
        frame.center_lon_deg,
        summary.to_lowercase()
    );
    for (layer, suffix) in [(Layer::Elevation, ""), (Layer::Biome, "_biome")] {
        render_region_sheet(
            &name.to_uppercase().replace('_', " "),
            &summary,
            (&region, layer),
            source.maps(),
            &args.out.join(format!("{name}{suffix}.png")),
        )?;
        if args.full {
            let path = args.out.join(format!("{name}{suffix}_full.png"));
            render_region_full(&region, layer, &path)?;
        }
    }
    let overlap = if args.overlap {
        Some(check_overlap(&region, args.detail, settings, source)?)
    } else {
        None
    };
    Ok(RegionReport {
        name: name.to_string(),
        frame,
        cell_m: region.cell_m,
        build_ms,
        checks,
        biome_difference,
        overlap,
    })
}

/// A finished world to take regions from.
struct Source {
    run: WorldRun,
    orographic_budget: OrographicBudget,
}

impl Source {
    fn new(run: WorldRun) -> Result<Self> {
        let orographic_budget = run
            .climate
            .moisture
            .orographic_budget(run.climate_elev_m())?;
        Ok(Self {
            run,
            orographic_budget,
        })
    }

    fn snapshot(&self, frame: RegionFrame, detail: RegionDetail) -> Result<RegionSnapshot> {
        let climate = WorldClimate {
            climate: &self.run.climate,
            surface_elevation_m: self.run.climate_elev_m(),
            orographic_budget: &self.orographic_budget,
        };
        let (elevation_m, hydrology) = (&self.run.edit, &self.run.hydro);
        Ok(RegionSnapshot::take(
            frame,
            detail,
            elevation_m,
            hydrology,
            &climate,
        )?)
    }

    const fn maps(&self) -> WorldMaps<'_> {
        WorldMaps {
            elevation_m: &self.run.edit,
            hydrology: &self.run.hydro,
            biome: &self.run.edit_classes.biome,
            koppen: &self.run.edit_classes.koppen,
        }
    }

    /// Share of land that would have to change its biome for all of them to cover as much of the
    /// region as they do in the world.
    fn biome_difference(&self, region: &Region) -> f64 {
        let mut counts = [[0.0_f64; 256]; 2];
        for (i, &biome) in region.biome.as_slice().iter().enumerate() {
            let w = region.biome.width();
            let (lat, lon) = region.lat_lon_deg(i % w, i / w);
            let (x, y) = self.run.edit.nearest_cell(lat, lon);
            counts[0][usize::from(biome)] += 1.0;
            counts[1][usize::from(*self.run.edit_classes.biome.get(x, y))] += 1.0;
        }
        let land = counts.map(|count| count[1..].iter().sum::<f64>().max(1.0));
        (1..256)
            .map(|b| (counts[0][b] / land[0] - counts[1][b] / land[1]).abs())
            .sum::<f64>()
            / 2.0
    }
}

/// Builds a larger region with another variation, a quarter of the frame to the northeast, and
/// compares the two where they overlap.
fn check_overlap(
    region: &Region,
    detail: RegionDetail,
    settings: RegionSettings,
    source: &Source,
) -> Result<OverlapCheck> {
    /// Smallest river that has to be the same (`m³/s`); the world view shows rivers of this size.
    const RIVER_M3PS: f32 = 600.0;
    /// Farthest that a river may move between the regions (`m`).
    const REACH_M: f64 = 3_000.0;
    let (w, h) = (region.elevation_m.width(), region.elevation_m.height());
    let (center_lat_deg, center_lon_deg) = region.lat_lon_deg(3 * w / 4, h / 4);
    let frame = RegionFrame {
        center_lat_deg,
        center_lon_deg,
        width_km: (1.5 * region.frame.width_km).min(f64::from(MAX_REGION_KM)),
        height_km: (1.5 * region.frame.height_km).min(f64::from(MAX_REGION_KM)),
    };
    let other_settings = RegionSettings {
        variation: settings.variation + 1,
        ..settings
    };
    let snapshot = source.snapshot(frame, detail)?;
    let other = generate_region(&snapshot, other_settings, |_| Ok(()))?;
    let overlap = region.check_overlap(&other, RIVER_M3PS, REACH_M);
    println!(
        "  overlap: {} cells, coast differs on {:.2}%, main rivers on {:.1}%, height by {:.0} m",
        overlap.cells,
        100.0 * overlap.coast_mismatch_share,
        100.0 * overlap.river_mismatch_share,
        overlap.height_difference_p50_m,
    );
    Ok(overlap)
}

fn named_frame(
    name: &str,
    (center_lat_deg, center_lon_deg): (f64, f64),
    (width_km, height_km): (f64, f64),
) -> (String, RegionFrame) {
    let frame = RegionFrame {
        center_lat_deg,
        center_lon_deg,
        width_km,
        height_km,
    };
    (name.to_string(), frame)
}

/// Places on Earth whose look is well known.
fn known_places() -> Vec<(String, RegionFrame)> {
    vec![
        named_frame("finland", (62.5, 26.5), (400.0, 400.0)),
        named_frame("alps", (46.7, 9.0), (400.0, 300.0)),
        named_frame("canadian_shield", (54.0, -95.0), (1_000.0, 800.0)),
        named_frame("kansas", (39.0, -97.0), (400.0, 300.0)),
        named_frame("amazon", (-5.0, -62.0), (800.0, 600.0)),
        named_frame("sahara", (24.0, 8.0), (600.0, 500.0)),
        named_frame("great_basin", (39.5, -116.5), (400.0, 400.0)),
        named_frame("ukraine", (49.0, 33.0), (200.0, 160.0)),
    ]
}

/// Whether a place fits, by relief (`m`), annual runoff (`mm`), and potential evaporation (`mm`).
type Qualifies<'a> = &'a dyn Fn(f32, f32, f32) -> bool;

/// One place of each common kind: the middle one of all cells that qualify, not the best one.
fn ordinary_places(
    elevation_m: &Grid<f32>,
    hydrology: &HydrologyMaps,
) -> Vec<(String, RegionFrame)> {
    /// Distance from the sea and between compared heights, in world cells.
    const REACH: usize = 3;
    let (w, h) = (elevation_m.width(), elevation_m.height());
    let around = |x: usize, y: usize| {
        (0..9).map(move |k| {
            let nx = (x + w + (k % 3) * REACH - REACH) % w;
            *elevation_m.get(nx, y + (k / 3) * REACH - REACH)
        })
    };
    let middle = |qualifies: Qualifies<'_>| {
        let cells: Vec<(usize, usize)> = (h / 12..h - h / 12)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let low = around(x, y).fold(f32::INFINITY, f32::min);
                let high = around(x, y).fold(f32::NEG_INFINITY, f32::max);
                let runoff_mm = *hydrology.annual_runoff_mm.get(x, y);
                let pet_mm = *hydrology.annual_pet_mm.get(x, y);
                low >= 0.0 && qualifies(high - low, runoff_mm, pet_mm)
            })
            .collect();
        cells
            .get(cells.len() / 2)
            .map(|&(x, y)| (elevation_m.lat_deg(y), elevation_m.lon_deg(x)))
    };
    let kinds: [(&str, (f64, f64), Qualifies<'_>); 6] = [
        ("plain", (400.0, 320.0), &|relief_m, runoff_mm, pet_mm| {
            relief_m < 150.0 && runoff_mm > 200.0 && pet_mm > 700.0
        }),
        ("plain_close", (200.0, 160.0), &|relief_m, runoff_mm, _| {
            relief_m < 200.0 && runoff_mm > 200.0
        }),
        ("desert", (400.0, 320.0), &|relief_m, runoff_mm, _| {
            relief_m < 600.0 && runoff_mm < 15.0
        }),
        ("cold", (400.0, 320.0), &|relief_m, runoff_mm, pet_mm| {
            relief_m < 500.0 && runoff_mm > 150.0 && pet_mm < 500.0
        }),
        ("hills", (400.0, 320.0), &|relief_m, runoff_mm, _| {
            (400.0..900.0).contains(&relief_m) && runoff_mm > 200.0
        }),
        (
            "mountains",
            (400.0, 320.0),
            &|relief_m, runoff_mm, pet_mm| {
                relief_m > 1_200.0 && runoff_mm > 200.0 && pet_mm < 700.0
            },
        ),
    ];
    kinds
        .into_iter()
        .filter_map(|(name, size_km, qualifies)| {
            Some(named_frame(name, middle(qualifies)?, size_km))
        })
        .collect()
}

/// Frames of every size around features that are hard to get right.
fn typical_frames(
    elevation_m: &Grid<f32>,
    hydrology: &HydrologyMaps,
) -> Vec<(String, RegionFrame)> {
    let highest = |score: &dyn Fn(usize, usize) -> f32| {
        let (w, h) = (elevation_m.width(), elevation_m.height());
        let mut best = (0, 0, f32::NEG_INFINITY);
        for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
            let value = score(x, y);
            if value > best.2 {
                best = (x, y, value);
            }
        }
        (elevation_m.lat_deg(best.1), elevation_m.lon_deg(best.0))
    };
    let land = |x: usize, y: usize| *elevation_m.get(x, y) >= 0.0;
    let discharge = |x: usize, y: usize| *hydrology.discharge_m3ps.get(x, y);
    let mouth = highest(&|x, y| if land(x, y) { discharge(x, y) } else { -1.0 });
    let peak = highest(&|x, y| *elevation_m.get(x, y));
    let date_line = highest(&|x, y| {
        let from_line = x.min(elevation_m.width() - 1 - x);
        if land(x, y) {
            discharge(x, y).min(1_000.0) - from_line as f32 * 100.0
        } else {
            f32::MIN
        }
    });
    let polar = highest(&|x, y| {
        if land(x, y) {
            -(y.min(elevation_m.height() - 1 - y) as f32)
        } else {
            f32::MIN
        }
    });
    let frame = |name: &str, center: (f64, f64), width_km, height_km| {
        named_frame(name, center, (width_km, height_km))
    };
    vec![
        frame("mouth_1000", mouth, 1_000.0, 800.0),
        frame("mouth_200", mouth, 200.0, 160.0),
        frame("peak_2000", peak, 2_000.0, 1_500.0),
        frame("peak_400", peak, 400.0, 400.0),
        frame("dateline_600", date_line, 600.0, 600.0),
        frame("polar_1200", polar, 1_200.0, 1_200.0),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_parsed_and_checked() {
        let frame = parse_frame("-12.5, 179, 300, 200").expect("frame");
        assert!((frame.center_lat_deg + 12.5).abs() < f64::EPSILON);
        assert!((frame.height_km - 200.0).abs() < f64::EPSILON);
        assert!(parse_frame("1,2,3").is_err());
        assert!(parse_frame("95,0,300,300").is_err());
    }
}
