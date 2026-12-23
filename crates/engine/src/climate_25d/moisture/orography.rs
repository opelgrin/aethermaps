//! Edit-grid Smith & Barstad (2004) linear orographic precipitation downscaling and shared
//! resolution-independent terrain gradient sampling.

use crate::climate::OrographicDownscaleParams;
use crate::error::EngineError;
use crate::grid::{BilinearStencil, Grid, to_f32};
use crate::math::smoothstep;

use super::config::{
    DEG_LAT_PER_M, EDIT_OROG_SLOPE_DEADZONE_MPS, OROG_FULL_WIND_MPS, OROG_MIN_WIND_MPS,
    OROG_SHADOW_TAPER_END_M, OROG_SHADOW_TAPER_START_M,
};

const OROG_CONV_FRACS: [f64; 5] = [0.0, 0.25, 0.55, 0.90, 1.35];
/// Dense upwind barrier march (~30–40 km spacing) avoiding discrete-ray aliasing behind narrow
/// sculpted mountain chains, tapered smoothly over `140–310 km` for organic downwind recovery.
const OROG_SHADOW_DISTS_M: [f64; 8] = [
    30_000.0, 60_000.0, 95_000.0, 130_000.0, 170_000.0, 210_000.0, 250_000.0, 290_000.0,
];

/// Borrowed monthly synoptic and edit-grid elevation fields for Smith–Barstad downscaling.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OrographicFields<'a> {
    pub(crate) precip_synoptic_mm: &'a Grid<f32>,
    pub(crate) wind_u_mps: &'a Grid<f32>,
    pub(crate) wind_v_mps: &'a Grid<f32>,
    pub(crate) edit_effective_elev_m: &'a Grid<f32>,
}

/// Precomputed edit-grid cell coordinates and sim-grid stencil for hot-loop orographic sampling.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OrographicCellGeo {
    pub(crate) sim_stencil: BilinearStencil,
    pub(crate) lat_deg: f64,
    pub(crate) lon_deg: f64,
    pub(crate) cos_lat: f64,
    pub(crate) dlon_per_m: f64,
    pub(crate) elev_m: f64,
}

/// Precomputed constants shared across all cells of a Smith–Barstad orographic downscale pass.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OrographicContext {
    grad_dlat_deg: f64,
    inv_span_m: f64,
    conv_weights: [f64; 5],
    inv_wt_sum: f64,
    shadow_dist_weights: [f64; 8],
    params: OrographicDownscaleParams,
}

impl OrographicContext {
    /// Precomputes resolution-independent gradient steps, upwind convolution weights, and
    /// distance-tapered rain-shadow recovery weights once per pass.
    #[must_use]
    pub(crate) fn new(grad_step_m: f64, params: OrographicDownscaleParams) -> Self {
        let conv_weights = OROG_CONV_FRACS.map(|frac| (-frac).exp());
        let wt_sum: f64 = conv_weights.iter().sum();
        let shadow_dist_weights = OROG_SHADOW_DISTS_M.map(|dist_m| {
            1.0 - smoothstep(OROG_SHADOW_TAPER_START_M, OROG_SHADOW_TAPER_END_M, dist_m)
        });
        Self {
            grad_dlat_deg: grad_step_m * DEG_LAT_PER_M,
            inv_span_m: 1.0 / (2.0 * grad_step_m),
            conv_weights,
            inv_wt_sum: 1.0 / wt_sum,
            shadow_dist_weights,
            params,
        }
    }
}

