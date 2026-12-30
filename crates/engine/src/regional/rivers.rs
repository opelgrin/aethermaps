//! Rivers of a region as lines, to be drawn smoothly at any zoom.

use std::collections::HashMap;

use crate::erosion::NO_RECEIVER;
use crate::grid::to_f32;

use super::discharge::Flow;
use super::terrain::Surface;
use super::water::Cover;

/// Discharge (`m³/s`) of the smallest rivers on cells of 1 km. A river needs a catchment many cells
/// wide to be told apart from its neighbours, so the limit grows with the size of the cells.
const FAINTEST_M3PS: f64 = 6.0;
/// Rounds of smoothing, which take the steps of the grid out of the lines.
const SMOOTHING_ROUNDS: u32 = 3;
/// Every how many cells a line keeps a point.
const POINT_SPACING: usize = 2;

/// A stretch of river from its source, or from where it enters the map, to its mouth.
#[derive(Debug, Clone, PartialEq)]
pub struct RiverLine {
    /// Map position (`m` east and north of the centre) and discharge (`m³/s`), going downstream.
    /// Rivers that cross the edge of the map end just outside of it.
    pub points: Vec<[f32; 3]>,
}

/// Rivers of a finished surface within the frame, whose cells start after `border` and number
/// `(w, h)`.
pub(super) struct RiverMap<'a> {
    pub(super) surface: &'a Surface,
    pub(super) flow: &'a Flow,
    pub(super) border: (usize, usize),
    pub(super) size: (usize, usize),
}

impl RiverMap<'_> {
    /// All rivers. Where two meet, the larger one goes on and the other ends on its line.
    pub(super) fn lines(&self) -> Vec<RiverLine> {
        let faintest = self.faintest_m3ps();
        let rivers: Vec<usize> = self
            .flow
            .network
            .order
            .iter()
            .rev()
            .map(|&cell| cell as usize)
            .filter(|&cell| self.discharge(cell) >= faintest && self.is_river(cell))
            .collect();
        // The largest river that flows into each cell.
        let mut feeder: HashMap<usize, usize> = HashMap::new();
        for &cell in &rivers {
            if let Some(next) = self.downstream(cell) {
                let largest = feeder.entry(next).or_insert(cell);
                if self.discharge(cell) > self.discharge(*largest) {
                    *largest = cell;
                }
            }
        }
        // Lines from the sea upwards, so that a river finds the smooth place of the one it joins.
        let mut place: HashMap<usize, [f64; 2]> = HashMap::with_capacity(rivers.len());
        let mut lines = Vec::new();
        for &mouth in &rivers {
            let next = self.downstream(mouth);
            let joins_river = next.is_some_and(|next| place.contains_key(&next));
            if joins_river && next.and_then(|next| feeder.get(&next)) == Some(&mouth) {
                continue;
            }
            let mut cells = vec![mouth];
            let mut top = mouth;
            while let Some(&above) = feeder.get(&top) {
                cells.push(above);
                top = above;
            }
            cells.reverse();
            lines.push(self.line(&cells, next, faintest, &mut place));
        }
        lines
    }

    /// Line through `cells`, from the lake above them if there is one to the cell `next` below.
    fn line(
        &self,
        cells: &[usize],
        next: Option<usize>,
        faintest: f64,
        place: &mut HashMap<usize, [f64; 2]>,
    ) -> RiverLine {
        let source = self.lake_above(cells[0], faintest);
        let mut at: Vec<[f64; 2]> = source
            .iter()
            .chain(cells)
            .map(|&cell| self.center_m(cell))
            .collect();
        at.extend(next.map(|next| {
            place
                .get(&next)
                .copied()
                .unwrap_or_else(|| self.center_m(next))
        }));
        for _ in 0..SMOOTHING_ROUNDS {
            smooth(&mut at);
        }
        let first = usize::from(source.is_some());
        place.extend(cells.iter().copied().zip(at.iter().skip(first).copied()));

        let last = at.len() - 1;
        let discharge =
            |i: usize| self.discharge(cells[i.saturating_sub(first).min(cells.len() - 1)]);
        let points = (0..=last)
            .filter(|i| i.is_multiple_of(POINT_SPACING) || *i == last)
            .map(|i| [to_f32(at[i][0]), to_f32(at[i][1]), to_f32(discharge(i))])
            .collect();
        RiverLine { points }
    }

    fn faintest_m3ps(&self) -> f64 {
        FAINTEST_M3PS * (self.surface.grid.cell_m * 1.0e-3).powf(1.5)
    }

    fn discharge(&self, cell: usize) -> f64 {
        self.flow.discharge_m3ps[cell]
    }

    fn downstream(&self, cell: usize) -> Option<usize> {
        let next = self.flow.network.receiver[cell];
        (next != NO_RECEIVER).then_some(next as usize)
    }

    fn center_m(&self, cell: usize) -> [f64; 2] {
        let grid = &self.surface.grid;
        let (east_m, north_m) = grid.center_m(cell % grid.w, cell / grid.w);
        [east_m, north_m]
    }

    /// Whether a river runs over a cell in the frame or right beside it.
    fn is_river(&self, cell: usize) -> bool {
        let w = self.surface.grid.w;
        let near = |i: usize, border: usize, n: usize| i + 1 >= border && i <= border + n;
        near(cell % w, self.border.0, self.size.0)
            && near(cell / w, self.border.1, self.size.1)
            && Cover::has_rivers(self.surface.waters.cover[cell] as u8)
    }

    /// Lake whose outlet is `cell`.
    fn lake_above(&self, cell: usize, faintest: f64) -> Option<usize> {
        let mut lake = None;
        self.surface.geom.for_each_neighbor(cell, |n, _| {
            if self.surface.waters.cover[n] == Cover::Lake
                && self.downstream(n) == Some(cell)
                && self.discharge(n) >= faintest
            {
                lake = Some(n);
            }
        });
        lake
    }
}

/// Moves every point but the first and last towards the middle of its neighbours.
fn smooth(at: &mut [[f64; 2]]) {
    let mut before = at[0];
    for i in 1..at.len().saturating_sub(1) {
        let here = at[i];
        at[i] = [0, 1].map(|k| 0.25 * before[k] + 0.5 * here[k] + 0.25 * at[i + 1][k]);
        before = here;
    }
}
