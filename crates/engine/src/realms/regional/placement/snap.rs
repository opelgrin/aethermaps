//! Moves settlements from the centre of their travel cell to a good spot on the fine terrain.

use crate::realms::SiteKind;
use crate::realms::regional::banks::WettedChannelMask;
use crate::realms::regional::fine::{FineGrid, center_m, province_at};
use crate::realms::regional::surface::{CLIFF_SLOPE, RegionalSurface};
use crate::realms::{ProvinceFinder, settlements::Site};
use crate::regional::{Cover, Region};

use super::features::STREAM_M3PS;

/// Refines an auto-placed regional settlement from its coarse travel-cell center onto the best
/// dry, gentle fine-grid cell in its local block matching its `SiteKind` and province. Returns its
/// latitude and longitude (`deg`).
pub(super) fn snap_regional_settlement(
    region: &Region,
    surface: &RegionalSurface,
    site: &Site,
    province: Option<u32>,
    finder: &ProvinceFinder,
) -> (f64, f64) {
    let grid = &surface.ground.grid;
    let tw = grid.geom.w;
    let (cx, cy) = (site.cell % tw, site.cell / tw);
    let fine = FineGrid::new(region);
    let (fw, fh) = (fine.width, fine.height);
    let stride = surface.stride.max(1);
    let center_fx = (cx * stride + stride / 2).min(fw - 1);
    let center_fy = (cy * stride + stride / 2).min(fh - 1);

    let mut best: Option<(f64, usize, usize)> = None;
    let mut best_any: Option<(f64, usize, usize)> = None;
    let mut eval_cell = |fx: usize, fy: usize, dist_norm: f64| -> bool {
        if fine.cover(fx, fy) != Cover::Land || surface.banks.is_wetted(fx, fy) {
            return false;
        }
        let slope = fine.slope(fx, fy);
        if slope >= CLIFF_SLOPE {
            return false;
        }
        let score =
            fine_site_score(&fine, &surface.banks, site.kind, (fx, fy), slope) - 0.08 * dist_norm;
        if best_any.is_none_or(|(b, _, _)| score > b) {
            best_any = Some((score, fx, fy));
        }
        if best.is_none_or(|(b, _, _)| score > b)
            && (province.is_none()
                || province_at(region, finder, center_m(region, fx, fy)) == province)
        {
            best = Some((score, fx, fy));
        }
        true
    };

    // First search strictly inside the settlement's own coarse travel cell so saved positions
    // round-trip back to the exact same coarse cell during recompute / Update.
    let mut found_in_block = false;
    for fy in cy * stride..(cy * stride + stride).min(fh) {
        for fx in cx * stride..(cx * stride + stride).min(fw) {
            let d =
                (fx as f64 - center_fx as f64).hypot(fy as f64 - center_fy as f64) / stride as f64;
            found_in_block |= eval_cell(fx, fy, d);
        }
    }
    if !found_in_block {
        let radius = stride.clamp(1, 8).cast_signed();
        let clamped = |from: usize, by: isize, count: usize| {
            (from.cast_signed() + by)
                .clamp(0, count.cast_signed() - 1)
                .cast_unsigned()
        };
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let (fx, fy) = (clamped(center_fx, dx, fw), clamped(center_fy, dy, fh));
                eval_cell(fx, fy, (dx as f64).hypot(dy as f64) / radius as f64);
            }
        }
    }

    best.or(best_any).map_or_else(
        || grid.lat_lon_deg(site.cell),
        |(_, fx, fy)| {
            let (e, n) = center_m(region, fx, fy);
            region.projection().map_to_lat_lon(e, n)
        },
    )
}

fn fine_site_score(
    fine: &FineGrid<'_>,
    banks: &WettedChannelMask,
    site: SiteKind,
    (fx, fy): (usize, usize),
    slope: f32,
) -> f64 {
    let q = fine
        .discharge_m3ps(fx, fy)
        .max(banks.adjacent_river_q(fx, fy));
    let mut touches_sea = false;
    let mut touches_lake = false;
    let mut touches_marsh = false;
    let mut touches_river = q >= STREAM_M3PS || banks.borders_wetted(fx, fy);
    for (nx, ny) in fine.neighbors8(fx, fy) {
        match fine.cover(nx, ny) {
            Cover::Sea => touches_sea = true,
            Cover::Lake | Cover::ClosedLake => touches_lake = true,
            Cover::Marsh => touches_marsh = true,
            Cover::Land => touches_river |= fine.discharge_m3ps(nx, ny) >= STREAM_M3PS,
            Cover::Pan => {}
        }
    }
    let bonus_if = |holds: bool, bonus: f64| if holds { bonus } else { 0.0 };
    let feature = match site {
        SiteKind::River
        | SiteKind::Confluence
        | SiteKind::HeadOfNavigation
        | SiteKind::RiverCrossing
        | SiteKind::BorderCrossing => {
            bonus_if(touches_river, 1.5) + f64::from(q).max(0.0).sqrt() * 0.015
        }
        SiteKind::RiverMouth => {
            bonus_if(touches_sea || touches_lake, 1.0) + bonus_if(touches_river, 1.0)
        }
        SiteKind::Coast | SiteKind::ShelteredCoast | SiteKind::FishingCove => {
            bonus_if(touches_sea, 1.5)
        }
        SiteKind::LakeShore | SiteKind::LakeOutlet => bonus_if(touches_lake, 1.5),
        SiteKind::MarshEdge => bonus_if(touches_marsh, 1.2),
        _ => bonus_if(touches_river, 0.2),
    };
    feature - f64::from(slope) * 4.0
}
