//! Fine-grid wide-river wetted channel masks (`8 √Q m`) and single-bank road helpers.

use std::collections::HashMap;

use crate::regional::{Cover, Region, river_half_width_m};

/// Minimum drawn half-width (`m`) for a river to carve a wetted channel mask (`≥ 100 m` wide).
pub(super) const MIN_WETTED_HALF_WIDTH_M: f32 = 50.0;
/// Minimum bank clearance (`m`) kept between a riverside road and a river's `4 √Q m` water edge.
const MIN_BANK_CLEARANCE_M: f64 = 25.0;
/// Maximum bank clearance (`m`) added beyond `4 √Q m` for riverside roads.
const MAX_BANK_CLEARANCE_M: f64 = 120.0;
/// Discharge (`m³/s`) threshold for coarse bank cells to receive the river-valley foot bonus.
const BANK_VALLEY_MIN_M3PS: f32 = 50.0;

/// Fine-grid mask of river channels whose drawn half-width (`4 √Q m`) is wide enough to separate
/// water from dry buildable riverbanks.
pub(super) struct WettedChannelMask {
    fw: usize,
    fh: usize,
    /// Fine cell center lies inside `4 √Q m` of a river with half-width `≥ 50 m`.
    wetted: Vec<bool>,
    /// Fine cell center lies inside `4 √Q m` of a navigable river (`q ≥ navigable_m3ps`).
    wetted_nav: Vec<bool>,
    /// Max discharge (`m³/s`) of the river covering a wetted fine cell (`0.0` outside).
    river_q: Vec<f32>,
}

impl WettedChannelMask {
    /// Builds the fine-grid wetted channel mask from `region.rivers` (and `region.discharge_m3ps`
    /// for synthetic grids whose wide rivers have no polyline geometry).
    pub(super) fn build(region: &Region, navigable_m3ps: f32) -> Self {
        let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
        let cell_m = region.cell_m;
        let west_m = -0.5 * fw as f64 * cell_m;
        let north_m = 0.5 * fh as f64 * cell_m;
        let n = fw * fh;
        let mut wetted = vec![false; n];
        let mut wetted_nav = vec![false; n];
        let mut river_q = vec![0.0_f32; n];

        let mut stamp_segment = |a: (f64, f64), b: (f64, f64), q: f32| {
            let half_w = river_half_width_m(q);
            if half_w < MIN_WETTED_HALF_WIDTH_M {
                return;
            }
            let r = f64::from(half_w);
            let r_sq = r * r;
            let (min_e, max_e) = (a.0.min(b.0) - r, a.0.max(b.0) + r);
            let (min_n, max_n) = (a.1.min(b.1) - r, a.1.max(b.1) + r);
            let x0 = map_to_col(min_e, west_m, cell_m, fw);
            let x1 = map_to_col(max_e, west_m, cell_m, fw);
            let y0 = map_to_row(max_n, north_m, cell_m, fh);
            let y1 = map_to_row(min_n, north_m, cell_m, fh);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len_sq = dx * dx + dy * dy;
            let nav = q >= navigable_m3ps;
            for fy in y0..=y1 {
                let pn = north_m - (fy as f64 + 0.5) * cell_m;
                let row = fy * fw;
                for fx in x0..=x1 {
                    let pe = west_m + (fx as f64 + 0.5) * cell_m;
                    let t = if len_sq > f64::MIN_POSITIVE {
                        (((pe - a.0) * dx + (pn - a.1) * dy) / len_sq).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let d_sq = (pe - a.0 - t * dx).powi(2) + (pn - a.1 - t * dy).powi(2);
                    if d_sq <= r_sq {
                        let idx = row + fx;
                        wetted[idx] = true;
                        if nav {
                            wetted_nav[idx] = true;
                        }
                        if q > river_q[idx] {
                            river_q[idx] = q;
                        }
                    }
                }
            }
        };

        for river in &region.rivers {
            for pair in river.points.windows(2) {
                let a = (f64::from(pair[0][0]), f64::from(pair[0][1]));
                let b = (f64::from(pair[1][0]), f64::from(pair[1][1]));
                let q = pair[0][2].max(pair[1][2]);
                stamp_segment(a, b, q);
            }
        }

        // Also cover synthetic rasters that set wide-river discharge directly without `RiverLine`.
        if region.rivers.is_empty() {
            let discharge = region.discharge_m3ps.as_slice();
            let cover = region.cover.as_slice();
            for fy in 0..fh {
                let row = fy * fw;
                let pn = north_m - (fy as f64 + 0.5) * cell_m;
                for fx in 0..fw {
                    let idx = row + fx;
                    let q = discharge[idx];
                    if Cover::from_id(cover[idx]).unwrap_or(Cover::Land) == Cover::Land
                        && river_half_width_m(q) >= MIN_WETTED_HALF_WIDTH_M
                    {
                        let pe = west_m + (fx as f64 + 0.5) * cell_m;
                        stamp_segment((pe, pn), (pe, pn), q);
                    }
                }
            }
        }

        Self {
            fw,
            fh,
            wetted,
            wetted_nav,
            river_q,
        }
    }

    #[inline]
    pub(super) fn is_wetted(&self, fx: usize, fy: usize) -> bool {
        self.wetted[fy * self.fw + fx]
    }

    #[inline]
    pub(super) fn is_wetted_idx(&self, idx: usize) -> bool {
        self.wetted[idx]
    }

    /// True if dry fine cell `(fx, fy)` directly borders (4-way cardinal) a wetted navigable river.
    pub(super) fn borders_navigable(&self, fx: usize, fy: usize) -> bool {
        if self.wetted[fy * self.fw + fx] {
            return false;
        }
        self.any_cardinal(fx, fy, |idx| self.wetted_nav[idx])
    }

    /// True if dry fine cell `(fx, fy)` directly borders (4-way cardinal) any wetted river channel.
    pub(super) fn borders_wetted(&self, fx: usize, fy: usize) -> bool {
        if self.wetted[fy * self.fw + fx] {
            return false;
        }
        self.any_cardinal(fx, fy, |idx| self.wetted[idx])
    }

    /// Highest river discharge (`m³/s`) covering a 4-way cardinal neighbour of `(fx, fy)`.
    pub(super) fn adjacent_river_q(&self, fx: usize, fy: usize) -> f32 {
        let mut best = self.river_q[fy * self.fw + fx];
        for (dx, dy) in [(1_isize, 0_isize), (-1, 0), (0, 1), (0, -1)] {
            let (nx, ny) = (fx.cast_signed() + dx, fy.cast_signed() + dy);
            if nx < 0 || ny < 0 || nx >= self.fw.cast_signed() || ny >= self.fh.cast_signed() {
                continue;
            }
            let idx = ny.cast_unsigned() * self.fw + nx.cast_unsigned();
            best = best.max(self.river_q[idx]);
        }
        best
    }

    /// Coarse-grid flags for bank-aware river ports (dry coarse cell contains or borders a wetted
    /// navigable river channel).
    pub(super) fn coarse_borders_navigable(
        &self,
        tw: usize,
        th: usize,
        stride: usize,
    ) -> Vec<bool> {
        let mut out = vec![false; tw * th];
        for cy in 0..th {
            let y0 = cy * stride;
            let y1 = (y0 + stride).min(self.fh);
            for cx in 0..tw {
                let x0 = cx * stride;
                let x1 = (x0 + stride).min(self.fw);
                let mut touches = false;
                'block: for fy in y0..y1 {
                    for fx in x0..x1 {
                        let idx = fy * self.fw + fx;
                        if self.wetted_nav[idx] || self.borders_navigable(fx, fy) {
                            touches = true;
                            break 'block;
                        }
                    }
                }
                out[cy * tw + cx] = touches;
            }
        }
        out
    }

