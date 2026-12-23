//! Binary wire framing and elevation summary statistics for [`super::WorldState`].

use crate::error::EngineError;
use crate::grid::{Grid, extend_f32_slice_le_bytes, f32_slice_to_le_bytes, f32_to_le_bytes};

use super::cache::SimulationCache;
use super::types::{LayerBinary, LayerGridKind, LayerId};

pub(super) fn elevation_stats(sculpted: &Grid<f32>, sea_level_offset_m: f32) -> (f32, f32, f64) {
    let mut min_v = f32::INFINITY;
    let mut max_v = f32::NEG_INFINITY;
    let mut hit_area = 0.0_f64;
    let mut total_area = 0.0_f64;
    let width = sculpted.width() as f64;
    for (y, row) in sculpted.rows().enumerate() {
        let area = sculpted.cell_area_m2(y);
        let mut hits = 0_usize;
        for &raw in row {
            let eff = raw - sea_level_offset_m;
            if eff < min_v {
                min_v = eff;
            }
            if eff > max_v {
                max_v = eff;
            }
            if eff >= 0.0 {
                hits += 1;
            }
        }
        hit_area += (hits as f64) * area;
        total_area += width * area;
    }
    let land_fraction = if total_area > 0.0 {
        hit_area / total_area
    } else {
        0.0
    };
    (min_v, max_v, land_fraction)
}

pub(super) fn push_layer_wire_header(out: &mut Vec<u8>, width: usize, height: usize) {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "grid dimensions fit comfortably in u32"
    )]
    {
        out.extend_from_slice(&(width as u32).to_le_bytes());
        out.extend_from_slice(&(height as u32).to_le_bytes());
    }
}

pub(super) fn encode_u8_wire(grid: &Grid<u8>) -> Vec<u8> {
    let slice = grid.as_slice();
    let mut out = Vec::with_capacity(LayerBinary::WIRE_HEADER_BYTES + slice.len());
    push_layer_wire_header(&mut out, grid.width(), grid.height());
    out.extend_from_slice(slice);
    out
}

pub(super) fn encode_f32_wire(grid: &Grid<f32>) -> Vec<u8> {
    let slice = grid.as_slice();
    let mut out = Vec::with_capacity(LayerBinary::WIRE_HEADER_BYTES + size_of_val(slice));
    push_layer_wire_header(&mut out, grid.width(), grid.height());
    extend_f32_slice_le_bytes(&mut out, slice);
    out
}

pub(super) fn encode_effective_f32_wire(sculpted: &Grid<f32>, sea_level_offset_m: f32) -> Vec<u8> {
    let slice = sculpted.as_slice();
    let mut out = Vec::with_capacity(LayerBinary::WIRE_HEADER_BYTES + size_of_val(slice));
    push_layer_wire_header(&mut out, sculpted.width(), sculpted.height());
    if sea_level_offset_m == 0.0 {
        extend_f32_slice_le_bytes(&mut out, slice);
    } else {
        for &v in slice {
            out.extend_from_slice(&(v - sea_level_offset_m).to_le_bytes());
        }
    }
    out
}

pub(super) fn encode_f32_grid(grid: &Grid<f32>) -> Vec<u8> {
    f32_slice_to_le_bytes(grid.as_slice())
}

pub(super) fn encode_effective_f32_grid(sculpted: &Grid<f32>, sea_level_offset_m: f32) -> Vec<u8> {
    if sea_level_offset_m == 0.0 {
        f32_slice_to_le_bytes(sculpted.as_slice())
    } else {
        f32_to_le_bytes(sculpted.as_slice().iter().map(|&v| v - sea_level_offset_m))
    }
}

/// Encodes a non-elevation layer from `cache` into a [`LayerBinary`] payload.
pub(super) fn encode_cached_layer_binary(
    cache: &mut SimulationCache,
    layer: LayerId,
    month: Option<usize>,
) -> Result<LayerBinary, EngineError> {
    let (width, height, resolved_month, bytes) = match layer.grid_kind() {
        LayerGridKind::Edit => encode_cached_edit_layer(cache, layer, month)?,
        LayerGridKind::Sim => encode_cached_sim_layer(cache, layer, month),
    };
    Ok(LayerBinary {
        layer,
        width,
        height,
        dtype: layer.dtype(),
        grid: layer.grid_kind(),
        month: resolved_month,
        bytes,
    })
}

