//! Cells and steps that travellers move by: sixteen directions over the globe, poles included.

use std::collections::{BTreeMap, BTreeSet};

use rayon::prelude::*;

use crate::erosion::D8Geometry;
use crate::grid::{EARTH_RADIUS_KM, Grid, lat_deg_for_row, to_f32};
use crate::math::cell_u32;
use crate::regional::Projection;

/// Smallest angle (`rad`) between a long step and the short ones, so that every long step adds a
/// direction. It only matters where rows of different cell counts meet; elsewhere the closest pair
/// is 16° apart.
const LEAST_TURN_RAD: f64 = 0.2;

/// How a step leaves its cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StepKind {
    /// Through a shared edge. `via` holds the cell itself.
    Side,
    /// Through a shared corner. `via` holds the two other cells at that corner.
    Corner,
    /// Across the two cells in `via`, in order, spending a quarter of the way in each cell.
    Long,
}

/// A straight step from one cell to another.
#[derive(Debug, Clone, Copy)]
pub(super) struct Step {
    pub(super) to: u32,
    pub(super) via: [u32; 2],
    pub(super) km: f32,
    pub(super) kind: StepKind,
}

/// Column and row offsets of the sixteen steps between rows with equally many cells.
pub(super) const OFFSETS: [(isize, isize); 16] = [
    (0, -1),
    (1, 0),
    (0, 1),
    (-1, 0),
    (1, -1),
    (1, 1),
    (-1, 1),
    (-1, -1),
    (1, -2),
    (2, -1),
    (2, 1),
    (1, 2),
    (-1, 2),
    (-2, 1),
    (-2, -1),
    (-1, -2),
];

/// Steps of the cells in one row.
enum RowSteps {
    /// All rows within reach have equally many cells: lengths (`km`) of [`OFFSETS`].
    Regular([f32; 16]),
    /// Steps listed cell by cell; the first index counts from the start of the row.
    Listed(Vec<Vec<Step>>),
}

/// Underlying topology and coordinate mapping of a [`TravelGrid`].
enum GridKind {
    /// Wrapping spherical raster with merged polar rows.
    Globe {
        rows: Vec<RowSteps>,
        /// Sine and cosine of the latitude of each row.
        lat: Vec<(f64, f64)>,
    },
    /// Flat open-edge equal-area map in metres (Lambert azimuthal projection).
    Planar {
        projection: Projection,
        cell_m: f64,
        west_m: f64,
        north_m: f64,
        /// Step lengths (`km`) for [`OFFSETS`].
        lengths_km: [f32; 16],
    },
}

/// The cells of [`D8Geometry`] with the steps between them.
///
/// Every step can be taken back: it has the same length and crosses the same cells both ways.
pub(super) struct TravelGrid {
    pub(super) geom: D8Geometry,
    kind: GridKind,
}

impl TravelGrid {
    pub(super) fn globe(raster: &Grid<f32>) -> Self {
        let geom = D8Geometry::from_grid(raster);
        let h = geom.h;
        let lat = (0..h)
            .map(|y| lat_deg_for_row(y, h).to_radians().sin_cos())
            .collect();
        let mut grid = Self {
            geom,
            kind: GridKind::Globe {
                rows: Vec::new(),
                lat,
            },
        };
        let rows: Vec<RowSteps> = (0..h)
            .into_par_iter()
            .map(|y| {
                if grid.is_regular(y) {
                    RowSteps::Regular(grid.regular_lengths(y))
                } else {
                    let (start, count) = grid.geom.row_span(y);
                    RowSteps::Listed((start..start + count).map(|c| grid.list_steps(c)).collect())
                }
            })
            .collect();
        if let GridKind::Globe { rows: slot, .. } = &mut grid.kind {
            *slot = rows;
        }
        grid.make_mutual();
        grid
    }

    /// Flat open-edge grid of `w × h` square cells (`cell_m` wide), centred on `projection`.
    pub(super) fn planar(w: usize, h: usize, cell_m: f64, projection: Projection) -> Self {
        let geom = D8Geometry::planar(w, h, cell_m);
        let lengths_km =
            OFFSETS.map(|(dx, dy)| to_f32((dx as f64).hypot(dy as f64) * cell_m * 1.0e-3));
        Self {
            geom,
            kind: GridKind::Planar {
                projection,
                cell_m,
                west_m: -0.5 * w as f64 * cell_m,
                north_m: 0.5 * h as f64 * cell_m,
                lengths_km,
            },
        }
    }

