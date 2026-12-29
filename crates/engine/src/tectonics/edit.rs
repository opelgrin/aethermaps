//! Changes a user makes to the plates of a world.
//!
//! Positions and directions are given on the finished globe, never on a map, so every view edits
//! plates alike. Edits only touch the [`PlateLayout`]; boundaries and terrain follow from it.

use serde::{Deserialize, Serialize};

use crate::error::EngineError;
use crate::params::BoundedParam;

use super::checks::MAX_PLATES;
use super::continents::ContinentGeology;
use super::crust::OutlineWarp;
use super::layout::{Craton, OceanCap, Plate, PlateLayout, fragment_hold};
use super::plates::{cm_per_yr_to_rad_per_myr, free_plate_id, velocity_cm_yr};
use super::reshape::{SplitLine, too_many_plates};
use super::sphere::{
    RADIUS_KM, Rotation, Vec3, add_scaled, cross, dot, from_lat_lon_deg, km_to_rad, lat_lon_deg,
    norm, north_east, unit,
};
use super::stroke::Stroke;
use super::{OPEN_OCEAN_LEVEL_KM, TectonicWorld};

/// Most edits accepted at once.
const MAX_EDITS: usize = 2_048;
/// Most points that describe one stroke; the editor sends far fewer.
const MAX_STROKE_POINTS: usize = 1_024;
/// Motion of an ocean plate that was just added, typical of today's ocean plates.
const NEW_PLATE_MOTION: PlateMotion = PlateMotion {
    speed_cm_yr: 5.0,
    bearing_deg: 300.0,
    spin_deg_per_myr: 0.0,
};

/// How a plate moves, seen from its [`PlateInfo`] anchor.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlateMotion {
    /// Speed of the anchor (`cm/yr`).
    pub speed_cm_yr: f64,
    /// Heading of the anchor (`deg` clockwise from north).
    pub bearing_deg: f64,
    /// Turning about the anchor (`deg/Myr`, positive = clockwise).
    pub spin_deg_per_myr: f64,
}

/// One change to a layout. Plates are named by [`Plate::id`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlateEdit {
    /// Gives a plate a new motion.
    SetMotion {
        /// Plate to change.
        plate: u8,
        /// Its new motion.
        #[serde(flatten)]
        motion: PlateMotion,
    },
    /// Carries a continent or an ocean plate along the shortest path until its anchor lies at a
    /// new position. Its heading turns with the path, as it would on a real journey.
    Move {
        /// Plate to move.
        plate: u8,
        /// Latitude of the new anchor (`deg`).
        lat_deg: f64,
        /// Longitude of the new anchor (`deg`).
        lon_deg: f64,
    },
    /// Turns a continent on the spot; the plate's motion stays as it is.
    Turn {
        /// Plate whose continent turns.
        plate: u8,
        /// Clockwise angle (`deg`).
        turn_deg: f64,
    },
    /// Adds a plate that carries no continent.
    AddOceanPlate {
        /// Latitude of its center (`deg`).
        lat_deg: f64,
        /// Longitude of its center (`deg`).
        lon_deg: f64,
        /// Reach from the center (`km`); coasts and other ocean plates cut it short.
        radius_km: f64,
    },
    /// Changes the reach of an ocean plate.
    ResizeOceanPlate {
        /// Plate to resize.
        plate: u8,
        /// New reach (`km`).
        radius_km: f64,
    },
    /// Removes an ocean plate; its neighbours take over the sea floor.
    RemoveOceanPlate {
        /// Plate to remove.
        plate: u8,
    },
    /// Splits a plate along the great circle through two points. The smaller side becomes a new
    /// plate, and the two start to move apart. Land stays whole until it is moved.
    SplitPlate {
        /// Plate to split.
        plate: u8,
        /// Latitude of one end of the line (`deg`).
        from_lat_deg: f64,
        /// Longitude of that end (`deg`).
        from_lon_deg: f64,
        /// Latitude of the other end (`deg`).
        to_lat_deg: f64,
        /// Longitude of that end (`deg`).
        to_lon_deg: f64,
    },
    /// Joins two plates, usually neighbours, into one that moves as the first did.
    JoinPlates {
        /// Plate that remains.
        plate: u8,
        /// Plate that becomes part of it.
        with: u8,
    },
    /// Paints land with one stroke. It extends the painted continent it touches first; otherwise it
    /// becomes a continent of its own, on the plate of the land it touches or lies mostly on. The
    /// stroke tells how much land there is and roughly where, and the coast is up to the engine.
    PaintContinent {
        /// Course of the stroke as `[latitude, longitude]` (`deg`); a single point for a click.
        points: Vec<[f64; 2]>,
        /// Width of the stroke (`km`).
        width_km: f64,
        /// What its crust is made of.
        geology: ContinentGeology,
    },
    /// Removes a continent, or a part of a split one, from the plate that carries it. Sea floor
    /// takes its place, and the plate stays. The point only matters if the plate carries several.
    RemoveContinent {
        /// Plate that carries it.
        plate: u8,
        /// Latitude of a point on it (`deg`).
        lat_deg: f64,
        /// Longitude of that point (`deg`).
        lon_deg: f64,
    },
}

