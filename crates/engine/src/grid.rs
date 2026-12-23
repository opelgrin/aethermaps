use std::f64::consts::PI;

use rayon::prelude::*;

use crate::error::EngineError;

/// Mean Earth radius in meters (`6,371 km`).
pub const EARTH_RADIUS_M: f64 = 6_371_000.0;

/// Earth sidereal rotation rate `Ω` (`rad/s`).
pub(crate) const EARTH_OMEGA_RAD_PER_S: f64 = 7.292_115e-5;

/// Narrows an `f64` solver-precision scalar to `f32` grid storage precision.
#[expect(
    clippy::cast_possible_truncation,
    reason = "solver fields convert from f64 working precision to f32 grid storage"
)]
pub(crate) const fn to_f32(v: f64) -> f32 {
    v as f32
}

/// Row-major equirectangular 2D raster following the universal AetherMaps coordinate convention:
/// - `y = 0` is North (`+90°`), `y = height - 1` is South (`-90°`)
/// - `x = 0` is West (`-180°`), `x = width - 1` is East (`+180°`), wrapping modulo `width`
/// - Flat storage indexed as `y * width + x`
#[derive(Debug, Clone, PartialEq)]
pub struct Grid<T> {
    width: usize,
    height: usize,
    data: Vec<T>,
}

/// Maps `lon_deg` into `[0, 360)` degrees without calling `rem_euclid` (`fmod`) for typical
/// longitudes within `[-540, 540)`.
#[inline]
fn wrap_lon_0_360(lon_deg: f64) -> f64 {
    let mut shifted = lon_deg + 180.0;
    if shifted < 0.0 {
        shifted += 360.0;
        if shifted < 0.0 {
            shifted = shifted.rem_euclid(360.0);
        }
    } else if shifted >= 360.0 {
        shifted -= 360.0;
        if shifted >= 360.0 {
            shifted = shifted.rem_euclid(360.0);
        }
    }
    shifted
}

/// Precomputed horizontal (`x`) bilinear interpolation coordinates for a grid of width `w`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BilinearX {
    pub(crate) wx0: usize,
    pub(crate) wx1: usize,
    pub(crate) tx: f64,
}

/// Precomputed vertical (`y`) bilinear interpolation coordinates for a grid of height `h`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BilinearY {
    pub(crate) row0: usize,
    pub(crate) row1: usize,
    pub(crate) ty: f64,
}

/// Precomputed 2D bilinear stencil on a grid of fixed `(width, height)`.
///
/// Reusing one stencil across multiple rasters on the same grid (e.g. 12 months of sim-grid
/// temperature, synoptic precipitation, and transport winds) eliminates redundant coordinate math.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BilinearStencil {
    pub(crate) x: BilinearX,
    pub(crate) y: BilinearY,
}

impl<T> Grid<T> {
    /// Creates a new grid filled with `value`.
    pub fn new(width: usize, height: usize, value: T) -> Result<Self, EngineError>
    where
        T: Clone,
    {
        let len = checked_len(width, height)?;
        Ok(Self {
            width,
            height,
            data: vec![value; len],
        })
    }

