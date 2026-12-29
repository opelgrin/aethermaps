//! A blank ocean world: a single plate of ocean floor to build plates and continents on.
//!
//! Its patch of ocean floor reaches around the globe and lies beneath all others (see
//! [`OceanCap::reaches_around_globe`]), so an added plate has the reach the user gave it.

use rayon::prelude::*;

use super::edit::EditFrame;
use super::layout::{LAYOUT_MESH_N, OceanCap, Plate, PlateLayout};
use super::params::TectonicParams;
use super::plates::PlateMap;
use super::sphere::{SphereMesh, angle, km_to_rad};

impl PlateLayout {
    /// One plate of ocean floor around the whole globe, at rest, to build a world on from scratch.
    /// `seed` shapes the irregular outlines of whatever is added.
    #[must_use]
    pub fn blank_ocean(seed: u64) -> Self {
        let handle = [1.0, 0.0, 0.0];
        Self {
            params: TectonicParams {
                layout_seed: seed,
                detail_seed: seed,
                ocean_fraction: 1.0,
                ..TectonicParams::default()
            },
            cratons: Vec::new(),
            rim_offset_rad: 0.0,
            fragments: Vec::new(),
            sutures: Vec::new(),
            warpings: Vec::new(),
            plates: vec![Plate {
                id: 0,
                angular_velocity: [0.0; 3],
                ocean_caps: vec![OceanCap {
                    center: handle,
                    radius_rad: OceanCap::AROUND_GLOBE_RAD,
                    handle,
                    cuts: Vec::new(),
                }],
            }],
            hotspots: Vec::new(),
        }
    }