/// Position and motion of a plate as the editor shows them.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlateInfo {
    /// [`Plate::id`].
    pub id: u8,
    /// Latitude of the point the plate is held by (`deg`): the middle of its largest continent, or of
    /// the ocean plate.
    pub lat_deg: f64,
    /// Longitude of that point (`deg`).
    pub lon_deg: f64,
    /// Motion seen from there.
    #[serde(flatten)]
    pub motion: PlateMotion,
    /// Number of continents, or parts of them, that the plate carries.
    pub continents: usize,
    /// Reach of an ocean plate (`km`). `None` if the plate carries a continent, was joined from
    /// several, or fills whatever others leave, as none of these has a single reach to change.
    pub radius_km: Option<f64>,
}

pub(super) fn rejected(detail: impl Into<String>) -> EngineError {
    EngineError::InvalidPlates {
        detail: detail.into(),
    }
}

/// Speed limit of a dragged plate (`cm/yr`).
const fn speed_bound(value: f32) -> BoundedParam {
    bound("speed_cm_yr", value, 0.0, 15.0)
}

const fn spin_bound(value: f32) -> BoundedParam {
    bound("spin_deg_per_myr", value, -1.0, 1.0)
}

const fn radius_bound(value: f32) -> BoundedParam {
    bound("radius_km", value, 300.0, 12_000.0)
}

const fn continent_width_bound(value: f32) -> BoundedParam {
    bound("continent_width_km", value, 500.0, 6_000.0)
}

/// Longest stroke that paints a continent, half way around the globe.
const fn continent_length_bound(value: f32) -> BoundedParam {
    bound("continent_length_km", value, 0.0, 20_000.0)
}

const fn bound(name: &'static str, value: f32, min: f32, max: f32) -> BoundedParam {
    BoundedParam {
        name,
        value,
        min,
        max,
    }
}

impl PlateEdit {
    /// Adjustable values with their limits, set to those of a new ocean plate or continent.
    #[must_use]
    pub const fn bounded_fields() -> [BoundedParam; 5] {
        /// Reach suggested for a new ocean plate (`km`).
        const NEW_RADIUS_KM: f32 = 2_500.0;
        /// Width suggested for painting continents (`km`). A click then gives about half of
        /// Australia.
        const NEW_CONTINENT_WIDTH_KM: f32 = 2_200.0;
        [
            speed_bound(5.0),
            spin_bound(0.0),
            radius_bound(NEW_RADIUS_KM),
            continent_width_bound(NEW_CONTINENT_WIDTH_KM),
            continent_length_bound(0.0),
        ]
    }

