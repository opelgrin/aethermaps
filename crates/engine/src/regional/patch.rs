//! The part of the world's grid that lies under a region.

use crate::grid::{Grid, to_f32};

/// Ways to read a value between cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sampling {
    /// Straight between the four cells around a point.
    Linear,
    /// Smooth through the sixteen cells around a point.
    Smooth,
}

/// Which world cells a patch holds. Columns count eastwards from `x0`, across the date line if need
/// be; a patch around a pole holds all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PatchLayout {
    pub(super) world_w: usize,
    pub(super) world_h: usize,
    pub(super) x0: usize,
    pub(super) y0: usize,
    pub(super) w: usize,
    pub(super) h: usize,
}

impl PatchLayout {
    /// Smallest patch that holds all `points` (latitude and longitude, `deg`) and `margin` cells
    /// around them. `over_pole` says whether the points surround a pole.
    pub(super) fn around(
        (world_w, world_h): (usize, usize),
        center_lon_deg: f64,
        points: impl Iterator<Item = (f64, f64)>,
        over_pole: bool,
        margin: usize,
    ) -> Self {
        let (mut south, mut north) = (90.0_f64, -90.0_f64);
        let (mut west, mut east) = (0.0_f64, 0.0_f64);
        for (lat, lon) in points {
            south = south.min(lat);
            north = north.max(lat);
            let offset = crate::grid::wrap_lon_deg(lon - center_lon_deg);
            west = west.min(offset);
            east = east.max(offset);
        }
        let row = |lat: f64| whole((90.0 - lat) / 180.0 * world_h as f64);
        let (margin, last_row) = (margin.cast_signed(), world_h.cast_signed() - 1);
        let y0 = (row(north) - margin).clamp(0, last_row);
        let y1 = (row(south) + margin).clamp(0, last_row);
        let column =
            |offset: f64| whole((center_lon_deg + offset + 180.0) / 360.0 * world_w as f64);
        let (x0, x1) = (column(west) - margin, column(east) + margin);
        let wide = over_pole || x1 - x0 + 1 >= world_w.cast_signed();
        let (x0, w) = if wide {
            (0, world_w)
        } else {
            let start = x0.rem_euclid(world_w.cast_signed()).cast_unsigned();
            (start, (x1 - x0 + 1).cast_unsigned())
        };
        Self {
            world_w,
            world_h,
            x0,
            y0: y0.cast_unsigned(),
            w,
            h: (y1 - y0 + 1).cast_unsigned(),
        }
    }

    pub(super) const fn len(&self) -> usize {
        self.w * self.h
    }

    /// Fractional column and row of a point (`deg`), whole numbers at the middle of cells.
    pub(super) fn frac(&self, lat_deg: f64, lon_deg: f64) -> (f64, f64) {
        let world_w = self.world_w as f64;
        let column = (lon_deg + 180.0) / 360.0 * world_w - 0.5 - self.x0 as f64;
        // Points just west of the patch stay just west of it.
        let slack = 0.5 * (world_w - self.w as f64);
        let column = (column + slack).rem_euclid(world_w) - slack;
        let row = (90.0 - lat_deg) / 180.0 * self.world_h as f64 - 0.5 - self.y0 as f64;
        (column, row)
    }

    /// Index of a cell. Steps across a pole continue on its other side; steps past the edge of the
    /// patch stay at the edge.
    pub(super) fn index(&self, mut x: isize, y: isize) -> usize {
        let last = self.world_h.cast_signed() - 1;
        let mut row = y + self.y0.cast_signed();
        let around = self.w == self.world_w;
        if around && (row < 0 || row > last) {
            row = if row < 0 {
                -1 - row
            } else {
                2 * last + 1 - row
            };
            x += self.world_w.cast_signed() / 2;
        }
        let y = (row - self.y0.cast_signed()).clamp(0, self.h.cast_signed() - 1);
        let x = if around {
            x.rem_euclid(self.w.cast_signed())
        } else {
            x.clamp(0, self.w.cast_signed() - 1)
        };
        y.cast_unsigned() * self.w + x.cast_unsigned()
    }

    /// Index of the cell that contains a point given by [`Self::frac`].
    pub(super) fn nearest(&self, (fx, fy): (f64, f64)) -> usize {
        self.index(whole(fx + 0.5), whole(fy + 0.5))
    }

    /// Column and row of the world for a cell of the patch.
    pub(super) const fn world_cell(&self, idx: usize) -> (usize, usize) {
        (
            (self.x0 + idx % self.w) % self.world_w,
            self.y0 + idx / self.w,
        )
    }

