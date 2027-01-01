use std::str::FromStr;

use crate::climate::{SimProgress, SimStage};
use crate::tectonics::{TectonicParams, TectonicWorld};

use super::*;

#[test]
fn layer_wire_frame_reports_cached_grid_not_configured_sim_grid() {
    let mut state = WorldState::new_procedural("Wire", 32, 16, 3).expect("world");
    state
        .run_simulation(
            PlanetParams::default(),
            Some(SimConfig::new(36, 18)),
            &mut NoopObserver,
        )
        .expect("simulation");
    // Change the sim resolution setting without re-simulating.
    let meta = state
        .set_planet_params(PlanetParams::default(), Some(SimConfig::new(72, 36)))
        .expect("params");
    assert_eq!((meta.sim_width, meta.sim_height), (72, 36));

    let wire = state
        .layer_wire_bytes(LayerId::WindU, Some(0))
        .expect("wind layer");
    let (dims, wind) = split_f32_wire(&wire);
    assert_eq!(dims, (36, 18), "dims must describe the cached raster");
    assert_eq!(wind.len(), 36 * 18);
}

/// Splits an `f32` layer frame into its `(width, height)` header and cells.
fn split_f32_wire(wire: &[u8]) -> ((usize, usize), Vec<f32>) {
    let (dims, cells) = split_wire(wire);
    let (chunks, rest) = cells.as_chunks::<4>();
    assert!(rest.is_empty(), "f32 layers hold 4 bytes per cell");
    (
        dims,
        chunks.iter().copied().map(f32::from_le_bytes).collect(),
    )
}

#[test]
fn wind_and_pressure_without_a_month_are_annual_means() {
    let mut state = simulated_cordillera(7);
    for layer in [LayerId::WindU, LayerId::WindV, LayerId::Pressure] {
        let months: Vec<Vec<f32>> = (0..MONTHS_PER_YEAR)
            .map(|m| split_f32_wire(&state.layer_wire_bytes(layer, Some(m)).unwrap()).1)
            .collect();
        let (_, annual) = split_f32_wire(&state.layer_wire_bytes(layer, None).unwrap());

        assert_eq!(annual.len(), months[0].len());
        assert_ne!(annual, months[0], "{layer:?} must not fall back to January");
        for (i, &got) in annual.iter().enumerate() {
            let sum: f64 = months.iter().map(|month| f64::from(month[i])).sum();
            let want = sum / MONTHS_PER_YEAR as f64;
            assert!(
                (f64::from(got) - want).abs() <= want.abs() * 1e-6 + 1e-6,
                "{layer:?} cell {i}: {got} vs mean {want}"
            );
        }
    }
}

/// Splits a layer frame into its `(width, height)` header and raster bytes.
fn split_wire(wire: &[u8]) -> ((usize, usize), &[u8]) {
    let (header, cells) = wire.split_at(LAYER_WIRE_HEADER_BYTES);
    let dim = |at: usize| {
        u32::from_le_bytes(header[at..at + 4].try_into().expect("u32 header field")) as usize
    };
    ((dim(0), dim(4)), cells)
}

#[test]
fn elevation_wire_applies_the_sea_level_offset() {
    let mut state = WorldState::new_procedural("Wire", 32, 16, 3).expect("world");
    for sea_level_offset_m in [0.0, 75.0] {
        let params = PlanetParams {
            sea_level_offset_m,
            ..PlanetParams::default()
        };
        state.set_planet_params(params, None).expect("sea level");
        let wire = state
            .layer_wire_bytes(LayerId::Elevation, None)
            .expect("elevation wire");
        let expected = state.elevation.effective_grid(sea_level_offset_m);
        assert_eq!(
            split_f32_wire(&wire),
            ((32, 16), expected.as_slice().to_vec())
        );
    }
}

fn bits(g: &Grid<f32>) -> Vec<u32> {
    g.as_slice().iter().map(|v| v.to_bits()).collect()
}

fn simulated_cordillera(seed: u64) -> WorldState {
    let mut state = WorldState::new_synthetic(SyntheticWorldKind::Cordillera, 64, 32, Some(seed))
        .expect("synthetic world");
    state
        .run_simulation(
            PlanetParams::default(),
            Some(SimConfig::new(36, 18)),
            &mut NoopObserver,
        )
        .expect("simulation");
    state
}

