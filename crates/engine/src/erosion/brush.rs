//! Interactive spherical erosion brush: local hydraulic droplet incision and thermal talus creep.

use crate::grid::{Grid, lat_deg_for_row, lon_deg_for_col, to_f32};
use crate::hydrology::D8_OFFSETS;
use crate::sculpt::{BrushLock, MAX_SCULPT_ELEVATION_M, MIN_SCULPT_ELEVATION_M};

use super::config::{
    BRUSH_COAST_TAPER_M, EARTH_RADIUS_KM, ErosionBrushMode, ErosionBrushParams, MAX_THERMAL_RATE,
    MIN_COAST_LAND_M,
};

/// Fast deterministic `SplitMix64` PRNG for repeatable hydraulic brush droplets.
#[derive(Debug, Clone, Copy)]
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    #[inline]
    const fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform `f64` in `[0.0, 1.0)`.
    #[inline]
    fn next_f64(&mut self) -> f64 {
        const INV: f64 = 1.0 / ((1_u64 << 53) as f64);
        ((self.next_u64() >> 11) as f64) * INV
    }
}

/// Contiguous `±180°`-wrapped local patch with spherical weights and metric steps.
struct BrushPatch {
    eff: Vec<f32>,
    weight: Vec<f32>,
    active_cells: Vec<(usize, usize)>,
    patch_cols: Vec<usize>,
    py_min: usize,
    pw: usize,
    ph: usize,
    dy_m: f64,
    row_dx_m: Vec<f64>,
    full_wrap: bool,
}

/// Orders global columns contiguously around the brush center with a `halo`-cell border, even
/// across the `±180°` antimeridian.
fn ordered_patch_cols(col_list: &[usize], w: usize, halo: usize) -> (Vec<usize>, bool) {
    let full_wrap = col_list.len() + halo * 2 >= w;
    if full_wrap {
        return ((0..w).collect(), true);
    }

    let mut contiguous = true;
    for pair in col_list.windows(2) {
        if pair[1] != (pair[0] + 1) % w {
            contiguous = false;
            break;
        }
    }
    let ordered_start = if contiguous {
        col_list[0]
    } else {
        col_list
            .windows(2)
            .find_map(|pair| (pair[1] > pair[0] + 1).then_some(pair[1]))
            .unwrap_or(col_list[0])
    };

    let total = col_list.len() + halo * 2;
    let start = (ordered_start + w - halo % w) % w;
    let cols = (0..total).map(|offset| (start + offset) % w).collect();
    (cols, false)
}

/// Extracts a wrapped local patch and spherical brush falloff weights around `params`.
fn extract_brush_patch(
    sculpted_m: &Grid<f32>,
    sea_level_offset_m: f32,
    y_min: usize,
    y_max: usize,
    col_list: &[usize],
    params: ErosionBrushParams,
) -> Option<BrushPatch> {
    const HALO: usize = 2;

    let (w, h) = (sculpted_m.width(), sculpted_m.height());
    let py_min = y_min.saturating_sub(HALO);
    let py_max = (y_max + HALO).min(h - 1);
    let ph = py_max - py_min + 1;
    let (patch_cols, full_wrap) = ordered_patch_cols(col_list, w, HALO);
    let pw = patch_cols.len();

    let mut eff = vec![0.0_f32; pw * ph];
    let mut weight = vec![0.0_f32; pw * ph];
    let mut active_cells = Vec::new();

    let lat_c_rad = params.lat_deg.to_radians();
    let lon_c_rad = params.lon_deg.to_radians();
    let (sin_lat_c, cos_lat_c) = (lat_c_rad.sin(), lat_c_rad.cos());
    let radius_km = f64::from(params.radius_km);

    let src = sculpted_m.as_slice();
    for ly in 0..ph {
        let gy = py_min + ly;
        let lat_rad = lat_deg_for_row(gy, h).to_radians();
        let (sin_lat, cos_lat) = (lat_rad.sin(), lat_rad.cos());
        let row_off = ly * pw;

        for (lx, &gx) in patch_cols.iter().enumerate() {
            let cell_eff = src[gy * w + gx] - sea_level_offset_m;
            eff[row_off + lx] = cell_eff;

            let dlon_rad = lon_deg_for_col(gx, w).to_radians() - lon_c_rad;
            let cos_angle =
                (sin_lat_c * sin_lat + cos_lat_c * cos_lat * dlon_rad.cos()).clamp(-1.0, 1.0);
            let dist_km = EARTH_RADIUS_KM * cos_angle.acos();
            if dist_km > radius_km {
                continue;
            }
            let lock_ok = match params.lock {
                BrushLock::None => true,
                BrushLock::LandOnly => cell_eff >= 0.0,
                BrushLock::OceanOnly => cell_eff < 0.0,
            };
            if !lock_ok {
                continue;
            }
            let wt = params.falloff.weight(to_f32(dist_km / radius_km));
            if wt > 1.0e-5 {
                weight[row_off + lx] = wt;
                active_cells.push((lx, ly));
            }
        }
    }

    if active_cells.is_empty() {
        return None;
    }

    let dy_m = sculpted_m.dy_m();
    let row_dx_m = (0..ph)
        .map(|ly| sculpted_m.dx_m(py_min + ly).max(1.0))
        .collect();

    Some(BrushPatch {
        eff,
        weight,
        active_cells,
        patch_cols,
        py_min,
        pw,
        ph,
        dy_m,
        row_dx_m,
        full_wrap,
    })
}

