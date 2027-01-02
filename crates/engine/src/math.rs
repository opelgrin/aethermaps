//! Shared numerical smoothers and compact index primitives.

/// Fewest cells worth splitting a simple per-cell pass across worker threads.
pub(crate) const PAR_MIN_CELLS: usize = 16_384;

/// `C¹` Hermite smoothstep transitioning from `0.0` at `edge0` to `1.0` at `edge1`.
#[inline]
#[must_use]
pub(crate) fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `C∞` sigmoid transitioning smoothly from `0.0` below `center` to `1.0` above `center`.
#[inline]
#[must_use]
pub(crate) fn sigmoid_tanh(x: f64, center: f64, width: f64) -> f64 {
    f64::midpoint(1.0, ((x - center) / width).tanh())
}

/// Smooth positive part `0.5 * (sqrt(x² + eps²) + x)` eliminating `C⁰` kinks across `x = 0`.
#[inline]
#[must_use]
pub(crate) fn softplus_pos(x: f64, eps: f64) -> f64 {
    f64::midpoint(x.hypot(eps), x)
}

/// Narrows a grid cell index (`usize`) to compact `u32` storage (valid up to `4.29e9` cells).
#[inline]
#[must_use]
pub(crate) const fn cell_u32(idx: usize) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "grid cell indices fit in u32"
    )]
    let v = idx as u32;
    v
}
