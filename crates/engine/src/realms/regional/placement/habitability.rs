//! Regional habitability, scaled to the people that the world has in each province.

use std::collections::BTreeMap;

use rayon::prelude::*;

use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::realms::regional::fine::WorldCells;
use crate::realms::regional::province_key;
use crate::realms::regional::surface::RegionalSurface;

/// Reconciled regional cell populations, density raster, and per-province world budgets.
pub(in crate::realms::regional) struct ReconciledHabitability {
    pub(in crate::realms::regional) people: Vec<f64>,
    pub(in crate::realms::regional) people_per_km2: Grid<f32>,
    pub(in crate::realms::regional) budgets: BTreeMap<Option<u32>, f64>,
}

#[derive(Default)]
struct ProvinceSums {
    world_people: f64,
    raw_people: f64,
    buildable_km2: f64,
}

/// Reconciles regional habitability to the world's in-frame province totals.
pub(in crate::realms::regional) fn reconcile_habitability(
    surface: &RegionalSurface,
    world_cells: &WorldCells,
    world_density: &Grid<f32>,
) -> Result<ReconciledHabitability, EngineError> {
    let ground = &surface.ground;
    let grid = &ground.grid;
    let n = grid.len();
    let raw_people = |c: usize| f64::from(surface.raw_density[c]) * grid.area_km2(c);

    // Integrate world `people_per_km2` over the un-bent pre-image of each regional travel cell.
    let world_people: Vec<f64> = (0..n)
        .into_par_iter()
        .map(|c| {
            if ground.water[c] {
                return 0.0;
            }
            let (lat, lon) = world_cells.lat_lon_deg[c];
            f64::from(world_density.sample_bilinear(lat, lon).max(0.0)) * grid.area_km2(c)
        })
        .collect();
    let mut sums: BTreeMap<Option<u32>, ProvinceSums> = BTreeMap::new();
    for c in 0..n {
        let sum = sums
            .entry(province_key(world_cells.province[c]))
            .or_default();
        sum.world_people += world_people[c];
        sum.raw_people += raw_people(c);
        if ground.buildable[c] {
            sum.buildable_km2 += grid.area_km2(c);
        }
    }

    // Budgets hold what was handed out, which is nothing where a province only has water or cliffs.
    let mut people = vec![0.0_f64; n];
    let mut budgets: BTreeMap<Option<u32>, f64> = BTreeMap::new();
    for c in 0..n {
        let key = province_key(world_cells.province[c]);
        let sum = &sums[&key];
        if sum.world_people > 0.0 {
            if sum.raw_people > 0.0 {
                people[c] = raw_people(c) * (sum.world_people / sum.raw_people);
            } else if ground.buildable[c] && sum.buildable_km2 > 0.0 {
                people[c] = sum.world_people * (grid.area_km2(c) / sum.buildable_km2);
            }
        }
        *budgets.entry(key).or_default() += people[c];
    }

    let w = grid.geom.w;
    let people_per_km2 = Grid::from_par_fn(w, grid.geom.h, |x, y| {
        let c = y * w + x;
        to_f32(people[c] / grid.area_km2(c).max(1.0e-9))
    })?;
    Ok(ReconciledHabitability {
        people,
        people_per_km2,
        budgets,
    })
}
