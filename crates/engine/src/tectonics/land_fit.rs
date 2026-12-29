//! Sizes painted blocks until their land covers as much ground as the stroke did.
//!
//! Irregular outlines, shelves of uneven width, and uneven crust all change how much of a continent
//! stands above the sea, and most for small ones. Rather than smoothing them out, the blocks of each
//! section of the stroke grow or shrink by a common distance, which keeps the shape natural.
//!
//! A stroke stands for everything within the coast. Seas that flood a basin inside count as land here,
//! or else they would push the coast out.

use rayon::prelude::*;

use crate::error::EngineError;

use super::crust::{AssembledCrust, OutlineWarp};
use super::crust_column;
use super::edit::{EditFrame, rejected};
use super::layout::{PlateLayout, drowned_margin_rad};
use super::plates::PlateMap;
use super::provinces::{CrustColumn, MAX_BLOCKS};
use super::sphere::{Vec3, cells_near, km_to_rad};
use super::stroke::Stroke;

/// Size of the cells that ground is measured in, relative to the half-width of the stroke.
const CELL_SIZE: f64 = 0.12;
/// Mismatch that is close enough, relative to the painted area.
const TOLERANCE: f64 = 0.02;
/// How much land in the wrong section counts, next to land that is missing or too much altogether.
const SECTION_WEIGHT: f64 = 0.15;
/// Share of a stroke that must lie on open water to be worth painting.
const MIN_NEW_SHARE: f64 = 0.05;
/// Times the blocks are resized, at most.
const MAX_ROUNDS: usize = 14;
/// Least radius a block shrinks to (`rad`), see [`Craton::radius_rad`]. Even where eight blocks weld
/// together, no crust is left by then.
///
/// [`Craton::radius_rad`]: super::layout::Craton::radius_rad
pub(super) const LEAST_RADIUS_RAD: f64 = -km_to_rad(700.0);

/// Sections of a stroke, which are sized one by one so that none of them drowns.
pub(super) struct Sections<'a> {
    /// Where they start, and the end of the stroke (`rad` along its line).
    pub(super) starts: &'a [f64],
    /// Section of each new block.
    pub(super) of_blocks: &'a [usize],
}

impl Sections<'_> {
    const fn count(&self) -> usize {
        self.starts.len() - 1
    }

    /// Section found `along_rad` from the start of the stroke.
    fn at(&self, along_rad: f64) -> usize {
        let later = &self.starts[1..self.count()];
        later.partition_point(|&start| start <= along_rad)
    }

    /// Adds up what belongs to each section.
    fn sum(&self, parts: impl Iterator<Item = (usize, f64)>) -> Vec<f64> {
        let mut sums = vec![0.0; self.count()];
        for (section, part) in parts {
            sums[section] += part;
        }
        sums
    }

    /// Length (`rad`) of the coast along each section of `stroke`: the land it gains, per distance
    /// that the coast moves out.
    fn coast_rad(&self, stroke: &Stroke) -> Vec<f64> {
        (0..self.count())
            .map(|i| {
                let tips = usize::from(i == 0) + usize::from(i + 1 == self.count());
                let sides = 2.0 * (self.starts[i + 1] - self.starts[i]);
                sides + tips as f64 * std::f64::consts::PI * stroke.radius_rad
            })
            .collect()
    }
}

/// A bit of ground near a stroke that is still under water.
struct Cell {
    p: Vec3,
    /// Share of the sphere.
    area: f64,
    section: usize,
    is_painted: bool,
}

impl PlateLayout {
    /// Resizes the blocks that `painted` has in addition to `self` until they turn as much sea into
    /// land as `stroke` covers. `map` holds the plates of `self`.
    pub(super) fn fit_land(
        &self,
        frame: &EditFrame,
        map: &PlateMap,
        painted: &mut Self,
        stroke: &Stroke,
        sections: &Sections<'_>,
    ) -> Result<(), EngineError> {
        let min_wavelength_rad = 2.0 * CELL_SIZE * stroke.radius_rad;
        let sea = self.sea_near(frame, map, stroke, sections)?;
        let painted_sea = sea.iter().filter(|cell| cell.is_painted);
        let wanted = sections.sum(painted_sea.map(|cell| (cell.section, cell.area)));
        let total: f64 = wanted.iter().sum();
        let coast_rad = sections.coast_rad(stroke);

        let mut trial = Trial::new(frame, painted, sections, &sea, min_wavelength_rad);
        let mut growth = vec![0.0; sections.count()];
        // Land can come and go at once where the crust is level, so steps shrink once they overshoot.
        let mut steps = vec![(0.0_f64, 1.0); sections.count()];
        let mut best = (f64::INFINITY, growth.clone());
        for _ in 0..MAX_ROUNDS {
            let land = trial.land_when_grown(&growth);
            let off: f64 = land.iter().zip(&wanted).map(|(a, b)| (a - b).abs()).sum();
            let off_in_all = (land.iter().sum::<f64>() - total).abs();
            let mismatch = (off_in_all + SECTION_WEIGHT * off) / total;
            if mismatch < best.0 {
                best = (mismatch, growth.clone());
            }
            if mismatch < TOLERANCE {
                break;
            }
            for (i, (last, pace)) in steps.iter_mut().enumerate() {
                let missing = (wanted[i] - land[i]) * 4.0 * std::f64::consts::PI;
                let limit = 0.5 * stroke.radius_rad;
                let step = (missing / coast_rad[i]).clamp(-limit, limit);
                if step * *last < 0.0 {
                    *pace *= 0.5;
                }
                *last = step;
                growth[i] += *pace * step;
            }
        }
        trial.resize_blocks(&best.1);
        painted.cratons = trial.layout.cratons;
        Ok(())
    }