    /// Moves the top-left corner of a planar grid to `(west, north)` (`m` from the frame centre), for
    /// a grid that does not cover its map to the last column and row.
    pub(super) const fn with_corner_m(mut self, (west, north): (f64, f64)) -> Self {
        if let GridKind::Planar {
            west_m, north_m, ..
        } = &mut self.kind
        {
            (*west_m, *north_m) = (west, north);
        }
        self
    }

    pub(super) const fn cell_m(&self) -> Option<f64> {
        match self.kind {
            GridKind::Planar { cell_m, .. } => Some(cell_m),
            GridKind::Globe { .. } => None,
        }
    }

    /// Flat index deltas matching [`OFFSETS`] on a planar grid, or `None` on a globe.
    pub(super) const fn planar_deltas(&self) -> Option<[isize; 16]> {
        match self.kind {
            GridKind::Planar { .. } => {
                let w = self.geom.w.cast_signed();
                let mut deltas = [0_isize; 16];
                let mut i = 0;
                while i < 16 {
                    let (dx, dy) = OFFSETS[i];
                    deltas[i] = dy * w + dx;
                    i += 1;
                }
                Some(deltas)
            }
            GridKind::Globe { .. } => None,
        }
    }

    /// Calls `visit(offset_index, step)` for every valid planar step leaving `cell`.
    #[inline]
    pub(super) fn for_each_planar_step(&self, cell: usize, mut visit: impl FnMut(usize, Step)) {
        let GridKind::Planar { lengths_km, .. } = &self.kind else {
            return;
        };
        let (w, h) = (self.geom.w.cast_signed(), self.geom.h.cast_signed());
        let (cx, cy) = (
            (cell % self.geom.w).cast_signed(),
            (cell / self.geom.w).cast_signed(),
        );
        let at = |dx: isize, dy: isize| cell_u32(((cy + dy) * w + (cx + dx)).cast_unsigned());
        for (i, (&(dx, dy), &km)) in OFFSETS.iter().zip(lengths_km).enumerate() {
            let (nx, ny) = (cx + dx, cy + dy);
            if nx < 0 || ny < 0 || nx >= w || ny >= h {
                continue;
            }
            visit(i, regular_step(cell, i, (dx, dy), km, at));
        }
    }

    /// Centre of `cell` on a planar grid (`m` east and north of the frame centre).
    #[inline]
    pub(super) fn cell_center_m(&self, cell: usize) -> Option<(f64, f64)> {
        match self.kind {
            GridKind::Planar {
                cell_m,
                west_m,
                north_m,
                ..
            } => {
                let (x, y) = (cell % self.geom.w, cell / self.geom.w);
                Some((
                    west_m + (x as f64 + 0.5) * cell_m,
                    north_m - (y as f64 + 0.5) * cell_m,
                ))
            }
            GridKind::Globe { .. } => None,
        }
    }

    /// Planar cell containing `(east_m, north_m)`, or `None` if outside bounds or spherical.
    #[inline]
    pub(super) fn cell_at_map(&self, east_m: f64, north_m: f64) -> Option<usize> {
        let GridKind::Planar {
            cell_m,
            west_m,
            north_m: top_m,
            ..
        } = self.kind
        else {
            return None;
        };
        let fx = (east_m - west_m) / cell_m;
        let fy = (top_m - north_m) / cell_m;
        if fx < 0.0 || fy < 0.0 || fx >= self.geom.w as f64 || fy >= self.geom.h as f64 {
            return None;
        }
        let x = floor_index(fx, self.geom.w);
        let y = floor_index(fy, self.geom.h);
        Some(y * self.geom.w + x)
    }

    /// Planar cell containing `(east_m, north_m)`, or the closest one to a point beyond the edges.
    /// `None` on a globe.
    pub(super) fn cell_near_map(&self, east_m: f64, north_m: f64) -> Option<usize> {
        let GridKind::Planar {
            cell_m,
            west_m,
            north_m: top_m,
            ..
        } = self.kind
        else {
            return None;
        };
        let x = floor_index((east_m - west_m) / cell_m, self.geom.w);
        let y = floor_index((top_m - north_m) / cell_m, self.geom.h);
        Some(y * self.geom.w + x)
    }

