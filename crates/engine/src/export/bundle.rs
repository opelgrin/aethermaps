//! Heightmap 16-bit, Categorical Masks, and Game Data Bundle writers with shared Oudin soil
//! bucket spinup, parallel row stepping, and crop-aware river polyline export.

use std::borrow::Cow;

use rayon::prelude::*;
use serde::Serialize;

use crate::classification::{Biome, ClimateZone, KoppenClass};
use crate::climate::{MONTHS_PER_YEAR, SimClimate};
use crate::climate_25d::ocean::is_sea_ice;
use crate::error::EngineError;
use crate::grid::{BilinearStencil, BilinearX, Grid, lat_deg_for_row, to_f32};
use crate::hydrology::{
    DEFAULT_RIVER_MIN_DISCHARGE_M3PS, HydrologyConfig, RiverNetwork, RiverPolyline,
    WaterBalanceSpinup,
};
use crate::palette::{biome_color, koppen_color, zone_color};
use crate::params::PlanetParams;
use crate::project::GeoCropBounds;
use crate::solar::solar_declination_rad;
use crate::water_balance::{
    extraterrestrial_radiation_mj_m2_day, oudin_pet_month_mm, step_soil_bucket,
};

use super::sink::{
    OutputSink, build_river_mask_cropped, build_water_mask_cropped, encode_f32_as_png16,
    encode_u8_as_png8, extract_cropped_f32, extract_cropped_u8, sample_sim_field_to_target,
    slice_min_max_u8,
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

    /// Writes one encoded layer file and records its manifest entry.
    fn push_entry(
        &mut self,
        entry: BundleFileEntry,
        bytes: &[u8],
        compress: bool,
    ) -> Result<(), EngineError> {
        self.sink.write_entry(&entry.path, bytes, compress)?;
        self.files.push(entry);
        Ok(())
    }

    fn write_f32(
        &mut self,
        stem: &str,
        layer: &str,
        units: &'static str,
        (width, height): (usize, usize),
        month: Option<usize>,
        (data, min, max): (&[f32], f32, f32),
    ) -> Result<(), EngineError> {
        let (path, dtype, bytes, compress) = match self.encoding {
            BundleEncoding::RawBinary => {
                #[cfg(target_endian = "little")]
                let raw: Cow<'_, [u8]> = Cow::Borrowed(bytemuck::cast_slice(data));
                #[cfg(not(target_endian = "little"))]
                let raw: Cow<'_, [u8]> = Cow::Owned(crate::grid::f32_slice_to_le_bytes(data));
                (format!("{stem}.f32.bin"), "f32_le", raw, false)
            }
            BundleEncoding::Png16Bit => (
                format!("{stem}.png"),
                "u16_png_normalized",
                Cow::Owned(encode_f32_as_png16(data, width, height, min, max)?),
                true,
            ),
        };
        let entry = BundleFileEntry {
            path,
            layer: layer.to_string(),
            dtype,
            units,
            width,
            height,
            min,
            max,
            month,
        };
        self.push_entry(entry, &bytes, compress)
    }

    fn write_u8(
        &mut self,
        stem: &str,
        layer: &str,
        units: &'static str,
        (width, height): (usize, usize),
        month: Option<usize>,
        data: &[u8],
    ) -> Result<(), EngineError> {
        let (path, dtype, bytes, compress) = match self.encoding {
            BundleEncoding::RawBinary => {
                (format!("{stem}.u8.bin"), "u8", Cow::Borrowed(data), false)
            }
            BundleEncoding::Png16Bit => (
                format!("{stem}.png"),
                "u8_png_id",
                Cow::Owned(encode_u8_as_png8(data, width, height)?),
                true,
            ),
        };
        let (min_u8, max_u8) = slice_min_max_u8(data);
        let entry = BundleFileEntry {
            path,
            layer: layer.to_string(),
            dtype,
            units,
            width,
            height,
            min: f32::from(min_u8),
            max: f32::from(max_u8),
            month,
        };
        self.push_entry(entry, &bytes, compress)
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
) -> Result<(), EngineError> {
    let (png, sidecar_json) = encode_heightmap_16bit_pair(src, req)?;
    sink.write_entry("heightmap.png", &png, true)?;
    sink.write_entry("heightmap.json", &sidecar_json, false)?;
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

    let masks: [(&str, Cow<'_, [u8]>); 4] = [
        (
            "biome_mask.png",
            extract_cropped_u8(&products.classification.biome, crop),
        ),
        (
            "koppen_mask.png",
            extract_cropped_u8(&products.classification.koppen, crop),
        ),
        (
            "land_sea_lake_mask.png",
            Cow::Owned(build_water_mask_cropped(
                elev,
                &products.hydrology.lake_mask,
                crop,
            )),
        ),
        (
            "river_network_mask.png",
            Cow::Owned(build_river_mask_cropped(
                &products.hydrology.discharge_m3ps,
                crop,
                DEFAULT_RIVER_MIN_DISCHARGE_M3PS,
            )),
        ),
    ];
    for (name, raw) in &masks {
        sink.write_entry(
            name,
            &encode_u8_as_png8(raw, crop.width, crop.height)?,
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
        files: masks.iter().map(|(name, _)| (*name).to_string()).collect(),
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
        let raw_network = products
            .hydrology
            .extract_river_polylines(DEFAULT_RIVER_MIN_DISCHARGE_M3PS);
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
            Some(spinup_soil_bucket(src, climate, target_grid, &hydro_cfg)?)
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

            // Edit-grid months are borrowed from the editor's cache when it holds them.
            let month_temp: Option<Cow<'_, Grid<f32>>> = if need_temp {
                Some(match req.bundle_resolution {
                    BundleResolution::EditGrid => src.edit_temp_month_c(m)?,
                    BundleResolution::SimGrid => {
                        Cow::Borrowed(&climate.temperature.surface_temp_monthly_c[m])
                    }
                })
            } else {
                None
            };
            let month_temp_ref = month_temp.as_deref();

            let month_precip: Option<Cow<'_, Grid<f32>>> = if need_precip {
                Some(match req.bundle_resolution {
                    BundleResolution::EditGrid => src.edit_precip_month_mm(m)?,
                    BundleResolution::SimGrid => {
                        Cow::Borrowed(&climate.moisture.precip_synoptic_monthly_mm[m])
                    }
                })
            } else {
                None
            };
            let month_precip_ref = month_precip.as_deref();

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
                    let elev_slice = target_grid.as_slice();
                    let sst_slice = sst_data.as_ref();
                    let mut ice = vec![0_u8; target_crop.width * target_crop.height];
                    ice.par_chunks_exact_mut(target_crop.width)
                        .enumerate()
                        .for_each(|(dy, dst_row)| {
                            let elev_row = (target_crop.y0 + dy) * tw;
                            let sst_row = dy * target_crop.width;
                            for (dx, dst) in dst_row.iter_mut().enumerate() {
                                let x = (target_crop.x0 + dx) % tw;
                                let is_ocean = elev_slice[elev_row + x] < 0.0;
                                *dst = u8::from(is_ocean && is_sea_ice(sst_slice[sst_row + dx]));
                            }
                        });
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

/// Spins up Jan-1 root-zone soil water storage (`mm`, `f64`) without allocating throwaway
/// full-resolution monthly grids.
///
/// For `BundleResolution::EditGrid`, seeds each land cell via the same sim-grid
/// [`WaterBalanceSpinup`] used by Stage 5 hydrology (`< 1 ms` at 4K instead of a duplicate
/// 12-month Smith–Barstad pass); for `BundleResolution::SimGrid`, runs the 1-year spinup directly
/// on the compact simulation grid.
fn spinup_soil_bucket(
    src: &ExportSource<'_>,
    climate: &SimClimate,
    target_elev: &Grid<f32>,
    cfg: &HydrologyConfig,
) -> Result<Vec<f64>, EngineError> {
    let is_sim = target_elev.width() == climate.sim_elevation_m.width()
        && target_elev.height() == climate.sim_elevation_m.height();
    debug_assert!(is_sim || std::ptr::eq(target_elev, src.effective_edit));

    if !is_sim {
        let spinup = WaterBalanceSpinup::new(climate, &src.params, cfg)?;
        let (w, h) = (target_elev.width(), target_elev.height());
        let sim_ref = &climate.sim_elevation_m;
        let sim_xs: Vec<BilinearX> = (0..w)
            .map(|x| sim_ref.bilinear_x(target_elev.lon_deg(x)))
            .collect();
        let elev_slice = target_elev.as_slice();
        let mut storage = vec![0.0_f64; w * h];
        storage
            .par_chunks_exact_mut(w)
            .enumerate()
            .for_each(|(y, row)| {
                let by = sim_ref.bilinear_y(lat_deg_for_row(y, h));
                let row_off = y * w;
                for (x, slot) in row.iter_mut().enumerate() {
                    if elev_slice[row_off + x] >= 0.0 {
                        let stencil = BilinearStencil {
                            x: sim_xs[x],
                            y: by,
                        };
                        *slot = spinup.seed_land_storage_stencil(stencil);
                    }
                }
            });
        return Ok(storage);
    }

    let mut storage = vec![cfg.soil_capacity_mm * 0.5; target_elev.len()];
    for m in 0..MONTHS_PER_YEAR {
        let tg = &climate.temperature.surface_temp_monthly_c[m];
        let pg = &climate.moisture.precip_synoptic_monthly_mm[m];
        spinup_soil_bucket_month(&mut storage, target_elev, tg, pg, m, src.params, cfg);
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
                let _ = step_soil_bucket(slot, p, pet, cfg.soil_bucket_params());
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
                let runoff =
                    step_soil_bucket(&mut row_storage[x], p, pet, cfg.soil_bucket_params());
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
