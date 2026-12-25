//! Plate-tectonic world layouts: plates, crust history, geological provinces, and coastlines.
//!
//! [`PlateLayout`] is the compact, serializable description of a world. [`TectonicWorld`] turns it
//! into crust at any point on the sphere, at any resolution:
//!
//! 1. Ancient blocks form an assembled landmass, which splits along irregular rifts
//!    (`layout`, `crust`) and drifts to its present position (`drift`).
//! 2. Plates follow from the drifted pieces and the oceans between them (`plates`).
//! 3. Boundaries are traced on the sphere and thicken or bend nearby crust (`boundaries`).
//! 4. Crust thickness and provinces are composed per point (`provinces`); land is whatever
//!    floats above the sea level that meets the requested ocean share.
//!
//! Every step works on unit vectors, never on raster cells, and natural irregularity is applied to
//! outlines and crust thickness rather than to the resulting height. Mountain growth, erosion, and
//! flooding then run on grids (`relief`).

mod boundaries;
mod crust;
mod drift;
mod layout;
mod params;
mod plates;
mod progress;
mod provinces;
mod random;
mod relief;
mod seafloor;
mod sphere;
#[cfg(test)]
mod tests;

use rayon::prelude::*;

use crate::elevation::WorldElevation;
use crate::error::EngineError;
use crate::grid::{Grid, lat_deg_for_row, lon_deg_for_col, to_f32};
use crate::noise::SphericalNoise;
use crate::world_build::{WorldBuildObserver, WorldBuildStage};

pub use boundaries::{BoundaryKind, BoundarySegment};
pub use layout::{Craton, Fragment, Hotspot, Plate, PlateLayout, Suture, Warping};
pub use params::{Archetype, TectonicParams};
pub use provinces::{CrustSample, Province};
pub use sphere::{Rotation, lat_lon_deg};

use boundaries::{Ground, Influence, InfluenceField, trace_boundaries};
use crust::{AssembledCrust, OutlineWarp};
use plates::PlateMap;
use progress::Progress;
use provinces::{Column, CrustColumn, MAX_BLOCKS};
use seafloor::Seafloor;
use sphere::{SphereMesh, Vec3, weighted_quantile};

/// Quads per cube face when solving for sea level (about 60 km).
const SEA_LEVEL_MESH_N: usize = 160;
/// Largest displacement coastline detail adds beyond layout-scale irregularity (`rad`).
const FINE_WARP_BOUND_RAD: f64 = 0.10;
/// Crust-sampling wavelength used when boundaries probe ground softness and continentality (`rad`).
const GROUND_SAMPLE_WAVELENGTH_RAD: f64 = 0.03;
/// Height gained per kilometre of extra crust on land (`m/km`): `1 - 2800 / 3300`.
const LAND_M_PER_KM: f64 = 151.5;
/// Depth change per kilometre of crust under water (`m/km`): `(3300 - 2800) / (3300 - 1030)`.
const SEABED_M_PER_KM: f64 = 220.3;

/// Generates finished terrain, with progress reports and cancellation.
///
/// The edit grid must be `1024 x 512` or a doubling of it up to `4096 x 2048`; every size shows the
/// same world.
pub fn generate_tectonic_world(
    params: &TectonicParams,
    width: usize,
    height: usize,
    observer: &mut dyn WorldBuildObserver,
) -> Result<WorldElevation, EngineError> {
    params.validate()?;
    TectonicWorld::check_edit_size(width, height)?;
    let mut progress = Progress::new(observer);
    progress.begin(WorldBuildStage::Layout, "")?;
    let world = TectonicWorld::generate(params)?;
    progress.layout_done();
    WorldElevation::new(world.build_terrain(height, &mut progress)?)
}

/// Rasterized layout. All grids share the same dimensions.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutMaps {
    /// Height at which the crust floats relative to sea level (`m`), before mountains and erosion.
    pub base_elevation_m: Grid<f32>,
    /// [`Province`] discriminants.
    pub province: Grid<u8>,
    /// Plate indices.
    pub plate: Grid<u8>,
    /// [`BoundaryKind`] discriminants along plate boundaries, `0` elsewhere.
    pub boundary: Grid<u8>,
}

/// World evaluated from a [`PlateLayout`].
#[derive(Debug, Clone)]
pub struct TectonicWorld {
    layout: PlateLayout,
    globe: Rotation,
    plates: PlateMap,
    column: CrustColumn,
    segments: Vec<BoundarySegment>,
    influence: InfluenceField,
    seafloor: Seafloor,
    sea_level_crust_km: f64,
}

