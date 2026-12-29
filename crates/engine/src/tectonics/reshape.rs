//! Splits a plate in two and joins two plates into one.
//!
//! A split cuts the continents of a plate where they lay before they drifted, so both sides keep
//! the same history and matching coasts. A join only changes which plate carries what.

use rayon::prelude::*;

use crate::error::EngineError;

use super::checks::{MAX_FRAGMENTS, MAX_PLATES};
use super::edit::{EditFrame, rejected};
use super::layout::{ContinentPart, Fragment, LAYOUT_MESH_N, OceanCap, Plate, PlateLayout};
use super::plates::{PlateMap, cm_per_yr_to_rad_per_myr, free_plate_id};
use super::sphere::{
    Rotation, SphereMesh, Vec3, add_scaled, angle, cross, dot, km_to_rad, midpoint, unit,
};

/// Smallest piece worth cutting off, as a share of the sphere (about `200,000 km²`). Less than that
/// stays with the rest of its continent.
const MIN_PIECE_SHARE: f64 = 4.0e-4;
/// Shortest line that shows a direction.
const MIN_LINE_RAD: f64 = km_to_rad(100.0);
/// Speed at which each half of a split plate moves away from the cut (`cm/yr`). Together they open
/// about as fast as the Atlantic does.
const PARTING_CM_YR: f64 = 1.5;

/// Line drawn across a plate, in the layout's frame.
#[derive(Debug, Clone, Copy)]
pub(super) struct SplitLine {
    ends: [Vec3; 2],
}

/// Which side of a line something lies on: `0` where the line's normal points to, `1` opposite.
type Side = usize;

/// What a line does to one continent or patch of ocean floor.
enum Division {
    /// It lies on one side, but for scraps. `area` is all of it that was measured, as a share of the
    /// sphere.
    Whole { side: Side, area: f64 },
    /// The line cuts it.
    Cut([Piece; 2]),
}

/// Area on one side of a line.
#[derive(Debug, Clone, Copy, Default)]
struct Piece {
    /// Share of the sphere.
    area: f64,
    /// Sum of its points, weighted by area.
    sum: Vec3,
}

impl Piece {
    fn plus(self, other: Self) -> Self {
        Self {
            area: self.area + other.area,
            sum: add_scaled(self.sum, other.sum, 1.0),
        }
    }
}

impl SplitLine {
    pub(super) fn new(ends: [Vec3; 2]) -> Result<Self, EngineError> {
        let length_rad = angle(ends[0], ends[1]);
        if length_rad < MIN_LINE_RAD || length_rad > std::f64::consts::PI - MIN_LINE_RAD {
            return Err(rejected("draw a longer line to split a plate"));
        }
        Ok(Self { ends })
    }

    /// Normal of the great circle that meets the line's ends once the outline irregularity is
    /// applied, for something that moved to its place by `rotation`.
    fn normal(&self, frame: &EditFrame, rotation: &Rotation) -> Vec3 {
        let [a, b] = self
            .ends
            .map(|end| frame.warp.coarse(rotation.apply_inverse(end)));
        unit(cross(a, b))
    }

    /// Rotation vector (`rad/Myr`) that carries `side` away from the line.
    fn parting(&self, side: Side) -> Vec3 {
        let away = unit(cross(self.ends[0], self.ends[1]));
        let rate = cm_per_yr_to_rad_per_myr(PARTING_CM_YR);
        let signed = if side == 0 { rate } else { -rate };
        cross(midpoint(self.ends[0], self.ends[1]), away).map(|c| c * signed)
    }
}