    /// Creates a grid from an existing row-major flat buffer.
    pub fn from_vec(width: usize, height: usize, data: Vec<T>) -> Result<Self, EngineError> {
        let expected = checked_len(width, height)?;
        if data.len() != expected {
            return Err(EngineError::BufferLengthMismatch {
                expected,
                actual: data.len(),
            });
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    /// Creates a grid by evaluating `f(x, y)` sequentially in row-major order.
    pub fn from_fn<F>(width: usize, height: usize, mut f: F) -> Result<Self, EngineError>
    where
        F: FnMut(usize, usize) -> T,
    {
        let len = checked_len(width, height)?;
        let mut data = Vec::with_capacity(len);
        for y in 0..height {
            for x in 0..width {
                data.push(f(x, y));
            }
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    /// Creates a grid in parallel over cells using `rayon` (`f(x, y)` must be pure/deterministic).
    ///
    /// Uses an exact-size [`IndexedParallelIterator`](rayon::iter::IndexedParallelIterator) so
    /// `rayon` allocates the backing `Vec` once without intermediate per-thread chunk copies.
    pub fn from_par_fn<F>(width: usize, height: usize, f: F) -> Result<Self, EngineError>
    where
        T: Send,
        F: Fn(usize, usize) -> T + Sync,
    {
        let len = checked_len(width, height)?;
        let f_ref = &f;
        let data: Vec<T> = (0..len)
            .into_par_iter()
            .map(|idx| f_ref(idx % width, idx / width))
            .collect();
        Ok(Self {
            width,
            height,
            data,
        })
    }

    /// Creates a grid by preallocating once with `init` and filling each row `y` in parallel via
    /// `fill_row(y, row_slice)` (avoids per-cell division/modulo and allows per-row hoisting).
    pub(crate) fn from_par_rows<F>(
        width: usize,
        height: usize,
        init: T,
        fill_row: F,
    ) -> Result<Self, EngineError>
    where
        T: Clone + Send,
        F: Fn(usize, &mut [T]) + Sync,
    {
        let len = checked_len(width, height)?;
        let mut data = vec![init; len];
        data.par_chunks_exact_mut(width)
            .enumerate()
            .for_each(|(y, row)| fill_row(y, row));
        Ok(Self {
            width,
            height,
            data,
        })
    }

    /// Maps every cell through `f` in parallel, preserving dimensions.
    #[must_use]
    pub fn map<U, F>(&self, f: F) -> Grid<U>
    where
        T: Sync,
        U: Send,
        F: Fn(&T) -> U + Sync,
    {
        Grid {
            width: self.width,
            height: self.height,
            data: self.data.par_iter().map(&f).collect(),
        }
    }

    /// Grid width (longitude columns).
    #[must_use]
    pub const fn width(&self) -> usize {
        self.width
    }

    /// Grid height (latitude rows).
    #[must_use]
    pub const fn height(&self) -> usize {
        self.height
    }

    /// Total number of cells (`width * height`).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.data.len()
    }

    /// Always `false` for valid grids since `width > 0` and `height > 0`.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Underlying row-major slice.
    #[must_use]
    pub fn as_slice(&self) -> &[T] {
        &self.data
    }

    /// Mutable underlying row-major slice.
    #[must_use]
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        &mut self.data
    }

    /// Consumes the grid and returns the underlying flat buffer.
    #[must_use]
    pub fn into_vec(self) -> Vec<T> {
        self.data
    }

    /// Computes flat row-major index `y * width + x`.
    #[inline]
    #[must_use]
    pub const fn index(&self, x: usize, y: usize) -> usize {
        y * self.width + x
    }

    /// Returns a reference to cell `(x, y)`.
    #[inline]
    #[must_use]
    pub fn get(&self, x: usize, y: usize) -> &T {
        &self.data[self.index(x, y)]
    }

    /// Returns a mutable reference to cell `(x, y)`.
    #[inline]
    #[must_use]
    pub fn get_mut(&mut self, x: usize, y: usize) -> &mut T {
        let idx = self.index(x, y);
        &mut self.data[idx]
    }

    /// Wraps a signed column index modulo `width` into `0..width`.
    #[inline]
    #[must_use]
    pub const fn wrap_x(&self, x: isize) -> usize {
        #[expect(
            clippy::cast_possible_wrap,
            reason = "grid width fits comfortably within isize"
        )]
        let w = self.width as isize;
        x.rem_euclid(w) as usize
    }

