//! 8-bit and 16-bit PNG heightmap importer with sea-level calibration and procedural
//! coastal-distance auto-bathymetry generation.

use std::collections::VecDeque;

use image::ImageFormat;
use serde::{Deserialize, Serialize};

use crate::elevation::WorldElevation;
use crate::error::EngineError;
use crate::grid::{EARTH_RADIUS_M, Grid, to_f32};
use crate::noise::SphericalNoise;

/// Configuration for decoding and calibrating an imported 8/16-bit PNG heightmap.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeightmapImportConfig {
    /// Human-readable world name.
    pub name: String,
    /// Target edit grid width (e.g. `1024`, `2048`, `4096`).
    pub target_width: usize,
    /// Target edit grid height (e.g. `512`, `1024`, `2048`).
    pub target_height: usize,
    /// Deepest bathymetry elevation (`m`, must be `< 0.0`).
    pub min_elevation_m: f32,
    /// Peak land elevation (`m`, must be `> 0.0`).
    pub max_elevation_m: f32,
    /// Normalized grayscale threshold in `[0.0, 1.0]` corresponding to `0.0 m` sea level.
    pub sea_level_norm: f32,
    /// When `true`, synthesize realistic shelf-to-abyssal ocean bathymetry from coastal distance
    /// (ideal for land-only heightmaps whose ocean pixels are flat black).
    pub auto_bathymetry: bool,
    /// Deterministic seed for subtle abyssal bathymetry relief when `auto_bathymetry` is enabled.
    #[serde(default = "default_import_seed")]
    pub seed: u64,
}

const fn default_import_seed() -> u64 {
    0xBA74_1AE7
}

impl HeightmapImportConfig {
    /// Validates grid dimensions and calibration bounds.
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.target_width < 4 || self.target_height < 2 {
            return Err(EngineError::InvalidDimensions {
                width: self.target_width,
                height: self.target_height,
            });
        }
        if !self.sea_level_norm.is_finite()
            || self.sea_level_norm < 0.0
            || self.sea_level_norm > 1.0
        {
            return Err(EngineError::InvalidParameter {
                name: "sea_level_norm",
                value: self.sea_level_norm,
                min: 0.0,
                max: 1.0,
            });
        }
        if !self.min_elevation_m.is_finite() || self.min_elevation_m >= 0.0 {
            return Err(EngineError::InvalidParameter {
                name: "min_elevation_m",
                value: self.min_elevation_m,
                min: -10_000.0,
                max: -10.0,
            });
        }
        if !self.max_elevation_m.is_finite() || self.max_elevation_m <= 0.0 {
            return Err(EngineError::InvalidParameter {
                name: "max_elevation_m",
                value: self.max_elevation_m,
                min: 10.0,
                max: 10_000.0,
            });
        }
        Ok(())
    }
}