/// Fast Smith–Barstad orographic precipitation evaluation (`mm/month`) for a single edit-grid
/// cell, reusing a precomputed sim-grid [`BilinearStencil`], row latitude geometry, and
/// [`OrographicContext`].
#[inline]
#[must_use]
pub(crate) fn sample_orographic_precip_stencil_mm(
    fields: &OrographicFields<'_>,
    cell: OrographicCellGeo,
    ctx: &OrographicContext,
) -> f32 {
    let p_syn = f64::from(fields.precip_synoptic_mm.sample_stencil(cell.sim_stencil)).max(0.0);

    // Ocean cells receive pure synoptic precipitation without terrain modulation.
    if cell.elev_m < 0.0 || p_syn <= 0.0 {
        return to_f32(p_syn);
    }

    let u = f64::from(fields.wind_u_mps.sample_stencil(cell.sim_stencil));
    let v = f64::from(fields.wind_v_mps.sample_stencil(cell.sim_stencil));
    let speed = u.hypot(v);
    // Smooth C¹ ramp vanishing identically at `OROG_MIN_WIND_MPS` so calm ITCZ troughs and wind
    // reversals never produce single-pixel step cliffs or 180° upwind-ray flips.
    if speed <= OROG_MIN_WIND_MPS {
        return to_f32(p_syn);
    }
    let wind_weight = smoothstep(OROG_MIN_WIND_MPS, OROG_FULL_WIND_MPS, speed);

    let inv_speed = 1.0 / speed;
    let upwind_step = (
        -(u * inv_speed) * cell.dlon_per_m,
        -(v * inv_speed) * DEG_LAT_PER_M,
    );
    let fallout_m = (speed * ctx.params.fallout_time_s).clamp(25_000.0, 110_000.0);

    let w_eff = sample_upwind_vertical_vel(
        fields.edit_effective_elev_m,
        cell,
        (u, v),
        upwind_step,
        fallout_m,
        ctx,
    );
    let max_upwind_excess_m = sample_upwind_barrier_excess_m(
        fields.edit_effective_elev_m,
        cell,
        upwind_step,
        &ctx.shadow_dist_weights,
    );

    // Symmetric gentle-plain deadzone (`EDIT_OROG_SLOPE_DEADZONE_MPS`) so rolling lowlands and
    // flat coastlines are neither artificially boosted nor rain-shadowed.
    let up_excess = (w_eff - EDIT_OROG_SLOPE_DEADZONE_MPS).max(0.0);
    let lift = if up_excess > 0.0 {
        1.0 + ctx.params.windward_boost_gain * (up_excess / ctx.params.upslope_scale_mps).tanh()
    } else {
        1.0
    };
    let lee_excess = (-w_eff - EDIT_OROG_SLOPE_DEADZONE_MPS).max(0.0);
    let lee =
        (-ctx.params.leeward_suppress_gain * (lee_excess / ctx.params.upslope_scale_mps)).exp();
    let shadow = (-ctx.params.shadow_suppress_gain
        * (max_upwind_excess_m / ctx.params.shadow_height_scale_m))
        .exp();

    let raw_factor = (lift * lee * shadow).clamp(ctx.params.min_factor, ctx.params.max_factor);
    let factor = 1.0 + wind_weight * (raw_factor - 1.0);
    to_f32((p_syn * factor).max(0.0))
}

/// Evaluates the exponentially weighted upwind convolution of `u · ∇h` modeling cloud formation
/// and advective fallout drift over length `fallout_m`.
#[inline]
fn sample_upwind_vertical_vel(
    elev: &Grid<f32>,
    cell: OrographicCellGeo,
    wind: (f64, f64),
    upwind_step: (f64, f64),
    fallout_m: f64,
    ctx: &OrographicContext,
) -> f64 {
    let grad = (ctx.grad_dlat_deg, ctx.inv_span_m);
    // Point 0 (`frac == 0.0`) reuses `(lat_deg, lon_deg, cos_lat)` directly without trig.
    let mut w_sum = ctx.conv_weights[0]
        * sample_orographic_vertical_vel_fast(
            elev,
            cell.lat_deg,
            cell.lon_deg,
            cell.cos_lat,
            wind,
            grad,
        );
    for i in 1..OROG_CONV_FRACS.len() {
        let s_m = OROG_CONV_FRACS[i] * fallout_m;
        let s_lat = (cell.lat_deg + upwind_step.1 * s_m).clamp(-89.5, 89.5);
        let s_lon = cell.lon_deg + upwind_step.0 * s_m;
        let s_cos = s_lat.to_radians().cos().max(0.08);
        let w_orog = sample_orographic_vertical_vel_fast(elev, s_lat, s_lon, s_cos, wind, grad);
        w_sum += ctx.conv_weights[i] * w_orog;
    }
    w_sum * ctx.inv_wt_sum
}

