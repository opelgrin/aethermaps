//! Vector river polylines traced along the routed D8 drainage graph.

use std::f64::consts::PI;

use serde::{Deserialize, Serialize};

use crate::classification::KoppenClass;
use crate::d8::{D8_OFFSETS, d8_neighbor};
use crate::grid::{EARTH_RADIUS_M, Grid, to_f32};
use crate::math::cell_u32;

use super::HydrologyMaps;

/// Discharge (`m³/s`) of the smallest rivers on cells of 1 km. A river needs a catchment many cells
/// wide to be told apart from its neighbours, so the limit grows with the size of the cells.
pub const FAINTEST_RIVER_M3PS: f64 = 6.0;
/// Exponent of that growth.
pub const FAINTEST_RIVER_POWER: f64 = 1.5;
/// Drawn width (`m`) of a river at `1 m³/s`; physical width grows as `RIVER_WIDTH_COEF_M * √Q`
/// (half-width `4 √Q m`, so `800 m` wide at `10,000 m³/s`).
pub const RIVER_WIDTH_COEF_M: f64 = 8.0;

/// Physical river width (`m`) for discharge `discharge_m3ps`.
#[must_use]
pub fn river_width_m(discharge_m3ps: f32) -> f32 {
    to_f32(RIVER_WIDTH_COEF_M * f64::from(discharge_m3ps.max(0.0)).sqrt())
}

/// Physical river half-width (`m`) for discharge `discharge_m3ps`.
#[must_use]
pub fn river_half_width_m(discharge_m3ps: f32) -> f32 {
    0.5 * river_width_m(discharge_m3ps)
}

/// Discharge (`m³/s`) of the smallest rivers shown on cells or pixels of `cell_m`.
#[must_use]
pub fn faintest_river_m3ps(cell_m: f64) -> f64 {
    FAINTEST_RIVER_M3PS * (cell_m * 1.0e-3).powf(FAINTEST_RIVER_POWER)
}

/// Equatorial cell width (`m`) on a global equirectangular grid of `grid_width` columns.
#[must_use]
pub fn equatorial_cell_m(grid_width: usize) -> f64 {
    2.0 * PI * EARTH_RADIUS_M / grid_width.max(1) as f64
}

/// Default minimum discharge (`m³/s`) for world rivers on a grid of `grid_width` columns.
#[must_use]
pub fn world_river_min_discharge_m3ps(grid_width: usize) -> f32 {
    to_f32(faintest_river_m3ps(equatorial_cell_m(grid_width)))
}

/// A single contiguous river polyline split cleanly at the `±180°` antimeridian.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RiverPolyline {
    /// Ordered vertices `[lon_deg, lat_deg, discharge_m3ps]` from upstream to downstream.
    pub vertices: Vec<[f32; 3]>,
}

/// Extracted vector river network ready for 2D/3D GPU ribbon rendering and JSON export.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RiverNetwork {
    /// Minimum discharge threshold (`m³/s`) used to filter river cells.
    pub min_discharge_m3ps: f32,
    /// Peak discharge (`m³/s`) across the full hydrology grid (for width normalization).
    pub max_discharge_m3ps: f32,
    /// Contiguous mainstem and tributary polylines.
    pub polylines: Vec<RiverPolyline>,
}