/// Applies local hydraulic droplet and/or thermal talus erosion inside the spherical brush
/// footprint, wrapping seamlessly across the `±180°` antimeridian.
pub(crate) fn apply_erosion_brush(
    sculpted_m: &mut Grid<f32>,
    sea_level_offset_m: f32,
    y_min: usize,
    y_max: usize,
    col_list: &[usize],
    params: ErosionBrushParams,
) {
    if col_list.is_empty() || y_min > y_max || params.strength <= 1.0e-5 {
        return;
    }
    let Some(mut patch) = extract_brush_patch(
        sculpted_m,
        sea_level_offset_m,
        y_min,
        y_max,
        col_list,
        params,
    ) else {
        return;
    };

    if matches!(
        params.mode,
        ErosionBrushMode::Combined | ErosionBrushMode::Hydraulic
    ) {
        run_brush_droplets(&mut patch, params);
    }

    if matches!(
        params.mode,
        ErosionBrushMode::Combined | ErosionBrushMode::Thermal
    ) {
        let thermal_iters = match params.mode {
            ErosionBrushMode::Thermal => 5,
            ErosionBrushMode::Combined => 2,
            ErosionBrushMode::Hydraulic => 0,
        };
        let talus_deg = match params.mode {
            ErosionBrushMode::Thermal => 1.2_f64,
            ErosionBrushMode::Combined | ErosionBrushMode::Hydraulic => 1.8_f64,
        };
        let talus_tan = talus_deg.to_radians().tan();
        let rate = (0.18 + 0.24 * f64::from(params.strength)).min(MAX_THERMAL_RATE);
        run_brush_thermal(&mut patch, talus_tan, rate, thermal_iters);
    }

    write_back_brush_patch(sculpted_m, sea_level_offset_m, &patch);
}

/// Writes weighted cells from `patch` back into `sculpted_m`, clamped to sculpted elevation bounds.
fn write_back_brush_patch(sculpted_m: &mut Grid<f32>, sea_level_offset_m: f32, patch: &BrushPatch) {
    let w = sculpted_m.width();
    let dst = sculpted_m.as_mut_slice();
    for ly in 0..patch.ph {
        let gy = patch.py_min + ly;
        let row_off = ly * patch.pw;
        for (lx, &gx) in patch.patch_cols.iter().enumerate() {
            if patch.weight[row_off + lx] <= 0.0 {
                continue;
            }
            dst[gy * w + gx] = (patch.eff[row_off + lx] + sea_level_offset_m)
                .clamp(MIN_SCULPT_ELEVATION_M, MAX_SCULPT_ELEVATION_M);
        }
    }
}

/// Droplet hydraulic parameters derived from [`ErosionBrushParams`].
#[derive(Clone, Copy)]
struct DropletKernelParams {
    strength: f64,
    erode_speed: f64,
    deposit_speed: f64,
    stop_at_sea: bool,
}

/// Bilinearly deposits `deposit` onto the 4 surrounding patch cells, masked by brush weight.
#[inline]
fn deposit_bilinear(
    patch: &mut BrushPatch,
    i00: usize,
    fx: f64,
    fy: f64,
    deposit: f64,
    stop_at_sea: bool,
) {
    let pw = patch.pw;
    let weights_2x2 = [
        (i00, (1.0 - fx) * (1.0 - fy)),
        (i00 + 1, fx * (1.0 - fy)),
        (i00 + pw, (1.0 - fx) * fy),
        (i00 + pw + 1, fx * fy),
    ];
    for (c_idx, bw) in weights_2x2 {
        let mask = f64::from(patch.weight[c_idx]);
        if mask <= 0.0 || (stop_at_sea && patch.eff[c_idx] < 0.0) {
            continue;
        }
        patch.eff[c_idx] += to_f32(deposit * bw * mask);
    }
}