/// Evaluates the distance-tapered maximum upwind barrier height excess (`m`) for rain-shadow
/// moisture stripping (ignores gentle `< 300 m` plains).
#[inline]
fn sample_upwind_barrier_excess_m(
    elev: &Grid<f32>,
    cell: OrographicCellGeo,
    upwind_step: (f64, f64),
    shadow_dist_weights: &[f64; 8],
) -> f64 {
    let mut max_upwind_excess_m = 0.0_f64;
    for (&dist_m, &dist_wt) in OROG_SHADOW_DISTS_M.iter().zip(shadow_dist_weights) {
        let s_lat = (cell.lat_deg + upwind_step.1 * dist_m).clamp(-89.5, 89.5);
        let s_lon = cell.lon_deg + upwind_step.0 * dist_m;
        let h_up = f64::from(elev.sample_bilinear(s_lat, s_lon).max(0.0));
        let excess_m = (h_up - cell.elev_m - 300.0).max(0.0) * dist_wt;
        max_upwind_excess_m = max_upwind_excess_m.max(excess_m);
    }
    max_upwind_excess_m
}

/// Pointwise Smith & Barstad (2004) orographic precipitation downscaling (`mm/month`) at a single
/// edit-grid cell `(x, y)` in `O(1)` time with zero heap allocations.
#[must_use]
pub(crate) fn sample_orographic_precip_cell_mm(
    fields: &OrographicFields<'_>,
    x: usize,
    y: usize,
    grad_step_m: f64,
    params: &OrographicDownscaleParams,
) -> f32 {
    let elev = fields.edit_effective_elev_m;
    let lat_deg = elev.lat_deg(y);
    let lon_deg = elev.lon_deg(x);
    let cos_lat = lat_deg.to_radians().cos().max(0.08);
    let cell = OrographicCellGeo {
        sim_stencil: fields.precip_synoptic_mm.bilinear_stencil(lat_deg, lon_deg),
        lat_deg,
        lon_deg,
        cos_lat,
        dlon_per_m: DEG_LAT_PER_M / cos_lat,
        elev_m: f64::from(*elev.get(x, y)),
    };
    let ctx = OrographicContext::new(grad_step_m, *params);
    sample_orographic_precip_stencil_mm(fields, cell, &ctx)
}

/// Downscales one month of synoptic precipitation (`mm/month`) onto `edit_effective_elev_m`
/// using Smith & Barstad (2004) linear orographic uplift (`u · ∇h`) with advective cloud
/// conversion/fallout smoothing and upwind barrier rain-shadow stripping.
pub(crate) fn downscale_orographic_precip_month_mm(
    fields: &OrographicFields<'_>,
    params: &OrographicDownscaleParams,
) -> Result<Grid<f32>, EngineError> {
    let elev = fields.edit_effective_elev_m;
    let w = elev.width();
    let h = elev.height();
    let elev_s = elev.as_slice();

    // Physical gradient step size (`>= 25 km`) keeps slope forcing resolution-independent across
    // `512×256` .. `4096×2048` edit grids without amplifying single-pixel elevation noise.
    let grad_step_m = elev.dy_m().max(25_000.0);
    let ctx = OrographicContext::new(grad_step_m, *params);

    // Precompute horizontal sim-grid bilinear coordinates once per column (`x`) so inner loops
    // don't repeat longitude wrapping for every row.
    let sim_xs: Vec<_> = (0..w)
        .map(|x| {
            let lon = elev.lon_deg(x);
            (lon, fields.precip_synoptic_mm.bilinear_x(lon))
        })
        .collect();

    Grid::from_par_rows(w, h, 0.0_f32, |y, row| {
        let lat_deg = elev.lat_deg(y);
        let cos_lat = lat_deg.to_radians().cos().max(0.08);
        let dlon_per_m = DEG_LAT_PER_M / cos_lat;
        let sim_y = fields.precip_synoptic_mm.bilinear_y(lat_deg);
        let elev_row = &elev_s[y * w..(y + 1) * w];
        for (x, (dst, &elev_f32)) in row.iter_mut().zip(elev_row).enumerate() {
            let (lon_deg, sim_x) = sim_xs[x];
            let cell = OrographicCellGeo {
                sim_stencil: BilinearStencil { x: sim_x, y: sim_y },
                lat_deg,
                lon_deg,
                cos_lat,
                dlon_per_m,
                elev_m: f64::from(elev_f32),
            };
            *dst = sample_orographic_precip_stencil_mm(fields, cell, &ctx);
        }
    })
}