    fn check(&self) -> Result<(), EngineError> {
        let finite = |value: f64| {
            if value.is_finite() {
                Ok(())
            } else {
                Err(rejected("an edit holds a value that is not a number"))
            }
        };
        let radius = |radius_km: f64| radius_bound(crate::grid::to_f32(radius_km)).check();
        match *self {
            Self::SetMotion { motion, .. } => {
                speed_bound(crate::grid::to_f32(motion.speed_cm_yr)).check()?;
                spin_bound(crate::grid::to_f32(motion.spin_deg_per_myr)).check()?;
                finite(motion.bearing_deg)
            }
            Self::Move {
                lat_deg, lon_deg, ..
            }
            | Self::RemoveContinent {
                lat_deg, lon_deg, ..
            } => finite(lat_deg + lon_deg),
            Self::PaintContinent {
                ref points,
                width_km,
                ..
            } => {
                if points.is_empty() || points.len() > MAX_STROKE_POINTS {
                    return Err(rejected("a stroke has too few or too many points"));
                }
                finite(points.iter().flatten().sum())?;
                continent_width_bound(crate::grid::to_f32(width_km)).check()
            }
            Self::Turn { turn_deg, .. } => finite(turn_deg),
            Self::AddOceanPlate {
                lat_deg,
                lon_deg,
                radius_km,
            } => {
                finite(lat_deg + lon_deg)?;
                radius(radius_km)
            }
            Self::ResizeOceanPlate { radius_km, .. } => radius(radius_km),
            Self::SplitPlate {
                from_lat_deg,
                from_lon_deg,
                to_lat_deg,
                to_lon_deg,
                ..
            } => finite(from_lat_deg + from_lon_deg + to_lat_deg + to_lon_deg),
            Self::RemoveOceanPlate { .. } | Self::JoinPlates { .. } => Ok(()),
        }
    }
}

/// Converts between a layout's own frame and the finished globe.
pub(super) struct EditFrame {
    globe: Rotation,
    pub(super) warp: OutlineWarp,
    /// Crust thickness that floats at sea level (`km`).
    pub(super) sea_level_crust_km: f64,
}

impl EditFrame {
    pub(super) fn new(layout: &PlateLayout, sea_level_crust_km: f64) -> Self {
        Self {
            globe: layout.params.globe_rotation(),
            warp: OutlineWarp::of(&layout.params),
            sea_level_crust_km,
        }
    }

    /// Point the user holds plate `index` by, in the layout's frame.
    pub(super) fn anchor(&self, layout: &PlateLayout, index: usize) -> Vec3 {
        let carried = (0..layout.fragments.len()).filter(|&i| {
            // Hold the largest continent: a point between several could lie on another plate.
            layout.fragments[i].plate == Some(index)
        });
        let largest = carried.max_by(|&a, &b| {
            let [a, b] = [a, b].map(|i| layout.fragment_size(i));
            a.total_cmp(&b)
        });
        if let Some(i) = largest {
            let middle = self.fragment_middle(layout, i);
            return layout.fragments[i].rotation.apply(middle);
        }
        let caps = layout.plates[index].ocean_caps.iter();
        caps.max_by(|a, b| a.radius_rad.total_cmp(&b.radius_rad))
            .map_or([0.0, 0.0, 1.0], |cap| cap.handle)
    }

    /// Middle of a fragment in the assembled frame, on the finished outline.
    pub(super) fn fragment_middle(&self, layout: &PlateLayout, fragment: usize) -> Vec3 {
        layout.fragments[fragment].part.as_ref().map_or_else(
            || self.warp.uncoarse(fragment_hold(&layout.cratons, fragment)),
            |part| part.middle,
        )
    }

    /// Carries a patch of ocean floor along. Its outline irregularity stays with the globe, so its
    /// center follows the point the patch is held by.
    fn carry_cap(&self, cap: &mut OceanCap, journey: &Rotation) {
        let handle = journey.apply(cap.handle);
        let landed = journey.apply(self.warp.coarse(cap.handle));
        let carry = journey.then(&Rotation::between(landed, self.warp.coarse(handle)));
        cap.center = unit(carry.apply(cap.center));
        for cut in &mut cap.cuts {
            *cut = unit(carry.apply(*cut));
        }
        cap.handle = unit(handle);
    }

