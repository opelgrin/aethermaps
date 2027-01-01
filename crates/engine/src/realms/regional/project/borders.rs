//! World province borders on a regional map.

use std::collections::HashMap;

use rayon::prelude::*;

use crate::grid::{EARTH_RADIUS_M, to_f32};
use crate::realms::Border;
use crate::realms::grid::{mix, unit_at};
use crate::realms::regional::ProjectedBorder;
use crate::realms::regional::clip::{PointM, clip_runs};
use crate::realms::regional::fine::{cell_clamped, half_m};
use crate::realms::regional::planar::{bin_key, bin_reach};
use crate::regional::{Cover, Region, RiverLine};

/// Maximum segment length (`m`) before subdividing a world border prior to bending.
const BORDER_SUBDIV_M: f64 = 12_000.0;
/// Maximum distance (`m`) from a warped border vertex to a regional main river for river-snapping.
const BORDER_RIVER_SNAP_FRACTION: f64 = 0.35;
/// Minimum regional river discharge (`m³/s`) eligible to carry a snapped regional border.
const BORDER_RIVER_MIN_M3PS: f32 = 200.0;
/// Width (`m`) of the buckets that find river vertices near a border.
const RIVER_BIN_M: f64 = 5_000.0;
/// Distance (`m`) between the ends of a border below which it is a closed loop.
const LOOP_GAP_M: f64 = 10.0;

/// Projects world border polylines through `Bends::bent` and snaps river-following segments to
/// detailed regional rivers without moving shared junctions.
pub(super) fn project_borders(region: &Region, borders: &[Border]) -> Vec<ProjectedBorder> {
    let rivers = BorderRivers::build(&region.rivers);
    let half = half_m(region);
    borders
        .par_iter()
        .filter_map(|border| {
            let mut line = bent_border(region, border)?;
            snap_to_rivers(region, &rivers, &mut line);
            // Keep only land-touching runs on the map (dropping offshore ocean borders).
            let on_map: Vec<ProjectedBorder> = clip_runs(&line, half)
                .iter()
                .flat_map(|run| land_runs(region, run))
                .map(|line_m| ProjectedBorder {
                    provinces: border.provinces,
                    line_m,
                })
                .collect();
            Some(on_map)
        })
        .flatten()
        .collect()
}

/// Map position (`m`) of a finely divided border, or `None` if it stays away from the map.
fn bent_border(region: &Region, border: &Border) -> Option<Vec<PointM>> {
    let projection = region.projection();
    let margin = 2.0 * region.world_cell_m();
    let reach_e = 0.5 * region.frame.width_km * 1.0e3 + margin;
    let reach_n = 0.5 * region.frame.height_km * 1.0e3 + margin;
    let mut bent: Vec<PointM> = Vec::new();
    let mut any_near = false;
    for pair in border.line.windows(2) {
        let a = unit_at((f64::from(pair[0][0]), f64::from(pair[0][1])));
        let b = unit_at((f64::from(pair[1][0]), f64::from(pair[1][1])));
        let chord_m = (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2]) * EARTH_RADIUS_M;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped positive subdivision count in 1..=64"
        )]
        let steps = ((chord_m / BORDER_SUBDIV_M).ceil().clamp(1.0, 64.0)) as usize;
        for s in usize::from(!bent.is_empty())..=steps {
            let p = mix(a, b, s as f64 / steps as f64);
            let (e, n) = projection.to_map(region.bent_unit(p));
            any_near |= e.abs() <= reach_e && n.abs() <= reach_n;
            bent.push((e, n));
        }
    }
    any_near.then_some(bent)
}

/// Pulls interior vertices toward major regional rivers nearby, while the ends stay in place.
fn snap_to_rivers(region: &Region, rivers: &BorderRivers, line: &mut [PointM]) {
    let [first, inner @ .., last] = line else {
        return;
    };
    if inner.is_empty() || rivers.0.is_empty() {
        return;
    }
    let snap_m = BORDER_RIVER_SNAP_FRACTION * region.world_cell_m();
    for pt in inner {
        if let Some(((rx, ry), dist)) = rivers.nearest(*pt, snap_m) {
            let weight = (1.0 - dist / snap_m).clamp(0.0, 1.0);
            pt.0 += (rx - pt.0) * weight;
            pt.1 += (ry - pt.1) * weight;
        }
    }
    if (first.0 - last.0).hypot(first.1 - last.1) < LOOP_GAP_M {
        *last = *first;
    }
}

/// Splits a border on the map into runs that touch land or freshwater lakes, omitting offshore
/// sea-only segments.
fn land_runs(region: &Region, pts: &[PointM]) -> Vec<Vec<[f32; 2]>> {
    let on_land: Vec<bool> = pts
        .iter()
        .map(|&(e, n)| {
            let (x, y) = cell_clamped(region, e, n);
            region.cover_at(x, y) != Cover::Sea
        })
        .collect();
    let mut runs = Vec::new();
    let mut current: Vec<[f32; 2]> = Vec::new();
    for i in 0..pts.len() {
        let keep = on_land[i] || (i > 0 && on_land[i - 1]) || (i + 1 < pts.len() && on_land[i + 1]);
        if keep {
            current.push([to_f32(pts[i].0), to_f32(pts[i].1)]);
        } else if current.len() >= 2 {
            runs.push(std::mem::take(&mut current));
        } else {
            current.clear();
        }
    }
    if current.len() >= 2 {
        runs.push(current);
    }
    runs
}

/// Vertices of regional rivers that are large enough to carry a border, by place.
struct BorderRivers(HashMap<(i32, i32), Vec<PointM>>);

impl BorderRivers {
    fn build(rivers: &[RiverLine]) -> Self {
        let mut bins: HashMap<(i32, i32), Vec<PointM>> = HashMap::new();
        for &[x, y, q] in rivers.iter().flat_map(|r| &r.points) {
            if q >= BORDER_RIVER_MIN_M3PS {
                let p = (f64::from(x), f64::from(y));
                bins.entry(bin_key(p, RIVER_BIN_M)).or_default().push(p);
            }
        }
        Self(bins)
    }

    /// Nearest river vertex within `max_m`, and how far away it is (`m`).
    fn nearest(&self, at: PointM, max_m: f64) -> Option<(PointM, f64)> {
        let reach = bin_reach(max_m, RIVER_BIN_M, (0.0, 64.0));
        let (kx, ky) = bin_key(at, RIVER_BIN_M);
        let mut best: Option<(PointM, f64)> = None;
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                for &p in self.0.get(&(kx + dx, ky + dy)).into_iter().flatten() {
                    let d = (p.0 - at.0).hypot(p.1 - at.1);
                    if d <= max_m && best.is_none_or(|(_, bd)| d < bd) {
                        best = Some((p, d));
                    }
                }
            }
        }
        best
    }
}
