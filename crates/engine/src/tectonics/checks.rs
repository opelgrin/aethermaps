//! Checks on plate layouts that come from a file or from edits.

use crate::error::EngineError;

use super::land_fit::LEAST_RADIUS_RAD;
use super::layout::{Plate, PlateLayout};
use super::params::TectonicParams;
use super::plates::cm_per_yr_to_rad_per_myr;
use super::provinces::MAX_BLOCKS;
use super::sphere::{Vec3, norm};

/// Most plates a layout may have.
pub(super) const MAX_PLATES: usize = 24;
/// Most fragments the crust index covers.
pub(super) const MAX_FRAGMENTS: usize = u64::BITS as usize;
/// Most joins, warpings, or hotspots; generated layouts have far fewer.
const MAX_FEATURES: usize = 1_024;
/// Most cuts around one piece of a plate.
const MAX_CUTS: usize = 64;
/// Fastest motion of any point on a plate (`cm/yr`), above every speed and spin an edit allows.
const MAX_RATE_CM_YR: f64 = 20.0;

fn ensure(ok: bool, what: &str) -> Result<(), EngineError> {
    if ok {
        Ok(())
    } else {
        Err(EngineError::InvalidPlates {
            detail: what.to_string(),
        })
    }
}

fn is_unit(v: Vec3) -> bool {
    (norm(v) - 1.0).abs() < 1.0e-6
}

/// Whether `value` is an angle on the sphere; false for NaN.
fn is_arc(value: f64) -> bool {
    (0.0..=std::f64::consts::PI).contains(&value)
}

fn are_cuts(cuts: &[Vec3]) -> bool {
    cuts.len() <= MAX_CUTS && cuts.iter().copied().all(is_unit)
}

impl PlateLayout {
    /// Checks that a world can be built from this layout.
    pub fn validate(&self) -> Result<(), EngineError> {
        self.check_params()?;
        self.check_plates()?;
        self.check_crust()?;
        self.check_features()
    }

    /// Edited plates can leave more or less ocean than the generator offers.
    fn check_params(&self) -> Result<(), EngineError> {
        let share = self.params.ocean_fraction;
        ensure(
            (0.0..=1.0).contains(&share),
            "the ocean share is out of range",
        )?;
        TectonicParams {
            ocean_fraction: TectonicParams::default().ocean_fraction,
            ..self.params
        }
        .validate()
    }

    fn check_plates(&self) -> Result<(), EngineError> {
        let max_rate = cm_per_yr_to_rad_per_myr(MAX_RATE_CM_YR);
        ensure(
            (1..=MAX_PLATES).contains(&self.plates.len()),
            "too few or too many plates",
        )?;
        for (i, plate) in self.plates.iter().enumerate() {
            let Plate {
                id,
                angular_velocity,
                ref ocean_caps,
            } = *plate;
            ensure(
                usize::from(id) < MAX_PLATES && self.plates[..i].iter().all(|p| p.id != id),
                "plate identifiers must be small and differ",
            )?;
            ensure(norm(angular_velocity) <= max_rate, "a plate is too fast")?;
            ensure(
                ocean_caps.len() <= MAX_PLATES
                    && ocean_caps.iter().all(|cap| {
                        is_unit(cap.center)
                            && is_unit(cap.handle)
                            && is_arc(cap.radius_rad)
                            && are_cuts(&cap.cuts)
                    }),
                "an ocean plate has no valid position",
            )?;
            ensure(
                self.carries_continent(i) || !ocean_caps.is_empty(),
                "each plate must carry a continent or ocean floor",
            )?;
        }
        Ok(())
    }