    fn position(&self, lat_deg: f64, lon_deg: f64) -> Vec3 {
        self.globe
            .apply_inverse(from_lat_lon_deg(lat_deg.clamp(-90.0, 90.0), lon_deg))
    }

    /// Rotation vector (`rad/Myr`) of a plate that moves as described at `anchor`.
    fn angular_velocity(&self, anchor: Vec3, motion: PlateMotion) -> Vec3 {
        let [north, east] = north_east(self.globe.apply(anchor));
        let (sin, cos) = motion.bearing_deg.to_radians().sin_cos();
        let heading = self
            .globe
            .apply_inverse(add_scaled(north.map(|c| c * cos), east, sin));
        let rate = cm_per_yr_to_rad_per_myr(motion.speed_cm_yr);
        let spin = -motion.spin_deg_per_myr.to_radians();
        add_scaled(cross(anchor, heading).map(|c| c * rate), anchor, spin)
    }

    fn motion(&self, anchor: Vec3, angular_velocity: Vec3) -> PlateMotion {
        let [north, east] = north_east(self.globe.apply(anchor));
        let velocity = self.globe.apply(velocity_cm_yr(angular_velocity, anchor));
        PlateMotion {
            speed_cm_yr: norm(velocity),
            bearing_deg: dot(velocity, east)
                .atan2(dot(velocity, north))
                .to_degrees()
                .rem_euclid(360.0),
            spin_deg_per_myr: -dot(angular_velocity, anchor).to_degrees(),
        }
    }
}

impl PlateLayout {
    /// The layout after `edits`, applied in order. An edit that cannot be applied, or that leaves a
    /// layout no world can be built from, is reported with its index.
    pub fn edited(&self, edits: &[PlateEdit]) -> Result<Self, EngineError> {
        self.edited_at(edits, None)
    }

    /// Like [`Self::edited`], for a caller that knows the sea level of this layout (`km` of crust).
    /// Painted land is measured against it, and finding it takes time.
    pub fn edited_at(
        &self,
        edits: &[PlateEdit],
        sea_level_crust_km: Option<f64>,
    ) -> Result<Self, EngineError> {
        if edits.len() > MAX_EDITS {
            return Err(rejected("too many edits at once"));
        }
        let paints = |edit: &PlateEdit| matches!(edit, PlateEdit::PaintContinent { .. });
        let sea_level_crust_km = sea_level_crust_km.unwrap_or_else(|| {
            if edits.iter().any(paints) {
                TectonicWorld::from_layout(self.clone()).sea_level_crust_km()
            } else {
                OPEN_OCEAN_LEVEL_KM
            }
        });
        let frame = EditFrame::new(self, sea_level_crust_km);
        let mut layout = self.clone();
        for (index, edit) in edits.iter().enumerate() {
            edit.check()
                .and_then(|()| layout.apply(&frame, edit))
                .and_then(|()| layout.validate())
                .map_err(|err| EngineError::RejectedEdit {
                    index,
                    source: Box::new(err),
                })?;
        }
        Ok(layout)
    }

    /// Position and motion of every plate.
    #[must_use]
    pub fn plate_infos(&self) -> Vec<PlateInfo> {
        let frame = EditFrame::new(self, OPEN_OCEAN_LEVEL_KM);
        self.plates
            .iter()
            .enumerate()
            .map(|(i, plate)| {
                let anchor = frame.anchor(self, i);
                let (lat_deg, lon_deg) = lat_lon_deg(frame.globe.apply(anchor));
                PlateInfo {
                    id: plate.id,
                    lat_deg,
                    lon_deg,
                    motion: frame.motion(anchor, plate.angular_velocity),
                    continents: self.fragments.iter().filter(|f| f.plate == Some(i)).count(),
                    radius_km: self
                        .is_single_patch(i)
                        .then(|| plate.ocean_caps[0].radius_rad * RADIUS_KM),
                }
            })
            .collect()
    }