    pub(super) const fn len(&self) -> usize {
        self.geom.cell_count()
    }

    /// Area of `cell` (`km²`).
    #[inline]
    pub(super) fn area_km2(&self, cell: usize) -> f64 {
        self.geom.cell_area_m2(cell) * 1.0e-6
    }

    /// Center of `cell` on the unit sphere.
    #[inline]
    pub(super) fn unit(&self, cell: usize) -> [f64; 3] {
        match &self.kind {
            GridKind::Globe { lat, .. } => {
                let y = self.geom.row_of(cell);
                let (sin_lat, cos_lat) = lat[y];
                let (sin_lon, cos_lon) = self.lon_deg(cell).to_radians().sin_cos();
                [cos_lat * cos_lon, cos_lat * sin_lon, sin_lat]
            }
            GridKind::Planar { projection, .. } => {
                let (east_m, north_m) = self.cell_center_m(cell).unwrap_or_default();
                projection.to_globe(east_m, north_m)
            }
        }
    }

    fn lon_deg(&self, cell: usize) -> f64 {
        let (start, count) = self.geom.row_span(self.geom.row_of(cell));
        ((cell - start) as f64 + 0.5) * 360.0 / count as f64 - 180.0
    }

    /// Latitude and longitude of the center of `cell` (`deg`).
    pub(super) fn lat_lon_deg(&self, cell: usize) -> (f64, f64) {
        match self.kind {
            GridKind::Globe { .. } => {
                let lat_deg = lat_deg_for_row(self.geom.row_of(cell), self.geom.h);
                (lat_deg, self.lon_deg(cell))
            }
            GridKind::Planar { .. } => lat_lon_deg_at(self.unit(cell)),
        }
    }

