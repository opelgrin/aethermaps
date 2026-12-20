//! Heightmap 16-bit, Categorical Masks, and Game Data Bundle writers with shared Oudin soil
//! bucket spinup, parallel row stepping, and crop-aware river polyline export.

use rayon::prelude::*;
use serde::Serialize;

use crate::classification::{Biome, ClimateZone, KoppenClass};
use crate::climate::{MONTHS_PER_YEAR, SimClimate};
use crate::climate_25d::SEAWATER_FREEZING_C;
use crate::error::EngineError;
use crate::grid::{Grid, lat_deg_for_row, to_f32};
use crate::hydrology::{
    HydrologyConfig, RiverNetwork, RiverPolyline, extraterrestrial_radiation_mj_m2_day,
    oudin_pet_month_mm, step_soil_bucket,
};
use crate::palette::{biome_color, koppen_color, zone_color};
use crate::params::PlanetParams;
use crate::project::GeoCropBounds;
use crate::solar::solar_declination_rad;

use super::sink::{
    OutputSink, build_river_mask_cropped, build_water_mask_cropped, encode_f32_as_png16,
    encode_u8_as_png8, extract_cropped_f32, extract_cropped_u8, sample_sim_field_to_target,
};
use super::{
    BundleEncoding, BundleResolution, ExportMonthlyLayer, ExportRequest, ExportSource, MONTH_NUMS,
    resolve_crop,
};

#[derive(Debug, Serialize)]
struct HeightmapSidecar<'a> {
    schema_version: u32,
    world_name: &'a str,
    engine_id: &'a str,
    engine_version: &'a str,
    encoding: &'static str,
    width: usize,
    height: usize,
    min_elevation_m: f32,
    max_elevation_m: f32,
    sea_level_offset_m: f32,
    crop_bounds: GeoCropBounds,
    coordinate_convention: CoordinateConvention,
}

#[derive(Debug, Serialize)]
struct CoordinateConvention {
    layout: &'static str,
    y_axis: &'static str,
    x_axis: &'static str,
    land_threshold: &'static str,
}

impl CoordinateConvention {
    const fn standard() -> Self {
        Self {
            layout: "row_major (y * width + x)",
            y_axis: "y = 0 is North (+90 deg) -> y = height - 1 is South (-90 deg)",
            x_axis: "x = 0 is West (-180 deg) -> x = width - 1 is East (+180 deg), periodic modulo width",
            land_threshold: "effective_elevation_m >= 0.0 is land; < 0.0 is ocean",
        }
    }
}

#[derive(Debug, Serialize)]
struct LookupEntry {
    id: u8,
    code: String,
    rgb: [u8; 3],
}

#[derive(Debug, Serialize)]
struct BundleFileEntry {
    path: String,
    layer: String,
    dtype: &'static str,
    units: &'static str,
    width: usize,
    height: usize,
    min: f32,
    max: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    month: Option<usize>,
}

#[derive(Debug, Serialize)]
struct BundleLookupTables {
    biomes: Vec<LookupEntry>,
    koppen: Vec<LookupEntry>,
    zones: Vec<LookupEntry>,
    water_mask: Vec<LookupEntry>,
    d8_flow_dir: Vec<D8Entry>,
}

#[derive(Debug, Serialize)]
struct D8Entry {
    id: u8,
    direction: &'static str,
    dx: isize,
    dy: isize,
}

#[derive(Debug, Serialize)]
struct GameBundleManifest<'a> {
    schema_version: u32,
    world_name: &'a str,
    engine_id: &'a str,
    engine_version: &'a str,
    edit_width: usize,
    edit_height: usize,
    sim_width: usize,
    sim_height: usize,
    crop_bounds: GeoCropBounds,
    coordinate_convention: CoordinateConvention,
    params: PlanetParams,
    encoding: BundleEncoding,
    monthly_resolution: BundleResolution,
    files: Vec<BundleFileEntry>,
    lookup_tables: BundleLookupTables,
}

