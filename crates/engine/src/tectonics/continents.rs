//! Adds continents of a chosen geology to a layout and removes continents from it.
//!
//! An added continent never was part of the landmass the others broke from, so it has blocks of its
//! own that neither trim nor weld with theirs. Its outline gets the same natural irregularity.

use serde::{Deserialize, Serialize};

use crate::error::EngineError;
use crate::noise::splitmix64;

use super::checks::MAX_FRAGMENTS;
use super::edit::{EditFrame, rejected};
use super::layout::{
    Craton, Fragment, LAYOUT_MESH_N, OceanCap, PlateLayout, Suture, Warping, block,
    drowned_margin_rad, fragment_center, join_neighbours, scatter_warpings,
};
use super::plates::PlateMap;
use super::random::{Rng, streams};
use super::sphere::{Rotation, SphereMesh, Vec3, add_scaled, cross, km_to_rad, unit, walk};

/// How far outside its layout-scale outline a continent still counts as pointed at: coastline detail
/// shifts coasts by about this much.
const POINTING_SLACK_RAD: f64 = km_to_rad(150.0);
/// Reach of the ocean floor left behind by a plate's last continent, as edits allow it.
const LEFT_FLOOR_RAD: [f64; 2] = [km_to_rad(300.0), km_to_rad(12_000.0)];

/// Reach from which a mixed continent has mountain belts as strong as generated continents.
const FULL_BELT_REACH_RAD: f64 = km_to_rad(1_800.0);

/// What the crust of an added continent is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContinentGeology {
    /// A bit of everything, as in generated continents.
    #[default]
    Mixed,
    /// Bare, worn-down ancient crust throughout.
    AncientShield,
    /// Old crust buried under level sediment.
    Plains,
    /// Two blocks welded together along a worn mountain belt.
    OldMountains,
    /// Interior warped up into one broad upland.
    Highland,
    /// Interior sagging into one broad sedimentary basin.
    InlandBasin,
}

impl ContinentGeology {
    /// All kinds in the order they are offered.
    pub const ALL: [Self; 6] = [
        Self::Mixed,
        Self::AncientShield,
        Self::Plains,
        Self::OldMountains,
        Self::Highland,
        Self::InlandBasin,
    ];

    /// Identifier in files and requests.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Mixed => "mixed",
            Self::AncientShield => "ancient_shield",
            Self::Plains => "plains",
            Self::OldMountains => "old_mountains",
            Self::Highland => "highland",
            Self::InlandBasin => "inland_basin",
        }
    }

    /// Human-readable name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Mixed => "Mixed",
            Self::AncientShield => "Ancient shield",
            Self::Plains => "Plains",
            Self::OldMountains => "Old mountains",
            Self::Highland => "Highland",
            Self::InlandBasin => "Inland basin",
        }
    }

    /// One plain sentence on the terrain it gives.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::Mixed => "A bit of everything, like generated continents.",
            Self::AncientShield => "Low, bare, worn-down old rock.",
            Self::Plains => "A flat interior covered in sediment.",
            Self::OldMountains => "Two old blocks joined along a worn range.",
            Self::Highland => "A broad raised interior.",
            Self::InlandBasin => "A wide, low interior that shallow sea may flood.",
        }
    }
}

/// Blocks of a continent of its own, around a point of the assembled frame.
struct Blueprint {
    cratons: Vec<Craton>,
    sutures: Vec<Suture>,
    warpings: Vec<Warping>,
}