/// Erodes a smooth 3×3 weighted footprint around `(ix, iy)`, tapering smoothly to zero near sea
/// level when `stop_at_sea` is true, and returns the actual depth removed.
#[inline]
fn erode_3x3_footprint(
    patch: &mut BrushPatch,
    ix: usize,
    iy: usize,
    erode_amt: f64,
    stop_at_sea: bool,
) -> f64 {
    const K3: [f64; 9] = [
        0.0625, 0.125, 0.0625, 0.125, 0.25, 0.125, 0.0625, 0.125, 0.0625,
    ];
    let pw = patch.pw;
    let mut actual_eroded = 0.0_f64;
    for ky in 0..3 {
        let cy = iy + ky - 1;
        for kx in 0..3 {
            let cx = ix + kx - 1;
            let c_idx = cy * pw + cx;
            let mask = f64::from(patch.weight[c_idx]);
            if mask <= 0.0 {
                continue;
            }
            let h_cell = f64::from(patch.eff[c_idx]);
            let mut cut = erode_amt * K3[ky * 3 + kx] * mask;
            if stop_at_sea {
                let floor_m = f64::from(MIN_COAST_LAND_M);
                if h_cell <= floor_m {
                    continue;
                }
                let coast_taper = (h_cell / BRUSH_COAST_TAPER_M).clamp(0.0, 1.0);
                cut = (cut * coast_taper).min(h_cell - floor_m);
            }
            if cut > 0.0 {
                patch.eff[c_idx] -= to_f32(cut);
                actual_eroded += cut;
            }
        }
    }
    actual_eroded
}

/// Samples a row-major patch buffer bilinearly at `(ix + fx, iy + fy)`.
#[inline]
fn sample_patch_bilinear(values: &[f32], pw: usize, i00: usize, fx: f64, fy: f64) -> f64 {
    f64::from(values[i00]) * (1.0 - fx) * (1.0 - fy)
        + f64::from(values[i00 + 1]) * fx * (1.0 - fy)
        + f64::from(values[i00 + pw]) * (1.0 - fx) * fy
        + f64::from(values[i00 + pw + 1]) * fx * fy
}

/// Evaluates base-level-clamped bilinear height and physical gradient `(h, dh/dx_m, dh/dy_m)`
/// at cell `(ix + fx, iy + fy)`.
#[inline]
fn sample_height_and_grad(
    patch: &BrushPatch,
    i00: usize,
    iy: usize,
    fx: f64,
    fy: f64,
    stop_at_sea: bool,
) -> (f64, f64, f64) {
    let pw = patch.pw;
    let base = |v: f32| {
        let f = f64::from(v);
        if stop_at_sea { f.max(0.0) } else { f }
    };
    let h00 = base(patch.eff[i00]);
    let h10 = base(patch.eff[i00 + 1]);
    let h01 = base(patch.eff[i00 + pw]);
    let h11 = base(patch.eff[i00 + pw + 1]);
    let h = h00 * (1.0 - fx) * (1.0 - fy)
        + h10 * fx * (1.0 - fy)
        + h01 * (1.0 - fx) * fy
        + h11 * fx * fy;
    let grad_x = ((h10 - h00) * (1.0 - fy) + (h11 - h01) * fy) / patch.row_dx_m[iy];
    let grad_y = ((h01 - h00) * (1.0 - fx) + (h11 - h10) * fx) / patch.dy_m;
    (h, grad_x, grad_y)
}