fn encode_cached_edit_layer(
    cache: &mut SimulationCache,
    layer: LayerId,
    month: Option<usize>,
) -> Result<(usize, usize, Option<usize>, Vec<u8>), EngineError> {
    let edit_w = cache.effective_edit.width();
    let edit_h = cache.effective_edit.height();
    let (resolved_month, bytes) = match layer {
        LayerId::Biome => (
            None,
            cache.edit_products.classification.biome.as_slice().to_vec(),
        ),
        LayerId::Koppen => (
            None,
            cache
                .edit_products
                .classification
                .koppen
                .as_slice()
                .to_vec(),
        ),
        LayerId::Zone => (
            None,
            cache.edit_products.classification.zone.as_slice().to_vec(),
        ),
        LayerId::LakeMask => (
            None,
            cache.edit_products.hydrology.lake_mask.as_slice().to_vec(),
        ),
        LayerId::Temperature => {
            let grid = match month {
                Some(m) => cache.temp_month_c(m)?,
                None => cache.annual_temp_c()?,
            };
            (month, encode_f32_grid(grid))
        }
        LayerId::Precipitation => {
            let grid = match month {
                Some(m) => cache.precip_month_mm(m)?,
                None => &cache.edit_products.hydrology.annual_precip_mm,
            };
            (month, encode_f32_grid(grid))
        }
        LayerId::SoilMoisture => (
            None,
            encode_f32_grid(&cache.edit_products.hydrology.mean_soil_moisture),
        ),
        LayerId::Runoff => (
            None,
            encode_f32_grid(&cache.edit_products.hydrology.annual_runoff_mm),
        ),
        LayerId::Discharge => (
            None,
            encode_f32_grid(&cache.edit_products.hydrology.discharge_m3ps),
        ),
        LayerId::Elevation
        | LayerId::Sst
        | LayerId::OceanCurrentU
        | LayerId::OceanCurrentV
        | LayerId::WindU
        | LayerId::WindV
        | LayerId::Pressure => unreachable!("non-edit layer dispatched to edit encoder"),
    };
    Ok((edit_w, edit_h, resolved_month, bytes))
}

fn encode_cached_sim_layer(
    cache: &SimulationCache,
    layer: LayerId,
    month: Option<usize>,
) -> (usize, usize, Option<usize>, Vec<u8>) {
    let sim_w = cache.climate.sim_elevation_m.width();
    let sim_h = cache.climate.sim_elevation_m.height();
    let (resolved_month, bytes) = match layer {
        LayerId::Sst => match month {
            Some(m) => (
                Some(m),
                encode_f32_grid(&cache.climate.ocean.sst_monthly_c[m]),
            ),
            None => (
                None,
                encode_f32_grid(&cache.climate.ocean.annual_mean_sst_c()),
            ),
        },
        LayerId::OceanCurrentU => (None, encode_f32_grid(&cache.climate.ocean.current_u_mps)),
        LayerId::OceanCurrentV => (None, encode_f32_grid(&cache.climate.ocean.current_v_mps)),
        LayerId::WindU => {
            let m = month.unwrap_or(0);
            (
                Some(m),
                encode_f32_grid(&cache.climate.atmosphere.wind_u_monthly_mps[m]),
            )
        }
        LayerId::WindV => {
            let m = month.unwrap_or(0);
            (
                Some(m),
                encode_f32_grid(&cache.climate.atmosphere.wind_v_monthly_mps[m]),
            )
        }
        LayerId::Pressure => {
            let m = month.unwrap_or(0);
            (
                Some(m),
                encode_f32_grid(&cache.climate.atmosphere.pressure_monthly_pa[m]),
            )
        }
        LayerId::Elevation
        | LayerId::Biome
        | LayerId::Koppen
        | LayerId::Zone
        | LayerId::Temperature
        | LayerId::Precipitation
        | LayerId::SoilMoisture
        | LayerId::Runoff
        | LayerId::Discharge
        | LayerId::LakeMask => unreachable!("non-sim layer dispatched to sim encoder"),
    };
    (sim_w, sim_h, resolved_month, bytes)
}