    pub(super) fn plate_index(&self, id: u8) -> Result<usize, EngineError> {
        self.plates
            .iter()
            .position(|p| p.id == id)
            .ok_or_else(|| rejected(format!("there is no plate {id}")))
    }

    fn ocean_plate_index(&self, id: u8) -> Result<usize, EngineError> {
        let index = self.plate_index(id)?;
        if self.carries_continent(index) {
            return Err(rejected("this plate carries a continent"));
        }
        Ok(index)
    }

    fn apply(&mut self, frame: &EditFrame, edit: &PlateEdit) -> Result<(), EngineError> {
        match *edit {
            PlateEdit::SetMotion { plate, motion } => {
                let index = self.plate_index(plate)?;
                let anchor = frame.anchor(self, index);
                self.plates[index].angular_velocity = frame.angular_velocity(anchor, motion);
            }
            PlateEdit::Move {
                plate,
                lat_deg,
                lon_deg,
            } => {
                let index = self.plate_index(plate)?;
                let target = frame.position(lat_deg, lon_deg);
                let journey = Rotation::between(frame.anchor(self, index), target);
                self.carry(frame, index, &journey);
                let plate = &mut self.plates[index];
                plate.angular_velocity = journey.apply(plate.angular_velocity);
            }
            PlateEdit::Turn { plate, turn_deg } => {
                let index = self.plate_index(plate)?;
                if !self.carries_continent(index) {
                    return Err(rejected("only plates with a continent can be turned"));
                }
                let anchor = frame.anchor(self, index);
                let turn = Rotation::about(anchor, -turn_deg.to_radians());
                self.carry(frame, index, &turn);
            }
            PlateEdit::AddOceanPlate {
                lat_deg,
                lon_deg,
                radius_km,
            } => {
                let anchor = frame.position(lat_deg, lon_deg);
                self.add_ocean_plate(frame, anchor, km_to_rad(radius_km))?;
            }
            PlateEdit::ResizeOceanPlate { plate, radius_km } => {
                let index = self.ocean_plate_index(plate)?;
                if !self.is_single_patch(index) {
                    return Err(rejected("this plate has no single reach to change"));
                }
                self.plates[index].ocean_caps[0].radius_rad = km_to_rad(radius_km);
            }
            PlateEdit::RemoveOceanPlate { plate } => {
                let index = self.ocean_plate_index(plate)?;
                if self.plates.len() == 1 {
                    return Err(rejected("a world needs at least one plate"));
                }
                self.remove_plate(index);
            }
            PlateEdit::SplitPlate {
                plate,
                from_lat_deg,
                from_lon_deg,
                to_lat_deg,
                to_lon_deg,
            } => {
                let index = self.plate_index(plate)?;
                let line = SplitLine::new([
                    frame.position(from_lat_deg, from_lon_deg),
                    frame.position(to_lat_deg, to_lon_deg),
                ])?;
                self.split_plate(frame, index, &line)?;
            }
            PlateEdit::JoinPlates { plate, with } => {
                let [index, other] = [self.plate_index(plate)?, self.plate_index(with)?];
                self.join_plates(frame, index, other)?;
            }
            PlateEdit::PaintContinent {
                ref points,
                width_km,
                geology,
            } => {
                let points: Vec<Vec3> = points
                    .iter()
                    .map(|&[lat_deg, lon_deg]| frame.position(lat_deg, lon_deg))
                    .collect();
                let stroke = Stroke::new(&points, km_to_rad(0.5 * width_km));
                continent_length_bound(crate::grid::to_f32(stroke.length_rad() * RADIUS_KM))
                    .check()?;
                self.paint_continent(frame, &stroke, geology)?;
            }
            PlateEdit::RemoveContinent {
                plate,
                lat_deg,
                lon_deg,
            } => {
                let index = self.plate_index(plate)?;
                self.remove_continent(frame, index, frame.position(lat_deg, lon_deg))?;
            }
        }
        Ok(())
    }