/// Measures both sides of a cut. `place` gives the position of a sampled point within the piece,
/// before and after outline irregularity, or `None` outside it.
fn divide(
    mesh: &[(Vec3, f64)],
    normal: Vec3,
    middle: Vec3,
    place: impl Fn(Vec3) -> Option<[Vec3; 2]> + Sync,
) -> Division {
    let pieces = mesh
        .par_iter()
        .filter_map(|&(p, area)| {
            let [q, warped] = place(p)?;
            let mut pieces = [Piece::default(); 2];
            pieces[usize::from(dot(warped, normal) < 0.0)] = Piece {
                area,
                sum: q.map(|c| c * area),
            };
            Some(pieces)
        })
        .collect::<Vec<_>>()
        .into_iter()
        .fold([Piece::default(); 2], |[a, b], [c, d]| {
            [a.plus(c), b.plus(d)]
        });
    let [first, second] = pieces.map(|piece| piece.area);
    if first >= MIN_PIECE_SHARE && second >= MIN_PIECE_SHARE {
        Division::Cut(pieces)
    } else if first + second > 0.0 {
        Division::Whole {
            side: usize::from(second > first),
            area: first + second,
        }
    } else {
        // Too small for the mesh, or hidden below other plates.
        Division::Whole {
            side: usize::from(dot(middle, normal) < 0.0),
            area: 0.0,
        }
    }
}

/// The normal of a cut, as seen from `side`.
fn facing(normal: Vec3, side: Side) -> Vec3 {
    if side == 0 {
        normal
    } else {
        normal.map(|c| -c)
    }
}

/// What a split leaves on each side of its line.
#[derive(Default)]
struct Sides {
    /// Fragments with their new extent, by index into the layout; the second part of a cut one is
    /// new and has no index yet.
    fragments: [Vec<(Option<usize>, Fragment)>; 2],
    caps: [Vec<OceanCap>; 2],
    /// Share of the sphere that was measured on each side.
    area: [f64; 2],
}

impl Sides {
    const fn is_empty(&self, side: Side) -> bool {
        self.fragments[side].is_empty() && self.caps[side].is_empty()
    }

    fn add_fragment(&mut self, index: usize, fragment: &Fragment, normal: Vec3, how: &Division) {
        let pieces = match how {
            Division::Whole { side, area } => {
                self.fragments[*side].push((Some(index), fragment.clone()));
                self.area[*side] += area;
                return;
            }
            Division::Cut(pieces) => pieces,
        };
        let total = pieces[0].area + pieces[1].area;
        let (cuts, share) = fragment
            .part
            .as_ref()
            .map_or((&[][..], 1.0), |part| (&part.cuts, part.share));
        for (side, piece) in pieces.iter().enumerate() {
            let part = ContinentPart {
                whole: fragment.whole(index),
                cuts: [cuts, &[facing(normal, side)]].concat(),
                middle: unit(piece.sum),
                share: share * piece.area / total,
            };
            let fragment = Fragment {
                part: Some(part),
                ..fragment.clone()
            };
            self.fragments[side].push(((side == 0).then_some(index), fragment));
            self.area[side] += piece.area;
        }
    }

    fn add_cap(&mut self, cap: &OceanCap, normal: Vec3, how: &Division) {
        let pieces = match how {
            Division::Whole { side, area } => {
                self.caps[*side].push(cap.clone());
                self.area[*side] += area;
                return;
            }
            Division::Cut(pieces) => pieces,
        };
        for (side, piece) in pieces.iter().enumerate() {
            self.caps[side].push(OceanCap {
                handle: unit(piece.sum),
                cuts: [&cap.cuts[..], &[facing(normal, side)]].concat(),
                ..cap.clone()
            });
            self.area[side] += piece.area;
        }
    }
}