#[derive(Debug, Serialize)]
struct MasksManifest<'a> {
    schema_version: u32,
    world_name: &'a str,
    engine_id: &'a str,
    engine_version: &'a str,
    width: usize,
    height: usize,
    crop_bounds: GeoCropBounds,
    files: Vec<String>,
    lookup_tables: BundleLookupTables,
}

/// Stateful writer bundling the sink, manifest file table, and chosen raster encoding.
struct BundleWriter<'a> {
    sink: &'a mut OutputSink,
    files: Vec<BundleFileEntry>,
    encoding: BundleEncoding,
}

impl<'a> BundleWriter<'a> {
    const fn new(sink: &'a mut OutputSink, encoding: BundleEncoding) -> Self {
        Self {
            sink,
            files: Vec::new(),
            encoding,
        }
    }

    fn write_f32(
        &mut self,
        stem: &str,
        layer: &str,
        units: &'static str,
        dims: (usize, usize),
        month: Option<usize>,
        (data, min, max): (&[f32], f32, f32),
    ) -> Result<(), EngineError> {
        let (width, height) = dims;
        match self.encoding {
            BundleEncoding::RawBinary => {
                let path = format!("{stem}.f32.bin");
                let mut bytes = Vec::with_capacity(data.len() * 4);
                for &v in data {
                    bytes.extend_from_slice(&v.to_le_bytes());
                }
                self.sink.write_entry(&path, &bytes, false)?;
                self.files.push(BundleFileEntry {
                    path,
                    layer: layer.to_string(),
                    dtype: "f32_le",
                    units,
                    width,
                    height,
                    min,
                    max,
                    month,
                });
            }
            BundleEncoding::Png16Bit => {
                let path = format!("{stem}.png");
                let png = encode_f32_as_png16(data, width, height, min, max)?;
                self.sink.write_entry(&path, &png, true)?;
                self.files.push(BundleFileEntry {
                    path,
                    layer: layer.to_string(),
                    dtype: "u16_png_normalized",
                    units,
                    width,
                    height,
                    min,
                    max,
                    month,
                });
            }
        }
        Ok(())
    }

    fn write_u8(
        &mut self,
        stem: &str,
        layer: &str,
        units: &'static str,
        dims: (usize, usize),
        month: Option<usize>,
        data: &[u8],
    ) -> Result<(), EngineError> {
        let (width, height) = dims;
        let min = f32::from(data.iter().copied().min().unwrap_or(0));
        let max = f32::from(data.iter().copied().max().unwrap_or(0));
        match self.encoding {
            BundleEncoding::RawBinary => {
                let path = format!("{stem}.u8.bin");
                self.sink.write_entry(&path, data, false)?;
                self.files.push(BundleFileEntry {
                    path,
                    layer: layer.to_string(),
                    dtype: "u8",
                    units,
                    width,
                    height,
                    min,
                    max,
                    month,
                });
            }
            BundleEncoding::Png16Bit => {
                let path = format!("{stem}.png");
                let png = encode_u8_as_png8(data, width, height)?;
                self.sink.write_entry(&path, &png, true)?;
                self.files.push(BundleFileEntry {
                    path,
                    layer: layer.to_string(),
                    dtype: "u8_png_id",
                    units,
                    width,
                    height,
                    min,
                    max,
                    month,
                });
            }
        }
        Ok(())
    }
}

pub(super) fn encode_heightmap_16bit_pair(
    src: &ExportSource<'_>,
    req: &ExportRequest,
) -> Result<(Vec<u8>, Vec<u8>), EngineError> {
    let elev = src.effective_edit;
    let (ew, eh) = (elev.width(), elev.height());
    let (bounds, crop) = resolve_crop(req, ew, eh)?;

    let (cropped, min_m, max_m) = extract_cropped_f32(elev, crop);
    let png = encode_f32_as_png16(&cropped, crop.width, crop.height, min_m, max_m)?;

    let sidecar = HeightmapSidecar {
        schema_version: 1,
        world_name: src.name,
        engine_id: src.engine_id,
        engine_version: src.engine_version,
        encoding: "uint16_linear_meters",
        width: crop.width,
        height: crop.height,
        min_elevation_m: min_m,
        max_elevation_m: max_m,
        sea_level_offset_m: src.params.sea_level_offset_m,
        crop_bounds: bounds,
        coordinate_convention: CoordinateConvention::standard(),
    };
    let sidecar_json =
        serde_json::to_vec_pretty(&sidecar).map_err(|err| EngineError::ExportFailed {
            detail: format!("failed to serialize heightmap sidecar JSON: {err}"),
        })?;
    Ok((png, sidecar_json))
}