impl TectonicWorld {
    /// Generates a layout from `params` and prepares it for sampling.
    pub fn generate(params: &TectonicParams) -> Result<Self, EngineError> {
        Ok(Self::from_layout(PlateLayout::generate(params)?))
    }

    /// Prepares an existing layout for sampling.
    #[must_use]
    pub fn from_layout(layout: PlateLayout) -> Self {
        let params = layout.params;
        let warp = OutlineWarp::new(
            params.layout_seed,
            params.detail_seed,
            f64::from(params.coastline_detail),
        );
        let crust = AssembledCrust::new(layout.cratons.clone(), layout.rim_offset_rad, warp);
        let plates = PlateMap::new(crust, &layout.fragments, layout.plates.clone());
        let segments = trace_boundaries(&plates);
        let column = CrustColumn::new(&layout);
        let tilt_axis = f64::from(params.globe_tilt_lon_deg + 90.0).to_radians();
        let globe = Rotation::about(
            [tilt_axis.cos(), tilt_axis.sin(), 0.0],
            f64::from(params.globe_tilt_deg).to_radians(),
        );
        let seafloor = Seafloor::new(&segments);
        let influence = InfluenceField::new(&segments, &layout, &plates, &seafloor, |p| {
            let ground_col = crust_column(
                &layout,
                &plates,
                &column,
                p,
                0.0,
                GROUND_SAMPLE_WAVELENGTH_RAD,
            );
            Ground {
                continental: ground_col.continental(),
                softness: ground_col.softness(),
            }
        });
        let mut world = Self {
            layout,
            globe,
            plates,
            column,
            segments,
            influence,
            seafloor,
            sea_level_crust_km: 0.0,
        };
        world.sea_level_crust_km = world.solve_sea_level(f64::from(params.ocean_fraction));
        world
    }

    /// The layout this world was built from.
    #[must_use]
    pub const fn layout(&self) -> &PlateLayout {
        &self.layout
    }

    /// Plate boundaries, in the generated (untilted) frame.
    #[must_use]
    pub fn boundaries(&self) -> &[BoundarySegment] {
        &self.segments
    }

    /// Rotation from the generated frame to the finished globe.
    #[must_use]
    pub const fn globe_rotation(&self) -> Rotation {
        self.globe
    }

    /// Crust thickness (`km`) that floats exactly at sea level.
    #[must_use]
    pub const fn sea_level_crust_km(&self) -> f64 {
        self.sea_level_crust_km
    }

    /// Crust at unit vector `p`, with irregularity down to `min_wavelength_rad`.
    #[must_use]
    pub fn sample(&self, p: [f64; 3], min_wavelength_rad: f64) -> CrustSample {
        self.sample_untilted(self.globe.apply_inverse(p), min_wavelength_rad)
    }

    /// Height (`m`) at which crust of `thickness_km` floats relative to sea level.
    fn base_elevation_m(&self, thickness_km: f64) -> f64 {
        let extra = thickness_km - self.sea_level_crust_km;
        extra
            * if extra >= 0.0 {
                LAND_M_PER_KM
            } else {
                SEABED_M_PER_KM
            }
    }

    /// Height (`m`) of the crust in `sample` relative to sea level, before erosion.
    #[must_use]
    pub fn elevation_m(&self, sample: &CrustSample) -> f64 {
        self.base_elevation_m(sample.thickness_km) + sample.seabed_offset_m
    }

    /// Plate at unit vector `p`.
    fn plate_at(&self, p: [f64; 3]) -> usize {
        self.plates.plate_at(self.globe.apply_inverse(p))
    }