    fn add_ocean_plate(
        &mut self,
        frame: &EditFrame,
        anchor: Vec3,
        radius_rad: f64,
    ) -> Result<(), EngineError> {
        if self.plates.len() >= MAX_PLATES {
            return Err(too_many_plates());
        }
        self.plates.push(Plate {
            id: free_plate_id(&self.plates),
            angular_velocity: frame.angular_velocity(anchor, NEW_PLATE_MOTION),
            ocean_caps: vec![OceanCap {
                center: frame.warp.coarse(anchor),
                radius_rad,
                handle: anchor,
                cuts: Vec::new(),
            }],
        });
        self.uncover_handles(frame);
        Ok(())
    }

    /// Rotates everything that plate `index` carries.
    fn carry(&mut self, frame: &EditFrame, index: usize, rotation: &Rotation) {
        for fragment in self.fragments.iter_mut().filter(|f| f.plate == Some(index)) {
            fragment.rotation = fragment.rotation.then(rotation);
        }
        for cap in &mut self.plates[index].ocean_caps {
            frame.carry_cap(cap, rotation);
        }
    }

    /// Whether plate `index` is one patch of ocean floor with an edge of its own and nothing else.
    fn is_single_patch(&self, index: usize) -> bool {
        matches!(&self.plates[index].ocean_caps[..], [cap] if !cap.reaches_around_globe())
            && !self.carries_continent(index)
    }

    /// Size of a fragment relative to others.
    fn fragment_size(&self, index: usize) -> f64 {
        let fragment = &self.fragments[index];
        let whole = fragment.whole(index);
        let blocks = self.cratons.iter().filter(|c| c.fragment == whole);
        let share = fragment.part.as_ref().map_or(1.0, |part| part.share);
        share * blocks.map(Craton::size).sum::<f64>()
    }