/// Traces one hydraulic erosion droplet across `patch`.
fn trace_droplet(
    patch: &mut BrushPatch,
    start: (f64, f64),
    kernel: DropletKernelParams,
    rng: &mut SplitMix64,
) {
    const MAX_STEPS: usize = 36;
    const INERTIA: f64 = 0.25;
    const GRAVITY: f64 = 4.0;
    const EVAP_RATE: f64 = 0.045;
    const CAPACITY_MULT: f64 = 1.6;
    const MIN_SLOPE_M: f64 = 4.0;

    let (pw, ph) = (patch.pw, patch.ph);
    let (mut px, mut py) = start;
    let (mut dir_x, mut dir_y) = (0.0_f64, 0.0_f64);
    let (mut speed, mut water, mut sediment) = (1.0_f64, 1.0_f64, 0.0_f64);

    for _ in 0..MAX_STEPS {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "px/py clamped inside [1, pw-2] x [1, ph-2]"
        )]
        let (ix, iy) = (px.floor() as usize, py.floor() as usize);
        if ix == 0 || iy == 0 || ix + 1 >= pw || iy + 1 >= ph {
            break;
        }
        let (fx, fy) = (px - ix as f64, py - iy as f64);
        let i00 = iy * pw + ix;

        if sample_patch_bilinear(&patch.weight, pw, i00, fx, fy) <= 1.0e-4 {
            break;
        }
        if kernel.stop_at_sea && sample_patch_bilinear(&patch.eff, pw, i00, fx, fy) < 0.0 {
            break;
        }

        let (h_old, grad_x, grad_y) =
            sample_height_and_grad(patch, i00, iy, fx, fy, kernel.stop_at_sea);
        dir_x = dir_x * INERTIA - grad_x * (1.0 - INERTIA);
        dir_y = dir_y * INERTIA - grad_y * (1.0 - INERTIA);
        let dir_len = dir_x.hypot(dir_y);
        if dir_len < 1.0e-12 {
            let angle = rng.next_f64() * std::f64::consts::TAU;
            (dir_x, dir_y) = (angle.cos(), angle.sin());
        } else {
            dir_x /= dir_len;
            dir_y /= dir_len;
        }

        let dx_m = patch.row_dx_m[iy];
        let step_m = dx_m.min(patch.dy_m);
        let nx = px + dir_x * (step_m / dx_m);
        let ny = py + dir_y * (step_m / patch.dy_m);
        if nx < 1.0 || ny < 1.0 || nx >= (pw - 2) as f64 || ny >= (ph - 2) as f64 {
            break;
        }

        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "nx/ny checked in bounds"
        )]
        let (nix, niy) = (nx.floor() as usize, ny.floor() as usize);
        let raw_new = sample_patch_bilinear(
            &patch.eff,
            pw,
            niy * pw + nix,
            nx - nix as f64,
            ny - niy as f64,
        );
        let h_new = if kernel.stop_at_sea {
            raw_new.max(0.0)
        } else {
            raw_new
        };
        let delta_h = h_new - h_old;
        let capacity = (-delta_h).max(MIN_SLOPE_M) * speed * water * CAPACITY_MULT;

        if sediment > capacity || delta_h > 0.0 {
            let deposit = if delta_h > 0.0 {
                delta_h.min(sediment)
            } else {
                (sediment - capacity) * kernel.deposit_speed
            }
            .max(0.0);
            sediment -= deposit;
            deposit_bilinear(patch, i00, fx, fy, deposit, kernel.stop_at_sea);
        } else {
            let erode_amt = ((capacity - sediment) * kernel.erode_speed)
                .min((-delta_h).max(0.0))
                .min(65.0 * kernel.strength);
            if erode_amt > 0.0 {
                sediment += erode_3x3_footprint(patch, ix, iy, erode_amt, kernel.stop_at_sea);
            }
        }

        if kernel.stop_at_sea && raw_new < 0.0 {
            break;
        }
        speed = (speed * speed - delta_h.min(0.0) * GRAVITY * 0.002)
            .clamp(0.05, 16.0)
            .sqrt();
        water *= 1.0 - EVAP_RATE;
        (px, py) = (nx, ny);
        if water < 0.05 {
            break;
        }
    }
}