impl Blueprint {
    /// Lays out crust reaching about `reach_rad` from `center`. The outline does not depend on the
    /// geology, so a user can compare kinds.
    fn new(center: Vec3, reach_rad: f64, geology: ContinentGeology, rng: &mut Rng) -> Self {
        let mut cratons = outline(center, reach_rad, rng);
        for craton in &mut cratons {
            craton.standalone = true;
            craton.age_ma = rng.range(1_600.0, 3_400.0);
            craton.shield = match geology {
                ContinentGeology::Mixed => rng.range(-0.9, 1.3).clamp(0.0, 1.0),
                ContinentGeology::AncientShield => 1.0,
                _ => 0.0,
            };
        }
        let warping = |reach: f64, thickness_km| Warping {
            center,
            fragment: 0,
            reach_rad: reach * reach_rad,
            thickness_km,
        };
        let (sutures, warpings) = match geology {
            ContinentGeology::Mixed => {
                let area = 0.5 * (1.0 - reach_rad.cos());
                let site = |rng: &mut Rng| {
                    let away = rng.tangent(center);
                    // The root spreads the sites evenly over the area.
                    walk(center, away, 0.8 * reach_rad * rng.range(0.0, 1.0).sqrt())
                };
                // Small blocks raise low belts; full-sized ones would bury a small continent.
                let strength = (reach_rad / FULL_BELT_REACH_RAD).min(1.0);
                let mut belts = join_neighbours(&cratons, rng);
                for belt in &mut belts {
                    belt.root_km *= strength;
                }
                (belts, scatter_warpings(0, area, site, rng))
            }
            ContinentGeology::OldMountains => {
                let belt = Suture {
                    cratons: [0, 1],
                    age_ma: rng.range(250.0, 450.0),
                    root_km: rng.range(8.0, 10.0),
                    opening: 0.0,
                };
                (vec![belt], Vec::new())
            }
            ContinentGeology::Highland => (Vec::new(), vec![warping(1.0, 7.0)]),
            ContinentGeology::InlandBasin => (Vec::new(), vec![warping(0.9, -3.2)]),
            ContinentGeology::AncientShield | ContinentGeology::Plains => (Vec::new(), Vec::new()),
        };
        Self {
            cratons,
            sutures,
            warpings,
        }
    }
}

/// Two large blocks side by side, with one or two small ones at their rims.
fn outline(center: Vec3, reach_rad: f64, rng: &mut Rng) -> Vec<Craton> {
    /// Share of the reach left to the large blocks, as the small ones add to the area.
    const MAIN_SHARE: f64 = 0.94;
    let main = MAIN_SHARE * reach_rad;
    let along = rng.tangent(center);
    let across = cross(center, along);
    let split = rng.range(0.42, 0.58);
    let mut cratons: Vec<Craton> = [(split, -1.0), (1.0 - split, 1.0)]
        .into_iter()
        .map(|(share, side)| {
            let radius = share * main;
            let half_length = main * rng.range(0.7, 1.0) - radius;
            let middle = walk(center, across, side * (main - radius));
            // Staggered blocks leave bays where they meet.
            let shifted = unit(add_scaled(middle, along, main * rng.range(-0.22, 0.22)));
            let dir = unit(cross(cross(shifted, along), shifted));
            block(shifted, dir, half_length.max(0.05 * main), radius)
        })
        .collect();
    for _ in 0..=rng.index(2) {
        let away = rng.tangent(center);
        let site = walk(center, away, reach_rad * rng.range(0.75, 0.95));
        let radius = reach_rad * rng.range(0.18, 0.32);
        let dir = rng.tangent(site);
        cratons.push(block(site, dir, radius * rng.range(0.0, 1.0), radius));
    }
    cratons
}

/// Random draws that depend on where a continent is placed but not on its size or geology.
fn placement_rng(layout_seed: u64, anchor: Vec3) -> Rng {
    // Rounding keeps the same place on every platform; adding zero drops the sign of `-0.0`.
    let place = anchor
        .map(|c| ((c * 1.0e6).round() + 0.0).to_bits())
        .into_iter()
        .fold(0, |hash, bits| splitmix64(hash ^ bits));
    Rng::new(layout_seed ^ place, streams::ADD_CONTINENT)
}