    /// Per-coarse-cell river discharge (`m³/s`) on **dry bank** cells bordering a river channel,
    /// leaving river-channel cells themselves at `0.0` so `Travel` moves the valley bonus onto banks.
    pub(super) fn coarse_bank_discharge(
        coarse_discharge: &[f32],
        coarse_water: &[bool],
        tw: usize,
        th: usize,
    ) -> Vec<f32> {
        let mut bank_q = vec![0.0_f32; tw * th];
        for cy in 0..th {
            for cx in 0..tw {
                let c = cy * tw + cx;
                if coarse_water[c] || coarse_discharge[c] >= BANK_VALLEY_MIN_M3PS {
                    continue;
                }
                let mut best = 0.0_f32;
                for (dx, dy) in [(1_isize, 0_isize), (-1, 0), (0, 1), (0, -1)] {
                    let (nx, ny) = (cx.cast_signed() + dx, cy.cast_signed() + dy);
                    if nx < 0 || ny < 0 || nx >= tw.cast_signed() || ny >= th.cast_signed() {
                        continue;
                    }
                    let nc = ny.cast_unsigned() * tw + nx.cast_unsigned();
                    if !coarse_water[nc] && coarse_discharge[nc] >= BANK_VALLEY_MIN_M3PS {
                        best = best.max(coarse_discharge[nc]);
                    }
                }
                bank_q[c] = best;
            }
        }
        bank_q
    }

    fn any_cardinal(&self, fx: usize, fy: usize, pred: impl Fn(usize) -> bool) -> bool {
        for (dx, dy) in [(1_isize, 0_isize), (-1, 0), (0, 1), (0, -1)] {
            let (nx, ny) = (fx.cast_signed() + dx, fy.cast_signed() + dy);
            if nx < 0 || ny < 0 || nx >= self.fw.cast_signed() || ny >= self.fh.cast_signed() {
                continue;
            }
            if pred(ny.cast_unsigned() * self.fw + nx.cast_unsigned()) {
                return true;
            }
        }
        false
    }
}