    /// Rasterizes the world. Irregularity finer than two cells is left out, so a coarser grid shows
    /// the same world with less detail.
    pub fn rasterize(&self, width: usize, height: usize) -> Result<LayoutMaps, EngineError> {
        if width == 0 || height == 0 {
            return Err(EngineError::InvalidDimensions { width, height });
        }
        let samples = self.sample_grid(width, height);
        let plate = |i: usize| {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "parameter bounds keep the plate count below 20"
            )]
            let plate = self.plate_at(cell_center(i, width, height)) as u8;
            plate
        };
        Ok(LayoutMaps {
            base_elevation_m: self.elevation_grid(&samples, width, height)?,
            province: Grid::from_vec(
                width,
                height,
                samples.iter().map(|s| s.province as u8).collect(),
            )?,
            plate: Grid::from_vec(
                width,
                height,
                (0..width * height).into_par_iter().map(plate).collect(),
            )?,
            boundary: self.boundary_grid(width, height)?,
        })
    }

    /// Marks the cells that plate boundaries pass through.
    fn boundary_grid(&self, width: usize, height: usize) -> Result<Grid<u8>, EngineError> {
        let mut grid = Grid::new(width, height, 0_u8)?;
        let cell_rad = std::f64::consts::PI / height as f64;
        for segment in &self.segments {
            for p in segment.points(0.5 * cell_rad) {
                let (lat, lon) = lat_lon_deg(self.globe.apply(p));
                let (col, row) = grid.nearest_cell(lat, lon);
                *grid.get_mut(col, row) = segment.kind() as u8;
            }
        }
        Ok(grid)
    }

    fn elevation_grid(
        &self,
        samples: &[CrustSample],
        width: usize,
        height: usize,
    ) -> Result<Grid<f32>, EngineError> {
        let elevation = samples.par_iter().map(|s| to_f32(self.elevation_m(s)));
        Grid::from_vec(width, height, elevation.collect())
    }

    /// Crust at every cell center, with irregularity down to two cells.
    fn sample_grid(&self, width: usize, height: usize) -> Vec<CrustSample> {
        let min_wavelength_rad = 2.0 * std::f64::consts::PI / height as f64;
        (0..width * height)
            .into_par_iter()
            .map(|i| self.sample(cell_center(i, width, height), min_wavelength_rad))
            .collect()
    }

    fn sample_untilted(&self, p: Vec3, min_wavelength_rad: f64) -> CrustSample {
        // Arcs, volcanoes, and ranges get the same ragged outlines as coasts; skip warping when
        // no boundary or hotspot bump can reach `p`.
        let effect = if self.influence.has_near(p) {
            let ragged = self.plates.crust().warp.refine(p, p, min_wavelength_rad);
            self.influence.at(ragged)
        } else {
            Influence::default()
        };
        let column = crust_column(
            &self.layout,
            &self.plates,
            &self.column,
            p,
            effect.active_margin,
            min_wavelength_rad,
        );
        let floor_lift_m = if column.continental() < 1.0 {
            self.seafloor.lift_m(p)
        } else {
            0.0
        };
        self.column
            .finish(&column, &effect, floor_lift_m, p, min_wavelength_rad)
    }

    /// Finds the crust thickness that leaves the requested share of the surface under water.
    fn solve_sea_level(&self, ocean_fraction: f64) -> f64 {
        let mesh = SphereMesh::new(SEA_LEVEL_MESH_N);
        let min_wavelength_rad = std::f64::consts::PI / SEA_LEVEL_MESH_N as f64;
        let samples: Vec<(f64, f64)> = mesh
            .cells()
            .par_iter()
            .map(|&(p, w)| {
                let sample = self.sample_untilted(p, min_wavelength_rad);
                // Crust that would float at the same height without the sea-floor offset.
                let level_km = sample.thickness_km + sample.seabed_offset_m / SEABED_M_PER_KM;
                (level_km, w)
            })
            .collect();
        weighted_quantile(samples, ocean_fraction)
    }
}

/// Continental column at `p`, or ocean floor where there is none.
fn crust_column(
    layout: &PlateLayout,
    plates: &PlateMap,
    column: &CrustColumn,
    p: Vec3,
    active_margin: f64,
    min_wavelength_rad: f64,
) -> Column {
    let crust = plates.crust();
    let mut best = Column::ocean();
    let mut rims = [f64::INFINITY; MAX_BLOCKS];
    let mut check_fragment = |i: usize| {
        if plates.fragment_gap(i, p) > FINE_WARP_BOUND_RAD {
            return;
        }
        let q = layout.fragments[i].rotation.apply_inverse(p);
        let coarse = crust.warp.coarse(q);
        if crust.margin(i, coarse) < -FINE_WARP_BOUND_RAD {
            return;
        }
        let refined = crust.warp.refine(q, coarse, min_wavelength_rad);
        let inside = crust.margin_with_own_rims(i, refined, &mut rims);
        if inside <= 0.0 {
            return;
        }
        let next = column.continental(
            layout,
            i,
            refined,
            &rims,
            inside,
            active_margin,
            min_wavelength_rad,
        );
        best = best.stacked_with(next);
    };

    if let Some(mut mask) = plates.candidate_fragments(p) {
        while mask != 0 {
            let i = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            check_fragment(i);
        }
    } else {
        for i in 0..layout.fragments.len() {
            check_fragment(i);
        }
    }
    best
}

/// Unit vector to the center of cell `i`.
fn cell_center(i: usize, width: usize, height: usize) -> Vec3 {
    let lat = lat_deg_for_row(i / width, height).to_radians();
    let lon = lon_deg_for_col(i % width, width).to_radians();
    SphericalNoise::unit_sphere(lat, lon)
}