pub(super) fn write_heightmap_16bit(
    src: &ExportSource<'_>,
    req: &ExportRequest,
    sink: &mut OutputSink,
    png_name: &str,
    json_name: &str,
) -> Result<(), EngineError> {
    let (png, sidecar_json) = encode_heightmap_16bit_pair(src, req)?;
    sink.write_entry(png_name, &png, true)?;
    sink.write_entry(json_name, &sidecar_json, false)?;
    Ok(())
}

pub(super) fn write_categorical_masks(
    src: &ExportSource<'_>,
    req: &ExportRequest,
    sink: &mut OutputSink,
) -> Result<(), EngineError> {
    let products = src.edit_products.ok_or(EngineError::SimulationRequired)?;
    let elev = src.effective_edit;
    let (ew, eh) = (elev.width(), elev.height());
    let (bounds, crop) = resolve_crop(req, ew, eh)?;

    {
        let biome_raw = extract_cropped_u8(&products.classification.biome, crop);
        sink.write_entry(
            "biome_mask.png",
            &encode_u8_as_png8(&biome_raw, crop.width, crop.height)?,
            true,
        )?;
    }
    {
        let koppen_raw = extract_cropped_u8(&products.classification.koppen, crop);
        sink.write_entry(
            "koppen_mask.png",
            &encode_u8_as_png8(&koppen_raw, crop.width, crop.height)?,
            true,
        )?;
    }
    {
        let water_raw = build_water_mask_cropped(elev, &products.hydrology.lake_mask, crop);
        sink.write_entry(
            "land_sea_lake_mask.png",
            &encode_u8_as_png8(&water_raw, crop.width, crop.height)?,
            true,
        )?;
    }
    {
        let river_raw = build_river_mask_cropped(&products.hydrology.discharge_m3ps, crop, 600.0);
        sink.write_entry(
            "river_network_mask.png",
            &encode_u8_as_png8(&river_raw, crop.width, crop.height)?,
            true,
        )?;
    }

    let manifest = MasksManifest {
        schema_version: 1,
        world_name: src.name,
        engine_id: src.engine_id,
        engine_version: src.engine_version,
        width: crop.width,
        height: crop.height,
        crop_bounds: bounds,
        files: vec![
            "biome_mask.png".to_string(),
            "koppen_mask.png".to_string(),
            "land_sea_lake_mask.png".to_string(),
            "river_network_mask.png".to_string(),
        ],
        lookup_tables: build_lookup_tables(),
    };
    let manifest_bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|err| EngineError::ExportFailed {
            detail: format!("failed to serialize masks manifest: {err}"),
        })?;
    sink.write_entry("masks_manifest.json", &manifest_bytes, false)?;
    Ok(())
}