impl PlateLayout {
    /// Splits plate `index` along the great circle through `line`. The larger side stays the same
    /// plate; the other becomes a new one. Both start to move apart.
    pub(super) fn split_plate(
        &mut self,
        frame: &EditFrame,
        index: usize,
        line: &SplitLine,
    ) -> Result<(), EngineError> {
        if self.plates.len() >= MAX_PLATES {
            return Err(too_many_plates());
        }
        let sides = self.divide_plate(frame, index, line);
        if sides.is_empty(0) || sides.is_empty(1) {
            return Err(rejected(if self.carries_continent(index) {
                "the line has to cross the continent of this plate"
            } else {
                "the line has to cross this plate"
            }));
        }
        let new_side = usize::from(sides.area[0] >= sides.area[1]);
        let old_velocity = self.plates[index].angular_velocity;
        let new_index = self.plates.len();
        self.plates.push(Plate {
            id: free_plate_id(&self.plates),
            angular_velocity: old_velocity,
            ocean_caps: Vec::new(),
        });
        for (side, (fragments, caps)) in sides.fragments.into_iter().zip(sides.caps).enumerate() {
            let owner = if side == new_side { new_index } else { index };
            for (slot, mut fragment) in fragments {
                fragment.plate = Some(owner);
                match slot {
                    Some(slot) => self.fragments[slot] = fragment,
                    None => self.fragments.push(fragment),
                }
            }
            let plate = &mut self.plates[owner];
            plate.ocean_caps = caps;
            plate.angular_velocity = add_scaled(old_velocity, line.parting(side), 1.0);
        }
        if self.fragments.len() > MAX_FRAGMENTS {
            return Err(rejected("the continents are in too many pieces already"));
        }
        for owner in [index, new_index] {
            self.limit_motion(frame, owner);
        }
        Ok(())
    }

    fn divide_plate(&self, frame: &EditFrame, index: usize, line: &SplitLine) -> Sides {
        let map = PlateMap::of(self);
        let mesh = SphereMesh::new(LAYOUT_MESH_N).cells();
        let mut sides = Sides::default();
        for (i, fragment) in self.fragments.iter().enumerate() {
            if fragment.plate != Some(index) {
                continue;
            }
            let normal = line.normal(frame, &fragment.rotation);
            let middle = frame.warp.coarse(frame.fragment_middle(self, i));
            let how = divide(&mesh, normal, middle, |p| {
                if map.fragment_gap(i, p) > 0.0 {
                    return None;
                }
                let q = fragment.rotation.apply_inverse(p);
                let warped = frame.warp.coarse(q);
                (map.fragment_distance(i, warped) < 0.0).then_some([q, warped])
            });
            sides.add_fragment(i, fragment, normal, &how);
        }
        for cap in &self.plates[index].ocean_caps {
            let normal = line.normal(frame, &Rotation::IDENTITY);
            let how = divide(&mesh, normal, frame.warp.coarse(cap.handle), |p| {
                let warped = frame.warp.coarse(p);
                (cap.distance(warped) < 0.0 && map.plate_at(p) == index).then_some([p, warped])
            });
            sides.add_cap(cap, normal, &how);
        }
        sides
    }

    /// Makes plate `index` carry everything that plate `other` does and removes `other`. The joined
    /// plate moves as plate `index` did.
    pub(super) fn join_plates(
        &mut self,
        frame: &EditFrame,
        index: usize,
        other: usize,
    ) -> Result<(), EngineError> {
        if index == other {
            return Err(rejected("a plate cannot be joined with itself"));
        }
        for fragment in self.fragments.iter_mut().filter(|f| f.plate == Some(other)) {
            fragment.plate = Some(index);
        }
        let caps = std::mem::take(&mut self.plates[other].ocean_caps);
        self.plates[index].ocean_caps.extend(caps);
        let index = index - usize::from(index > other);
        self.remove_plate(other);
        self.limit_motion(frame, index);
        Ok(())
    }

    /// Removes a plate that carries no continent.
    pub(super) fn remove_plate(&mut self, index: usize) {
        self.plates.remove(index);
        for carrier in self.fragments.iter_mut().filter_map(|f| f.plate.as_mut()) {
            *carrier -= usize::from(*carrier > index);
        }
    }
}

pub(super) fn too_many_plates() -> EngineError {
    rejected(format!("a world holds at most {MAX_PLATES} plates"))
}

#[cfg(test)]
mod tests {
    use super::super::OPEN_OCEAN_LEVEL_KM;
    use super::super::provinces::CrustColumn;
    use super::super::sphere::{from_lat_lon_deg, lat_lon_deg, norm, north_east, walk};
    use super::super::{Archetype, PlateEdit, PlateInfo, TectonicParams, crust_column};
    use super::*;