/// Deterministic spherical hydraulic droplet kernel over a local brush patch.
fn run_brush_droplets(patch: &mut BrushPatch, params: ErosionBrushParams) {
    if patch.pw < 3 || patch.ph < 3 {
        return;
    }

    let strength = f64::from(params.strength);
    let base_count = (patch.active_cells.len() * 3).clamp(240, 4_200);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "bounded positive droplet count"
    )]
    let droplet_count = ((base_count as f64) * (0.30 + 0.70 * strength)).round() as usize;

    #[expect(
        clippy::cast_possible_truncation,
        reason = "quantized lat/lon degrees fit trivially in i64"
    )]
    let lat_q = (params.lat_deg * 1_000.0).round() as i64;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "quantized lat/lon degrees fit trivially in i64"
    )]
    let lon_q = (params.lon_deg * 1_000.0).round() as i64;
    let mixed_seed = params.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ lat_q.cast_unsigned().wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ lon_q.cast_unsigned().wrapping_mul(0x94D0_49BB_1331_11EB);
    let mut rng = SplitMix64::new(mixed_seed);

    let stop_at_sea = params.lock != BrushLock::OceanOnly;
    let seed_cells: Vec<(usize, usize)> = if stop_at_sea {
        patch
            .active_cells
            .iter()
            .copied()
            .filter(|&(sx, sy)| patch.eff[sy * patch.pw + sx] >= 0.0)
            .collect()
    } else {
        patch.active_cells.clone()
    };
    if seed_cells.is_empty() {
        return;
    }

    let kernel = DropletKernelParams {
        strength,
        erode_speed: 0.28 * (0.45 + 0.55 * strength),
        deposit_speed: 0.28 * (0.45 + 0.55 * strength),
        stop_at_sea,
    };

    for _ in 0..droplet_count {
        let pick = usize::try_from(rng.next_u64() % (seed_cells.len() as u64)).unwrap_or(0);
        let (sx, sy) = seed_cells[pick];
        let px = (sx as f64 + rng.next_f64() - 0.5).clamp(1.0, (patch.pw - 2) as f64);
        let py = (sy as f64 + rng.next_f64() - 0.5).clamp(1.0, (patch.ph - 2) as f64);
        trace_droplet(patch, (px, py), kernel, &mut rng);
    }
}

/// Local spherical thermal talus-creep passes masked by brush weight.
fn run_brush_thermal(patch: &mut BrushPatch, talus_tan: f64, rate: f64, iterations: usize) {
    let (pw, ph) = (patch.pw, patch.ph);
    if iterations == 0 || pw < 2 || ph < 2 {
        return;
    }
    let coeff = rate / 8.0;
    let mut src = vec![0.0_f32; pw * ph];

    for _ in 0..iterations {
        src.copy_from_slice(&patch.eff);
        for ly in 0..ph {
            let dx_row = patch.row_dx_m[ly];
            let dx_n = if ly > 0 {
                f64::midpoint(dx_row, patch.row_dx_m[ly - 1])
            } else {
                dx_row
            };
            let dx_s = if ly + 1 < ph {
                f64::midpoint(dx_row, patch.row_dx_m[ly + 1])
            } else {
                dx_row
            };
            let dists = [
                patch.dy_m,
                dx_n.hypot(patch.dy_m),
                dx_row,
                dx_s.hypot(patch.dy_m),
                patch.dy_m,
                dx_s.hypot(patch.dy_m),
                dx_row,
                dx_n.hypot(patch.dy_m),
            ];
            let row_off = ly * pw;

            for lx in 0..pw {
                let idx = row_off + lx;
                let w_i = f64::from(patch.weight[idx]);
                if w_i <= 0.0 {
                    continue;
                }
                let h_i = f64::from(src[idx]);
                let mut delta_m = 0.0_f64;

                for (dir, &dist_m) in dists.iter().enumerate() {
                    let (dx, dy) = D8_OFFSETS[dir];
                    let ny_i = ly.cast_signed() + dy;
                    if ny_i < 0 || ny_i >= ph.cast_signed() {
                        continue;
                    }
                    let nx_i = lx.cast_signed() + dx;
                    let nx = if nx_i < 0 {
                        if patch.full_wrap {
                            pw - 1
                        } else {
                            continue;
                        }
                    } else if nx_i >= pw.cast_signed() {
                        if patch.full_wrap {
                            0
                        } else {
                            continue;
                        }
                    } else {
                        nx_i.cast_unsigned()
                    };
                    let n_idx = ny_i.cast_unsigned() * pw + nx;
                    let w_n = f64::from(patch.weight[n_idx]);
                    if w_n <= 0.0 {
                        continue;
                    }
                    let h_n = f64::from(src[n_idx]);
                    // Never slump material across the 0 m shoreline.
                    if (h_i >= 0.0) != (h_n >= 0.0) {
                        continue;
                    }
                    let thresh_m = talus_tan * dist_m;
                    let dh = h_i - h_n;
                    let pair_w = w_i.min(w_n);
                    if dh > thresh_m {
                        delta_m -= coeff * (dh - thresh_m) * pair_w;
                    } else if -dh > thresh_m {
                        delta_m += coeff * (-dh - thresh_m) * pair_w;
                    }
                }

                patch.eff[idx] = src[idx] + to_f32(delta_m);
            }
        }
    }
}