    /// Moves the handles of patches that reach around the globe out from under the plate that was
    /// added last, to the nearest place with open water around it.
    pub(super) fn uncover_handles(&mut self, frame: &EditFrame) {
        /// Open water that keeps a handle clear of other plates.
        const CLEAR_RAD: f64 = km_to_rad(1_500.0);
        let map = PlateMap::of(self);
        let added = self.plates.len() - 1;
        for (index, plate) in self.plates.iter_mut().enumerate() {
            for cap in &mut plate.ocean_caps {
                if !cap.reaches_around_globe() || map.plate_at(cap.handle) != added {
                    continue;
                }
                let cells = SphereMesh::new(LAYOUT_MESH_N).cells();
                let own = cells
                    .par_iter()
                    .filter(|&&(p, _)| map.plate_at(p) == index)
                    .map(|&(p, _)| {
                        (
                            map.open_water_rad(p).min(CLEAR_RAD),
                            angle(p, cap.handle),
                            p,
                        )
                    });
                // The clearest place, and among those that are clear enough the nearest.
                let best = own.max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.total_cmp(&a.1)));
                if let Some((_, _, handle)) = best {
                    cap.handle = handle;
                    cap.center = frame.warp.coarse(handle);
                }
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::sphere::from_lat_lon_deg;
    use super::super::tests::{FINE, MAX_JUMP_KM, largest_jump};
    use super::super::{ContinentGeology, PlateEdit, PlateInfo, PlateMotion, TectonicWorld};
    use super::*;

    const WIDTH: usize = 512;
    const HEIGHT: usize = 256;

    fn edited(layout: &PlateLayout, edits: &[PlateEdit]) -> PlateLayout {
        let edited = layout.edited(edits).expect("valid edits");
        let text = serde_json::to_string(&edited).expect("serializes");
        let read: PlateLayout = serde_json::from_str(&text).expect("reads back");
        assert_eq!(read, edited, "files keep the layout");
        edited
    }

    fn info(layout: &PlateLayout, id: u8) -> PlateInfo {
        let infos = layout.plate_infos();
        *infos.iter().find(|p| p.id == id).expect("plate exists")
    }

    const fn add_plate(lat_deg: f64, lon_deg: f64, radius_km: f64) -> PlateEdit {
        PlateEdit::AddOceanPlate {
            lat_deg,
            lon_deg,
            radius_km,
        }
    }

    fn add_land(lat_deg: f64, lon_deg: f64, radius_km: f64) -> PlateEdit {
        PlateEdit::PaintContinent {
            points: vec![[lat_deg, lon_deg]],
            width_km: 2.0 * radius_km,
            geology: ContinentGeology::Mixed,
        }
    }

    /// Splits plate 0 of a blank world from south to north, so that the halves lie east and west.
    const HALVE: PlateEdit = PlateEdit::SplitPlate {
        plate: 0,
        from_lat_deg: -20.0,
        from_lon_deg: 0.0,
        to_lat_deg: 20.0,
        to_lon_deg: 0.0,
    };

    /// Two halves of the globe that close in on each other, with a continent on each.
    pub(in super::super) fn world_from_scratch() -> PlateLayout {
        let halves = edited(
            &PlateLayout::blank_ocean(4),
            &[
                HALVE,
                add_land(10.0, 40.0, 2_500.0),
                add_land(-15.0, -45.0, 1_800.0),
            ],
        );
        let motion = |plate, bearing_deg| PlateEdit::SetMotion {
            plate,
            motion: PlateMotion {
                speed_cm_yr: 4.0,
                bearing_deg,
                spin_deg_per_myr: 0.0,
            },
        };
        let infos = halves.plate_infos();
        let motions: Vec<PlateEdit> = infos
            .iter()
            .map(|p| motion(p.id, if p.lon_deg > 0.0 { 270.0 } else { 90.0 }))
            .collect();
        edited(&halves, &motions)
    }

    fn share_of(layout: &PlateLayout, id: u8) -> f64 {
        let maps = TectonicWorld::from_layout(layout.clone())
            .rasterize(WIDTH, HEIGHT)
            .expect("maps");
        let own = maps
            .plate
            .as_slice()
            .iter()
            .map(|&p| f32::from(u8::from(p == id)));
        let own = crate::grid::Grid::from_vec(WIDTH, HEIGHT, own.collect()).expect("grid");
        own.area_weighted_fraction(|v| v > 0.5)
    }

    #[test]
    fn a_blank_ocean_is_one_resting_plate_under_deep_water() {
        let layout = edited(&PlateLayout::blank_ocean(3), &[]);
        let world = TectonicWorld::from_layout(layout.clone());
        assert_eq!(world.boundaries(), []);
        let maps = world.rasterize(WIDTH, HEIGHT).expect("maps");
        assert!(maps.plate.as_slice().iter().all(|&p| p == 0));
        let (deepest, highest) = maps.base_elevation_m.min_max();
        assert!(
            deepest > -7_000.0 && highest < -4_000.0,
            "{deepest}..{highest} m"
        );
        let plate = info(&layout, 0);
        assert!(plate.radius_km.is_none() && plate.continents == 0);
        assert!(plate.motion.speed_cm_yr < 1.0e-12);
    }

    #[test]
    fn added_plates_have_the_reach_they_are_given() {
        let blank = PlateLayout::blank_ocean(3);
        // On top of the first plate's handle, around a pole, and across the date line.
        for (lat_deg, lon_deg) in [(0.0, 0.0), (-88.0, 60.0), (30.0, 178.0)] {
            for radius_km in [1_500.0, 3_000.0, 8_000.0] {
                let layout = edited(&blank, &[add_plate(lat_deg, lon_deg, radius_km)]);
                let expected = 0.5 * (1.0 - km_to_rad(radius_km).cos());
                let share = share_of(&layout, 1);
                // The natural irregularity of outlines stretches some places and squeezes others.
                assert!(
                    (0.6..1.6).contains(&(share / expected)),
                    "{radius_km} km at {lat_deg}, {lon_deg}: {share} of the globe, not {expected}"
                );
                let map = PlateMap::of(&layout);
                for (i, plate) in layout.plates.iter().enumerate() {
                    let handle = plate.ocean_caps[0].handle;
                    assert_eq!(map.plate_at(handle), i, "a handle lies on its own plate");
                }
            }
        }
    }

    #[test]
    fn a_blank_ocean_splits_into_halves_that_part() {
        let blank = PlateLayout::blank_ocean(3);
        let halves = edited(&blank, &[HALVE]);
        assert_eq!(halves.plates.len(), 2);
        let share = share_of(&halves, 0);
        assert!((share - 0.5).abs() < 0.06, "one half covers {share}");
        let world = TectonicWorld::from_layout(halves.clone());
        // On a globe, halves that part on one side meet on the other.
        let closing = |lon_deg: f64| {
            let p = from_lat_lon_deg(0.0, lon_deg);
            let near = world.boundaries().iter();
            near.min_by(|a, b| angle(a.ends[0], p).total_cmp(&angle(b.ends[0], p)))
                .expect("boundary")
                .convergence_cm_yr
        };
        assert!(closing(0.0) < -2.0, "no new ocean opens along the line");
        assert!(closing(180.0) > 2.0, "nothing closes opposite the line");

        let joined = edited(&halves, &[PlateEdit::JoinPlates { plate: 0, with: 1 }]);
        assert_eq!(TectonicWorld::from_layout(joined).boundaries(), []);
        let one_left = edited(&halves, &[PlateEdit::RemoveOceanPlate { plate: 0 }]);
        assert!((share_of(&one_left, 1) - 1.0).abs() < 1.0e-9);
    }

    #[test]
    fn a_world_keeps_a_plate_and_the_first_one_has_no_reach() {
        let blank = PlateLayout::blank_ocean(3);
        let error = blank
            .edited(&[PlateEdit::RemoveOceanPlate { plate: 0 }])
            .expect_err("the last plate stays");
        assert!(error.to_string().contains("at least one plate"));
        let resize = PlateEdit::ResizeOceanPlate {
            plate: 0,
            radius_km: 2_000.0,
        };
        assert!(blank.edited(&[resize]).is_err());
    }

    #[test]
    fn continents_on_a_blank_ocean_are_land_without_seams() {
        let layout = world_from_scratch();
        assert_eq!(
            layout
                .plate_infos()
                .iter()
                .map(|p| p.continents)
                .sum::<usize>(),
            2
        );
        let sea_level =
            TectonicWorld::from_layout(PlateLayout::blank_ocean(4)).sea_level_crust_km();
        let world = TectonicWorld::from_layout_at(layout, Some(sea_level));
        let maps = world.rasterize(WIDTH, HEIGHT).expect("maps");
        let land = maps.base_elevation_m.area_weighted_fraction(|e| e >= 0.0);
        let asked: f64 = [2_500.0, 1_800.0]
            .iter()
            .map(|&km| 0.5 * (1.0 - km_to_rad(km).cos()))
            .sum();
        assert!(
            (land / asked - 1.0).abs() < 0.25,
            "{land} is land, not {asked}"
        );
        let jump = largest_jump(|p| world.sample(p, FINE).thickness_km, 24);
        assert!(jump < MAX_JUMP_KM, "{jump} km jump");
    }

    #[test]
    fn building_keeps_the_sea_where_the_editor_showed_it() {
        let blank = PlateLayout::blank_ocean(4);
        let sea_level = TectonicWorld::from_layout(blank.clone()).sea_level_crust_km();
        let island = edited(&blank, &[add_land(20.0, 30.0, 500.0)]);
        for (layout, most_ocean) in [(world_from_scratch(), 0.96), (island, 0.9999), (blank, 1.0)] {
            let mut world = TectonicWorld::from_layout_at(layout, Some(sea_level));
            world.adopt_ocean_share();
            let share = f64::from(world.layout().params.ocean_fraction);
            assert!(share <= most_ocean && share > 0.85, "{share} is ocean");
            world
                .layout()
                .validate()
                .expect("a mostly drowned world is valid");
            // Opening the editor again must find the same shores.
            let reopened = TectonicWorld::from_layout(world.layout().clone());
            let moved_m = (reopened.sea_level_crust_km() - sea_level).abs() * 151.5;
            assert!(moved_m < 10.0, "the sea moved by {moved_m} m");
        }
    }
}