impl PlateLayout {
    /// Adds a continent whose land reaches about `radius_rad` from `anchor` to the plate found there.
    pub(super) fn add_continent(
        &mut self,
        frame: &EditFrame,
        anchor: Vec3,
        radius_rad: f64,
        geology: ContinentGeology,
    ) -> Result<(), EngineError> {
        let index = self.fragments.len();
        if index >= MAX_FRAGMENTS {
            return Err(rejected("the world holds too many continents already"));
        }
        let plate = PlateMap::of(self).plate_at(anchor);
        let mut rng = placement_rng(self.params.layout_seed, anchor);
        let reach_rad = radius_rad + drowned_margin_rad(&self.params);
        let mut added = Blueprint::new(rng.point(), reach_rad, geology, &mut rng);

        for craton in &mut added.cratons {
            craton.fragment = index;
        }
        let middle = frame.warp.uncoarse(fragment_center(&added.cratons, index));
        self.fragments.push(Fragment {
            rotation: Rotation::between(middle, anchor),
            plate: Some(plate),
            part: None,
            removed: false,
        });
        let first = self.cratons.len();
        self.cratons.append(&mut added.cratons);
        self.sutures.extend(added.sutures.iter().map(|s| Suture {
            cratons: s.cratons.map(|c| first + c),
            ..*s
        }));
        self.warpings.extend(added.warpings.iter().map(|w| Warping {
            fragment: index,
            ..*w
        }));
        self.limit_motion(frame, plate);
        Ok(())
    }

    /// Removes the continent that plate `index` carries at `p`, or its only one wherever `p` is. Sea
    /// floor takes its place, and the plate stays.
    pub(super) fn remove_continent(
        &mut self,
        frame: &EditFrame,
        index: usize,
        p: Vec3,
    ) -> Result<(), EngineError> {
        let map = PlateMap::of(self);
        let fragments = || self.fragments.iter().enumerate();
        let carried = || fragments().filter(|(_, f)| f.plate == Some(index));
        let is_last = carried().count() == 1;
        let nearest = carried()
            .map(|(i, f)| {
                let q = frame.warp.coarse(f.rotation.apply_inverse(p));
                (map.fragment_distance(i, q), i)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, removed)) = nearest.filter(|n| is_last || n.0 < POINTING_SLACK_RAD) else {
            return Err(rejected("this plate has no continent here"));
        };
        if fragments().all(|(i, f)| i == removed || f.plate.is_none()) {
            return Err(rejected("a world needs at least one continent"));
        }
        if is_last && self.plates[index].ocean_caps.is_empty() {
            let floor = self.floor_of(frame, &map, index);
            self.plates[index].ocean_caps.push(floor);
        }
        let slivers = self.slivers_merged_with(frame, &map, removed);
        self.fragments[removed].plate = None;
        for i in slivers.into_iter().chain([removed]) {
            self.fragments[i].removed = true;
        }
        self.drop_unused_fragments();
        self.limit_motion(frame, index);
        Ok(())
    }