#[derive(Clone, Copy)]
struct BankSegment {
    a: (f64, f64),
    b: (f64, f64),
    normal: (f64, f64),
    half_width_m: f64,
}

#[derive(Clone, Copy)]
struct BankHit {
    proj: (f64, f64),
    normal: (f64, f64),
    signed_dist: f64,
    half_width_m: f64,
}

/// Spatial index of wide-river segments (`half_width_m ≥ 50 m`) for keeping riverside roads
/// cleanly outside `4 √Q m` on one consistent bank and crossing straight once at bridges.
pub(super) struct RiverBankIndex {
    bin_m: f64,
    clearance_m: f64,
    segments: Vec<BankSegment>,
    bins: HashMap<(i32, i32), Vec<usize>>,
}

impl RiverBankIndex {
    /// Builds a spatial index of wide-river segments from `region.rivers` (or falls back cleanly
    /// to empty when no river reaches `MIN_WETTED_HALF_WIDTH_M`).
    pub(super) fn build(region: &Region) -> Self {
        let bin_m = (region.cell_m * 6.0).max(1_500.0);
        let clearance_m = (0.35 * region.cell_m).clamp(MIN_BANK_CLEARANCE_M, MAX_BANK_CLEARANCE_M);
        let mut segments = Vec::new();
        let mut bins: HashMap<(i32, i32), Vec<usize>> = HashMap::new();

        for river in &region.rivers {
            for pair in river.points.windows(2) {
                let q = pair[0][2].max(pair[1][2]);
                let half_w = river_half_width_m(q);
                if half_w < MIN_WETTED_HALF_WIDTH_M {
                    continue;
                }
                let a = (f64::from(pair[0][0]), f64::from(pair[0][1]));
                let b = (f64::from(pair[1][0]), f64::from(pair[1][1]));
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let len = dx.hypot(dy);
                if len < 1.0 {
                    continue;
                }
                let normal = (-dy / len, dx / len);
                let seg_idx = segments.len();
                let half_width_m = f64::from(half_w);
                segments.push(BankSegment {
                    a,
                    b,
                    normal,
                    half_width_m,
                });
                let pad = half_width_m + clearance_m;
                let (bx0, by0) = bin_key(a.0.min(b.0) - pad, a.1.min(b.1) - pad, bin_m);
                let (bx1, by1) = bin_key(a.0.max(b.0) + pad, a.1.max(b.1) + pad, bin_m);
                for by in by0..=by1 {
                    for bx in bx0..=bx1 {
                        bins.entry((bx, by)).or_default().push(seg_idx);
                    }
                }
            }
        }

        Self {
            bin_m,
            clearance_m,
            segments,
            bins,
        }
    }

    /// True if `p` falls inside the wetted channel (`4 √Q m`) of any wide river.
    pub(super) fn inside_channel(&self, east_m: f64, north_m: f64) -> bool {
        self.nearest(east_m, north_m, 0.0)
            .is_some_and(|hit| hit.signed_dist.abs() < hit.half_width_m)
    }