#[test]
fn simulation_seeds_monthly_caches_with_exact_on_demand_downscales() {
    let state = simulated_cordillera(5);
    let cache = state.cache.as_ref().expect("cache");
    let edit = cache.climate_elev_m();
    for m in 0..MONTHS_PER_YEAR {
        let t = cache
            .climate
            .temperature
            .downscale_month_c(m, edit)
            .unwrap();
        let p = cache
            .climate
            .moisture
            .downscale_precip_month_mm(m, edit)
            .unwrap();
        let seeded_t = cache
            .downscaled_temp_monthly_c
            .peek(m)
            .expect("temp seeded");
        let seeded_p = cache
            .downscaled_precip_monthly_mm
            .peek(m)
            .expect("precip seeded");
        assert_eq!(bits(seeded_t), bits(&t), "temperature month {m}");
        assert_eq!(bits(seeded_p), bits(&p), "precipitation month {m}");
    }
    let annual = cache
        .climate
        .temperature
        .downscale_annual_mean_c(edit)
        .unwrap();
    let seeded_annual = cache.annual_temp_edit_c.as_ref().expect("annual seeded");
    assert_eq!(bits(seeded_annual), bits(&annual));
}

#[test]
fn exports_reusing_cached_downscales_match_fresh_downscales_bytewise() {
    let state = simulated_cordillera(21);
    let cache = state.cache.as_ref().expect("cache");
    let cached = cache.cached_edit_climate();
    assert!(cached.temp_monthly_c.iter().all(Option::is_some));
    assert!(cached.precip_monthly_mm.iter().all(Option::is_some));
    assert!(cached.annual_temp_c.is_some());

    let fresh_src = ExportSource {
        name: &state.name,
        engine_id: CLIMATE_ENGINE_25D_ID,
        engine_version: CLIMATE_ENGINE_25D_VERSION,
        params: state.params,
        effective_edit: &cache.effective_edit,
        climate_elev_m: cache.climate_elev_m(),
        climate: Some(&*cache.climate),
        edit_products: Some(&*cache.edit_products),
        cached: CachedEditClimate::default(),
    };
    let base = ExportRequest {
        format: crate::ExportFormat::GameDataBundle,
        destination_path: String::new(),
        layer: None,
        month: None,
        include_monthly_sequence: false,
        overlays: crate::ExportOverlayConfig::default(),
        crop: None,
        bundle_encoding: crate::BundleEncoding::RawBinary,
        bundle_resolution: crate::BundleResolution::EditGrid,
        as_zip: true,
        include_rivers_json: false,
        monthly_layers: vec![
            crate::ExportMonthlyLayer::Temperature,
            crate::ExportMonthlyLayer::Precipitation,
            crate::ExportMonthlyLayer::SoilMoisture,
            crate::ExportMonthlyLayer::Runoff,
        ],
    };
    let png = |layer: LayerId, month: Option<usize>, sequence: bool| ExportRequest {
        format: crate::ExportFormat::PngRender,
        layer: Some(layer),
        month,
        include_monthly_sequence: sequence,
        monthly_layers: Vec::new(),
        ..base.clone()
    };
    let requests = [
        base.clone(),
        ExportRequest {
            bundle_resolution: crate::BundleResolution::SimGrid,
            ..base.clone()
        },
        png(LayerId::Temperature, None, false),
        png(LayerId::Temperature, Some(3), false),
        png(LayerId::Precipitation, Some(7), false),
        png(LayerId::Precipitation, None, true),
    ];
    for req in &requests {
        let reused = state.export_to_bytes(req).expect("export with cache");
        let fresh = export_to_bytes(&fresh_src, req).expect("export without cache");
        assert_eq!(reused, fresh, "{:?} {:?}", req.format, req.layer);
    }
}