    /// Distance between two cells (`km`): great-circle on a globe, Euclidean on a planar map.
    #[inline]
    pub(super) fn distance_km(&self, a: usize, b: usize) -> f64 {
        match self.kind {
            GridKind::Globe { .. } => great_circle_km(self.unit(a), self.unit(b)),
            GridKind::Planar { cell_m, .. } => {
                let w = self.geom.w;
                let dx = (a % w) as f64 - (b % w) as f64;
                let dy = (a / w) as f64 - (b / w) as f64;
                #[expect(
                    clippy::imprecise_flops,
                    reason = "planar grid coordinates are bounded (<= 4096) so sum-of-squares cannot overflow or underflow and avoids libm hypot"
                )]
                let cells = (dx * dx + dy * dy).sqrt();
                cells * cell_m * 1.0e-3
            }
        }
    }

    /// Distance between two cells with these centers on the unit sphere (`km`), or `None` if it is
    /// certainly more than `max_km`. This is much cheaper than [`Self::distance_km`] for cells far
    /// apart on a globe or planar map.
    #[inline]
    pub(super) fn distance_within_km(
        &self,
        (a, unit_a): (usize, [f64; 3]),
        (b, unit_b): (usize, [f64; 3]),
        max_km: f64,
    ) -> Option<f64> {
        match self.kind {
            GridKind::Globe { .. } => {
                // The straight line through the globe is shorter than the way around it.
                let squares = [0, 1, 2].map(|i| (unit_a[i] - unit_b[i]).powi(2));
                let most = max_km / EARTH_RADIUS_KM;
                (squares.iter().sum::<f64>() <= most * most)
                    .then(|| great_circle_km(unit_a, unit_b))
            }
            GridKind::Planar { cell_m, .. } => {
                let w = self.geom.w;
                let dx = (a % w) as f64 - (b % w) as f64;
                let dy = (a / w) as f64 - (b / w) as f64;
                let dist_sq = dx * dx + dy * dy;
                let max_cells = max_km * 1.0e3 / cell_m;
                (dist_sq <= max_cells * max_cells).then(|| dist_sq.sqrt() * cell_m * 1.0e-3)
            }
        }
    }

    /// Cell that contains a point of the unit sphere (clamped to bounds on a planar map).
    pub(super) fn cell_containing(&self, p: [f64; 3]) -> usize {
        match self.kind {
            GridKind::Globe { .. } => {
                let north = 0.5 - p[2].clamp(-1.0, 1.0).asin() / std::f64::consts::PI;
                let y = floor_index(north * self.geom.h as f64, self.geom.h);
                let (start, count) = self.geom.row_span(y);
                let east = p[1].atan2(p[0]) / std::f64::consts::TAU + 0.5;
                start + floor_index(east * count as f64, count)
            }
            GridKind::Planar { projection, .. } => {
                let (east_m, north_m) = projection.to_map(p);
                self.cell_near_map(east_m, north_m).unwrap_or_default()
            }
        }
    }

    /// Calls `visit` with every step that leaves `cell`.
    #[inline]
    pub(super) fn for_each_step(&self, cell: usize, mut visit: impl FnMut(Step)) {
        match &self.kind {
            GridKind::Globe { rows, .. } => {
                let y = self.geom.row_of(cell);
                let (start, count) = self.geom.row_span(y);
                let k = cell - start;
                let lengths = match &rows[y] {
                    RowSteps::Listed(steps) => return steps[k].iter().copied().for_each(visit),
                    RowSteps::Regular(lengths) => lengths,
                };
                let at = |dx: isize, dy: isize| {
                    let mut x = k.cast_signed() + dx;
                    let count = count.cast_signed();
                    if x < 0 {
                        x += count;
                    } else if x >= count {
                        x -= count;
                    }
                    cell_u32((start.cast_signed() + dy * count + x).cast_unsigned())
                };
                for (i, (&(dx, dy), &km)) in OFFSETS.iter().zip(lengths).enumerate() {
                    visit(regular_step(cell, i, (dx, dy), km, at));
                }
            }
            GridKind::Planar { lengths_km, .. } => {
                let (w, h) = (self.geom.w.cast_signed(), self.geom.h.cast_signed());
                let (cx, cy) = (
                    (cell % self.geom.w).cast_signed(),
                    (cell / self.geom.w).cast_signed(),
                );
                let at =
                    |dx: isize, dy: isize| cell_u32(((cy + dy) * w + (cx + dx)).cast_unsigned());
                for (i, (&(dx, dy), &km)) in OFFSETS.iter().zip(lengths_km).enumerate() {
                    let (nx, ny) = (cx + dx, cy + dy);
                    if nx < 0 || ny < 0 || nx >= w || ny >= h {
                        continue;
                    }
                    visit(regular_step(cell, i, (dx, dy), km, at));
                }
            }
        }
    }

    /// Whether all rows within two of row `y` have as many cells as it does.
    fn is_regular(&self, y: usize) -> bool {
        let count = self.geom.row_span(y).1;
        y >= 2
            && y + 2 < self.geom.h
            && count > 4
            && (y - 2..=y + 2).all(|other| self.geom.row_span(other).1 == count)
    }

    fn regular_lengths(&self, y: usize) -> [f32; 16] {
        let (start, count) = self.geom.row_span(y);
        OFFSETS.map(|(dx, dy)| {
            let to = (start + 2).cast_signed() + dy * count.cast_signed() + dx;
            to_f32(self.distance_km(start + 2, to.cast_unsigned()))
        })
    }

    /// Steps of a cell whose surroundings are not a regular raster.
    fn list_steps(&self, cell: usize) -> Vec<Step> {
        let near = self.touching(cell);
        let from = self.unit(cell);
        let step = |to: usize, via: [usize; 2], kind| Step {
            to: cell_u32(to),
            via: via.map(cell_u32),
            km: to_f32(great_circle_km(from, self.unit(to))),
            kind,
        };
        let mut steps: Vec<Step> = Vec::new();
        for &(to, by_side) in &near {
            let corner: Vec<usize> = near
                .iter()
                .filter(|&&(v, side)| side && v != to && self.shares_side(v, to))
                .map(|&(v, _)| v)
                .collect();
            steps.push(match corner[..] {
                [a, b, ..] if !by_side => step(to, [a, b], StepKind::Corner),
                _ => step(to, [cell; 2], StepKind::Side),
            });
        }
        let beyond: BTreeSet<usize> = near
            .iter()
            .flat_map(|&(n, _)| self.touching(n))
            .map(|(n, _)| n)
            .filter(|n| *n != cell && near.iter().all(|(m, _)| m != n))
            .collect();
        for to in beyond {
            let target = self.unit(to);
            let is_new_way = near
                .iter()
                .all(|&(n, _)| angle_rad(from, target, self.unit(n)) >= LEAST_TURN_RAD);
            if is_new_way {
                // The middle of the second and third quarter of the way.
                let via = [0.375, 0.625].map(|t| self.cell_containing(mix(from, target, t)));
                steps.push(step(to, via, StepKind::Long));
            }
        }
        steps
    }

    /// Cells that touch `cell`, and whether they share a side. All cells around a pole touch.
    fn touching(&self, cell: usize) -> Vec<(usize, bool)> {
        let mut near = BTreeMap::new();
        self.geom.for_each_neighbor(cell, |n, _| {
            near.insert(n, self.shares_side(cell, n));
        });
        let y = self.geom.row_of(cell);
        if y == 0 || y + 1 == self.geom.h {
            let (start, count) = self.geom.row_span(y);
            for n in (start..start + count).filter(|&n| n != cell) {
                near.insert(n, true);
            }
        }
        near.into_iter().collect()
    }

    /// Whether two touching cells share more than a corner.
    fn shares_side(&self, a: usize, b: usize) -> bool {
        let (ya, yb) = (self.geom.row_of(a), self.geom.row_of(b));
        let ((start_a, count_a), (start_b, count_b)) =
            (self.geom.row_span(ya), self.geom.row_span(yb));
        let (ka, kb) = (a - start_a, b - start_b);
        if ya == yb {
            let apart = ka.abs_diff(kb);
            return apart == 1 || apart + 1 == count_a;
        }
        ya.abs_diff(yb) == 1
            && ka * count_b < (kb + 1) * count_a
            && kb * count_a < (ka + 1) * count_b
    }

    /// Makes long steps of listed cells mutual, so that every way can be travelled back.
    fn make_mutual(&mut self) {
        let GridKind::Globe { rows, .. } = &self.kind else {
            return;
        };
        let mut long: Vec<(usize, Step)> = Vec::new();
        for (y, row) in rows.iter().enumerate() {
            let RowSteps::Listed(cells) = row else {
                continue;
            };
            let start = self.geom.row_span(y).0;
            for (k, steps) in cells.iter().enumerate() {
                let kept = steps.iter().filter(|s| s.kind == StepKind::Long);
                long.extend(kept.map(|&s| (start + k, s)));
            }
        }
        let mut missing = Vec::new();
        let mut one_way = BTreeSet::new();
        for (from, step) in long {
            let to = step.to as usize;
            let mut found = false;
            self.for_each_step(to, |back| found |= back.to as usize == from);
            if found {
                continue;
            }
            let y = self.geom.row_of(to);
            let is_regular = matches!(
                &self.kind,
                GridKind::Globe { rows, .. } if matches!(rows[y], RowSteps::Regular(_))
            );
            if is_regular {
                one_way.insert((from, to));
            } else {
                let back = Step {
                    to: cell_u32(from),
                    via: [step.via[1], step.via[0]],
                    ..step
                };
                missing.push((to, back));
            }
        }
        for (from, to) in one_way {
            if let Some(steps) = self.listed_mut(from) {
                steps.retain(|s| s.to as usize != to);
            }
        }
        for (from, step) in missing {
            if let Some(steps) = self.listed_mut(from) {
                steps.push(step);
            }
        }
    }

    fn listed_mut(&mut self, cell: usize) -> Option<&mut Vec<Step>> {
        let y = self.geom.row_of(cell);
        let start = self.geom.row_span(y).0;
        match &mut self.kind {
            GridKind::Globe { rows, .. } => match &mut rows[y] {
                RowSteps::Listed(cells) => cells.get_mut(cell - start),
                RowSteps::Regular(_) => None,
            },
            GridKind::Planar { .. } => None,
        }
    }
}