    fn check_crust(&self) -> Result<(), EngineError> {
        let fragments = &self.fragments;
        ensure(fragments.len() <= MAX_FRAGMENTS, "too many continents")?;
        for (i, fragment) in fragments.iter().enumerate() {
            ensure(
                fragment.part.as_ref().is_none_or(|part| {
                    are_cuts(&part.cuts)
                        && is_unit(part.middle)
                        && part.share > 0.0
                        && part.share <= 1.0
                }),
                "a part of a continent is out of range",
            )?;
            let whole = fragment.whole(i);
            let blocks = self.cratons.iter().filter(|c| c.fragment == whole).count();
            ensure(
                (1..=MAX_BLOCKS).contains(&blocks),
                "a continent has too few or too many blocks",
            )?;
            ensure(
                fragment.rotation.is_valid()
                    && fragment.plate.is_none_or(|p| p < self.plates.len()),
                "a continent has no valid position",
            )?;
            ensure(
                !(fragment.removed && fragment.plate.is_some()),
                "a removed continent still lies on a plate",
            )?;
        }
        ensure(
            self.rim_offset_rad.abs() <= std::f64::consts::PI,
            "the rim offset is off",
        )?;
        for craton in &self.cratons {
            ensure(
                craton.fragment < fragments.len()
                    && craton.spine.into_iter().all(is_unit)
                    && (is_arc(craton.radius_rad)
                        || craton.standalone
                            && (LEAST_RADIUS_RAD..0.0).contains(&craton.radius_rad))
                    && (0.0..=1.0).contains(&craton.shield)
                    && craton.age_ma.is_finite(),
                "a crust block is out of range",
            )?;
        }
        Ok(())
    }

    fn check_features(&self) -> Result<(), EngineError> {
        let largest = self.sutures.len().max(self.warpings.len());
        ensure(
            largest.max(self.hotspots.len()) <= MAX_FEATURES,
            "too many geological features",
        )?;
        ensure(
            self.sutures.iter().all(|s| {
                let [a, b] = s.cratons.map(|c| self.cratons.get(c).map(|c| c.fragment));
                a.is_some()
                    && a == b
                    && [s.age_ma, s.root_km, s.opening]
                        .into_iter()
                        .all(f64::is_finite)
            }),
            "a join between blocks is out of range",
        )?;
        ensure(
            self.warpings.iter().all(|w| {
                w.fragment < self.fragments.len()
                    && is_unit(w.center)
                    && w.reach_rad > 0.0
                    && is_arc(w.reach_rad)
                    && w.thickness_km.is_finite()
            }),
            "a highland or basin is out of range",
        )?;
        ensure(
            self.hotspots
                .iter()
                .all(|h| is_unit(h.center) && h.vigour.is_finite()),
            "a hotspot is out of range",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Archetype, Rotation};
    use super::*;

    #[test]
    fn every_archetype_is_valid_and_broken_layouts_are_not() {
        for archetype in Archetype::ALL {
            let layout = PlateLayout::generate(&archetype.params()).expect("layout");
            layout.validate().expect("generated layouts are valid");
        }
        let good = PlateLayout::generate(&Archetype::EarthLike.params()).expect("layout");
        let breakages: [fn(&mut PlateLayout); 12] = [
            |l| l.plates.clear(),
            |l| l.plates[1].id = l.plates[0].id,
            |l| l.plates[0].angular_velocity[1] = f64::NAN,
            |l| l.plates[0].angular_velocity[1] = 1.0,
            |l| l.fragments[0].plate = Some(200),
            |l| l.fragments[1].plate = Some(0),
            |l| l.fragments[0].rotation = Rotation::about([1.0, 1.0, 0.0], 0.5),
            |l| l.cratons[0].fragment = 99,
            |l| l.cratons[0].spine[0] = [0.0; 3],
            |l| l.sutures[0].cratons[1] = 500,
            |l| l.hotspots[0].center = [f64::INFINITY, 0.0, 0.0],
            |l| l.params.ocean_fraction = 2.0,
        ];
        for (i, breakage) in breakages.into_iter().enumerate() {
            let mut layout = good.clone();
            breakage(&mut layout);
            assert!(layout.validate().is_err(), "breakage {i} went unnoticed");
        }
    }
}