    /// Clamps a signed row index into `0..height`.
    #[inline]
    #[must_use]
    pub fn clamp_y(&self, y: isize) -> usize {
        if y <= 0 {
            0
        } else {
            #[expect(
                clippy::cast_sign_loss,
                reason = "y > 0 is guaranteed by the branch above"
            )]
            let yu = y as usize;
            yu.min(self.height - 1)
        }
    }

    /// Returns a reference to cell `(x, y)` with periodic longitude wrapping and clamped poles.
    #[inline]
    #[must_use]
    pub fn get_wrapped(&self, x: isize, y: isize) -> &T {
        let wx = self.wrap_x(x);
        let cy = self.clamp_y(y);
        self.get(wx, cy)
    }

    /// Cell-center latitude in degrees (`+90°` North at `y = 0`, `-90°` South at `y = height - 1`).
    #[inline]
    #[must_use]
    pub fn lat_deg(&self, y: usize) -> f64 {
        lat_deg_for_row(y, self.height)
    }

    /// Cell-center longitude in degrees (`-180°` West at `x = 0`, `+180°` East at `x = width - 1`).
    #[inline]
    #[must_use]
    pub fn lon_deg(&self, x: usize) -> f64 {
        lon_deg_for_col(x, self.width)
    }

    /// Cell-center latitude in radians.
    #[inline]
    #[must_use]
    pub fn lat_rad(&self, y: usize) -> f64 {
        self.lat_deg(y).to_radians()
    }

    /// Cell-center longitude in radians.
    #[inline]
    #[must_use]
    pub fn lon_rad(&self, x: usize) -> f64 {
        self.lon_deg(x).to_radians()
    }

    /// Cosine of cell-center latitude (always strictly positive at cell centers).
    #[inline]
    #[must_use]
    pub fn cos_lat(&self, y: usize) -> f64 {
        self.lat_rad(y).cos()
    }

    /// Meridional angular step (`Δφ` in radians).
    #[inline]
    #[must_use]
    pub fn dlat_rad(&self) -> f64 {
        PI / self.height as f64
    }

    /// Zonal angular step (`Δλ` in radians).
    #[inline]
    #[must_use]
    pub fn dlon_rad(&self) -> f64 {
        2.0 * PI / self.width as f64
    }

    /// Meridional grid spacing in meters (`R * Δφ`).
    #[inline]
    #[must_use]
    pub fn dy_m(&self) -> f64 {
        EARTH_RADIUS_M * self.dlat_rad()
    }

    /// Zonal grid spacing in meters at row `y` (`R * cos(φ) * Δλ`).
    #[inline]
    #[must_use]
    pub fn dx_m(&self, y: usize) -> f64 {
        EARTH_RADIUS_M * self.cos_lat(y) * self.dlon_rad()
    }

    /// Exact spherical surface area of a cell in row `y` (`m²`).
    #[inline]
    #[must_use]
    pub fn cell_area_m2(&self, y: usize) -> f64 {
        let dlat = self.dlat_rad();
        let lat_north_rad = 0.5 * PI - (y as f64) * dlat;
        let lat_south_rad = 0.5 * PI - ((y + 1) as f64) * dlat;
        EARTH_RADIUS_M
            * EARTH_RADIUS_M
            * self.dlon_rad()
            * (lat_north_rad.sin() - lat_south_rad.sin())
    }

    /// Maps `(lat_deg, lon_deg)` to continuous cell-center coordinates `(fx, fy)`.
    /// Longitude wraps seamlessly into `[0, width)`; latitude clamps into `[0, height - 1]`.
    #[inline]
    #[must_use]
    pub fn lat_lon_to_frac(&self, lat_deg: f64, lon_deg: f64) -> (f64, f64) {
        let wrapped_lon = wrap_lon_0_360(lon_deg);
        let fx = (wrapped_lon / 360.0) * self.width as f64 - 0.5;
        let clamped_lat = lat_deg.clamp(-90.0, 90.0);
        let fy = ((90.0 - clamped_lat) / 180.0) * self.height as f64 - 0.5;
        (fx, fy.clamp(0.0, (self.height - 1) as f64))
    }

    /// Precomputes horizontal bilinear indices and fraction for `lon_deg`.
    #[inline]
    #[must_use]
    pub(crate) fn bilinear_x(&self, lon_deg: f64) -> BilinearX {
        let w = self.width;
        let fx = (wrap_lon_0_360(lon_deg) / 360.0) * w as f64 - 0.5;
        let x0_f = fx.floor();
        let tx = fx - x0_f;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "fx is in [-0.5, width - 0.5]"
        )]
        let x0 = x0_f as isize;
        let wx0 = if x0 < 0 {
            w - 1
        } else {
            let xu = x0.cast_unsigned();
            if xu >= w { 0 } else { xu }
        };
        let wx1 = if wx0 + 1 == w { 0 } else { wx0 + 1 };
        BilinearX { wx0, wx1, tx }
    }

    /// Precomputes vertical bilinear row offsets and fraction for `lat_deg`.
    #[inline]
    #[must_use]
    pub(crate) fn bilinear_y(&self, lat_deg: f64) -> BilinearY {
        let w = self.width;
        let h = self.height;
        let clamped_lat = lat_deg.clamp(-90.0, 90.0);
        let fy = (((90.0 - clamped_lat) / 180.0) * h as f64 - 0.5).clamp(0.0, (h - 1) as f64);
        let y0_f = fy.floor();
        let ty = fy - y0_f;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "fy is clamped to [0, height - 1]"
        )]
        let cy0 = (y0_f as usize).min(h - 1);
        let cy1 = (cy0 + 1).min(h - 1);
        BilinearY {
            row0: cy0 * w,
            row1: cy1 * w,
            ty,
        }
    }

    /// Precomputes a reusable 2D bilinear stencil at `(lat_deg, lon_deg)`.
    #[inline]
    #[must_use]
    pub(crate) fn bilinear_stencil(&self, lat_deg: f64, lon_deg: f64) -> BilinearStencil {
        BilinearStencil {
            x: self.bilinear_x(lon_deg),
            y: self.bilinear_y(lat_deg),
        }
    }

    /// Returns the nearest `(x, y)` cell center for `(lat_deg, lon_deg)`.
    #[inline]
    #[must_use]
    pub fn nearest_cell(&self, lat_deg: f64, lon_deg: f64) -> (usize, usize) {
        let (fx, fy) = self.lat_lon_to_frac(lat_deg, lon_deg);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "fx and fy are bounded by grid dimensions"
        )]
        let ix = fx.round() as isize;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "fy is clamped to 0..=height-1"
        )]
        let iy = fy.round() as isize;
        (self.wrap_x(ix), self.clamp_y(iy))
    }

    /// Iterator over rows as slices of length `width`.
    pub fn rows(&self) -> impl Iterator<Item = &[T]> {
        self.data.chunks_exact(self.width)
    }

    /// Mutable iterator over rows as slices of length `width`.
    pub fn rows_mut(&mut self) -> impl Iterator<Item = &mut [T]> {
        self.data.chunks_exact_mut(self.width)
    }
}