    fn layout() -> PlateLayout {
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

    /// A line through the point a plate is held by.
    fn split(layout: &PlateLayout, plate: u8, bearing_deg: f64) -> PlateEdit {
        let at = info(layout, plate);
        let p = from_lat_lon_deg(at.lat_deg, at.lon_deg);
        let [north, east] = north_east(p);
        let (sin, cos) = bearing_deg.to_radians().sin_cos();
        let along = add_scaled(north.map(|c| c * cos), east, sin);
        let [from, to] = [-0.1, 0.1].map(|d| lat_lon_deg(walk(p, along, d)));
        PlateEdit::SplitPlate {
            plate,
            from_lat_deg: from.0,
            from_lon_deg: from.1,
            to_lat_deg: to.0,
            to_lon_deg: to.1,
        }
    }

    fn edited(layout: &PlateLayout, edits: &[PlateEdit]) -> PlateLayout {
        layout.edited(edits).expect("valid edit")
    }

    fn new_id(before: &PlateLayout) -> u8 {
        free_plate_id(&before.plates)
    }

    fn mesh() -> Vec<(Vec3, f64)> {
        SphereMesh::new(LAYOUT_MESH_N).cells()
    }

    /// Thickness of the continents (`km`), before plate boundaries act on them.
    fn crust_km(layout: &PlateLayout) -> Vec<f64> {
        let (map, column) = (PlateMap::of(layout), CrustColumn::new(layout));
        let at = |p| crust_column(layout, &map, &column, p, 0.0, 0.03).thickness_km;
        mesh().par_iter().map(|&(p, _)| at(p)).collect()
    }

    fn plate_ids(layout: &PlateLayout) -> Vec<u8> {
        let map = PlateMap::of(layout);
        let at = |p| layout.plates[map.plate_at(p)].id;
        mesh().par_iter().map(|&(p, _)| at(p)).collect()
    }

    fn differing<T: PartialEq>(a: &[T], b: &[T]) -> usize {
        a.iter().zip(b).filter(|(a, b)| a != b).count()
    }

    #[test]
    fn a_split_keeps_the_land_whole_until_the_parts_move() {
        let whole = layout();
        for bearing_deg in [0.0, 60.0, 130.0] {
            let parted = edited(&whole, &[split(&whole, 0, bearing_deg)]);
            assert_eq!(differing(&crust_km(&whole), &crust_km(&parted)), 0);

            let new = new_id(&whole);
            let [before, after] = [&whole, &parted].map(plate_ids);
            let mut cells = [0_usize; 256];
            for &id in &after {
                cells[usize::from(id)] += 1;
            }
            let [kept, split_off] = [cells[0], cells[usize::from(new)]];
            assert!(split_off > 200 && kept >= split_off / 2);
            // Trenches shift a little, because the halves no longer move alike.
            let elsewhere = before.iter().zip(&after);
            let elsewhere = elsewhere.filter(|&(&a, &b)| a != b && !(a == 0 && b == new));
            assert!(elsewhere.count() < before.len() / 100);
        }
    }

    #[test]
    fn halves_part_and_open_a_sea_with_matching_coasts() {
        let whole = layout();
        let parted = edited(&whole, &[split(&whole, 0, 60.0)]);
        let new = new_id(&whole);
        let [a, b] = [0, new].map(|id| {
            let index = parted.plate_index(id).expect("plate");
            parted.plates[index].angular_velocity
        });
        let relative = add_scaled(b, a, -1.0);
        let opening = norm(relative) / cm_per_yr_to_rad_per_myr(1.0);
        assert!((opening - 2.0 * PARTING_CM_YR).abs() < 1.0e-6);

        // Carried along its own motion, the new plate leaves ocean floor behind it.
        let continental = |crust: &[f64]| {
            let cells = mesh();
            let thick = cells.iter().zip(crust).filter(|&(_, &km)| km > 25.0);
            thick.map(|(&(_, w), _)| w).sum::<f64>()
        };
        let at = info(&parted, new);
        let far = edited(
            &parted,
            &[PlateEdit::Move {
                plate: new,
                lat_deg: -at.lat_deg,
                lon_deg: at.lon_deg + 180.0,
            }],
        );
        let gone = crust_km(&whole)
            .into_iter()
            .zip(crust_km(&far))
            .filter(|&(before, after)| before > 25.0 && after < 12.0)
            .count();
        assert!(gone > 100, "only {gone} cells turned into ocean");
        let [before, after] = [&whole, &far].map(|l| continental(&crust_km(l)));
        assert!(after > 0.6 * before && after < 1.2 * before);
    }

    #[test]
    fn joining_the_halves_undoes_a_split() {
        let whole = layout();
        for plate in [0, ocean_id(&whole)] {
            let new = new_id(&whole);
            let motion = info(&whole, plate).motion;
            let joined = edited(
                &whole,
                &[
                    split(&whole, plate, 20.0),
                    PlateEdit::JoinPlates { plate, with: new },
                    PlateEdit::SetMotion { plate, motion },
                ],
            );
            assert_eq!(joined.plates.len(), whole.plates.len());
            assert_eq!(differing(&crust_km(&whole), &crust_km(&joined)), 0);
            let changed = differing(&plate_ids(&whole), &plate_ids(&joined));
            assert!(changed < 140, "{changed} cells changed plates");
        }
    }

    #[test]
    fn a_joined_plate_carries_everything_and_moves_as_one() {
        let apart = layout();
        let joined = edited(&apart, &[PlateEdit::JoinPlates { plate: 1, with: 0 }]);
        assert_eq!(info(&joined, 1).continents, 2);
        assert!(joined.plate_index(0).is_err());
        let expected: Vec<u8> = plate_ids(&apart).iter().map(|&i| i.max(1)).collect();
        let changed = differing(&expected, &plate_ids(&joined));
        assert!(changed < expected.len() / 100, "{changed} cells changed");

        let gap = |l: &PlateLayout| {
            let frame = EditFrame::new(l, OPEN_OCEAN_LEVEL_KM);
            let [a, b] = [0, 1].map(|i| l.fragments[i].rotation.apply(frame.fragment_middle(l, i)));
            angle(a, b)
        };
        let moved = edited(
            &joined,
            &[
                PlateEdit::Move {
                    plate: 1,
                    lat_deg: 40.0,
                    lon_deg: -100.0,
                },
                PlateEdit::Turn {
                    plate: 1,
                    turn_deg: 70.0,
                },
            ],
        );
        assert!((gap(&moved) - gap(&joined)).abs() < 1.0e-9);

        // Ocean floor joins a continent just as well.
        let ocean = ocean_id(&apart);
        let mixed = edited(
            &apart,
            &[PlateEdit::JoinPlates {
                plate: ocean,
                with: 0,
            }],
        );
        let mixed = info(&mixed, ocean);
        assert_eq!((mixed.continents, mixed.radius_km), (1, None));
    }

    #[test]
    fn the_larger_side_stays_the_same_plate_even_if_no_continent_is_cut() {
        let apart = layout();
        let joined = edited(&apart, &[PlateEdit::JoinPlates { plate: 1, with: 0 }]);
        let new = new_id(&joined);
        // A short line half way between the continents, across the way from one to the other.
        let [a, b] = [0, 1].map(|id| {
            let at = info(&apart, id);
            from_lat_lon_deg(at.lat_deg, at.lon_deg)
        });
        let (between, across) = (midpoint(a, b), unit(cross(a, b)));
        let ends = [-0.1, 0.1].map(|d| lat_lon_deg(walk(between, across, d)));
        for [from, to] in [ends, [ends[1], ends[0]]] {
            let parted = edited(
                &joined,
                &[PlateEdit::SplitPlate {
                    plate: 1,
                    from_lat_deg: from.0,
                    from_lon_deg: from.1,
                    to_lat_deg: to.0,
                    to_lon_deg: to.1,
                }],
            );
            assert_eq!(parted.fragments.len(), joined.fragments.len(), "uncut");
            let ids = plate_ids(&parted);
            let cells = |id| -> usize { ids.iter().map(|&i| usize::from(i == id)).sum() };
            let [kept, split_off] = [1, new].map(cells);
            assert!(split_off > 0 && kept > split_off, "{kept} and {split_off}");
        }
    }

    #[test]
    fn half_an_ocean_plate_keeps_its_shape_when_moved() {
        let whole = layout();
        let ocean = ocean_id(&whole);
        let new = new_id(&whole);
        let parted = edited(&whole, &[split(&whole, ocean, 45.0)]);
        let moved = edited(
            &parted,
            &[PlateEdit::Move {
                plate: new,
                lat_deg: -30.0,
                lon_deg: 20.0,
            }],
        );
        let at = info(&moved, new);
        assert!((at.lat_deg + 30.0).abs() < 1.0e-6 && (at.lon_deg - 20.0).abs() < 1.0e-6);
        let shape = |l: &PlateLayout| {
            let cap = &l.plates[l.plate_index(new).expect("plate")].ocean_caps[0];
            dot(cap.center, cap.cuts[0])
        };
        assert!((shape(&moved) - shape(&parted)).abs() < 1.0e-9);
    }

    #[test]
    fn continents_can_be_split_again_and_again() {
        let mut current = layout();
        let start = crust_km(&current);
        for step in 0..5 {
            let bearing_deg = 37.0 * f64::from(step);
            current = edited(&current, &[split(&current, 0, bearing_deg)]);
        }
        assert_eq!(current.plates.len(), layout().plates.len() + 5);
        assert_eq!(differing(&start, &crust_km(&current)), 0);
        let shares: f64 = current
            .fragments
            .iter()
            .filter_map(|f| f.part.as_ref())
            .map(|part| part.share)
            .sum();
        assert!((shares - 1.0).abs() < 1.0e-6, "parts add up to {shares}");
    }

    #[test]
    fn impossible_splits_and_joins_are_rejected() {
        let layout = layout();
        let line = |plate, from: [f64; 2], to: [f64; 2]| PlateEdit::SplitPlate {
            plate,
            from_lat_deg: from[0],
            from_lon_deg: from[1],
            to_lat_deg: to[0],
            to_lon_deg: to[1],
        };
        let at = info(&layout, 0);
        let here = [at.lat_deg, at.lon_deg];
        // A great circle whose pole is the plate itself stays a quarter of the globe away.
        let far = [0.0, 90.0].map(|bearing: f64| {
            let p = from_lat_lon_deg(here[0], here[1]);
            let [north, east] = north_east(p);
            let (lat, lon) = lat_lon_deg(if bearing > 0.0 { east } else { north });
            [lat, lon]
        });
        for edit in [
            line(0, here, here),
            line(0, far[0], far[1]),
            line(200, far[0], here),
            line(0, [f64::NAN, 0.0], here),
            PlateEdit::JoinPlates { plate: 1, with: 1 },
            PlateEdit::JoinPlates {
                plate: 1,
                with: 200,
            },
        ] {
            assert!(
                layout.edited(std::slice::from_ref(&edit)).is_err(),
                "accepted {edit:?}"
            );
        }
    }

    #[test]
    fn layouts_saved_before_plates_could_be_split_still_load() {
        let layout = layout();
        let mut json = serde_json::to_value(&layout).expect("serialize");
        for plate in json["plates"].as_array_mut().expect("plates") {
            let plate = plate.as_object_mut().expect("plate");
            let caps = plate.remove("ocean_caps").expect("caps");
            plate.insert("ocean_cap".into(), caps.get(0).cloned().unwrap_or_default());
        }
        let loaded: PlateLayout = serde_json::from_value(json).expect("deserialize");
        assert_eq!(loaded, layout);
    }
}
