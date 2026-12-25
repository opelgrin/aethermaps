//! Rain budget of the edit-grid orographic modulation.
//!
//! The sim-grid moisture balance already decides how much rain a mountain region receives,
//! including its broad slopes. The edit-grid modulation only decides where inside that region it
//! falls, so windward gains must not exceed what the lee and the rest of the region give up.
//!
//! Only surplus rain is taken back. Where shadows remove more than the windward side gains, the
//! difference stays in the air as vapour; raining it out next to the shadow would draw a wet band
//! on the plains behind every range.

use rayon::prelude::*;

use crate::climate::{MONTHS_PER_YEAR, OrographicDownscaleParams, into_monthly};
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};

use super::config::{OROG_BUDGET_NODE_SPACING_DEG, OROG_BUDGET_SAMPLE_SPACING_M};
use super::orography::{
    OrographicColumn, OrographicContext, OrographicFields, OrographicRow, land_orographic_factor,
};

/// Scales (`0..=1`) by which edit-grid land rain is multiplied so that the orographic modulation
/// never adds rain to a region, one grid per month (`0..12`).
///
/// Supply and modulated rain are summed onto the grid nodes with the same bilinear weights that
/// later interpolate the scale. Those weights add up to `1` in every cell, so the land total cannot
/// exceed the synoptic one, while the scale stays continuous (no visible cell edges).
#[derive(Debug, Clone, PartialEq)]
pub struct OrographicBudget {
    monthly_scale: [Grid<f32>; MONTHS_PER_YEAR],
}

impl OrographicBudget {
    /// Balances all 12 months of `fields_for_month` in one go.
    pub(crate) fn new<'a>(
        fields_for_month: impl Fn(usize) -> OrographicFields<'a>,
        params: &OrographicDownscaleParams,
    ) -> Result<Self, EngineError> {
        let scales = (0..MONTHS_PER_YEAR)
            .map(|month| orographic_budget_scale(&fields_for_month(month), params))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            monthly_scale: into_monthly(scales)?,
        })
    }

    /// Scale grid of `month` (`0..12`).
    pub(crate) const fn month(&self, month: usize) -> &Grid<f32> {
        &self.monthly_scale[month]
    }
}

/// Area-weighted land rain (`mm·m²`) around one grid node, before and after modulation.
#[derive(Clone, Copy, Default)]
struct NodeRain {
    synoptic: f64,
    modulated: f64,
}

impl NodeRain {
    fn add(&mut self, weight: f64, synoptic: f64, modulated: f64) {
        self.synoptic += weight * synoptic;
        self.modulated += weight * modulated;
    }
}

/// Computes one month's scale grid; see [`OrographicBudget`].
pub(super) fn orographic_budget_scale(
    fields: &OrographicFields<'_>,
    params: &OrographicDownscaleParams,
) -> Result<Grid<f32>, EngineError> {
    let elev = fields.edit_effective_elev_m;
    let nodes = budget_nodes()?;
    let ctx = OrographicContext::for_edit_grid(elev, *params);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small positive ratio of physical spacings"
    )]
    let stride = ((OROG_BUDGET_SAMPLE_SPACING_M / elev.dy_m()) as usize).max(1);
    let sampled = |len: usize| (stride / 2..len).step_by(stride).collect::<Vec<_>>();
    let columns: Vec<_> = sampled(elev.width())
        .into_iter()
        .map(|x| {
            (
                x,
                OrographicColumn::new(fields.precip_synoptic_mm, &nodes, elev.lon_deg(x)),
            )
        })
        .collect();

    // Each edit row only reaches two node rows; merging them in order keeps the sums independent
    // of thread scheduling.
    let rows: Vec<_> = sampled(elev.height())
        .into_par_iter()
        .map(|y| sum_edit_row(fields, &ctx, &nodes, &columns, y))
        .collect();
    let mut totals = vec![NodeRain::default(); nodes.len()];
    for (row_starts, partial) in rows {
        for (start, node_row) in row_starts.into_iter().zip(partial) {
            for (total, node) in totals[start..].iter_mut().zip(node_row) {
                total.add(1.0, node.synoptic, node.modulated);
            }
        }
    }
    let scale = totals
        .iter()
        .map(|t| {
            if t.modulated > 0.0 {
                to_f32((t.synoptic / t.modulated).min(1.0))
            } else {
                1.0
            }
        })
        .collect();
    Grid::from_vec(nodes.width(), nodes.height(), scale)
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

/// Sums the land rain of edit row `y` onto the two node rows around it, returned with the index of
/// each node row's first cell.
fn sum_edit_row(
    fields: &OrographicFields<'_>,
    ctx: &OrographicContext,
    nodes: &Grid<f32>,
    columns: &[(usize, OrographicColumn)],
    y: usize,
) -> ([usize; 2], [Vec<NodeRain>; 2]) {
    let elev = fields.edit_effective_elev_m;
    let row = OrographicRow::new(fields.precip_synoptic_mm, nodes, elev.lat_deg(y));
    let node_y = row.budget_y;
    let area_m2 = elev.cell_area_m2(y);
    let mut sums = [(); 2].map(|()| vec![NodeRain::default(); nodes.width()]);
    for &(x, column) in columns {
        let elev_m = f64::from(*elev.get(x, y));
        if elev_m < 0.0 {
            continue;
        }
        let cell = row.cell(column, elev_m);
        let synoptic = f64::from(fields.precip_synoptic_mm.sample_stencil(cell.sim_stencil));
        let modulated = synoptic * land_orographic_factor(fields, cell, ctx);
        let node_x = column.budget_x;
        for (sum, wy) in sums.iter_mut().zip([1.0 - node_y.ty, node_y.ty]) {
            let weight = area_m2 * wy;
            sum[node_x.wx0].add(weight * (1.0 - node_x.tx), synoptic, modulated);
            sum[node_x.wx1].add(weight * node_x.tx, synoptic, modulated);
        }
    }
    ([node_y.row0, node_y.row1], sums)
}