impl HydrologyMaps {
    /// Extracts contiguous river mainstem & tributary polylines above `min_discharge_m3ps` (`m³/s`),
    /// cleanly split at the `±180°` antimeridian with light interior smoothing so D8 rivers render
    /// smoothly on both 2D equirectangular and 3D spherical globe canvases.
    ///
    /// Rivers start where the land thaws: cells that `koppen` (same size as these maps) marks as
    /// frozen all year have none, but their water still counts downstream.
    #[must_use]
    pub fn extract_river_polylines(
        &self,
        koppen: &Grid<u8>,
        min_discharge_m3ps: f32,
    ) -> RiverNetwork {
        let threshold = min_discharge_m3ps.max(1.0);
        let w = self.discharge_m3ps.width();
        let h = self.discharge_m3ps.height();
        let total = w * h;
        let q_s = self.discharge_m3ps.as_slice();
        let dir_s = self.flow_dir.as_slice();
        let lake_s = self.lake_mask.as_slice();
        let koppen_s = koppen.as_slice();

        let is_river = |idx: usize| {
            q_s[idx] >= threshold
                && lake_s[idx] == 0
                && dir_s[idx] < 8
                && !KoppenClass::is_frozen_all_year(koppen_s[idx])
        };

        let downstream_of = |idx: usize| -> Option<usize> {
            let dir = usize::from(dir_s[idx]);
            if dir >= D8_OFFSETS.len() {
                return None;
            }
            d8_neighbor(idx % w, idx / w, dir, w, h).map(|(nx, ny)| ny * w + nx)
        };

        // Track the dominant (highest-discharge) upstream river cell entering each river cell
        // so mainstems form single continuous polylines while tributaries terminate cleanly on
        // the confluence vertex.
        // Use u32 sentinel (`u32::MAX`) instead of Option<usize> (4x smaller at 4096×2048: 33 MB vs 134 MB).
        let mut primary_upstream: Vec<u32> = vec![u32::MAX; total];
        for idx in 0..total {
            if !is_river(idx) {
                continue;
            }
            let Some(next) = downstream_of(idx) else {
                continue;
            };
            if !is_river(next) {
                continue;
            }
            let prev = primary_upstream[next];
            let replace = prev == u32::MAX || q_s[idx] > q_s[prev as usize];
            if replace {
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "edit grid cell indices fit in u32"
                )]
                {
                    primary_upstream[next] = idx as u32;
                }
            }
        }

        let cell_vertex = |idx: usize, q_override: Option<f32>| -> [f32; 3] {
            let x = idx % w;
            let y = idx / w;
            let lon = to_f32(self.discharge_m3ps.lon_deg(x));
            let lat = to_f32(self.discharge_m3ps.lat_deg(y));
            [lon, lat, q_override.unwrap_or(q_s[idx])]
        };

        let mut polylines = Vec::new();
        for start in 0..total {
            if !is_river(start) || primary_upstream[start] != u32::MAX {
                continue;
            }

            let mut current_seg: Vec<[f32; 3]> = Vec::new();
            let mut cur = start;
            let mut steps = 0_usize;
            current_seg.push(cell_vertex(cur, None));

            while let Some(next) = downstream_of(cur) {
                steps += 1;
                if steps > total {
                    break;
                }
                let next_is_river = is_river(next);
                let v_prev = *current_seg.last().unwrap_or(&cell_vertex(cur, None));
                // Keep discharge continuous at the mouth cell (ocean/lake cell has q=0).
                let v_next = cell_vertex(next, (!next_is_river).then_some(q_s[cur]));

                let dlon = v_next[0] - v_prev[0];
                if dlon.abs() > 180.0 {
                    split_antimeridian_segment(&mut polylines, &mut current_seg, v_prev, v_next);
                } else {
                    current_seg.push(v_next);
                }

                let cur_u32 = cell_u32(cur);
                if !next_is_river || primary_upstream[next] != cur_u32 {
                    break;
                }
                cur = next;
            }

            push_smoothed_polyline(&mut polylines, current_seg);
        }

        RiverNetwork {
            min_discharge_m3ps: threshold,
            max_discharge_m3ps: self.stats.max_discharge_m3ps,
            polylines,
        }
    }
}

/// Splits a river segment crossing the `±180°` antimeridian, pushing the completed segment and
/// starting a fresh segment on the opposite side of the wrap.
fn split_antimeridian_segment(
    polylines: &mut Vec<RiverPolyline>,
    current_seg: &mut Vec<[f32; 3]>,
    v_prev: [f32; 3],
    v_next: [f32; 3],
) {
    let dlon = v_next[0] - v_prev[0];
    let edge_lon = if dlon > 180.0 { -180.0_f32 } else { 180.0_f32 };
    let wrapped_next_lon = if dlon > 180.0 {
        v_next[0] - 360.0
    } else {
        v_next[0] + 360.0
    };
    let denom = wrapped_next_lon - v_prev[0];
    let t = if denom.abs() > 1e-6 {
        ((edge_lon - v_prev[0]) / denom).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let cross_lat = v_prev[1] + (v_next[1] - v_prev[1]) * t;
    let cross_q = v_prev[2] + (v_next[2] - v_prev[2]) * t;

    current_seg.push([edge_lon, cross_lat, cross_q]);
    let finished = std::mem::replace(current_seg, vec![[-edge_lon, cross_lat, cross_q], v_next]);
    push_smoothed_polyline(polylines, finished);
}

/// Applies one light 3-point smoothing pass to interior vertices (anchoring endpoints) to reduce
/// D8 grid stair-stepping before pushing a valid polyline.
fn push_smoothed_polyline(out: &mut Vec<RiverPolyline>, mut vertices: Vec<[f32; 3]>) {
    if vertices.len() < 2 {
        return;
    }
    if vertices.len() >= 3 {
        let mut smoothed = vertices.clone();
        for i in 1..vertices.len() - 1 {
            smoothed[i][0] =
                0.25 * vertices[i - 1][0] + 0.5 * vertices[i][0] + 0.25 * vertices[i + 1][0];
            smoothed[i][1] =
                0.25 * vertices[i - 1][1] + 0.5 * vertices[i][1] + 0.25 * vertices[i + 1][1];
        }
        vertices = smoothed;
    }
    out.push(RiverPolyline { vertices });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_river_threshold_scales_with_cell_size() {
        let q_1k = world_river_min_discharge_m3ps(1024);
        let q_2k = world_river_min_discharge_m3ps(2048);
        let q_4k = world_river_min_discharge_m3ps(4096);
        assert!(q_1k > q_2k && q_2k > q_4k && q_4k > 0.0);
        // Doubling resolution halves cell_m, reducing threshold by 2^1.5 ≈ 2.83×.
        let ratio = f64::from(q_1k / q_2k);
        assert!((ratio - 2.0_f64.powf(FAINTEST_RIVER_POWER)).abs() < 1e-3);
        // Matches regional's faintest_river_m3ps at the same equatorial cell width.
        let expected = to_f32(faintest_river_m3ps(equatorial_cell_m(2048)));
        assert!((q_2k - expected).abs() < 1e-3);
    }
}