/// Samples east-minus-west and north-minus-south land heights (`m`, ocean clamped to `0`)
/// around `(lat_deg, lon_deg)` at `±step_m` physical distance (a `2 step_m` baseline).
#[inline]
pub(super) fn sample_land_height_diffs(
    elev: &Grid<f32>,
    lat_deg: f64,
    lon_deg: f64,
    step_m: f64,
) -> (f64, f64) {
    let dlat = step_m * DEG_LAT_PER_M;
    let cos_lat = lat_deg.to_radians().cos().max(0.08);
    sample_land_height_diffs_fast(elev, lat_deg, lon_deg, cos_lat, dlat)
}

/// Shared-axis bilinear gradient stencil: `h_e`/`h_w` share `bilinear_y(lat_deg)` and `h_n`/`h_s`
/// share `bilinear_x(lon_deg)`, halving coordinate math across the 4-point cross stencil.
#[inline]
fn sample_land_height_diffs_fast(
    elev: &Grid<f32>,
    lat_deg: f64,
    lon_deg: f64,
    cos_lat: f64,
    dlat: f64,
) -> (f64, f64) {
    let dlon = dlat / cos_lat;
    let y_mid = elev.bilinear_y(lat_deg);
    let x_mid = elev.bilinear_x(lon_deg);

    let h_e = f64::from(
        elev.sample_stencil(BilinearStencil {
            x: elev.bilinear_x(lon_deg + dlon),
            y: y_mid,
        })
        .max(0.0),
    );
    let h_w = f64::from(
        elev.sample_stencil(BilinearStencil {
            x: elev.bilinear_x(lon_deg - dlon),
            y: y_mid,
        })
        .max(0.0),
    );
    let h_n = f64::from(
        elev.sample_stencil(BilinearStencil {
            x: x_mid,
            y: elev.bilinear_y((lat_deg + dlat).min(89.5)),
        })
        .max(0.0),
    );
    let h_s = f64::from(
        elev.sample_stencil(BilinearStencil {
            x: x_mid,
            y: elev.bilinear_y((lat_deg - dlat).max(-89.5)),
        })
        .max(0.0),
    );
    (h_e - h_w, h_n - h_s)
}

/// Evaluates `u * dh/dx + v * dh/dy_north` (`m/s`) at `(lat_deg, lon_deg)` with precomputed
/// `cos_lat`, `wind = (u_mps, v_mps)`, and `grad = (dlat, inv_span)`.
#[inline]
fn sample_orographic_vertical_vel_fast(
    elev: &Grid<f32>,
    lat_deg: f64,
    lon_deg: f64,
    cos_lat: f64,
    wind: (f64, f64),
    grad: (f64, f64),
) -> f64 {
    let (dh_ew, dh_ns) = sample_land_height_diffs_fast(elev, lat_deg, lon_deg, cos_lat, grad.0);
    (wind.0 * dh_ew + wind.1 * dh_ns) * grad.1
}