    /// Slivers that look like part of continent `index` because their crust meets it, but not that of
    /// another continent. A continent the user added has none: what it covers was there before.
    fn slivers_merged_with(&self, frame: &EditFrame, map: &PlateMap, index: usize) -> Vec<usize> {
        let whole = self.fragments[index].whole(index);
        let blocks = |fragment: usize| self.cratons.iter().filter(move |c| c.fragment == fragment);
        if blocks(whole).any(|c| c.standalone) {
            return Vec::new();
        }
        let meets = |sliver: usize, continent: usize| {
            blocks(sliver).any(|block| {
                let [a, b] = block.spine;
                [a, unit(add_scaled(a, b, 1.0)), b].into_iter().any(|end| {
                    let today = self.fragments[sliver]
                        .rotation
                        .apply(frame.warp.uncoarse(end));
                    let q = self.fragments[continent].rotation.apply_inverse(today);
                    map.fragment_distance(continent, frame.warp.coarse(q)) < block.radius_rad
                })
            })
        };
        let fragments = || self.fragments.iter().enumerate();
        let is_sliver = |f: &Fragment| f.plate.is_none() && !f.removed;
        fragments()
            .filter(|&(i, f)| is_sliver(f) && meets(i, index))
            .filter(|&(i, _)| {
                !fragments().any(|(k, f)| k != index && f.plate.is_some() && meets(i, k))
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// Patch of ocean floor about as large as plate `index` and in the same place.
    fn floor_of(&self, frame: &EditFrame, map: &PlateMap, index: usize) -> OceanCap {
        let cells = SphereMesh::new(LAYOUT_MESH_N).cells();
        let own = cells.iter().filter(|&&(p, _)| map.plate_at(p) == index);
        let (area, sum) = own.fold((0.0, [0.0; 3]), |(area, sum), &(p, w)| {
            (area + w, add_scaled(sum, p, w))
        });
        let handle = if area > 0.0 {
            unit(sum)
        } else {
            frame.anchor(self, index)
        };
        // A cap of radius `r` covers `(1 - cos r) / 2` of the sphere.
        let radius_rad = (1.0 - 2.0 * area).clamp(-1.0, 1.0).acos();
        OceanCap {
            center: frame.warp.coarse(handle),
            radius_rad: radius_rad.clamp(LEFT_FLOOR_RAD[0], LEFT_FLOOR_RAD[1]),
            handle,
            cuts: Vec::new(),
        }
    }

    /// Forgets removed fragments that shape nothing else. The blocks of a generated continent stay,
    /// because they still trim the coasts that once faced it.
    fn drop_unused_fragments(&mut self) {
        for index in (0..self.fragments.len()).rev() {
            let mut fragments = self.fragments.iter().enumerate();
            let has_parts = fragments.any(|(i, f)| i != index && f.whole(i) == index);
            let mut cratons = self.cratons.iter();
            let faced_others = cratons.any(|c| c.fragment == index && !c.standalone);
            if self.fragments[index].removed && !has_parts && !faced_others {
                self.drop_fragment(index);
            }
        }
    }

    fn drop_fragment(&mut self, index: usize) {
        let shifted = |i: usize| i - usize::from(i > index);
        self.fragments.remove(index);
        for part in self.fragments.iter_mut().filter_map(|f| f.part.as_mut()) {
            part.whole = shifted(part.whole);
        }
        self.warpings.retain(|w| w.fragment != index);
        for warping in &mut self.warpings {
            warping.fragment = shifted(warping.fragment);
        }
        let mut kept = 0;
        let new_places: Vec<Option<usize>> = self
            .cratons
            .iter()
            .map(|c| {
                (c.fragment != index).then(|| {
                    kept += 1;
                    kept - 1
                })
            })
            .collect();
        self.cratons.retain(|c| c.fragment != index);
        for craton in &mut self.cratons {
            craton.fragment = shifted(craton.fragment);
        }
        self.sutures.retain_mut(|s| {
            let [a, b] = s.cratons.map(|c| new_places[c]);
            let places = a.zip(b);
            if let Some((a, b)) = places {
                s.cratons = [a, b];
            }
            places.is_some()
        });
    }
}

#[cfg(test)]
mod tests {
    use rayon::prelude::*;

    use super::super::provinces::CrustColumn;
    use super::super::sphere::{angle, from_lat_lon_deg, lat_lon_deg};
    use super::super::{
        Archetype, LayoutMaps, PlateEdit, PlateInfo, Province, TectonicParams, TectonicWorld,
        crust_column,
    };
    use super::*;

    const EARTH_AREA_KM2: f64 = 5.1e8;
    const RADIUS_KM: f64 = 1_500.0;

    fn layout() -> PlateLayout {
        PlateLayout::generate(&TectonicParams {
            globe_tilt_deg: 50.0,
            globe_tilt_lon_deg: 30.0,
            ..Archetype::EarthLike.params()
        })
        .expect("layout")
    }

    fn edited(layout: &PlateLayout, edits: &[PlateEdit]) -> PlateLayout {
        let edited = layout.edited(edits).expect("valid edit");
        edited.validate().expect("valid layout");
        edited
    }

    fn info(layout: &PlateLayout, id: u8) -> PlateInfo {
        let infos = layout.plate_infos();
        *infos.iter().find(|p| p.id == id).expect("plate exists")
    }

    /// An ocean plate, whose handle lies in open water.
    fn ocean(layout: &PlateLayout) -> PlateInfo {
        let infos = layout.plate_infos();
        let widest = infos.iter().filter(|p| p.radius_km.is_some());
        *widest
            .max_by(|a, b| a.radius_km.partial_cmp(&b.radius_km).expect("finite"))
            .expect("ocean plate")
    }

    fn add(at: &PlateInfo, radius_km: f64, geology: ContinentGeology) -> PlateEdit {
        PlateEdit::AddContinent {
            lat_deg: at.lat_deg,
            lon_deg: at.lon_deg,
            radius_km,
            geology,
        }
    }

    const fn remove(at: &PlateInfo) -> PlateEdit {
        PlateEdit::RemoveContinent {
            plate: at.id,
            lat_deg: at.lat_deg,
            lon_deg: at.lon_deg,
        }
    }

    /// Thickness of the continents (`km`), before plate boundaries act on them.
    fn crust_km(layout: &PlateLayout) -> Vec<f64> {
        let (map, column) = (PlateMap::of(layout), CrustColumn::new(layout));
        let at = |p| crust_column(layout, &map, &column, p, 0.0, 0.03).thickness_km;
        let cells = SphereMesh::new(LAYOUT_MESH_N).cells();
        cells.par_iter().map(|&(p, _)| at(p)).collect()
    }

    /// The land within reach of an added continent.
    struct Land {
        area_km2: f64,
        mean_m: f64,
        /// Share of the land, and of the shallow sea around it, that each province covers.
        shares: [f64; Province::ALL.len()],
    }

    fn land_around(world: &TectonicWorld, at: &PlateInfo, reach_km: f64) -> Land {
        const WIDTH: usize = 512;
        const HEIGHT: usize = 256;
        let maps: LayoutMaps = world.rasterize(WIDTH, HEIGHT).expect("maps");
        let center = from_lat_lon_deg(at.lat_deg, at.lon_deg);
        let mut land = Land {
            area_km2: 0.0,
            mean_m: 0.0,
            shares: [0.0; Province::ALL.len()],
        };
        let mut crust = 0.0;
        for y in 0..HEIGHT {
            let lat = 90.0 - (y as f64 + 0.5) * 180.0 / HEIGHT as f64;
            let cell_km2 = EARTH_AREA_KM2 * lat.to_radians().cos() * std::f64::consts::PI
                / (2 * WIDTH * HEIGHT) as f64;
            for x in 0..WIDTH {
                let lon = (x as f64 + 0.5) * 360.0 / WIDTH as f64 - 180.0;
                if angle(center, from_lat_lon_deg(lat, lon)) > km_to_rad(reach_km) {
                    continue;
                }
                let i = y * WIDTH + x;
                let elevation_m = f64::from(maps.base_elevation_m.as_slice()[i]);
                let province = usize::from(maps.province.as_slice()[i]);
                if elevation_m >= 0.0 {
                    land.area_km2 += cell_km2;
                    land.mean_m += elevation_m * cell_km2;
                }
                if province != Province::OceanFloor as usize {
                    land.shares[province] += cell_km2;
                    crust += cell_km2;
                }
            }
        }
        land.mean_m /= land.area_km2;
        land.shares = land.shares.map(|share| share / crust);
        land
    }

    /// Turns a point on the finished globe into the frame layouts are made in.
    fn layout_point(layout: &PlateLayout, p: Vec3) -> Vec3 {
        layout.params.globe_rotation().apply_inverse(p)
    }

    /// Largest change of crust (`km`) at least `beyond_rad` away from `p`.
    fn change_beyond(before: &[f64], after: &[f64], p: Vec3, beyond_rad: f64) -> f64 {
        let cells = SphereMesh::new(LAYOUT_MESH_N).cells();
        let changes = cells.iter().zip(before.iter().zip(after));
        changes
            .filter(|((q, _), _)| angle(p, *q) > beyond_rad)
            .map(|(_, (a, b))| (a - b).abs())
            .fold(0.0, f64::max)
    }

    #[test]
    fn each_geology_gives_its_own_land() {
        let before = layout();
        let at = ocean(&before);
        let sea = TectonicWorld::from_layout(before.clone()).sea_level_crust_km();
        let lands = ContinentGeology::ALL.map(|geology| {
            let layout = edited(&before, &[add(&at, RADIUS_KM, geology)]);
            let world = TectonicWorld::from_layout_at(layout, Some(sea));
            land_around(&world, &at, 1.6 * RADIUS_KM)
        });
        let share = |geology: ContinentGeology, province: Province| {
            lands[geology as usize].shares[province as usize]
        };
        for (geology, province, least) in [
            (ContinentGeology::AncientShield, Province::Shield, 0.35),
            (ContinentGeology::Plains, Province::Platform, 0.45),
            (ContinentGeology::OldMountains, Province::AncientRange, 0.04),
            (ContinentGeology::Highland, Province::Highland, 0.25),
            (ContinentGeology::InlandBasin, Province::Basin, 0.12),
        ] {
            let found = share(geology, province);
            assert!(found > least, "{geology:?} has only {found} {province:?}");
            // Whatever a kind stands for is missing from plains.
            if geology != ContinentGeology::Plains {
                assert!(share(ContinentGeology::Plains, province) < 0.25 * found);
            }
        }
        let mean_m = |geology: ContinentGeology| lands[geology as usize].mean_m;
        assert!(mean_m(ContinentGeology::Highland) > mean_m(ContinentGeology::Plains) + 150.0);
        assert!(mean_m(ContinentGeology::InlandBasin) < mean_m(ContinentGeology::Plains));
    }

    #[test]
    fn land_reaches_about_as_far_as_asked() {
        let before = layout();
        let sea = TectonicWorld::from_layout(before.clone()).sea_level_crust_km();
        // Far from other land, so that only the new continent is measured.
        let at = info(&before, 6);
        for radius_km in [700.0, 1_500.0, 3_000.0] {
            let layout = edited(&before, &[add(&at, radius_km, ContinentGeology::Plains)]);
            let world = TectonicWorld::from_layout_at(layout, Some(sea));
            let land = land_around(&world, &at, 1.6 * radius_km);
            let reach_km = (land.area_km2 / std::f64::consts::PI).sqrt();
            let ratio = reach_km / radius_km;
            assert!((0.8..1.25).contains(&ratio), "{radius_km} km: {ratio}");
        }
    }

    #[test]
    fn new_continents_leave_the_others_alone() {
        let before = layout();
        let crust = crust_km(&before);
        for id in [0, 6] {
            let at = info(&before, id);
            let center = layout_point(&before, from_lat_lon_deg(at.lat_deg, at.lon_deg));
            let after = edited(&before, &[add(&at, RADIUS_KM, ContinentGeology::Mixed)]);
            let change = change_beyond(&crust, &crust_km(&after), center, km_to_rad(3_500.0));
            assert!(change < 1.0e-9, "crust changed by {change} km far away");
            assert_eq!(
                info(&after, id).continents,
                info(&before, id).continents + 1
            );
        }
    }

    #[test]
    fn removing_an_added_continent_undoes_it() {
        let before = layout();
        let at = ocean(&before);
        let added = edited(&before, &[add(&at, RADIUS_KM, ContinentGeology::Mixed)]);
        assert_ne!(added, before);
        assert_eq!(edited(&added, &[remove(&at)]), before);
    }

    /// Share of the surface that belonged to one continent alone, which is gone, and is still land.
    fn left_over(before: &PlateLayout, after: &PlateLayout, sea: f64) -> f64 {
        let map = PlateMap::of(before);
        let warp = &map.crust().warp;
        let inside = |i: usize, p: Vec3| {
            let q = before.fragments[i].rotation.apply_inverse(p);
            map.fragment_distance(i, warp.coarse(q)) < 0.0
        };
        let carried =
            || (0..before.fragments.len()).filter(|&i| before.fragments[i].plate.is_some());
        let gone = |i: usize| after.fragments[i].removed;
        let cells = SphereMesh::new(LAYOUT_MESH_N).cells();
        let land = crust_km(after);
        let left = cells.iter().zip(land).filter(|&(&(p, _), crust)| {
            crust > sea
                && carried().any(|i| gone(i) && inside(i, p))
                && !carried().any(|i| !gone(i) && inside(i, p))
        });
        left.map(|((_, w), _)| w).sum()
    }

    #[test]
    fn slivers_that_merged_with_a_continent_go_with_it() {
        // In both worlds, a sliver lies inside the outline of a continent.
        for layout_seed in [0, 2] {
            let before = PlateLayout::generate(&TectonicParams {
                layout_seed,
                ..Archetype::EarthLike.params()
            })
            .expect("layout");
            let sea = TectonicWorld::from_layout(before.clone()).sea_level_crust_km();
            for at in before.plate_infos().iter().filter(|p| p.continents > 0) {
                let after = edited(&before, &[remove(at)]);
                let left = left_over(&before, &after, sea);
                assert!(left < 1.0e-4, "{left} of the surface is left over");
            }
        }
    }

    #[test]
    fn all_continents_but_one_can_be_removed() {
        let mut layout = layout();
        let sea = TectonicWorld::from_layout(layout.clone()).sea_level_crust_km();
        let plates = layout.plates.len();
        loop {
            let carried = layout
                .fragments
                .iter()
                .filter(|f| f.plate.is_some())
                .count();
            let infos = layout.plate_infos();
            let at = *infos.iter().find(|p| p.continents > 0).expect("continent");
            if carried == 1 {
                let error = layout
                    .edited(&[remove(&at)])
                    .expect_err("the last one stays");
                assert!(error.to_string().contains("at least one continent"));
                break;
            }
            let after = edited(&layout, &[remove(&at)]);
            assert_eq!(after.plates.len(), plates, "its plate stays");
            assert_eq!(info(&after, at.id).continents, at.continents - 1);

            let [old, new] = [&layout, &after].map(crust_km);
            let cells = SphereMesh::new(LAYOUT_MESH_N).cells();
            let grown = old.iter().zip(&new).filter(|(a, b)| **b > **a + 1.0e-9);
            assert_eq!(grown.count(), 0, "nothing grows into the gap");
            let lost: f64 = cells
                .iter()
                .zip(old.iter().zip(&new))
                .filter(|(_, (a, b))| **a > sea && **b < sea)
                .map(|((_, w), _)| w)
                .sum();
            assert!(lost > 0.003, "{lost} of the surface turned into sea");
            layout = after;
        }
    }

    #[test]
    fn one_half_of_a_split_continent_can_be_removed() {
        let before = layout();
        let at = ocean(&before);
        let whole = edited(&before, &[add(&at, 2_500.0, ContinentGeology::Plains)]);
        let held = info(&whole, at.id);
        // Cut from south to north through the point the plate is held by.
        let split = PlateEdit::SplitPlate {
            plate: held.id,
            from_lat_deg: held.lat_deg - 6.0,
            from_lon_deg: held.lon_deg,
            to_lat_deg: held.lat_deg + 6.0,
            to_lon_deg: held.lon_deg,
        };
        let halves = edited(&whole, &[split]);
        let center = from_lat_lon_deg(held.lat_deg, held.lon_deg);
        let east_dir = unit(cross([0.0, 0.0, 1.0], center));
        let [west, east] = [-0.15, 0.15].map(|d| walk(center, east_dir, d));
        let crust_at = |layout: &PlateLayout, p: Vec3| {
            let (map, column) = (PlateMap::of(layout), CrustColumn::new(layout));
            crust_column(layout, &map, &column, layout_point(layout, p), 0.0, 0.03).thickness_km
        };

        // The plate found at a point, held right there.
        let half_at = |layout: &PlateLayout, p: Vec3| {
            let plate = PlateMap::of(layout).plate_at(layout_point(layout, p));
            let (lat_deg, lon_deg) = lat_lon_deg(p);
            PlateInfo {
                lat_deg,
                lon_deg,
                ..info(layout, layout.plates[plate].id)
            }
        };
        let one_left = edited(&halves, &[remove(&half_at(&halves, west))]);
        assert!(crust_at(&one_left, west) < 25.0);
        assert!(crust_at(&one_left, east) > 30.0);
        let none_left = edited(&one_left, &[remove(&half_at(&one_left, east))]);
        assert!(crust_at(&none_left, east) < 25.0);
        assert_eq!(none_left.fragments, before.fragments);
        assert_eq!(none_left.cratons, before.cratons);
    }

    #[test]
    fn of_several_continents_the_one_pointed_at_goes() {
        let before = layout();
        let both = edited(&before, &[PlateEdit::JoinPlates { plate: 0, with: 1 }]);
        let joined = info(&both, 0);
        assert_eq!(joined.continents, 2);
        for [gone, kept] in [[0, 1], [1, 0]] {
            let PlateInfo {
                lat_deg, lon_deg, ..
            } = info(&before, gone);
            let at = PlateInfo {
                lat_deg,
                lon_deg,
                ..joined
            };
            let after = edited(&both, &[remove(&at)]);
            let plates = [gone, kept].map(|i| after.fragments[usize::from(i)].plate);
            assert_eq!(plates, [None, Some(0)]);
        }
        let antipode = PlateInfo {
            lat_deg: -joined.lat_deg,
            lon_deg: joined.lon_deg + 180.0,
            ..joined
        };
        assert!(both.edited(&[remove(&antipode)]).is_err());
    }

    #[test]
    fn added_continents_travel_with_their_plate() {
        let before = layout();
        let at = ocean(&before);
        let edits = [
            add(&at, RADIUS_KM, ContinentGeology::OldMountains),
            PlateEdit::Move {
                plate: at.id,
                lat_deg: at.lat_deg * 0.5,
                lon_deg: at.lon_deg + 25.0,
            },
            PlateEdit::Turn {
                plate: at.id,
                turn_deg: 40.0,
            },
        ];
        let moved = edited(&before, &edits);
        let after = info(&moved, at.id);
        assert_eq!(after.continents, 1);
        let shape = |layout: &PlateLayout| *layout.cratons.last().expect("block");
        assert_eq!(shape(&moved), shape(&edited(&before, &edits[..1])));
        // It is found, and can be removed, where it lies now.
        assert_eq!(
            info(&edited(&moved, &[remove(&after)]), at.id).continents,
            0
        );
    }

    #[test]
    fn the_outline_does_not_depend_on_the_geology() {
        let before = layout();
        let at = ocean(&before);
        let blocks = ContinentGeology::ALL.map(|geology| {
            let layout = edited(&before, &[add(&at, RADIUS_KM, geology)]);
            let added = layout.cratons[before.cratons.len()..].to_vec();
            added
                .iter()
                .map(|c| (c.spine, c.radius_rad))
                .collect::<Vec<_>>()
        });
        assert!(blocks.iter().all(|b| *b == blocks[0]));
    }

    #[test]
    fn impossible_continents_are_rejected() {
        let before = layout();
        let at = ocean(&before);
        for radius_km in [0.0, 10_000.0, f64::NAN] {
            let edit = add(&at, radius_km, ContinentGeology::Mixed);
            assert!(before.edited(&[edit]).is_err());
        }
        let error = before.edited(&[remove(&at)]).expect_err("ocean floor only");
        assert!(error.to_string().contains("no continent here"));
    }

    #[test]
    fn files_only_mention_continents_that_were_added_or_removed() {
        let before = layout();
        let json = serde_json::to_string(&before).expect("serialize");
        assert!(!json.contains("standalone") && !json.contains("removed"));

        let at = ocean(&before);
        let first = before.plate_infos()[0];
        let after = edited(
            &before,
            &[
                add(&at, RADIUS_KM, ContinentGeology::Highland),
                remove(&first),
            ],
        );
        let json = serde_json::to_string(&after).expect("serialize");
        let loaded: PlateLayout = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(loaded, after);
    }

    #[test]
    fn slugs_match_the_serialized_names() {
        for geology in ContinentGeology::ALL {
            let json = serde_json::to_value(geology).expect("serialize");
            assert_eq!(json, geology.slug());
        }
        assert_eq!(ContinentGeology::default(), ContinentGeology::ALL[0]);
    }
}