    /// Slows plate `index` down to what [`PlateEdit::SetMotion`] accepts.
    pub(super) fn limit_motion(&mut self, frame: &EditFrame, index: usize) {
        let anchor = frame.anchor(self, index);
        let motion = frame.motion(anchor, self.plates[index].angular_velocity);
        let limit = |value: f64, bound: BoundedParam| {
            value.clamp(f64::from(bound.min), f64::from(bound.max))
        };
        let limited = PlateMotion {
            speed_cm_yr: limit(motion.speed_cm_yr, speed_bound(0.0)),
            spin_deg_per_myr: limit(motion.spin_deg_per_myr, spin_bound(0.0)),
            ..motion
        };
        if limited != motion {
            self.plates[index].angular_velocity = frame.angular_velocity(anchor, limited);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Archetype, TectonicParams, TectonicWorld};
    use super::*;

    fn tilted_layout() -> PlateLayout {
        PlateLayout::generate(&TectonicParams {
            globe_tilt_deg: 50.0,
            globe_tilt_lon_deg: 30.0,
            ..Archetype::EarthLike.params()
        })
        .expect("layout")
    }

    fn info(layout: &PlateLayout, id: u8) -> PlateInfo {
        let infos = layout.plate_infos();
        *infos.iter().find(|p| p.id == id).expect("plate exists")
    }

    fn ocean_id(layout: &PlateLayout) -> u8 {
        let ocean = layout.plates.iter().find(|p| !p.ocean_caps.is_empty());
        ocean.expect("ocean plate").id
    }

    fn assert_near(a: f64, b: f64) {
        assert!((a - b).abs() < 1.0e-6, "{a} is not {b}");
    }

    fn assert_motion(a: PlateMotion, b: PlateMotion) {
        assert_near(a.speed_cm_yr, b.speed_cm_yr);
        assert_near(a.bearing_deg, b.bearing_deg);
        assert_near(a.spin_deg_per_myr, b.spin_deg_per_myr);
    }

    #[test]
    fn plates_take_the_motion_they_are_given() {
        let layout = tilted_layout();
        let motion = PlateMotion {
            speed_cm_yr: 7.0,
            bearing_deg: 215.0,
            spin_deg_per_myr: 0.4,
        };
        for plate in [0, ocean_id(&layout)] {
            let edited = layout
                .edited(&[PlateEdit::SetMotion { plate, motion }])
                .expect("valid edit");
            assert_motion(info(&edited, plate).motion, motion);
            assert_eq!(edited.fragments, layout.fragments);
        }
    }

    #[test]
    fn restating_a_motion_changes_nothing() {
        let layout = tilted_layout();
        for plate in layout.plate_infos() {
            let edited = layout
                .edited(&[PlateEdit::SetMotion {
                    plate: plate.id,
                    motion: plate.motion,
                }])
                .expect("generated motions are within the limits");
            for (a, b) in edited.plates.iter().zip(&layout.plates) {
                let change = add_scaled(a.angular_velocity, b.angular_velocity, -1.0);
                assert!(norm(change) < 1.0e-12);
            }
        }
    }

    #[test]
    fn moved_plates_arrive_where_they_are_dropped() {
        let layout = tilted_layout();
        for plate in [0, ocean_id(&layout)] {
            let before = info(&layout, plate);
            for (lat_deg, lon_deg) in [
                (12.0, -170.0),
                (-85.0, 40.0),
                (-before.lat_deg, before.lon_deg + 180.0),
            ] {
                let edited = layout
                    .edited(&[PlateEdit::Move {
                        plate,
                        lat_deg,
                        lon_deg,
                    }])
                    .expect("valid edit");
                let after = info(&edited, plate);
                assert_near(after.lat_deg, lat_deg);
                assert_near((after.lon_deg - lon_deg + 540.0).rem_euclid(360.0), 180.0);
                assert_near(after.motion.speed_cm_yr, before.motion.speed_cm_yr);
                assert_near(
                    after.motion.spin_deg_per_myr,
                    before.motion.spin_deg_per_myr,
                );
            }
        }
    }

    #[test]
    fn turning_keeps_the_place_and_motion_of_a_continent() {
        let layout = tilted_layout();
        let turn = |turn_deg| PlateEdit::Turn { plate: 0, turn_deg };
        let turned = layout.edited(&[turn(40.0)]).expect("valid edit");
        let (before, after) = (info(&layout, 0), info(&turned, 0));
        assert_near(after.lat_deg, before.lat_deg);
        assert_near(after.lon_deg, before.lon_deg);
        assert_motion(after.motion, before.motion);
        assert_ne!(turned.fragments[0], layout.fragments[0]);

        let back = turned.edited(&[turn(-40.0)]).expect("valid edit");
        let p = [0.6, 0.0, 0.8];
        let [a, b] = [&back, &layout].map(|l| l.fragments[0].rotation.apply(p));
        assert!(norm(add_scaled(a, b, -1.0)) < 1.0e-12);
    }

    #[test]
    fn ocean_plates_come_and_go_without_renaming_others() {
        let layout = tilted_layout();
        let removed = ocean_id(&layout);
        let last = layout.plates.last().expect("plates").id;
        assert_ne!(removed, last);
        let without = layout
            .edited(&[PlateEdit::RemoveOceanPlate { plate: removed }])
            .expect("valid edit");
        assert_eq!(without.plates.len(), layout.plates.len() - 1);
        assert_eq!(info(&without, last), info(&layout, last));

        let added = without
            .edited(&[PlateEdit::AddOceanPlate {
                lat_deg: -20.0,
                lon_deg: 100.0,
                radius_km: 2_000.0,
            }])
            .expect("valid edit");
        let plate = info(&added, removed);
        assert_near(plate.lat_deg, -20.0);
        assert_near(plate.lon_deg, 100.0);
        assert_near(plate.radius_km.expect("ocean plate"), 2_000.0);

        let resized = added
            .edited(&[PlateEdit::ResizeOceanPlate {
                plate: removed,
                radius_km: 4_000.0,
            }])
            .expect("valid edit");
        assert_near(
            info(&resized, removed).radius_km.expect("ocean plate"),
            4_000.0,
        );
    }

    #[test]
    fn impossible_edits_are_rejected() {
        let layout = tilted_layout();
        let ocean = ocean_id(&layout);
        let motion = PlateMotion {
            speed_cm_yr: 99.0,
            ..NEW_PLATE_MOTION
        };
        let add = PlateEdit::AddOceanPlate {
            lat_deg: 0.0,
            lon_deg: 0.0,
            radius_km: 2_000.0,
        };
        let one = |edit| vec![edit];
        for edits in [
            one(PlateEdit::SetMotion { plate: 0, motion }),
            one(PlateEdit::RemoveOceanPlate { plate: 0 }),
            one(PlateEdit::RemoveOceanPlate { plate: 200 }),
            one(PlateEdit::Turn {
                plate: ocean,
                turn_deg: 5.0,
            }),
            one(PlateEdit::ResizeOceanPlate {
                plate: ocean,
                radius_km: 1.0,
            }),
            one(PlateEdit::Move {
                plate: 0,
                lat_deg: f64::NAN,
                lon_deg: 0.0,
            }),
            vec![add; MAX_PLATES],
        ] {
            assert!(layout.edited(&edits).is_err(), "accepted {edits:?}");
        }
    }

    #[test]
    fn the_strongest_motion_an_edit_allows_is_valid() {
        let motion = PlateMotion {
            speed_cm_yr: 15.0,
            bearing_deg: 10.0,
            spin_deg_per_myr: -1.0,
        };
        let edit = PlateEdit::SetMotion { plate: 0, motion };
        tilted_layout().edited(&[edit]).expect("within the limits");
    }

    #[test]
    fn a_new_motion_leaves_distant_ground_alone() {
        // A world with long island arcs away from the edited plate.
        let layout = PlateLayout::generate(&TectonicParams {
            layout_seed: 2,
            ..Archetype::EarthLike.params()
        })
        .expect("layout");
        let edit = PlateEdit::SetMotion {
            plate: 0,
            motion: PlateMotion {
                speed_cm_yr: 9.0,
                bearing_deg: 90.0,
                spin_deg_per_myr: 0.0,
            },
        };
        let after = layout.edited(&[edit]).expect("valid edit");
        let [before, after] = [layout, after].map(|l| {
            TectonicWorld::from_layout(l)
                .rasterize(256, 128)
                .expect("valid dimensions")
        });
        // Land changes only near the plate that was edited, in its own cells or next to them.
        let own = |x: usize, y: usize| *before.plate.get(x, y) == 0 || *after.plate.get(x, y) == 0;
        let (mut far, mut changed) = (0, 0);
        for y in 12..116 {
            for x in 0..256 {
                let near = (y - 12..=y + 12)
                    .step_by(3)
                    .any(|v| (0..=48).step_by(3).any(|u| own((x + 232 + u) % 256, v)));
                if near {
                    continue;
                }
                far += 1;
                let [a, b] = [&before, &after].map(|m| *m.base_elevation_m.get(x, y) >= 0.0);
                changed += usize::from(a != b);
            }
        }
        assert!(far > 5_000, "only {far} cells lie far away");
        assert!(
            changed * 500 < far,
            "{changed} of {far} distant cells flipped"
        );
    }

    #[test]
    fn a_rejected_edit_is_named_by_its_place_in_the_list() {
        let fine = |turn_deg| PlateEdit::Turn { plate: 0, turn_deg };
        let missing = PlateEdit::RemoveOceanPlate { plate: 200 };
        let too_wide = PlateEdit::AddOceanPlate {
            lat_deg: 0.0,
            lon_deg: 0.0,
            radius_km: 1.0e6,
        };
        for bad in [missing, too_wide] {
            let error = tilted_layout()
                .edited(&[fine(10.0), bad, fine(20.0)])
                .expect_err("rejected");
            assert_eq!(error.edit_index(), Some(1));
        }
    }
}