#[test]
fn meta_elevation_stats_track_terrain_and_sea_level_changes() {
    let mut state = WorldState::new_synthetic(SyntheticWorldKind::Cordillera, 64, 32, Some(3))
        .expect("synthetic world");
    let fresh =
        |s: &WorldState| elevation_stats(s.elevation.sculpted_grid(), s.params.sea_level_offset_m);
    assert_eq!(state.elevation_stats(), fresh(&state));
    assert_eq!(state.elevation_stats(), fresh(&state));

    state
        .apply_brush_patch(BrushStroke {
            kind: crate::sculpt::BrushKind::Raise,
            lat_deg: 0.0,
            lon_deg: 0.0,
            radius_km: 2_000.0,
            strength: 1.0,
            falloff: crate::sculpt::BrushFalloff::Smooth,
            target_elevation_m: None,
            lock: crate::sculpt::BrushLock::None,
            stroke_id: Some(1),
            seed: None,
            erosion_mode: crate::erosion::ErosionBrushMode::Combined,
        })
        .expect("brush");
    let after_brush = state.meta();
    assert_eq!(
        (
            after_brush.min_elevation_m,
            after_brush.max_elevation_m,
            after_brush.land_fraction
        ),
        fresh(&state)
    );
    state.undo_patch().expect("undo");
    assert_eq!(state.elevation_stats(), fresh(&state));

    // Committing a run adopts its params (including sea level) without a terrain revision bump.
    let raised_sea = PlanetParams {
        sea_level_offset_m: 400.0,
        ..PlanetParams::default()
    };
    let revision = state.terrain_revision;
    state
        .run_simulation(raised_sea, Some(SimConfig::new(36, 18)), &mut NoopObserver)
        .expect("simulation");
    assert_eq!(state.terrain_revision, revision);
    assert_eq!(state.elevation_stats(), fresh(&state));
    assert!(state.meta().land_fraction < after_brush.land_fraction);
}

