//! How easily rivers and waves wear the rock of every province.

use rayon::prelude::*;

use crate::erosion::{HARD_ROCK_PER_MYR, Rivers, SOFT_ROCK_PER_MYR, SphericalD8Geometry};
use crate::grid::Grid;
use crate::noise::SphericalNoise;

use super::super::provinces::CrustSample;
use super::super::random::{Fractal, salts};
use super::super::{GridCoords, TectonicWorld};

/// Extra erodibility of rock being broken up by active mountain building, per `km` of crust still
/// being added.
const FRACTURING_PER_KM: f64 = 0.25;
/// Spread of hardness between neighbouring rock bodies (natural logarithm of erodibility).
const ROCK_VARIETY: f64 = 2.2;

impl TectonicWorld {
    /// Rivers on the cells of `grid`, in the rock given by `samples`, with valleys at least
    /// `valley_width_m` apart. `settling` says how readily they drop their load.
    pub(super) fn rivers(
        &self,
        grid: &Grid<f32>,
        samples: &[CrustSample],
        valley_width_m: f64,
        settling: f64,
    ) -> Rivers {
        let (w, h) = (grid.width(), grid.height());
        let rock_bodies = Fractal {
            noise: SphericalNoise::new(
                self.layout
                    .params
                    .detail_seed
                    .wrapping_add(salts::ROCK_BODIES),
            ),
            wavelength_rad: 0.08,
            gain: 0.85,
        };
        let min_wavelength_rad = 2.0 * grid.dlat_rad();
        let hardness = (HARD_ROCK_PER_MYR / SOFT_ROCK_PER_MYR).ln();
        let coords = GridCoords::new(w, h);
        let erodibility: Vec<f64> = samples
            .par_chunks_exact(w)
            .enumerate()
            .flat_map_iter(|(y, row)| {
                let coords = &coords;
                let rock_bodies = &rock_bodies;
                row.iter().enumerate().map(move |(x, s)| {
                    let position = self.globe.apply_inverse(coords.unit_vec(x, y));
                    let variety = rock_bodies.sample(position, 0, 8, min_wavelength_rad);
                    let intact = SOFT_ROCK_PER_MYR * (hardness * s.rock_strength).exp();
                    intact
                        * (ROCK_VARIETY * variety).exp()
                        * (1.0 + FRACTURING_PER_KM * s.growing_km)
                })
            })
            .collect();
        let geom = SphericalD8Geometry::from_grid(grid);
        let erodibility = geom.merge(&erodibility);
        Rivers::new(geom, erodibility, valley_width_m, settling)
    }
}