pub(super) fn write_game_data_bundle(
    src: &ExportSource<'_>,
    req: &ExportRequest,
    sink: &mut OutputSink,
) -> Result<(), EngineError> {
    let climate = src.climate.ok_or(EngineError::SimulationRequired)?;
    let products = src.edit_products.ok_or(EngineError::SimulationRequired)?;
    let elev = src.effective_edit;
    let (ew, eh) = (elev.width(), elev.height());
    let (sw, sh) = (
        climate.sim_elevation_m.width(),
        climate.sim_elevation_m.height(),
    );

    let (bounds, edit_crop) = resolve_crop(req, ew, eh)?;
    let sim_crop = bounds.to_pixels(sw, sh)?;
    let edit_dims = (edit_crop.width, edit_crop.height);

    let mut writer = BundleWriter::new(sink, req.bundle_encoding);

    // 1. Static edit-grid layers — each buffer scoped so memory is released immediately.
    {
        let (elev_data, min_m, max_m) = extract_cropped_f32(elev, edit_crop);
        writer.write_f32(
            "static/elevation",
            "elevation",
            "m",
            edit_dims,
            None,
            (&elev_data, min_m, max_m),
        )?;
    }
    {
        let water_mask = build_water_mask_cropped(elev, &products.hydrology.lake_mask, edit_crop);
        writer.write_u8(
            "static/land_ocean_lake_mask",
            "land_ocean_lake_mask",
            "id",
            edit_dims,
            None,
            &water_mask,
        )?;
    }
    {
        let biome = extract_cropped_u8(&products.classification.biome, edit_crop);
        writer.write_u8("static/biome", "biome", "id", edit_dims, None, &biome)?;
    }
    {
        let koppen = extract_cropped_u8(&products.classification.koppen, edit_crop);
        writer.write_u8("static/koppen", "koppen", "id", edit_dims, None, &koppen)?;
    }
    {
        let zone = extract_cropped_u8(&products.classification.zone, edit_crop);
        writer.write_u8("static/zone", "zone", "id", edit_dims, None, &zone)?;
    }
    {
        let (q_data, q_min, q_max) =
            extract_cropped_f32(&products.hydrology.discharge_m3ps, edit_crop);
        writer.write_f32(
            "static/discharge",
            "discharge",
            "m3/s",
            edit_dims,
            None,
            (&q_data, q_min, q_max),
        )?;
    }
    {
        let flow_dir = extract_cropped_u8(&products.hydrology.flow_dir, edit_crop);
        writer.write_u8(
            "static/flow_dir",
            "flow_dir",
            "d8_id",
            edit_dims,
            None,
            &flow_dir,
        )?;
    }

    if req.include_rivers_json {
        let raw_network = products.hydrology.extract_river_polylines(600.0);
        let network = if req.crop.is_some() {
            clip_river_network_to_crop(&raw_network, bounds)
        } else {
            raw_network
        };
        let rivers_bytes =
            serde_json::to_vec_pretty(&network).map_err(|err| EngineError::ExportFailed {
                detail: format!("failed to serialize rivers.json: {err}"),
            })?;
        writer
            .sink
            .write_entry("static/rivers.json", &rivers_bytes, false)?;
        writer.files.push(BundleFileEntry {
            path: "static/rivers.json".to_string(),
            layer: "rivers".to_string(),
            dtype: "json_polylines",
            units: "deg_m3ps",
            width: edit_crop.width,
            height: edit_crop.height,
            min: network.min_discharge_m3ps,
            max: network.max_discharge_m3ps,
            month: None,
        });
    }

    // 2. User-selectable 12-month layers streamed month-by-month to bound peak RAM.
    if !req.monthly_layers.is_empty() {
        let wants = |layer: ExportMonthlyLayer| req.monthly_layers.contains(&layer);
        let needs_soil_or_runoff =
            wants(ExportMonthlyLayer::SoilMoisture) || wants(ExportMonthlyLayer::Runoff);

        let target_grid: &Grid<f32> = match req.bundle_resolution {
            BundleResolution::EditGrid => elev,
            BundleResolution::SimGrid => &climate.sim_elevation_m,
        };
        let target_crop = match req.bundle_resolution {
            BundleResolution::EditGrid => edit_crop,
            BundleResolution::SimGrid => sim_crop,
        };
        let target_dims = (target_crop.width, target_crop.height);
        let hydro_cfg = HydrologyConfig::default();

        // Spin up the Oudin soil bucket in-place (zero monthly grid allocations during year 1).
        let mut soil_storage = if needs_soil_or_runoff {
            Some(spinup_soil_bucket(
                climate,
                target_grid,
                src.params,
                &hydro_cfg,
            )?)
        } else {
            None
        };

        // Ocean currents are steady-state; resample once rather than 12× inside the monthly loop.
        let static_curr_u = wants(ExportMonthlyLayer::OceanCurrentU).then(|| {
            sample_sim_field_to_target(
                &climate.ocean.current_u_mps,
                target_grid,
                target_crop,
                req.bundle_resolution,
            )
        });
        let static_curr_v = wants(ExportMonthlyLayer::OceanCurrentV).then(|| {
            sample_sim_field_to_target(
                &climate.ocean.current_v_mps,
                target_grid,
                target_crop,
                req.bundle_resolution,
            )
        });

        for (m, num) in MONTH_NUMS.iter().enumerate() {
            let need_temp = wants(ExportMonthlyLayer::Temperature) || needs_soil_or_runoff;
            let need_precip = wants(ExportMonthlyLayer::Precipitation) || needs_soil_or_runoff;

            let owned_temp = if need_temp && req.bundle_resolution == BundleResolution::EditGrid {
                Some(climate.temperature.downscale_month_c(m, elev)?)
            } else {
                None
            };
            let month_temp_ref: Option<&Grid<f32>> = if need_temp {
                match req.bundle_resolution {
                    BundleResolution::EditGrid => owned_temp.as_ref(),
                    BundleResolution::SimGrid => {
                        Some(&climate.temperature.surface_temp_monthly_c[m])
                    }
                }
            } else {
                None
            };

            let owned_precip = if need_precip && req.bundle_resolution == BundleResolution::EditGrid
            {
                Some(climate.moisture.downscale_precip_month_mm(m, elev)?)
            } else {
                None
            };
            let month_precip_ref: Option<&Grid<f32>> = if need_precip {
                match req.bundle_resolution {
                    BundleResolution::EditGrid => owned_precip.as_ref(),
                    BundleResolution::SimGrid => {
                        Some(&climate.moisture.precip_synoptic_monthly_mm[m])
                    }
                }
            } else {
                None
            };

            if wants(ExportMonthlyLayer::Temperature)
                && let Some(tg) = month_temp_ref
            {
                let (data, min_v, max_v) = extract_cropped_f32(tg, target_crop);
                writer.write_f32(
                    &format!("monthly/{num}/temperature"),
                    "temperature",
                    "degC",
                    target_dims,
                    Some(m),
                    (&data, min_v, max_v),
                )?;
            }

            if wants(ExportMonthlyLayer::Precipitation)
                && let Some(pg) = month_precip_ref
            {
                let (data, min_v, max_v) = extract_cropped_f32(pg, target_crop);
                writer.write_f32(
                    &format!("monthly/{num}/precipitation"),
                    "precipitation",
                    "mm/month",
                    target_dims,
                    Some(m),
                    (&data, min_v, max_v),
                )?;
            }

            if let (Some(storage), Some(tg), Some(pg)) =
                (soil_storage.as_mut(), month_temp_ref, month_precip_ref)
            {
                let (sm_grid, runoff_grid) = step_soil_bucket_month(
                    storage,
                    target_grid,
                    tg,
                    pg,
                    m,
                    src.params,
                    &hydro_cfg,
                )?;
                if wants(ExportMonthlyLayer::SoilMoisture) {
                    let (data, min_v, max_v) = extract_cropped_f32(&sm_grid, target_crop);
                    writer.write_f32(
                        &format!("monthly/{num}/soil_moisture"),
                        "soil_moisture",
                        "0..1",
                        target_dims,
                        Some(m),
                        (&data, min_v, max_v),
                    )?;
                }
                if wants(ExportMonthlyLayer::Runoff) {
                    let (data, min_v, max_v) = extract_cropped_f32(&runoff_grid, target_crop);
                    writer.write_f32(
                        &format!("monthly/{num}/runoff"),
                        "runoff",
                        "mm/month",
                        target_dims,
                        Some(m),
                        (&data, min_v, max_v),
                    )?;
                }
            }

            if wants(ExportMonthlyLayer::WindU) {
                let (data, min_v, max_v) = sample_sim_field_to_target(
                    &climate.atmosphere.wind_u_monthly_mps[m],
                    target_grid,
                    target_crop,
                    req.bundle_resolution,
                );
                writer.write_f32(
                    &format!("monthly/{num}/wind_u"),
                    "wind_u",
                    "m/s",
                    target_dims,
                    Some(m),
                    (&data, min_v, max_v),
                )?;
            }

            if wants(ExportMonthlyLayer::WindV) {
                let (data, min_v, max_v) = sample_sim_field_to_target(
                    &climate.atmosphere.wind_v_monthly_mps[m],
                    target_grid,
                    target_crop,
                    req.bundle_resolution,
                );
                writer.write_f32(
                    &format!("monthly/{num}/wind_v"),
                    "wind_v",
                    "m/s",
                    target_dims,
                    Some(m),
                    (&data, min_v, max_v),
                )?;
            }

            if wants(ExportMonthlyLayer::Sst) || wants(ExportMonthlyLayer::SeaIceMask) {
                let (sst_data, min_v, max_v) = sample_sim_field_to_target(
                    &climate.ocean.sst_monthly_c[m],
                    target_grid,
                    target_crop,
                    req.bundle_resolution,
                );
                if wants(ExportMonthlyLayer::Sst) {
                    writer.write_f32(
                        &format!("monthly/{num}/sst"),
                        "sst",
                        "degC",
                        target_dims,
                        Some(m),
                        (&sst_data, min_v, max_v),
                    )?;
                }
                if wants(ExportMonthlyLayer::SeaIceMask) {
                    let tw = target_grid.width();
                    let mut ice = Vec::with_capacity(target_crop.width * target_crop.height);
                    for dy in 0..target_crop.height {
                        let y = target_crop.y0 + dy;
                        let row_off = dy * target_crop.width;
                        for dx in 0..target_crop.width {
                            let x = (target_crop.x0 + dx) % tw;
                            let is_ocean = *target_grid.get(x, y) < 0.0;
                            let sst = sst_data[row_off + dx];
                            ice.push(u8::from(is_ocean && sst <= SEAWATER_FREEZING_C));
                        }
                    }
                    writer.write_u8(
                        &format!("monthly/{num}/sea_ice_mask"),
                        "sea_ice_mask",
                        "bool_u8",
                        target_dims,
                        Some(m),
                        &ice,
                    )?;
                }
            }

            if let Some((ref data, min_v, max_v)) = static_curr_u {
                writer.write_f32(
                    &format!("monthly/{num}/ocean_current_u"),
                    "ocean_current_u",
                    "m/s",
                    target_dims,
                    Some(m),
                    (data, min_v, max_v),
                )?;
            }

            if let Some((ref data, min_v, max_v)) = static_curr_v {
                writer.write_f32(
                    &format!("monthly/{num}/ocean_current_v"),
                    "ocean_current_v",
                    "m/s",
                    target_dims,
                    Some(m),
                    (data, min_v, max_v),
                )?;
            }
        }
    }

    let manifest = GameBundleManifest {
        schema_version: 1,
        world_name: src.name,
        engine_id: src.engine_id,
        engine_version: src.engine_version,
        edit_width: edit_crop.width,
        edit_height: edit_crop.height,
        sim_width: sim_crop.width,
        sim_height: sim_crop.height,
        crop_bounds: bounds,
        coordinate_convention: CoordinateConvention::standard(),
        params: src.params,
        encoding: req.bundle_encoding,
        monthly_resolution: req.bundle_resolution,
        files: writer.files,
        lookup_tables: build_lookup_tables(),
    };
    let manifest_bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|err| EngineError::ExportFailed {
            detail: format!("failed to serialize game bundle manifest.json: {err}"),
        })?;
    writer
        .sink
        .write_entry("manifest.json", &manifest_bytes, false)?;
    Ok(())
}