    /// Open water on and around `stroke`; fails if the stroke hardly covers any.
    fn sea_near(
        &self,
        frame: &EditFrame,
        map: &PlateMap,
        stroke: &Stroke,
        sections: &Sections<'_>,
    ) -> Result<Vec<Cell>, EngineError> {
        let cell_rad = CELL_SIZE * stroke.radius_rad;
        // Room for outlines and shelves twice as wide as usual.
        let near_rad = 2.0 * (stroke.radius_rad + drowned_margin_rad(&self.params));
        let cells = cells_near(cell_rad, |p, size_rad| {
            stroke.distance(p) < near_rad + size_rad
        });
        let column = CrustColumn::new(self);
        let (sea, land): (Vec<Cell>, Vec<Cell>) = cells
            .into_par_iter()
            .map(|(p, area)| {
                let (distance, along) = stroke.nearest(p);
                Cell {
                    p,
                    area,
                    section: sections.at(along),
                    is_painted: distance <= stroke.radius_rad,
                }
            })
            .partition(|cell| {
                let crust = crust_column(self, map, &column, cell.p, 0.0, 2.0 * cell_rad);
                crust.thickness_km < frame.sea_level_crust_km
            });
        let painted = |cells: &[Cell]| -> f64 {
            let painted = cells.iter().filter(|cell| cell.is_painted);
            painted.map(|cell| cell.area).sum()
        };
        let new = painted(&sea);
        if new < MIN_NEW_SHARE * (new + painted(&land)) {
            return Err(rejected(
                "there is land here already; paint across its coast",
            ));
        }
        Ok(sea)
    }
}

/// A painted layout whose new blocks are being sized.
struct Trial<'a> {
    /// The layout without its basins.
    layout: PlateLayout,
    column: CrustColumn,
    warp: OutlineWarp,
    sections: &'a Sections<'a>,
    /// Sizes the new blocks started with (`rad`). They come last in the layout.
    radii: Vec<f64>,
    /// Continent that the new blocks belong to.
    fragment: usize,
    /// Cells of open water in its stored frame, with their section and share of the sphere.
    cells: Vec<(Vec3, usize, f64)>,
    min_wavelength_rad: f64,
    sea_level_crust_km: f64,
}

impl<'a> Trial<'a> {
    fn new(
        frame: &EditFrame,
        painted: &PlateLayout,
        sections: &'a Sections<'a>,
        sea: &[Cell],
        min_wavelength_rad: f64,
    ) -> Self {
        let mut layout = painted.clone();
        for basin in layout.warpings.iter_mut().filter(|w| w.thickness_km < 0.0) {
            basin.thickness_km = 0.0;
        }
        let new_blocks = &layout.cratons[layout.cratons.len() - sections.of_blocks.len()..];
        let radii = new_blocks.iter().map(|c| c.radius_rad).collect();
        let fragment = new_blocks[0].fragment;
        let rotation = layout.fragments[fragment].rotation;
        let cells = sea.par_iter().map(|cell| {
            let q = rotation.apply_inverse(cell.p);
            let coarse = frame.warp.coarse(q);
            let refined = frame.warp.refine(q, coarse, min_wavelength_rad);
            (refined, cell.section, cell.area)
        });
        Self {
            column: CrustColumn::new(&layout),
            warp: frame.warp,
            sections,
            radii,
            fragment,
            cells: cells.collect(),
            min_wavelength_rad,
            sea_level_crust_km: frame.sea_level_crust_km,
            layout,
        }
    }

    /// Grows the new blocks of each section by `growth_rad` from the size they started with.
    fn resize_blocks(&mut self, growth_rad: &[f64]) {
        let first = self.layout.cratons.len() - self.radii.len();
        let blocks = self.layout.cratons[first..].iter_mut();
        let sizes = self.radii.iter().zip(self.sections.of_blocks);
        for (block, (radius, &section)) in blocks.zip(sizes) {
            block.radius_rad = (radius + growth_rad[section]).max(LEAST_RADIUS_RAD);
        }
    }

    /// Resizes the blocks and returns how much sea turns into land in each section, as a share of
    /// the sphere.
    fn land_when_grown(&mut self, growth_rad: &[f64]) -> Vec<f64> {
        self.resize_blocks(growth_rad);
        let blocks = self.layout.cratons.clone();
        let crust = AssembledCrust::new(blocks, self.layout.rim_offset_rad, self.warp);
        let land: Vec<(usize, f64)> = self
            .cells
            .par_iter()
            .filter(|&&(q, ..)| self.is_land(&crust, q))
            .map(|&(_, section, area)| (section, area))
            .collect();
        self.sections.sum(land.into_iter())
    }

    fn is_land(&self, crust: &AssembledCrust, q: Vec3) -> bool {
        let mut rims = [f64::INFINITY; MAX_BLOCKS];
        let inside = crust.margin_with_own_rims(self.fragment, q, &mut rims);
        if inside <= 0.0 {
            return false;
        }
        let column = self.column.continental(
            &self.layout,
            self.fragment,
            q,
            &rims,
            inside,
            0.0,
            self.min_wavelength_rad,
        );
        column.thickness_km > self.sea_level_crust_km
    }
}