impl Grid<f32> {
    /// Splits `(lat_deg, lon_deg)` into the containing cell-center lattice corner `(x0, y0)`
    /// and the fractional offsets `(tx, ty)` toward `(x0 + 1, y0 + 1)`.
    fn cell_and_frac(&self, lat_deg: f64, lon_deg: f64) -> (isize, isize, f64, f64) {
        let (fx, fy) = self.lat_lon_to_frac(lat_deg, lon_deg);
        let (x0_f, y0_f) = (fx.floor(), fy.floor());
        #[expect(
            clippy::cast_possible_truncation,
            reason = "grid coordinates fit within isize"
        )]
        let (x0, y0) = (x0_f as isize, y0_f as isize);
        (x0, y0, fx - x0_f, fy - y0_f)
    }

    /// Evaluates bilinear interpolation from a precomputed [`BilinearStencil`] belonging to a grid
    /// with identical dimensions.
    #[inline]
    #[must_use]
    pub(crate) fn sample_stencil(&self, s: BilinearStencil) -> f32 {
        let d = self.data.as_slice();
        let c00 = f64::from(d[s.y.row0 + s.x.wx0]);
        let c10 = f64::from(d[s.y.row0 + s.x.wx1]);
        let c01 = f64::from(d[s.y.row1 + s.x.wx0]);
        let c11 = f64::from(d[s.y.row1 + s.x.wx1]);

        let top = c00 + (c10 - c00) * s.x.tx;
        let bottom = c01 + (c11 - c01) * s.x.tx;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "interpolated scalar converts back to f32 grid precision"
        )]
        let value = (top + (bottom - top) * s.y.ty) as f32;
        value
    }

    /// Bilinear interpolation at `(lat_deg, lon_deg)` with periodic longitude wrapping
    /// and pole clamping.
    #[inline]
    #[must_use]
    pub fn sample_bilinear(&self, lat_deg: f64, lon_deg: f64) -> f32 {
        self.sample_stencil(self.bilinear_stencil(lat_deg, lon_deg))
    }

    /// Catmull-Rom bicubic interpolation at `(lat_deg, lon_deg)` with periodic longitude
    /// wrapping and pole clamping.
    #[must_use]
    pub fn sample_bicubic(&self, lat_deg: f64, lon_deg: f64) -> f32 {
        let (x0, y0, tx, ty) = self.cell_and_frac(lat_deg, lon_deg);

        let mut col_vals = [0.0_f64; 4];
        for (j, slot) in col_vals.iter_mut().enumerate() {
            #[expect(clippy::cast_possible_wrap, reason = "j is in 0..4")]
            let sy = y0 + (j as isize) - 1;
            let p0 = f64::from(*self.get_wrapped(x0 - 1, sy));
            let p1 = f64::from(*self.get_wrapped(x0, sy));
            let p2 = f64::from(*self.get_wrapped(x0 + 1, sy));
            let p3 = f64::from(*self.get_wrapped(x0 + 2, sy));
            *slot = catmull_rom(p0, p1, p2, p3, tx);
        }

        #[expect(
            clippy::cast_possible_truncation,
            reason = "interpolated scalar converts back to f32 grid precision"
        )]
        let value = catmull_rom(col_vals[0], col_vals[1], col_vals[2], col_vals[3], ty) as f32;
        value
    }

    /// Downsamples (or resamples) onto `(target_width, target_height)` using exact 2D box
    /// overlap weighted by spherical cell area (`cos(lat)`).
    ///
    /// Conserves global area-weighted means and preserves constant fields exactly,
    /// including non-integer resolution ratios (e.g., `512×256` or `1024×512` → `180×90`).
    pub fn downsample_area_weighted(
        &self,
        target_width: usize,
        target_height: usize,
    ) -> Result<Self, EngineError> {
        let _ = checked_len(target_width, target_height)?;
        if self.width == target_width && self.height == target_height {
            return Ok(self.clone());
        }

        let src_w = self.width as f64;
        let src_h = self.height as f64;
        let dst_w = target_width as f64;
        let dst_h = target_height as f64;

        let row_areas: Vec<f64> = (0..self.height).map(|y| self.cell_area_m2(y)).collect();

        // Precompute exact overlap intervals along x and y for fast parallel resampling.
        let x_spans: Vec<Vec<(usize, f64)>> = (0..target_width)
            .map(|tx| overlap_spans(tx, dst_w, src_w, self.width))
            .collect();
        let y_spans: Vec<Vec<(usize, f64)>> = (0..target_height)
            .map(|ty| overlap_spans(ty, dst_h, src_h, self.height))
            .collect();

        Self::from_par_fn(target_width, target_height, |tx, ty| {
            let mut sum = 0.0_f64;
            let mut weight_sum = 0.0_f64;
            for &(sy, y_frac) in &y_spans[ty] {
                let row_weight = y_frac * row_areas[sy];
                let row_offset = sy * self.width;
                for &(sx, x_frac) in &x_spans[tx] {
                    let w = row_weight * x_frac;
                    sum += f64::from(self.data[row_offset + sx]) * w;
                    weight_sum += w;
                }
            }
            #[expect(
                clippy::cast_possible_truncation,
                reason = "averaged scalar converts back to f32 grid precision"
            )]
            let avg = (sum / weight_sum) as f32;
            avg
        })
    }

    /// Downsamples effective elevation (`sculpted_m - sea_level_offset_m`) onto
    /// `(target_width, target_height)` using spherical area-weighted land/ocean majority
    /// classification and conditional class means.
    ///
    /// A target cell is classified as land (`>= 0.0`) iff at least `50%` of its spherical area is
    /// land (`effective >= 0.0`), preventing deep ocean bathymetry from drowning mostly-land
    /// coastal and island cells. Land cells take the area-weighted mean of their land sub-cells;
    /// ocean cells take the area-weighted mean of their ocean sub-cells.
    pub fn downsample_elevation_for_sim(
        &self,
        target_width: usize,
        target_height: usize,
        sea_level_offset_m: f32,
    ) -> Result<Self, EngineError> {
        let (elev, _) = self.downsample_elevation_and_land_fraction_for_sim(
            target_width,
            target_height,
            sea_level_offset_m,
        )?;
        Ok(elev)
    }

    /// Downsamples effective elevation alongside the continuous spherical area-weighted land
    /// fraction (`[0.0, 1.0]`) per target cell in one parallel pass.
    pub fn downsample_elevation_and_land_fraction_for_sim(
        &self,
        target_width: usize,
        target_height: usize,
        sea_level_offset_m: f32,
    ) -> Result<(Self, Self), EngineError> {
        let len = checked_len(target_width, target_height)?;
        if self.width == target_width && self.height == target_height {
            let elev = self.map(|&v| v - sea_level_offset_m);
            let land_frac = elev.map(|&v| if v >= 0.0 { 1.0_f32 } else { 0.0_f32 });
            return Ok((elev, land_frac));
        }

        let src_w = self.width as f64;
        let src_h = self.height as f64;
        let dst_w = target_width as f64;
        let dst_h = target_height as f64;
        let offset = f64::from(sea_level_offset_m);

        let row_areas: Vec<f64> = (0..self.height).map(|y| self.cell_area_m2(y)).collect();
        let x_spans: Vec<Vec<(usize, f64)>> = (0..target_width)
            .map(|tx| overlap_spans(tx, dst_w, src_w, self.width))
            .collect();
        let y_spans: Vec<Vec<(usize, f64)>> = (0..target_height)
            .map(|ty| overlap_spans(ty, dst_h, src_h, self.height))
            .collect();

        let mut elev_data = vec![0.0_f32; len];
        let mut frac_data = vec![0.0_f32; len];

        elev_data
            .par_chunks_exact_mut(target_width)
            .zip(frac_data.par_chunks_exact_mut(target_width))
            .enumerate()
            .for_each(|(ty, (elev_row, frac_row))| {
                for tx in 0..target_width {
                    let mut land_sum = 0.0_f64;
                    let mut land_w = 0.0_f64;
                    let mut ocean_sum = 0.0_f64;
                    let mut ocean_w = 0.0_f64;
                    for &(sy, y_frac) in &y_spans[ty] {
                        let row_weight = y_frac * row_areas[sy];
                        let row_offset = sy * self.width;
                        for &(sx, x_frac) in &x_spans[tx] {
                            let w = row_weight * x_frac;
                            let eff = f64::from(self.data[row_offset + sx]) - offset;
                            if eff >= 0.0 {
                                land_sum += eff * w;
                                land_w += w;
                            } else {
                                ocean_sum += eff * w;
                                ocean_w += w;
                            }
                        }
                    }
                    let total_w = land_w + ocean_w;
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "averaged elevation and land fraction convert back to f32 grid precision"
                    )]
                    {
                        frac_row[tx] = if total_w > 0.0 {
                            (land_w / total_w).clamp(0.0, 1.0) as f32
                        } else {
                            0.0
                        };
                        elev_row[tx] = if land_w >= ocean_w {
                            ((land_sum / land_w).max(0.0)) as f32
                        } else {
                            let avg = (ocean_sum / ocean_w) as f32;
                            if avg < 0.0 { avg } else { -f32::MIN_POSITIVE }
                        };
                    }
                }
            });

        Ok((
            Self::from_vec(target_width, target_height, elev_data)?,
            Self::from_vec(target_width, target_height, frac_data)?,
        ))
    }

    /// Returns `true` if every cell is finite (no `NaN` or `Inf`).
    #[must_use]
    pub fn is_all_finite(&self) -> bool {
        self.data.iter().all(|v| v.is_finite())
    }

    /// Returns `(min, max)` across all finite cells (or `(NaN, NaN)` if none are finite).
    #[must_use]
    pub fn min_max(&self) -> (f32, f32) {
        let mut min_v = f32::INFINITY;
        let mut max_v = f32::NEG_INFINITY;
        for &v in &self.data {
            if v.is_finite() {
                if v < min_v {
                    min_v = v;
                }
                if v > max_v {
                    max_v = v;
                }
            }
        }
        if min_v.is_infinite() {
            (f32::NAN, f32::NAN)
        } else {
            (min_v, max_v)
        }
    }

    /// Computes the exact spherical area-weighted global mean.
    #[must_use]
    pub fn area_weighted_mean(&self) -> f64 {
        let mut sum = 0.0_f64;
        let mut total_area = 0.0_f64;
        for (y, row) in self.rows().enumerate() {
            let area = self.cell_area_m2(y);
            let row_sum: f64 = row.iter().map(|&v| f64::from(v)).sum();
            sum += row_sum * area;
            total_area += area * (self.width as f64);
        }
        sum / total_area
    }

    /// Spherical area-weighted fraction (`[0.0, 1.0]`) of cells satisfying `pred`.
    #[must_use]
    pub fn area_weighted_fraction(&self, pred: impl Fn(f32) -> bool) -> f64 {
        let mut hit_area = 0.0_f64;
        let mut total_area = 0.0_f64;
        for (y, row) in self.rows().enumerate() {
            let area = self.cell_area_m2(y);
            let hits = row.iter().filter(|&&v| pred(v)).count();
            hit_area += (hits as f64) * area;
            total_area += (self.width as f64) * area;
        }
        hit_area / total_area
    }
}