/// Clips river polylines to `bounds`, splitting into contiguous sub-polylines inside the crop
/// (handling antimeridian-wrapping crops where `lon_min_deg > lon_max_deg`).
pub(super) fn clip_river_network_to_crop(
    network: &RiverNetwork,
    bounds: GeoCropBounds,
) -> RiverNetwork {
    let contains = |lon_deg: f64, lat_deg: f64| -> bool {
        if lat_deg < bounds.lat_min_deg || lat_deg > bounds.lat_max_deg {
            return false;
        }
        if bounds.lon_min_deg <= bounds.lon_max_deg {
            lon_deg >= bounds.lon_min_deg && lon_deg <= bounds.lon_max_deg
        } else {
            lon_deg >= bounds.lon_min_deg || lon_deg <= bounds.lon_max_deg
        }
    };

    let mut polylines = Vec::new();
    for poly in &network.polylines {
        let mut current: Vec<[f32; 3]> = Vec::new();
        for &v in &poly.vertices {
            if contains(f64::from(v[0]), f64::from(v[1])) {
                current.push(v);
            } else if current.len() >= 2 {
                polylines.push(RiverPolyline {
                    vertices: std::mem::take(&mut current),
                });
            } else {
                current.clear();
            }
        }
        if current.len() >= 2 {
            polylines.push(RiverPolyline { vertices: current });
        }
    }

    RiverNetwork {
        min_discharge_m3ps: network.min_discharge_m3ps,
        max_discharge_m3ps: network.max_discharge_m3ps,
        polylines,
    }
}

