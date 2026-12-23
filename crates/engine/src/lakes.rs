//! Sim-grid summary of inland lakes passed from Stage 5 hydrology back to the climate solver.
//!
//! A leaf module, so lake–climate feedback needs no dependency from Stages 1–4 on Stage 5.

use crate::error::EngineError;
use crate::grid::{Grid, overlap_spans, to_f32};

/// One edit-grid lake cell as seen by the climate solver.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LakeCellSample {
    pub(crate) x: usize,
    pub(crate) y: usize,
    /// Water surface elevation (`m`).
    pub(crate) surface_elev_m: f64,
    pub(crate) depth_m: f64,
    /// Annual evaporation from the lake (`mm/yr`).
    pub(crate) evap_mm_yr: f64,
}

/// Lakes aggregated onto the simulation grid by exact spherical area overlap.
///
/// Per-lake quantities are area-weighted means over the lakes inside each cell and `0.0` where
/// `fraction` is `0.0`.
#[derive(Debug, Clone, PartialEq)]
pub struct SimLakes {
    /// Fraction of the cell covered by lakes (`[0, 1]`), never above its land fraction.
    pub fraction: Grid<f32>,
    /// Mean water surface elevation (`m`).
    pub surface_elev_m: Grid<f32>,
    /// Mean water depth (`m`).
    pub mean_depth_m: Grid<f32>,
    /// Annual evaporation per unit lake area (`mm/yr`), as limited by the lakes' water balance.
    pub evap_mm_yr: Grid<f32>,
}

impl SimLakes {
    /// Aggregates `cells` of an edit grid shaped like `edit` onto a `(sim_w, sim_h)` grid;
    /// `None` when there are no lakes.
    pub(crate) fn aggregate(
        cells: impl Iterator<Item = LakeCellSample>,
        edit: &Grid<f32>,
        (sim_w, sim_h): (usize, usize),
    ) -> Result<Option<Self>, EngineError> {
        let (edit_w, edit_h) = (edit.width(), edit.height());
        // `(sim index, share of one sim-cell span)` pairs that each edit row overlaps.
        let row_spans: Vec<_> = (0..edit_h)
            .map(|y| overlap_spans(y, edit_h as f64, sim_h as f64, sim_h))
            .collect();
        let mut row_area_m2 = vec![0.0_f64; sim_h];
        for (y, spans) in row_spans.iter().enumerate() {
            for &(ty, share) in spans {
                row_area_m2[ty] += share * edit.cell_area_m2(y);
            }
        }

        let mut sums = vec![[0.0_f64; 4]; sim_w * sim_h];
        let mut any = false;
        for cell in cells {
            any = true;
            let area_m2 = edit.cell_area_m2(cell.y);
            let col_spans = overlap_spans(cell.x, edit_w as f64, sim_w as f64, sim_w);
            for &(ty, y_share) in &row_spans[cell.y] {
                let row_weight = y_share * area_m2 / row_area_m2[ty];
                for &(tx, x_share) in &col_spans {
                    let weight = row_weight * x_share;
                    let sum = &mut sums[ty * sim_w + tx];
                    sum[0] += weight;
                    sum[1] += weight * cell.surface_elev_m;
                    sum[2] += weight * cell.depth_m;
                    sum[3] += weight * cell.evap_mm_yr;
                }
            }
        }
        if !any {
            return Ok(None);
        }

        let mean = |k: usize| {
            let data = sums
                .iter()
                .map(|s| if s[0] > 0.0 { to_f32(s[k] / s[0]) } else { 0.0 })
                .collect();
            Grid::from_vec(sim_w, sim_h, data)
        };
        Ok(Some(Self {
            fraction: Grid::from_vec(
                sim_w,
                sim_h,
                sums.iter().map(|s| to_f32(s[0].min(1.0))).collect(),
            )?,
            surface_elev_m: mean(1)?,
            mean_depth_m: mean(2)?,
            evap_mm_yr: mean(3)?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregation_conserves_lake_area_and_evaporation_across_uneven_grids() {
        // 100 → 18 columns and 50 → 9 rows, so lake cells straddle sim-cell borders.
        let edit = Grid::new(100, 50, 200.0_f32).unwrap();
        let cells: Vec<_> = (10..23)
            .flat_map(|y| (95..100).chain(0..7).map(move |x| (x, y)))
            .map(|(x, y)| LakeCellSample {
                x,
                y,
                surface_elev_m: 300.0,
                depth_m: 100.0,
                evap_mm_yr: 500.0 + y as f64,
            })
            .collect();
        let (mut area, mut evap) = (0.0, 0.0);
        for c in &cells {
            area += edit.cell_area_m2(c.y);
            evap += edit.cell_area_m2(c.y) * c.evap_mm_yr;
        }

        let lakes = SimLakes::aggregate(cells.into_iter(), &edit, (18, 9))
            .unwrap()
            .expect("lakes present");
        let (mut sim_area, mut sim_evap) = (0.0, 0.0);
        for y in 0..9 {
            for x in 0..18 {
                let f = f64::from(*lakes.fraction.get(x, y));
                assert!((0.0..=1.0).contains(&f));
                let a = f * lakes.fraction.cell_area_m2(y);
                sim_area += a;
                sim_evap += a * f64::from(*lakes.evap_mm_yr.get(x, y));
                if f > 0.0 {
                    assert!((lakes.surface_elev_m.get(x, y) - 300.0).abs() < 1.0e-3);
                    assert!((lakes.mean_depth_m.get(x, y) - 100.0).abs() < 1.0e-3);
                }
            }
        }
        // Sim row area differs slightly from the summed edit-cell areas on a sphere.
        assert!(
            (sim_area / area - 1.0).abs() < 5.0e-3,
            "{sim_area} vs {area}"
        );
        assert!(
            (sim_evap / evap - 1.0).abs() < 5.0e-3,
            "{sim_evap} vs {evap}"
        );
    }

    #[test]
    fn no_lake_cells_aggregate_to_none() {
        let edit = Grid::new(16, 8, 200.0_f32).unwrap();
        let none = SimLakes::aggregate(std::iter::empty(), &edit, (8, 4)).unwrap();
        assert!(none.is_none());
    }
}
