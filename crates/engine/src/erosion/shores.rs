//! The last part of a global erosion pass: waves work on the finest shoreline the map has.

use rayon::prelude::*;

use crate::error::EngineError;
use crate::grid::{Grid, to_f32};

use super::config::{
    ErosionObserver, ErosionWeather, GROUND_PER_MYR, GlobalErosionConfig, ITERATION_MYR,
};
use super::drainage::SphericalD8Geometry;
use super::rivers::{Coasts, ErosionStep, WAVE_CUT_M, Waves};
use super::work_grid::RIVER_GRID_HEIGHT;

/// Lets waves wear the shores of `terrain_m` for as long as rivers worked on the land. Returns the
/// rock they took from every cell (`m`).
///
/// Rivers run on cells of one size, but waves need every island and inlet of the map: on coarser
/// cells they would miss small islands and leave bars in front of drowned land.
pub(super) fn wear_shores(
    terrain_m: &mut Grid<f32>,
    config: &GlobalErosionConfig,
    weather: Option<&ErosionWeather>,
    observer: &mut dyn ErosionObserver,
) -> Result<Grid<f32>, EngineError> {
    let (w, h) = (terrain_m.width(), terrain_m.height());
    let geom = SphericalD8Geometry::from_grid(terrain_m);
    let mut coasts = Coasts::new(&geom);
    coasts.waves = weather
        .map(|weather| waves(weather, terrain_m))
        .transpose()?;
    let step = ErosionStep {
        sea_level_m: 0.0,
        duration_myr: ITERATION_MYR * f64::from(config.hydraulic_strength),
        settling: 0.0,
        // The same waves cut through a narrower cell in less time.
        wave_cut_m: WAVE_CUT_M * h as f64 / RIVER_GRID_HEIGHT as f64,
    };
    let ground = vec![GROUND_PER_MYR; geom.cell_count()];
    let mut cells_m = geom.merge(terrain_m.as_slice());
    let mut cut_m = vec![0.0; cells_m.len()];
    for _ in 0..config.iterations {
        if observer.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        coasts.wear(&geom, &ground, &mut cells_m, &mut cut_m, &step);
    }

    let cut_m: Vec<f32> = (0..w * h)
        .into_par_iter()
        .map(|i| to_f32(geom.interpolate(&cut_m, i)))
        .collect();
    for (e, cut) in terrain_m.as_mut_slice().iter_mut().zip(&cut_m) {
        if *e >= 0.0 || !config.protect_ocean {
            *e -= cut;
        }
    }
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