/// Decodes an 8-bit or 16-bit PNG heightmap into a calibrated [`WorldElevation`] grid.
///
/// Full 16-bit grayscale precision is preserved through `DynamicImage::to_luma16()` before
/// bilinear resampling onto `(cfg.target_width, cfg.target_height)` with horizontal longitude wrap.
pub fn import_heightmap_png(
    png_bytes: &[u8],
    cfg: &HeightmapImportConfig,
) -> Result<WorldElevation, EngineError> {
    cfg.validate()?;

    let dyn_img =
        image::load_from_memory_with_format(png_bytes, ImageFormat::Png).map_err(|err| {
            EngineError::InvalidImage {
                detail: err.to_string(),
            }
        })?;

    let gray16 = dyn_img.to_luma16();
    let src_w = gray16.width() as usize;
    let src_h = gray16.height() as usize;
    if src_w == 0 || src_h == 0 {
        return Err(EngineError::InvalidImage {
            detail: "PNG dimensions must be non-zero".to_string(),
        });
    }

    let raw_samples = gray16.as_raw();
    let mut norm_grid = vec![0.0_f32; cfg.target_width * cfg.target_height];

    for y in 0..cfg.target_height {
        let v = (y as f64 + 0.5) / cfg.target_height as f64;
        let fy = (v * src_h as f64 - 0.5).clamp(0.0, (src_h - 1) as f64);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped within 0..src_h"
        )]
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(src_h - 1);
        let ty = fy - y0 as f64;

        for x in 0..cfg.target_width {
            let u = (x as f64 + 0.5) / cfg.target_width as f64;
            let fx = u * src_w as f64 - 0.5;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "source column index fits in isize"
            )]
            let ix0 = fx.floor() as isize;
            let tx = fx - ix0 as f64;

            let x0 = ix0.rem_euclid(src_w.cast_signed()).cast_unsigned();
            let x1 = (x0 + 1) % src_w;

            let p00 = f64::from(raw_samples[y0 * src_w + x0]) / 65_535.0;
            let p10 = f64::from(raw_samples[y0 * src_w + x1]) / 65_535.0;
            let p01 = f64::from(raw_samples[y1 * src_w + x0]) / 65_535.0;
            let p11 = f64::from(raw_samples[y1 * src_w + x1]) / 65_535.0;

            let top = p00 + (p10 - p00) * tx;
            let bot = p01 + (p11 - p01) * tx;
            norm_grid[y * cfg.target_width + x] = to_f32(top + (bot - top) * ty);
        }
    }

    let sea = cfg.sea_level_norm;
    let land_span = (1.0 - sea).max(1.0e-4);
    let ocean_span = sea.max(1.0e-4);

    let mut elev_data = vec![0.0_f32; cfg.target_width * cfg.target_height];
    for (dst, &n) in elev_data.iter_mut().zip(&norm_grid) {
        if n >= sea {
            let frac = ((n - sea) / land_span).clamp(0.0, 1.0);
            *dst = frac * cfg.max_elevation_m;
        } else {
            let frac = ((sea - n) / ocean_span).clamp(0.0, 1.0);
            *dst = -frac * (-cfg.min_elevation_m);
        }
    }

    let mut grid = Grid::from_vec(cfg.target_width, cfg.target_height, elev_data)?;
    if cfg.auto_bathymetry {
        apply_auto_bathymetry(&mut grid, cfg.min_elevation_m, cfg.seed);
    }

    WorldElevation::new(grid)
}