    fn nearest(&self, east_m: f64, north_m: f64, extra_reach_m: f64) -> Option<BankHit> {
        if self.bins.is_empty() {
            return None;
        }
        let (bx, by) = bin_key(east_m, north_m, self.bin_m);
        let reach = bin_reach(extra_reach_m + self.clearance_m + 2_000.0, self.bin_m).min(3);
        let mut best: Option<(f64, BankHit)> = None;
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let Some(ids) = self.bins.get(&(bx + dx, by + dy)) else {
                    continue;
                };
                for &id in ids {
                    let seg = self.segments[id];
                    let (sdx, sdy) = (seg.b.0 - seg.a.0, seg.b.1 - seg.a.1);
                    let len_sq = (sdx * sdx + sdy * sdy).max(1.0);
                    let t = (((east_m - seg.a.0) * sdx + (north_m - seg.a.1) * sdy) / len_sq)
                        .clamp(0.0, 1.0);
                    let proj = (seg.a.0 + t * sdx, seg.a.1 + t * sdy);
                    let (vx, vy) = (east_m - proj.0, north_m - proj.1);
                    let dist = vx.hypot(vy);
                    let limit = seg.half_width_m + self.clearance_m + extra_reach_m;
                    if dist <= limit && best.is_none_or(|(bd, _)| dist < bd) {
                        let signed_dist = vx * seg.normal.0 + vy * seg.normal.1;
                        best = Some((
                            dist,
                            BankHit {
                                proj,
                                normal: seg.normal,
                                signed_dist,
                                half_width_m: seg.half_width_m,
                            },
                        ));
                    }
                }
            }
        }
        best.map(|(_, h)| h)
    }

    /// Resolves a road polyline around wide rivers so it stays outside `4 √Q m` on one consistent
    /// bank and crosses straight perpendicular to the river centerline only once when start and
    /// end lie on opposite banks.
    pub(super) fn keep_road_on_banks(
        &self,
        points: &[((f64, f64), bool)],
    ) -> Vec<((f64, f64), bool)> {
        if self.bins.is_empty() || points.len() < 3 {
            return points.to_vec();
        }
        let reach = self.bin_m;
        let start_hit = self.nearest(points[0].0.0, points[0].0.1, reach);
        let end_hit = self.nearest(
            points[points.len() - 1].0.0,
            points[points.len() - 1].0.1,
            reach,
        );
        let mut active_side: Option<f64> = start_hit.map(|h| sign_nonzero(h.signed_dist));
        let mut prev_normal: Option<(f64, f64)> = start_hit.map(|h| h.normal);
        let target_side: Option<f64> = start_hit.zip(end_hit).map(|(sh, eh)| {
            let align = if sh.normal.0 * eh.normal.0 + sh.normal.1 * eh.normal.1 >= 0.0 {
                1.0
            } else {
                -1.0
            };
            sign_nonzero(eh.signed_dist * align)
        });
        let must_cross = active_side
            .zip(target_side)
            .is_some_and(|(s, e)| (s - e).abs() > 0.5);
        let mut crossed = false;
        let cross_at = points.len() / 2;

        let mut out: Vec<((f64, f64), bool)> = Vec::with_capacity(points.len() + 2);
        out.push(points[0]);

        for (i, &(p, water)) in points.iter().enumerate().skip(1).take(points.len() - 2) {
            if water {
                out.push((p, true));
                continue;
            }
            let Some(mut hit) = self.nearest(p.0, p.1, 0.0) else {
                out.push((p, false));
                continue;
            };
            if let Some(pn) = prev_normal
                && hit.normal.0 * pn.0 + hit.normal.1 * pn.1 < 0.0
            {
                hit.normal = (-hit.normal.0, -hit.normal.1);
                hit.signed_dist = -hit.signed_dist;
            }
            prev_normal = Some(hit.normal);
            let side = *active_side.get_or_insert_with(|| sign_nonzero(hit.signed_dist));
            let offset = hit.half_width_m + self.clearance_m;

            if must_cross && !crossed && i >= cross_at {
                // Single perpendicular bridge crossing straight from current bank to opposite bank.
                let from_bank = (
                    hit.proj.0 + side * hit.normal.0 * offset,
                    hit.proj.1 + side * hit.normal.1 * offset,
                );
                let to_bank = (
                    hit.proj.0 - side * hit.normal.0 * offset,
                    hit.proj.1 - side * hit.normal.1 * offset,
                );
                push_unique(&mut out, from_bank, false);
                push_unique(&mut out, to_bank, false);
                active_side = Some(-side);
                crossed = true;
                continue;
            }

            let bank_pt = (
                hit.proj.0 + side * hit.normal.0 * offset,
                hit.proj.1 + side * hit.normal.1 * offset,
            );
            push_unique(&mut out, bank_pt, false);
        }

        if let Some(&last) = points.last() {
            push_unique(&mut out, last.0, last.1);
        }
        out
    }
}

const fn sign_nonzero(v: f64) -> f64 {
    if v >= 0.0 { 1.0 } else { -1.0 }
}

fn push_unique(out: &mut Vec<((f64, f64), bool)>, p: (f64, f64), water: bool) {
    let same = out.last().is_some_and(|&(last, _)| {
        last.0.to_bits() == p.0.to_bits() && last.1.to_bits() == p.1.to_bits()
    });
    if !same {
        out.push((p, water));
    }
}

fn map_to_col(east_m: f64, west_m: f64, cell_m: f64, width: usize) -> usize {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive coordinate fits in usize"
    )]
    (((east_m - west_m) / cell_m)
        .floor()
        .clamp(0.0, width.saturating_sub(1) as f64) as usize)
}

fn map_to_row(north_m: f64, north_top_m: f64, cell_m: f64, height: usize) -> usize {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive coordinate fits in usize"
    )]
    (((north_top_m - north_m) / cell_m)
        .floor()
        .clamp(0.0, height.saturating_sub(1) as f64) as usize)
}

fn bin_key(e: f64, n: f64, bin_m: f64) -> (i32, i32) {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "regional coordinates divided by bin size fit comfortably in i32"
    )]
    ((e / bin_m).floor() as i32, (n / bin_m).floor() as i32)
}

fn bin_reach(max_m: f64, bin_m: f64) -> i32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "bounded positive search radius fits in i32"
    )]
    ((max_m / bin_m).ceil().clamp(0.0, 64.0) as i32)
}