/// The step from `cell` at index `i` of [`OFFSETS`], where `at(dx, dy)` finds the cells around it.
#[inline]
fn regular_step(
    cell: usize,
    i: usize,
    (dx, dy): (isize, isize),
    km: f32,
    at: impl Fn(isize, isize) -> u32,
) -> Step {
    let (kind, via) = match i {
        0..4 => (StepKind::Side, [cell_u32(cell); 2]),
        4..8 => (StepKind::Corner, [at(dx, 0), at(0, dy)]),
        _ if dx.abs() == 2 => {
            let half = dx / 2;
            (StepKind::Long, [at(half, 0), at(half, dy)])
        }
        _ => {
            let half = dy / 2;
            (StepKind::Long, [at(0, half), at(dx, half)])
        }
    };
    Step {
        to: at(dx, dy),
        via,
        km,
        kind,
    }
}

/// Point of the unit sphere at a latitude and longitude (`deg`).
pub(super) fn unit_at((lat_deg, lon_deg): (f64, f64)) -> [f64; 3] {
    let (sin_lat, cos_lat) = lat_deg.to_radians().sin_cos();
    let (sin_lon, cos_lon) = lon_deg.to_radians().sin_cos();
    [cos_lat * cos_lon, cos_lat * sin_lon, sin_lat]
}