/// Synthesizes continental shelf, slope, and abyssal plain bathymetry across ocean cells (`< 0 m`)
/// using spherical multi-source BFS coastal distance + seam-free spherical relief noise.
fn apply_auto_bathymetry(grid: &mut Grid<f32>, min_elevation_m: f32, seed: u64) {
    let w = grid.width();
    let h = grid.height();
    let total = w * h;

    let mut dist_cells = vec![u32::MAX; total];
    let mut queue = VecDeque::new();

    // Seed BFS from every land cell (distance 0)
    for (idx, (&elev, dist)) in grid
        .as_slice()
        .iter()
        .zip(dist_cells.iter_mut())
        .enumerate()
    {
        if elev >= 0.0 {
            *dist = 0;
            queue.push_back(idx);
        }
    }

    // All-ocean world: give smooth abyssal depth with mid-ocean ridges
    let has_land = !queue.is_empty();
    if has_land {
        while let Some(idx) = queue.pop_front() {
            let x = idx % w;
            let y = idx / w;
            let next_d = dist_cells[idx].saturating_add(1);

            let west = if x == 0 { w - 1 } else { x - 1 };
            let east = if x + 1 == w { 0 } else { x + 1 };
            let neighbors = [
                Some(y * w + west),
                Some(y * w + east),
                (y > 0).then(|| (y - 1) * w + x),
                (y + 1 < h).then(|| (y + 1) * w + x),
            ];
            for n_idx in neighbors.into_iter().flatten() {
                if dist_cells[n_idx] == u32::MAX {
                    dist_cells[n_idx] = next_d;
                    queue.push_back(n_idx);
                }
            }
        }
    }

    let noise = SphericalNoise::new(seed);
    let dy_km = (std::f64::consts::PI * EARTH_RADIUS_M * 1.0e-3) / h as f64;
    let abyss_m = min_elevation_m.min(-1_500.0);

    for y in 0..h {
        let lat = grid.lat_deg(y);
        for x in 0..w {
            let idx = y * w + x;
            if *grid.get(x, y) >= 0.0 {
                continue;
            }
            let lon = grid.lon_deg(x);
            let xyz = SphericalNoise::unit_sphere(lat.to_radians(), lon.to_radians());
            let ridge = to_f32(noise.fbm_sphere(xyz, 4.5, 4, 2.05, 0.5)) * 550.0;

            let depth_m = if has_land {
                let d_km = f64::from(dist_cells[idx]) * dy_km;
                // Gentle continental shelf (-40..-240 m) -> steep slope -> abyssal plain
                let shelf_t = (d_km / 240.0).min(1.0);
                let slope_t = ((d_km - 240.0).max(0.0) / 900.0).min(1.0);
                let smooth_slope = slope_t * slope_t * (3.0 - 2.0 * slope_t);
                let base = -35.0 - 205.0 * shelf_t + (f64::from(abyss_m) + 240.0) * smooth_slope;
                to_f32(base) + ridge * to_f32(smooth_slope)
            } else {
                abyss_m * 0.8 + ridge
            };

            *grid.get_mut(x, y) = depth_m.clamp(min_elevation_m, -10.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{ImageBuffer, Luma};

    use super::*;

    #[test]
    fn imports_16bit_png_with_sea_level_calibration_and_auto_bathymetry() {
        // Synthesize a 64x32 16-bit PNG with a central land island (value 55000) and black ocean (0)
        let mut img: ImageBuffer<Luma<u16>, Vec<u16>> = ImageBuffer::new(64, 32);
        for y in 0..32 {
            for x in 0..64 {
                let val = if (20..44).contains(&x) && (10..22).contains(&y) {
                    55_000_u16
                } else {
                    0_u16
                };
                img.put_pixel(x, y, Luma([val]));
            }
        }
        let mut png_bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
            .expect("encode 16-bit png");

        let cfg = HeightmapImportConfig {
            name: "Imported Island".to_string(),
            target_width: 64,
            target_height: 32,
            min_elevation_m: -4_500.0,
            max_elevation_m: 5_000.0,
            sea_level_norm: 0.35,
            auto_bathymetry: true,
            seed: 99,
        };
        let world = import_heightmap_png(&png_bytes, &cfg).expect("import succeeds");
        assert_eq!(world.width(), 64);
        assert_eq!(world.height(), 32);
        assert!(world.sculpted_grid().is_all_finite());

        // Island center should be high land; coastal ocean shallower than far abyssal ocean
        assert!(*world.sculpted_grid().get(32, 16) > 3_000.0);
        let coastal = *world.sculpted_grid().get(19, 16);
        let abyssal = *world.sculpted_grid().get(2, 16);
        assert!(coastal < 0.0 && abyssal < 0.0);
        assert!(
            abyssal < coastal - 500.0,
            "expected auto-bathymetry to deepen away from coast: coastal={coastal}, abyssal={abyssal}"
        );
    }

    #[test]
    fn rejects_malformed_png_bytes() {
        let cfg = HeightmapImportConfig {
            name: "Bad".to_string(),
            target_width: 32,
            target_height: 16,
            min_elevation_m: -4_000.0,
            max_elevation_m: 4_000.0,
            sea_level_norm: 0.5,
            auto_bathymetry: false,
            seed: 1,
        };
        assert!(matches!(
            import_heightmap_png(b"not a png", &cfg),
            Err(EngineError::InvalidImage { .. })
        ));
    }
}
