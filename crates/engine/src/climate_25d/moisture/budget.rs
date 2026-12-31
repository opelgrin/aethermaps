//! Rain budget of the edit-grid orographic modulation.
//!
//! The sim-grid moisture balance already decides how much rain a mountain region receives,
//! including its broad slopes. The edit-grid modulation only decides where inside that region it
//! falls, so windward gains must not exceed what the lee slopes and rain shadows give up. Shadows over
//! the sea count as well, so an island can have more rain than the sea around it.
//!
//! Only the gains are scaled back: flat land and shadows keep their own factor. Where shadows
//! remove more than the windward side gains, the difference stays in the air as vapour; raining it
//! out next to the shadow would draw a wet band on the plains behind every range.

use rayon::prelude::*;

use crate::climate::{MONTHS_PER_YEAR, OrographicDownscaleParams, into_monthly};
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};

use super::config::{
    OROG_BUDGET_NODE_SPACING_DEG, OROG_BUDGET_SAMPLE_SPACING_M, OROG_SHADOW_TAPER_END_M,
};
use super::orography::{
    OrographicColumn, OrographicContext, OrographicFields, OrographicRow, orographic_factor,
};

/// Scales (`0..=1`) applied to the windward rain gains of the edit grid so that the orographic
/// modulation never adds rain to a region, one grid per month (`0..12`).
///
/// Gains and losses are summed onto the grid nodes with the same weights that later interpolate the
/// scale. Those weights add up to `1` in every cell, so the gains cannot exceed the losses,
/// while the scale stays continuous (no visible cell edges).
#[derive(Debug, Clone, PartialEq)]
pub struct OrographicBudget {
    monthly_scale: [Grid<f32>; MONTHS_PER_YEAR],
    blocks: SampleBlocks,
}

impl OrographicBudget {
    /// Balances all 12 months of `fields_for_month` in one go.
    pub(crate) fn new<'a>(
        fields_for_month: impl Fn(usize) -> OrographicFields<'a>,
        params: &OrographicDownscaleParams,
    ) -> Result<Self, EngineError> {
        let pass = BudgetPass::new(&fields_for_month(0), params)?;
        let scales = (0..MONTHS_PER_YEAR)
            .map(|month| pass.scale(&fields_for_month(month)))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            monthly_scale: into_monthly(scales)?,
            blocks: pass.blocks,
        })
    }

    /// Whether an edit-grid cell lies at sea, out of reach of any land, where the modulation leaves
    /// the synoptic rain as it is.
    #[inline]
    pub(crate) fn is_open_sea(&self, x: usize, y: usize) -> bool {
        self.blocks.at(x, y) == BlockSampling::Skip
    }

    /// Scale grid of `month` (`0..12`).
    pub(crate) const fn month(&self, month: usize) -> &Grid<f32> {
        &self.monthly_scale[month]
    }
}

/// Computes one month's scale grid; see [`OrographicBudget`].
pub(super) fn orographic_budget_scale(
    fields: &OrographicFields<'_>,
    params: &OrographicDownscaleParams,
) -> Result<Grid<f32>, EngineError> {
    BudgetPass::new(fields, params)?.scale(fields)
}

/// Area-weighted rain (`mm·m²`) that the modulation adds and removes around one grid node.
#[derive(Clone, Copy, Default)]
struct NodeRain {
    gained: f64,
    lost: f64,
}

impl NodeRain {
    fn add(&mut self, weight: f64, other: Self) {
        self.gained += weight * other.gained;
        self.lost += weight * other.lost;
    }

    /// Share of the gains that the losses pay for.
    fn gain_scale(self) -> f64 {
        if self.gained > 0.0 {
            (self.lost / self.gained).min(1.0)
        } else {
            1.0
        }
    }
}

/// Terrain sampling shared by the balances of all months.
struct BudgetPass {
    ctx: OrographicContext,
    nodes: Grid<f32>,
    columns: Vec<OrographicColumn>,
    blocks: SampleBlocks,
}

impl BudgetPass {
    fn new(
        fields: &OrographicFields<'_>,
        params: &OrographicDownscaleParams,
    ) -> Result<Self, EngineError> {
        let elev = fields.edit_effective_elev_m;
        let nodes = budget_nodes()?;
        let columns = (0..elev.width())
            .map(|x| OrographicColumn::new(fields.precip_synoptic_mm, &nodes, elev.lon_deg(x)))
            .collect();
        Ok(Self {
            ctx: OrographicContext::for_edit_grid(elev, *params),
            nodes,
            columns,
            blocks: SampleBlocks::new(elev),
        })
    }