/// Spins up root-zone soil water storage (`mm`, `f64`) for 1 full annual cycle in-place without
/// allocating throwaway output grids.
fn spinup_soil_bucket(
    climate: &SimClimate,
    target_elev: &Grid<f32>,
    params: PlanetParams,
    cfg: &HydrologyConfig,
) -> Result<Vec<f64>, EngineError> {
    let mut storage = vec![cfg.soil_capacity_mm * 0.5; target_elev.len()];
    let is_sim = target_elev.width() == climate.sim_elevation_m.width()
        && target_elev.height() == climate.sim_elevation_m.height();

    for m in 0..MONTHS_PER_YEAR {
        let owned_t = (!is_sim)
            .then(|| climate.temperature.downscale_month_c(m, target_elev))
            .transpose()?;
        let owned_p = (!is_sim)
            .then(|| climate.moisture.downscale_precip_month_mm(m, target_elev))
            .transpose()?;
        let tg = owned_t
            .as_ref()
            .unwrap_or(&climate.temperature.surface_temp_monthly_c[m]);
        let pg = owned_p
            .as_ref()
            .unwrap_or(&climate.moisture.precip_synoptic_monthly_mm[m]);

        spinup_soil_bucket_month(&mut storage, target_elev, tg, pg, m, params, cfg);
    }
    Ok(storage)
}