    /// Copies the patch out of a world raster.
    pub(super) fn copy<T: Copy>(&self, world: &Grid<T>) -> Vec<T> {
        (0..self.len())
            .map(|i| {
                let (x, y) = self.world_cell(i);
                *world.get(x, y)
            })
            .collect()
    }

    /// Value of `field` at a point given by [`Self::frac`].
    pub(super) fn sample(&self, field: &[f32], (fx, fy): (f64, f64), how: Sampling) -> f32 {
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let (x0, y0) = (whole(x0), whole(y0));
        let at = |dx: isize, dy: isize| f64::from(field[self.index(x0 + dx, y0 + dy)]);
        to_f32(match how {
            Sampling::Linear => {
                let row = |dy| at(0, dy) * (1.0 - tx) + at(1, dy) * tx;
                row(0) * (1.0 - ty) + row(1) * ty
            }
            Sampling::Smooth => {
                let (wx, wy) = (catmull_rom_weights(tx), catmull_rom_weights(ty));
                (0..4)
                    .map(|j: usize| {
                        let row: f64 = (0..4)
                            .map(|i: usize| wx[i] * at(i.cast_signed() - 1, j.cast_signed() - 1))
                            .sum();
                        wy[j] * row
                    })
                    .sum()
            }
        })
    }
}

impl PatchLayout {
    /// Smooth height at a point given by [`Self::frac`]. Smooth curves overshoot next to steep
    /// slopes; between cells that are all land they stay above the lowest one, and between sea cells
    /// below the highest, so that no seas or islands appear that the world does not have.
    pub(super) fn sample_height(&self, field: &[f32], at: (f64, f64)) -> f32 {
        let height = self.sample(field, at, Sampling::Smooth);
        let (x, y) = (whole(at.0), whole(at.1));
        let around =
            [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| field[self.index(x + dx, y + dy)]);
        let lowest = around.iter().copied().fold(f32::INFINITY, f32::min);
        let highest = around.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        if lowest >= 0.0 {
            height.max(lowest)
        } else if highest < 0.0 {
            height.min(highest)
        } else {
            height
        }
    }
}

/// Weights of the four points around a gap, `t` of the way from the second to the third.
pub(super) fn catmull_rom_weights(t: f64) -> [f64; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [
        0.5 * (-t3 + 2.0 * t2 - t),
        1.0 + 0.5 * (3.0 * t3 - 5.0 * t2),
        0.5 * (-3.0 * t3 + 4.0 * t2 + t),
        0.5 * (t3 - t2),
    ]
}

/// Largest whole number that is not above `v`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "cell positions are far below isize::MAX"
)]
pub(super) const fn whole(v: f64) -> isize {
    v.floor() as isize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(center: (f64, f64), over_pole: bool) -> PatchLayout {
        let (lat, lon) = center;
        let corners =
            [(-3.0, -3.0), (3.0, 3.0)].map(|(a, b)| ((lat + a).clamp(-90.0, 90.0), lon + b));
        PatchLayout::around((360, 180), lon, corners.into_iter(), over_pole, 3)
    }

    #[test]
    fn patches_match_the_world_across_the_date_line_and_around_poles() {
        let world = Grid::from_par_fn(360, 180, |x, y| (y * 1_000 + x) as f32).expect("grid");
        for (center, over_pole) in [
            ((10.0, 20.0), false),
            ((-40.0, 179.5), false),
            ((5.0, -179.0), false),
            ((89.0, 0.0), true),
        ] {
            let patch = layout(center, over_pole);
            let field = patch.copy(&world);
            for (dlat, dlon) in [(0.0, 0.0), (0.7, 2.6), (-1.0, -2.9)] {
                let (lat, lon) = (center.0 + dlat, center.1 + dlon);
                let expected = world.nearest_cell(lat, lon);
                let at = patch.nearest(patch.frac(lat, lon));
                assert!((field[at] - *world.get(expected.0, expected.1)).abs() < 0.5);
            }
        }
    }

    #[test]
    fn steps_across_a_pole_arrive_on_its_other_side() {
        let patch = layout((90.0, 0.0), true);
        assert_eq!(patch.index(10, -1), patch.index(190, 0));
        assert_eq!(patch.index(200, -2), patch.index(20, 1));
    }

    #[test]
    fn smooth_sampling_passes_through_cells() {
        for t in [0.0, 0.3, 0.9] {
            assert!((catmull_rom_weights(t).iter().sum::<f64>() - 1.0).abs() < 1.0e-12);
        }
        assert!((catmull_rom_weights(0.0)[1] - 1.0).abs() < 1.0e-12);
    }
}