/// Latitude and longitude (`deg`) of a point of the unit sphere.
pub(super) fn lat_lon_deg_at([x, y, z]: [f64; 3]) -> (f64, f64) {
    (
        z.clamp(-1.0, 1.0).asin().to_degrees(),
        y.atan2(x).to_degrees(),
    )
}

pub(super) fn great_circle_km(a: [f64; 3], b: [f64; 3]) -> f64 {
    let chord = (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2]);
    2.0 * (0.5 * chord).min(1.0).asin() * EARTH_RADIUS_KM
}

/// Point a share `t` of the way from `a` to `b`, which are close to each other.
pub(super) fn mix(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    let p = [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
    let norm = p[0].hypot(p[1]).hypot(p[2]).max(f64::MIN_POSITIVE);
    p.map(|v| v / norm)
}

/// Angle at `from` between the ways to two close points.
fn angle_rad(from: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let to_a = [0, 1, 2].map(|i| a[i] - from[i]);
    let to_b = [0, 1, 2].map(|i| b[i] - from[i]);
    let dot = |u: [f64; 3], v: [f64; 3]| u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
    let norms = (dot(to_a, to_a) * dot(to_b, to_b)).sqrt();
    (dot(to_a, to_b) / norms).clamp(-1.0, 1.0).acos()
}

/// Index of the cell at `position` in a row of `count` cells.
pub(super) fn floor_index(position: f64, count: usize) -> usize {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the position is clamped to the row"
    )]
    let index = position.max(0.0) as usize;
    index.min(count - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_step_can_be_taken_back() {
        let grid = TravelGrid::globe(&Grid::new(128, 64, 0.0_f32).unwrap());
        for cell in 0..grid.len() {
            grid.for_each_step(cell, |step| {
                let mut back = None;
                grid.for_each_step(step.to as usize, |s| {
                    if s.to as usize == cell {
                        back = Some(s);
                    }
                });
                let back = back.unwrap_or_else(|| panic!("no way back to {cell}"));
                assert_eq!(back.kind, step.kind);
                assert!((back.km - step.km).abs() < 0.01 * step.km);
                if step.kind != StepKind::Side {
                    let sorted = |mut via: [u32; 2]| {
                        via.sort_unstable();
                        via
                    };
                    assert_eq!(sorted(back.via), sorted(step.via));
                }
            });
        }
    }

    #[test]
    fn every_planar_step_can_be_taken_back() {
        let grid = TravelGrid::planar(24, 18, 1_000.0, Projection::new(35.0, 10.0));
        assert!(grid.cell_m().is_some());
        assert_eq!(grid.len(), 24 * 18);
        assert!((grid.area_km2(0) - 1.0).abs() < 1e-6);
        for cell in 0..grid.len() {
            let center = grid.cell_center_m(cell).unwrap();
            assert_eq!(grid.cell_at_map(center.0, center.1), Some(cell));
            assert_eq!(grid.cell_containing(grid.unit(cell)), cell);
            grid.for_each_step(cell, |step| {
                let mut back = None;
                grid.for_each_step(step.to as usize, |s| {
                    if s.to as usize == cell {
                        back = Some(s);
                    }
                });
                let back = back.unwrap_or_else(|| panic!("no way back to {cell}"));
                assert_eq!(back.kind, step.kind);
                assert!((back.km - step.km).abs() < 1e-4);
                if step.kind != StepKind::Side {
                    let sorted = |mut via: [u32; 2]| {
                        via.sort_unstable();
                        via
                    };
                    assert_eq!(sorted(back.via), sorted(step.via));
                }
            });
        }
    }
}
