//! Binary wire framing and elevation summary statistics for [`super::WorldState`].

use crate::grid::{Grid, extend_f32_slice_le_bytes};

/// Size of the little-endian `[width:u32, height:u32]` header in front of every layer's raster
/// bytes. It spares receivers from inferring dimensions, which differ between the edit and sim
/// grids and can lag behind the current settings.
pub const LAYER_WIRE_HEADER_BYTES: usize = 8;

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
    let mut out = Vec::with_capacity(LAYER_WIRE_HEADER_BYTES + slice.len());
    push_layer_wire_header(&mut out, grid.width(), grid.height());
    out.extend_from_slice(slice);
    out
}

pub(super) fn encode_f32_wire(grid: &Grid<f32>) -> Vec<u8> {
    let slice = grid.as_slice();
    let mut out = Vec::with_capacity(LAYER_WIRE_HEADER_BYTES + size_of_val(slice));
    push_layer_wire_header(&mut out, grid.width(), grid.height());
    extend_f32_slice_le_bytes(&mut out, slice);
    out
}

pub(super) fn encode_effective_f32_wire(sculpted: &Grid<f32>, sea_level_offset_m: f32) -> Vec<u8> {
    let slice = sculpted.as_slice();
    let mut out = Vec::with_capacity(LAYER_WIRE_HEADER_BYTES + size_of_val(slice));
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
