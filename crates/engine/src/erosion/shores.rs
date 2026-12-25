//! The last part of a global erosion pass: waves work on the finest shoreline the map has.

use rayon::prelude::*;

use crate::error::EngineError;
use crate::grid::{Grid, to_f32};

use super::config::{ErosionObserver, ErosionWeather, GROUND_PER_MYR, GlobalErosionConfig};
use super::drainage::SphericalD8Geometry;
use super::rivers::{Coasts, ErosionStep, WAVE_CUT_M, Waves};
use super::work_grid::RIVER_GRID_HEIGHT;

/// Lets waves wear the shores of `terrain_m`, one `step` for every iteration of the rivers. Returns
/// the rock they took from every cell (`m`).
///
/// Rivers run on cells of one size, but waves need every island and inlet of the map: on coarser
/// cells they would miss small islands and leave bars in front of drowned land.
pub(super) fn wear_shores(
    terrain_m: &mut Grid<f32>,
    existing_geom: Option<&SphericalD8Geometry>,
    config: &GlobalErosionConfig,
    step: &ErosionStep,
    weather: Option<&ErosionWeather>,
    observer: &mut dyn ErosionObserver,
) -> Result<Grid<f32>, EngineError> {
    let (w, h) = (terrain_m.width(), terrain_m.height());
    let owned_geom;
    let geom = if let Some(g) = existing_geom {
        g
    } else {
        owned_geom = SphericalD8Geometry::from_grid(terrain_m);
        &owned_geom
    };
    let waves = weather
        .map(|weather| waves(weather, terrain_m))
        .transpose()?;
    // The same waves cut through a narrower cell in less time.
    let wave_cut_m = WAVE_CUT_M * h as f64 / RIVER_GRID_HEIGHT as f64;
    let coasts = Coasts::new(geom, wave_cut_m, waves);
    let ground = vec![GROUND_PER_MYR; geom.cell_count()];
    let mut cells_m = geom.merge(terrain_m.as_slice());
    let mut cut_m = vec![0.0; cells_m.len()];
    for _ in 0..config.iterations {
        if observer.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        coasts.wear(
            geom,
            &ground,
            &mut cells_m,
            &mut cut_m,
            step,
            config.protect_ocean,
        );
    }

    let cut_m: Vec<f32> = geom.to_raster(&cut_m).into_par_iter().map(to_f32).collect();
    terrain_m
        .as_mut_slice()
        .par_iter_mut()
        .zip(&cut_m)
        .for_each(|(e, &cut)| {
            if *e >= 0.0 || !config.protect_ocean {
                *e -= cut;
            }
        });
    Grid::from_vec(w, h, cut_m)
}

fn waves(weather: &ErosionWeather, terrain_m: &Grid<f32>) -> Result<Waves, EngineError> {
    Waves::from_wind(
        &weather.wind_u_monthly_mps,
        &weather.wind_v_monthly_mps,
        |lat, lon| {
            let (x, y) = terrain_m.nearest_cell(lat, lon);
            *terrain_m.get(x, y) < 0.0
        },
    )
}