fn spinup_soil_bucket_month(
    storage_mm: &mut [f64],
    elev: &Grid<f32>,
    temp_c: &Grid<f32>,
    precip_mm: &Grid<f32>,
    month: usize,
    params: PlanetParams,
    cfg: &HydrologyConfig,
) {
    let (w, h) = (elev.width(), elev.height());
    let decl = solar_declination_rad(month, params.axial_tilt_deg, 0.0);
    let elev_slice = elev.as_slice();
    let temp_slice = temp_c.as_slice();
    let precip_slice = precip_mm.as_slice();

    storage_mm
        .par_chunks_exact_mut(w)
        .enumerate()
        .for_each(|(y, row_storage)| {
            let lat_rad = lat_deg_for_row(y, h).to_radians();
            let r_e = extraterrestrial_radiation_mj_m2_day(lat_rad, decl);
            let row_off = y * w;
            for (x, slot) in row_storage.iter_mut().enumerate() {
                let idx = row_off + x;
                if elev_slice[idx] < 0.0 {
                    *slot = 0.0;
                    continue;
                }
                let pet = oudin_pet_month_mm(f64::from(temp_slice[idx]), r_e);
                let p = f64::from(precip_slice[idx]).max(0.0);
                let _ = step_soil_bucket(slot, p, pet, cfg);
            }
        });
}

