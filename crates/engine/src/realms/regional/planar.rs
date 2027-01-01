//! Points of map polylines, and the buckets that find them by place.

use super::clip::PointM;

/// Appends a point unless it repeats the last one exactly.
pub(super) fn push_unique(out: &mut Vec<(PointM, bool)>, p: PointM, water: bool) {
    let same = out.last().is_some_and(|&(last, _)| {
        last.0.to_bits() == p.0.to_bits() && last.1.to_bits() == p.1.to_bits()
    });
    if !same {
        out.push((p, water));
    }
}

/// Column and row of the `bin_m` wide bucket that holds a point.
pub(super) fn bin_key((east_m, north_m): PointM, bin_m: f64) -> (i32, i32) {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "regional coordinates divided by bin size fit comfortably in i32"
    )]
    let key = (
        (east_m / bin_m).floor() as i32,
        (north_m / bin_m).floor() as i32,
    );
    key
}

/// Buckets to search on each side to cover `reach_m`, within `limits`.
pub(super) fn bin_reach(reach_m: f64, bin_m: f64, limits: (f64, f64)) -> i32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "clamped to a small search radius"
    )]
    let reach = (reach_m / bin_m).ceil().clamp(limits.0, limits.1) as i32;
    reach
}