    fn scale(&self, fields: &OrographicFields<'_>) -> Result<Grid<f32>, EngineError> {
        // Each edit row only reaches two node rows; merging them in order keeps the sums
        // independent of thread scheduling.
        let rows: Vec<_> = (0..fields.edit_effective_elev_m.height())
            .into_par_iter()
            .map(|y| self.sum_edit_row(fields, y))
            .collect();
        let mut totals = vec![NodeRain::default(); self.nodes.len()];
        for (row_starts, partial) in rows {
            for (start, node_row) in row_starts.into_iter().zip(partial) {
                for (total, node) in totals[start..].iter_mut().zip(node_row) {
                    total.add(1.0, node);
                }
            }
        }
        let width = self.nodes.width();
        let scale = totals
            .chunks_exact(width)
            .enumerate()
            .flat_map(|(y, row)| widened_row_scale(row, self.nodes.lat_deg(y)))
            .collect();
        Grid::from_vec(width, self.nodes.height(), scale)
    }

    /// Sums the rain moved in edit row `y` onto the two node rows around it, returned with the
    /// index of each node row's first cell.
    fn sum_edit_row(
        &self,
        fields: &OrographicFields<'_>,
        y: usize,
    ) -> ([usize; 2], [Vec<NodeRain>; 2]) {
        let elev = fields.edit_effective_elev_m;
        let row = OrographicRow::new(fields.precip_synoptic_mm, &self.nodes, elev.lat_deg(y));
        let node_y = row.budget_y;
        let area_m2 = elev.cell_area_m2(y);
        let mut sums = [(); 2].map(|()| vec![NodeRain::default(); self.nodes.width()]);
        self.blocks.for_each_sample(y, |x, cells| {
            let elev_m = f64::from(*elev.get(x, y));
            let column = self.columns[x];
            let cell = row.cell(column, elev_m);
            let synoptic = f64::from(fields.precip_synoptic_mm.sample_stencil(cell.sim_stencil));
            let change = synoptic * (orographic_factor(fields, cell, &self.ctx) - 1.0);
            let rain = NodeRain {
                gained: change.max(0.0),
                lost: (-change).max(0.0),
            };
            let node_x = column.budget_x;
            for (sum, wy) in sums.iter_mut().zip([1.0 - node_y.ty, node_y.ty]) {
                let weight = area_m2 * cells * wy;
                sum[node_x.wx0].add(weight * (1.0 - node_x.tx), rain);
                sum[node_x.wx1].add(weight * node_x.tx, rain);
            }
        });
        ([node_y.row0, node_y.row1], sums)
    }
}

/// Empty grid with the node layout of every scale grid.
fn budget_nodes() -> Result<Grid<f32>, EngineError> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small positive ratio of angles"
    )]
    let height = (180.0 / OROG_BUDGET_NODE_SPACING_DEG).round() as usize;
    Grid::new(2 * height, height, 1.0)
}

/// Gain scale at each node of a row at `lat_deg`, balanced over the same east-west distance as at
/// the equator.
///
/// Nodes crowd together toward the poles, so the row is shared out over fewer, evenly spaced nodes
/// and the result is interpolated back with the same weights, which keeps the balance exact.
/// Their number is even, so that opposite sides of the globe are treated alike.
fn widened_row_scale(row: &[NodeRain], lat_deg: f64) -> Vec<f32> {
    let width = row.len() as f64;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "non-negative and at most the row width"
    )]
    let count = 2 * ((width / 2.0 * lat_deg.to_radians().cos()).round() as usize).max(1);
    // The two wide nodes around node `x`, and the weight of the second.
    let around = |x: usize| {
        let pos = (x as f64 + 0.5) * count as f64 / width + count as f64 - 0.5;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "`pos` is non-negative and below twice the row width"
        )]
        let west = pos as usize;
        (west % count, (west + 1) % count, pos.fract())
    };

    let mut wide = vec![NodeRain::default(); count];
    for (x, &node) in row.iter().enumerate() {
        let (west, east, t) = around(x);
        wide[west].add(1.0 - t, node);
        wide[east].add(t, node);
    }
    (0..row.len())
        .map(|x| {
            let (west, east, t) = around(x);
            to_f32((1.0 - t) * wide[west].gain_scale() + t * wide[east].gain_scale())
        })
        .collect()
}

/// How the cells of one square block of the edit grid are sampled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockSampling {
    /// Open sea out of reach of any mountain.
    Skip,
    /// Inland, where the centre cell stands for the whole block.
    Centre,
    /// Every cell, near coasts and at sea, where rain shadows can be narrow.
    Every,
}

/// Edit-grid cells sampled for the budget: one per [`OROG_BUDGET_SAMPLE_SPACING_M`] inland, and
/// every cell near coasts and in rain shadows at sea, so that small islands are neither missed nor
/// judged by a single slope.
#[derive(Debug, Clone, PartialEq)]
struct SampleBlocks {
    /// Block edge length (cells).
    size: usize,
    /// Edit-grid width (cells).
    width: usize,
    /// Row-major, one entry per block.
    sampling: Vec<BlockSampling>,
}