/// Wraps a longitude into `[-180, 180)` degrees.
#[inline]
#[must_use]
pub fn wrap_lon_deg(lon_deg: f64) -> f64 {
    let shifted = (lon_deg + 180.0).rem_euclid(360.0) - 180.0;
    if shifted >= 180.0 { -180.0 } else { shifted }
}

/// Appends `slice` as contiguous little-endian `f32` bytes into `out`.
///
/// Uses safe `bytemuck::cast_slice` on little-endian targets for a single bulk `memcpy` instead of
/// per-element byte loops (cutting 33 MB 4K raster encoding by ~5×).
pub fn extend_f32_slice_le_bytes(out: &mut Vec<u8>, slice: &[f32]) {
    #[cfg(target_endian = "little")]
    {
        out.extend_from_slice(bytemuck::cast_slice(slice));
    }
    #[cfg(not(target_endian = "little"))]
    {
        out.reserve(size_of_val(slice));
        for &v in slice {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
}

/// Encodes a `&[f32]` slice as contiguous little-endian `f32` bytes in one bulk copy.
#[must_use]
pub fn f32_slice_to_le_bytes(slice: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(size_of_val(slice));
    extend_f32_slice_le_bytes(&mut bytes, slice);
    bytes
}

/// Encodes `values` as contiguous little-endian `f32` bytes (the binary IPC / bundle raster
/// format).
#[must_use]
pub fn f32_to_le_bytes(values: impl ExactSizeIterator<Item = f32>) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(values.len() * size_of::<f32>());
    for v in values {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes
}

/// Cell-center latitude in degrees for row `y` in a grid of `height` rows.
#[inline]
#[must_use]
pub fn lat_deg_for_row(y: usize, height: usize) -> f64 {
    90.0 - (y as f64 + 0.5) * (180.0 / height as f64)
}

/// Cell-center longitude in degrees for column `x` in a grid of `width` columns.
#[inline]
#[must_use]
pub fn lon_deg_for_col(x: usize, width: usize) -> f64 {
    -180.0 + (x as f64 + 0.5) * (360.0 / width as f64)
}

fn checked_len(width: usize, height: usize) -> Result<usize, EngineError> {
    if width == 0 || height == 0 {
        return Err(EngineError::InvalidDimensions { width, height });
    }
    width
        .checked_mul(height)
        .ok_or(EngineError::InvalidDimensions { width, height })
}

fn catmull_rom(p0: f64, p1: f64, p2: f64, p3: f64, t: f64) -> f64 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

/// Source cells overlapped by destination cell `dst_idx` when `src_n` cells are regridded onto
/// `dst_n`, as `(source index, overlap in source-cell units)`.
pub(crate) fn overlap_spans(
    dst_idx: usize,
    dst_n: f64,
    src_n: f64,
    src_len: usize,
) -> Vec<(usize, f64)> {
    let start = (dst_idx as f64) * (src_n / dst_n);
    let end = ((dst_idx + 1) as f64) * (src_n / dst_n);

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "start >= 0 and bounded by src_len"
    )]
    let first = (start.floor() as usize).min(src_len - 1);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "end > 0 and bounded by src_len"
    )]
    let last_exclusive = (end.ceil() as usize).clamp(first + 1, src_len);

    let mut spans = Vec::with_capacity(last_exclusive - first);
    for s in first..last_exclusive {
        let cell_start = s as f64;
        let cell_end = (s + 1) as f64;
        let overlap = (end.min(cell_end) - start.max(cell_start)).max(0.0);
        if overlap > 0.0 {
            spans.push((s, overlap));
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_dimensions_and_buffer_mismatch() {
        assert!(Grid::<f32>::new(0, 10, 0.0).is_err());
        assert!(Grid::<f32>::new(10, 0, 0.0).is_err());
        assert!(Grid::from_vec(4, 2, vec![0.0_f32; 7]).is_err());
    }

    #[test]
    fn coordinate_orientation_and_spherical_symmetry_hold() {
        let grid = Grid::new(180, 90, 0.0_f32).unwrap();

        // North is y = 0 (+89 deg), South is y = 89 (-89 deg)
        assert!((grid.lat_deg(0) - 89.0).abs() < 1e-12);
        assert!((grid.lat_deg(89) + 89.0).abs() < 1e-12);
        // West is x = 0 (-179 deg), East is x = 179 (+179 deg)
        assert!((grid.lon_deg(0) + 179.0).abs() < 1e-12);
        assert!((grid.lon_deg(179) - 179.0).abs() < 1e-12);

        // Hemisphere symmetry & positive cos(lat)
        for y in 0..45 {
            let mirror = 89 - y;
            assert!(grid.cos_lat(y) > 0.0);
            assert!((grid.cos_lat(y) - grid.cos_lat(mirror)).abs() < 1e-12);
            let area_n = grid.cell_area_m2(y);
            let area_s = grid.cell_area_m2(mirror);
            assert!((area_n - area_s).abs() / area_n < 1e-12);
        }

        // Total spherical surface area equals 4 * pi * R^2
        let total_area: f64 = (0..grid.height())
            .map(|y| grid.cell_area_m2(y) * grid.width() as f64)
            .sum();
        let sphere_area = 4.0 * PI * EARTH_RADIUS_M * EARTH_RADIUS_M;
        assert!((total_area - sphere_area).abs() / sphere_area < 1e-12);
    }

    #[test]
    fn sampling_is_periodic_across_antimeridian() {
        // Smooth periodic function f(lat, lon) = sin(lon) * cos(lat)
        let grid = Grid::from_fn(72, 36, |x, y| {
            let lat = lat_deg_for_row(y, 36).to_radians();
            let lon = lon_deg_for_col(x, 72).to_radians();
            #[expect(clippy::cast_possible_truncation, reason = "test scalar")]
            let v = (lon.sin() * lat.cos()) as f32;
            v
        })
        .unwrap();

        for lat in [-75.0, -23.5, 0.0, 42.0, 80.0] {
            let a_bi = grid.sample_bilinear(lat, -180.0);
            let b_bi = grid.sample_bilinear(lat, 180.0);
            assert!((a_bi - b_bi).abs() < 1e-6, "bilinear seam at lat={lat}");

            let a_bc = grid.sample_bicubic(lat, -180.0);
            let b_bc = grid.sample_bicubic(lat, 180.0);
            assert!((a_bc - b_bc).abs() < 1e-6, "bicubic seam at lat={lat}");

            let c_bi = grid.sample_bilinear(lat, -179.3);
            let d_bi = grid.sample_bilinear(lat, 180.7);
            assert!((c_bi - d_bi).abs() < 1e-6);
        }
    }

    #[test]
    fn area_weighted_downsampling_conserves_global_mean() {
        // Non-integer ratio: 512x256 -> 180x90 (matches Earth fixture -> sim grid)
        let fine = Grid::from_par_fn(512, 256, |x, y| {
            let lat = lat_deg_for_row(y, 256).to_radians();
            let lon = lon_deg_for_col(x, 512).to_radians();
            #[expect(clippy::cast_possible_truncation, reason = "test scalar")]
            let v = (1000.0 * lat.sin() + 500.0 * (2.0 * lon).cos() * lat.cos()) as f32;
            v
        })
        .unwrap();

        let coarse = fine.downsample_area_weighted(180, 90).unwrap();
        let fine_mean = fine.area_weighted_mean();
        let coarse_mean = coarse.area_weighted_mean();
        assert!(
            (fine_mean - coarse_mean).abs() < 1e-3,
            "mean mismatch: fine={fine_mean}, coarse={coarse_mean}"
        );

        // Constant field preserved exactly
        let constant = Grid::new(512, 256, -42.5_f32).unwrap();
        let down = constant.downsample_area_weighted(180, 90).unwrap();
        assert!(down.as_slice().iter().all(|&v| (v + 42.5).abs() < 1e-5));
    }
}