#[test]
fn new_world_spec_wire_shape_is_flat_and_mode_tagged() {
    let spec: NewWorldSpec = serde_json::from_str(
        r#"{"mode":"synthetic","preset":"archipelago","width":64,"height":32,"sim_width":36,"sim_height":18}"#,
    )
    .expect("synthetic spec");
    assert_eq!(
        spec.terrain,
        NewWorldTerrain::Synthetic {
            preset: SyntheticWorldKind::Archipelago,
            name: None,
            seed: None,
        }
    );
    assert_eq!((spec.width, spec.sim_width), (64, Some(36)));

    let blank: NewWorldSpec =
        serde_json::from_str(r#"{"mode":"blank_ocean","name":"Sea","width":8,"height":4}"#)
            .expect("blank spec");
    assert!(matches!(
        blank.terrain,
        NewWorldTerrain::BlankOcean { depth_m: None, .. }
    ));
    assert!(
        serde_json::from_str::<NewWorldSpec>(
            r#"{"mode":"synthetic","preset":"atlantis","width":8,"height":4}"#
        )
        .is_err()
    );

    let custom: NewWorldSpec = serde_json::from_str(
        r#"{"mode":"procedural","name":"Custom","seed":123,"width":64,"height":32,"custom":{"ocean_fraction":0.82,"fragmentation":0.7}}"#,
    )
    .expect("custom procedural spec");
    assert!(matches!(
        custom.terrain,
        NewWorldTerrain::Procedural {
            custom: Some(p),
            ..
        } if (p.ocean_fraction - 0.82).abs() < 1e-6 && (p.fragmentation - 0.7).abs() < 1e-6
    ));

    let preview_req: TerrainPreviewRequest = serde_json::from_str(
        r#"{"mode":"procedural","name":"Prev","seed":42,"custom":{"ocean_fraction":0.6}}"#,
    )
    .expect("preview request");
    let wire = generate_terrain_preview_wire(&preview_req).expect("preview wire");
    assert_eq!(wire.len(), 8 + 256 * 128 * 4);
}
use crate::climate::NoopObserver;

struct RecordingObserver {
    events: Vec<SimProgressEvent>,
}

impl SimObserver for RecordingObserver {
    fn on_progress(&mut self, progress: SimProgress) {
        self.events.push(SimProgressEvent::from(progress));
    }
}

#[test]
fn world_state_elevation_binary_round_trips_and_requires_sim_for_climate() {
    let mut state = WorldState::new_synthetic(SyntheticWorldKind::Cordillera, 64, 32, Some(7))
        .expect("synthetic world should construct");

    let meta = state.meta();
    assert_eq!(meta.edit_width, 64);
    assert_eq!(meta.edit_height, 32);
    assert!(!meta.has_simulation);
    assert!(meta.simulation_stale);

    let elev_wire = state
        .layer_wire_bytes(LayerId::Elevation, None)
        .expect("elevation should be available before simulation");
    let (dims, elev) = split_f32_wire(&elev_wire);
    assert_eq!(dims, (64, 32));
    assert_eq!(elev.len(), 64 * 32);
    assert!(elev.iter().all(|v| v.is_finite()));

    assert!(matches!(
        state.layer_wire_bytes(LayerId::Biome, None),
        Err(EngineError::SimulationRequired)
    ));

    let pre_inspect = state
        .inspect_point(0.0, 0.0)
        .expect("point inspection works before simulation");
    assert!(!pre_inspect.has_simulation);
    assert!(pre_inspect.koppen_code.is_none());
}

#[test]
fn world_state_simulation_populates_binary_layers_and_point_inspection() {
    let mut state = WorldState::new_synthetic(SyntheticWorldKind::Cordillera, 64, 32, Some(99))
        .expect("synthetic world should construct");
    let mut observer = RecordingObserver { events: Vec::new() };

    let summary = state
        .run_simulation(
            PlanetParams::default(),
            Some(SimConfig::new(36, 18)),
            &mut observer,
        )
        .expect("simulation should succeed");

    assert_eq!(summary.sim_width, 36);
    assert_eq!(summary.sim_height, 18);
    assert_eq!(summary.edit_width, 64);
    assert_eq!(summary.edit_height, 32);
    assert!(observer.events.len() >= 2);
    assert!(
        observer
            .events
            .last()
            .is_some_and(|e| (e.fraction - 1.0).abs() < 1e-6)
    );
    let stage_rank = |stage| match stage {
        SimStage::OceanGyresAndSst => 1,
        SimStage::SurfacePressureAndWinds => 2,
        SimStage::SurfaceTemperature => 3,
        SimStage::MoistureAndPrecipitation => 4,
        SimStage::HydrologyAndBiomes => 5,
    };
    for pair in observer.events.windows(2) {
        assert!(
            pair[1].fraction >= pair[0].fraction,
            "simulation progress fraction stepped backwards: {:?} -> {:?}",
            pair[0],
            pair[1]
        );
        assert!(
            stage_rank(pair[1].stage) >= stage_rank(pair[0].stage),
            "simulation progress stage stepped backwards: {:?} -> {:?}",
            pair[0],
            pair[1]
        );
    }

    let meta = state.meta();
    assert!(meta.has_simulation);
    assert!(!meta.simulation_stale);

    let biome = state
        .layer_wire_bytes(LayerId::Biome, None)
        .expect("biome layer should be available");
    let (dims, biome) = split_wire(&biome);
    assert_eq!(dims, (64, 32));
    assert_eq!(biome.len(), 64 * 32, "u8 layers hold 1 byte per cell");

    let temp_jul = state
        .layer_wire_bytes(LayerId::Temperature, Some(6))
        .expect("monthly temperature should downscale cleanly");
    let (dims, temp_jul) = split_f32_wire(&temp_jul);
    assert_eq!(dims, (64, 32));
    assert_eq!(temp_jul.len(), 64 * 32);

    let sst = state
        .layer_wire_bytes(LayerId::Sst, Some(0))
        .expect("sim-grid SST should serialize cleanly");
    let (dims, sst) = split_f32_wire(&sst);
    assert_eq!(dims, (36, 18), "SST lives on the sim grid");
    assert_eq!(sst.len(), 36 * 18);

    let report = state
        .inspect_point(10.0, 0.0)
        .expect("point inspection should succeed after simulation");
    assert!(report.has_simulation);
    assert!(report.koppen_code.is_some());
    assert!(report.monthly_temp_c.is_some());
    assert!(report.monthly_precip_mm.is_some());

    assert!(matches!(
        state.layer_wire_bytes(LayerId::Temperature, Some(12)),
        Err(EngineError::InvalidParameter { name: "month", .. })
    ));
}

#[test]
fn layer_id_parses_all_wire_names_and_rejects_unknown() {
    for layer in LayerId::ALL {
        let parsed = LayerId::from_str(layer.as_str()).expect("known layer must parse");
        assert_eq!(parsed, layer);
        assert_eq!(
            serde_json::to_value(layer).expect("serialize layer"),
            serde_json::Value::String(layer.as_str().to_string()),
            "as_str must match the serde wire name"
        );
    }

    assert!(matches!(
        LayerId::from_str("not_a_layer"),
        Err(EngineError::UnknownLayer { .. })
    ));
}

#[test]
fn brush_undo_redo_and_new_world_work_end_to_end() {
    let mut state = WorldState::new_procedural("test", 64, 32, 1).expect("world builds");
    assert!(matches!(
        state.run_simulation(
            PlanetParams::default(),
            Some(SimConfig::new(2, 1)),
            &mut NoopObserver
        ),
        Err(EngineError::InvalidDimensions { .. })
    ));

    let before = state
        .layer_wire_bytes(LayerId::Elevation, None)
        .expect("elevation before");

    let patch = state
        .apply_brush_patch(BrushStroke {
            kind: crate::sculpt::BrushKind::Raise,
            lat_deg: 0.0,
            lon_deg: 0.0,
            radius_km: 600.0,
            strength: 0.8,
            falloff: crate::sculpt::BrushFalloff::Smooth,
            target_elevation_m: None,
            lock: crate::sculpt::BrushLock::None,
            stroke_id: Some(7),
            seed: None,
            erosion_mode: crate::erosion::ErosionBrushMode::Combined,
        })
        .expect("brush succeeds");
    assert!(patch.can_undo);
    assert!(!patch.can_redo);
    assert_eq!(
        patch.elevation_bytes.len(),
        patch.rect.width * patch.rect.height * 4
    );

    let undone = state.undo_patch().expect("undo returns dirty patch");
    assert!(!undone.can_undo);
    assert!(undone.can_redo);
    let after_undo = state
        .layer_wire_bytes(LayerId::Elevation, None)
        .expect("elevation after undo");
    assert_eq!(before, after_undo);

    let redone = state.redo_patch().expect("redo returns dirty patch");
    assert!(redone.can_undo);
    assert!(!redone.can_redo);

    let blank_meta = state
        .create_world(&NewWorldSpec {
            terrain: NewWorldTerrain::BlankOcean {
                name: "Blank Sea".to_string(),
                depth_m: Some(-3_000.0),
                seed: 5,
            },
            width: 32,
            height: 16,
            sim_width: None,
            sim_height: None,
            params: None,
        })
        .expect("blank ocean builds");
    assert_eq!(blank_meta.edit_width, 32);
    assert_eq!(blank_meta.undo_depth, 0);
    assert!(blank_meta.land_fraction < 1e-6);

    // Save/load .aether project archive round-trip
    let archive_bytes = state.save_project_bytes().expect("save .aether");
    let loaded_meta = state
        .load_project_bytes(&archive_bytes)
        .expect("load .aether");
    assert_eq!(loaded_meta.name, "Blank Sea");
    assert_eq!(loaded_meta.edit_width, 32);

    // Exporting Biome PNG before simulation requires running climate first.
    assert!(matches!(
        state.export_to_bytes(&ExportRequest {
            format: crate::export::ExportFormat::PngRender,
            destination_path: String::new(),
            layer: Some(LayerId::Biome),
            month: None,
            include_monthly_sequence: false,
            overlays: crate::export::ExportOverlayConfig::default(),
            crop: None,
            bundle_encoding: crate::export::BundleEncoding::RawBinary,
            bundle_resolution: crate::export::BundleResolution::EditGrid,
            as_zip: false,
            include_rivers_json: true,
            monthly_layers: Vec::new(),
        }),
        Err(EngineError::SimulationRequired)
    ));
}

#[test]
fn set_planet_params_persists_without_sim_and_inspect_matches_full_downscale() {
    let mut state = WorldState::new_synthetic(SyntheticWorldKind::Cordillera, 64, 32, Some(11))
        .expect("synthetic world constructs");
    let updated_params = PlanetParams {
        axial_tilt_deg: 28.0,
        sea_level_offset_m: 120.0,
        ..PlanetParams::default()
    };
    let meta = state
        .set_planet_params(updated_params, Some(SimConfig::new(36, 18)))
        .expect("set_planet_params succeeds");
    assert!((meta.params.axial_tilt_deg - 28.0).abs() < 1e-6);
    assert!((meta.params.sea_level_offset_m - 120.0).abs() < 1e-6);
    assert_eq!(meta.sim_width, 36);
    assert_eq!(meta.sim_height, 18);
    assert!(meta.simulation_stale);

    // Saving before simulation preserves updated params & sim dimensions.
    let bytes = state.save_project_bytes().expect("save .aether");
    let mut reloaded = WorldState::new_procedural("empty", 32, 16, 1).expect("placeholder world");
    let loaded_meta = reloaded.load_project_bytes(&bytes).expect("load .aether");
    assert!((loaded_meta.params.axial_tilt_deg - 28.0).abs() < 1e-6);
    assert!((loaded_meta.params.sea_level_offset_m - 120.0).abs() < 1e-6);
    assert_eq!(loaded_meta.sim_width, 36);

    // Run simulation and verify O(1) inspect_point matches downscaled monthly precip exactly.
    state
        .run_simulation(
            updated_params,
            Some(SimConfig::new(36, 18)),
            &mut NoopObserver,
        )
        .expect("sim succeeds");
    let report = state.inspect_point(15.0, -20.0).expect("inspect succeeds");
    let monthly_p = report.monthly_precip_mm.expect("monthly precip present");
    let (ex, ey) = state
        .elevation
        .sculpted_grid()
        .nearest_cell(report.lat_deg, report.lon_deg);
    for (m, &sampled_p) in monthly_p.iter().enumerate() {
        let layer = state
            .layer_wire_bytes(LayerId::Precipitation, Some(m))
            .expect("monthly precip binary");
        let full_p = split_f32_wire(&layer).1[ey * 64 + ex];
        assert!(
            (sampled_p - full_p).abs() < 1e-4,
            "month {m}: sampled {sampled_p} != full {full_p}"
        );
    }
}

#[test]
fn tectonic_specs_keep_their_controls_apart_from_planet_params() {
    let spec: NewWorldSpec = serde_json::from_value(serde_json::json!({
        "mode": "tectonic",
        "name": "Plates",
        "tectonics": { "layout_seed": 9, "ocean_fraction": 0.6 },
        "width": 1024,
        "height": 512,
        "params": {
            "global_temp_offset_c": 0.0,
            "axial_tilt_deg": 30.0,
            "sea_level_offset_m": 0.0,
            "moisture_factor": 1.0
        }
    }))
    .expect("spec parses");
    assert_eq!(spec.params.expect("planet params").axial_tilt_deg, 30.0);
    let NewWorldTerrain::Tectonic { tectonics, .. } = spec.terrain else {
        panic!("wrong terrain mode");
    };
    let expected = TectonicParams {
        layout_seed: 9,
        ocean_fraction: 0.6,
        ..TectonicParams::default()
    };
    assert_eq!(tectonics, expected);
}

#[test]
fn layout_preview_frames_hold_every_raster_of_the_layout() {
    let request = LayoutPreviewRequest {
        tectonics: TectonicParams::default(),
        width: 64,
        height: 32,
    };
    let frame = generate_layout_preview_wire(&request).expect("valid request");
    let maps = TectonicWorld::generate(&request.tectonics)
        .and_then(|world| world.rasterize(64, 32))
        .expect("valid layout");
    let cells = 64 * 32;
    assert_eq!(frame.len(), LAYER_WIRE_HEADER_BYTES + 7 * cells);
    let bytes = &frame[LAYER_WIRE_HEADER_BYTES + 4 * cells..];
    assert_eq!(&bytes[..cells], maps.province.as_slice());
    assert_eq!(&bytes[cells..2 * cells], maps.plate.as_slice());
    assert_eq!(&bytes[2 * cells..], maps.boundary.as_slice());
    for kind in 0..=3 {
        assert!(maps.boundary.as_slice().contains(&kind), "no kind {kind}");
    }

    let too_large = LayoutPreviewRequest {
        width: 1024,
        height: 512,
        ..request
    };
    assert!(generate_layout_preview_wire(&too_large).is_err());
}