fn step_soil_bucket_month(
    storage_mm: &mut [f64],
    elev: &Grid<f32>,
    temp_c: &Grid<f32>,
    precip_mm: &Grid<f32>,
    month: usize,
    params: PlanetParams,
    cfg: &HydrologyConfig,
) -> Result<(Grid<f32>, Grid<f32>), EngineError> {
    let (w, h) = (elev.width(), elev.height());
    let mut sm_out = vec![0.0_f32; w * h];
    let mut runoff_out = vec![0.0_f32; w * h];

    let decl = solar_declination_rad(month, params.axial_tilt_deg, 0.0);
    let cap = cfg.soil_capacity_mm.max(1.0);
    let elev_slice = elev.as_slice();
    let temp_slice = temp_c.as_slice();
    let precip_slice = precip_mm.as_slice();

    storage_mm
        .par_chunks_exact_mut(w)
        .zip(sm_out.par_chunks_exact_mut(w))
        .zip(runoff_out.par_chunks_exact_mut(w))
        .enumerate()
        .for_each(|(y, ((row_storage, row_sm), row_runoff))| {
            let lat_rad = lat_deg_for_row(y, h).to_radians();
            let r_e = extraterrestrial_radiation_mj_m2_day(lat_rad, decl);
            let row_off = y * w;
            for x in 0..w {
                let idx = row_off + x;
                if elev_slice[idx] < 0.0 {
                    row_storage[x] = 0.0;
                    row_sm[x] = 0.0;
                    row_runoff[x] = 0.0;
                    continue;
                }
                let pet = oudin_pet_month_mm(f64::from(temp_slice[idx]), r_e);
                let p = f64::from(precip_slice[idx]).max(0.0);
                let runoff = step_soil_bucket(&mut row_storage[x], p, pet, cfg);
                row_sm[x] = to_f32((row_storage[x] / cap).clamp(0.0, 1.0));
                row_runoff[x] = to_f32(runoff.max(0.0));
            }
        });

    Ok((
        Grid::from_vec(w, h, sm_out)?,
        Grid::from_vec(w, h, runoff_out)?,
    ))
}

fn build_lookup_tables() -> BundleLookupTables {
    let biomes = (0..=Biome::MAX_ID)
        .filter_map(|id| {
            Biome::from_id(id).map(|b| LookupEntry {
                id,
                code: b.code().to_string(),
                rgb: biome_color(id),
            })
        })
        .collect();

    let koppen = (0..=KoppenClass::MAX_ID)
        .filter_map(|id| {
            KoppenClass::from_id(id).map(|k| LookupEntry {
                id,
                code: k.code().to_string(),
                rgb: koppen_color(id),
            })
        })
        .collect();

    let zones = (0..=ClimateZone::MAX_ID)
        .filter_map(|id| {
            ClimateZone::from_id(id).map(|z| LookupEntry {
                id,
                code: z.code().to_string(),
                rgb: zone_color(id),
            })
        })
        .collect();

    let water_mask = vec![
        LookupEntry {
            id: 0,
            code: "OCEAN".to_string(),
            rgb: [18, 52, 102],
        },
        LookupEntry {
            id: 1,
            code: "LAND".to_string(),
            rgb: [120, 166, 92],
        },
        LookupEntry {
            id: 2,
            code: "FRESHWATER_LAKE".to_string(),
            rgb: [42, 138, 212],
        },
        LookupEntry {
            id: 3,
            code: "ENDORHEIC_LAKE".to_string(),
            rgb: [54, 174, 178],
        },
    ];

    let d8_flow_dir = vec![
        D8Entry {
            id: 0,
            direction: "N",
            dx: 0,
            dy: -1,
        },
        D8Entry {
            id: 1,
            direction: "NE",
            dx: 1,
            dy: -1,
        },
        D8Entry {
            id: 2,
            direction: "E",
            dx: 1,
            dy: 0,
        },
        D8Entry {
            id: 3,
            direction: "SE",
            dx: 1,
            dy: 1,
        },
        D8Entry {
            id: 4,
            direction: "S",
            dx: 0,
            dy: 1,
        },
        D8Entry {
            id: 5,
            direction: "SW",
            dx: -1,
            dy: 1,
        },
        D8Entry {
            id: 6,
            direction: "W",
            dx: -1,
            dy: 0,
        },
        D8Entry {
            id: 7,
            direction: "NW",
            dx: -1,
            dy: -1,
        },
        D8Entry {
            id: 255,
            direction: "SINK_OR_OCEAN",
            dx: 0,
            dy: 0,
        },
    ];

    BundleLookupTables {
        biomes,
        koppen,
        zones,
        water_mask,
        d8_flow_dir,
    }
}