impl SampleBlocks {
    fn new(elev: &Grid<f32>) -> Self {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "small positive ratio of physical spacings"
        )]
        let size = ((OROG_BUDGET_SAMPLE_SPACING_M / elev.dy_m()) as usize).max(1);
        let (w, h) = (elev.width(), elev.height());
        let (blocks_w, blocks_h) = (w.div_ceil(size), h.div_ceil(size));
        let land_cells: Vec<usize> = (0..blocks_w * blocks_h)
            .into_par_iter()
            .map(|i| {
                let (x0, y0) = (i % blocks_w * size, i / blocks_w * size);
                (y0..(y0 + size).min(h))
                    .flat_map(|y| (x0..(x0 + size).min(w)).map(move |x| (x, y)))
                    .filter(|&(x, y)| *elev.get(x, y) >= 0.0)
                    .count()
            })
            .collect();
        // Blocks cut short by the grid edge never count as full, so they are sampled in every cell.
        let is_full = |bx: usize, by: usize| land_cells[by * blocks_w + bx] == size * size;
        let near_land = blocks_near_land(&land_cells, elev, size);
        let sampling = (0..land_cells.len())
            .map(|i| {
                let (bx, by) = (i % blocks_w, i / blocks_w);
                let inland = (by.saturating_sub(1)..(by + 2).min(blocks_h)).all(|ny| {
                    [blocks_w - 1, 0, 1]
                        .iter()
                        .all(|dx| is_full((bx + dx) % blocks_w, ny))
                });
                match (near_land[i], inland) {
                    (false, _) => BlockSampling::Skip,
                    (true, true) => BlockSampling::Centre,
                    (true, false) => BlockSampling::Every,
                }
            })
            .collect();
        Self {
            size,
            width: w,
            sampling,
        }
    }

    /// Sampling of the block that holds an edit-grid cell.
    fn at(&self, x: usize, y: usize) -> BlockSampling {
        self.sampling[y / self.size * self.width.div_ceil(self.size) + x / self.size]
    }

    /// Calls `visit(x, cells)` for each sampled cell of edit row `y`, where `cells` is the number
    /// of cells it stands for.
    fn for_each_sample(&self, y: usize, mut visit: impl FnMut(usize, f64)) {
        let blocks_w = self.width.div_ceil(self.size);
        let row = &self.sampling[y / self.size * blocks_w..][..blocks_w];
        for (bx, sampling) in row.iter().enumerate() {
            let x0 = bx * self.size;
            match sampling {
                BlockSampling::Every => {
                    for x in x0..(x0 + self.size).min(self.width) {
                        visit(x, 1.0);
                    }
                }
                BlockSampling::Centre if y % self.size == self.size / 2 => {
                    visit(x0 + self.size / 2, (self.size * self.size) as f64);
                }
                BlockSampling::Centre | BlockSampling::Skip => {}
            }
        }
    }
}

/// Which blocks of `size` cells lie on land or so near that its mountains can change their rain.
/// `land_cells` counts the land cells of every block.
fn blocks_near_land(land_cells: &[usize], elev: &Grid<f32>, size: usize) -> Vec<bool> {
    let blocks_w = elev.width().div_ceil(size);
    let blocks_h = land_cells.len() / blocks_w;
    let block_m = size as f64 * elev.dy_m();
    let reach = blocks_across(OROG_SHADOW_TAPER_END_M, block_m);
    // Along rows first, then along columns, which covers a bit more than a circle.
    let along_rows: Vec<bool> = (0..blocks_h)
        .into_par_iter()
        .flat_map_iter(|by| {
            // The wind keeps its step in longitude on the way from any row that this one can reach.
            // Cells are narrowest in the first or last of these rows, whichever is nearer to a pole.
            let first = by.saturating_sub(reach) * size;
            let last = ((by + reach + 1) * size).min(elev.height()) - 1;
            let narrowest_m = elev.dx_m(first).min(elev.dx_m(last)) * size as f64;
            let reach = blocks_across(OROG_SHADOW_TAPER_END_M, narrowest_m).min(blocks_w / 2);
            let row = &land_cells[by * blocks_w..][..blocks_w];
            (0..blocks_w).map(move |bx| {
                (0..=2 * reach).any(|k| row[(bx + blocks_w + k - reach) % blocks_w] > 0)
            })
        })
        .collect();
    (0..along_rows.len())
        .map(|i| {
            let (bx, by) = (i % blocks_w, i / blocks_w);
            let rows = by.saturating_sub(reach)..(by + reach + 1).min(blocks_h);
            rows.into_iter().any(|ny| along_rows[ny * blocks_w + bx])
        })
        .collect()
}

/// Number of blocks of `block_m` that cover `distance_m` from anywhere within a block.
fn blocks_across(distance_m: f64, block_m: f64) -> usize {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "positive ratio of physical lengths"
    )]
    let blocks = (distance_m / block_m).ceil() as usize;
    blocks + 1
}
