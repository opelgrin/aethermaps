//! Paints continents: turns a stroke into the blocks, belts, and warpings of natural land.
//!
//! The stroke says how much land there should be and roughly where. Blocks of uneven size line up
//! along it, their outline gets the same irregularity as all others, and [`super::land_fit`] sizes
//! them until the land covers as much ground as the stroke. A painted continent never was part of
//! the landmass the others broke from, so its blocks neither trim nor weld with theirs.
//!
//! A stroke that touches a painted continent extends it. What is there already stays as it is.

use crate::error::EngineError;
use crate::noise::splitmix64;

use super::checks::MAX_FRAGMENTS;
use super::continents::ContinentGeology;
use super::edit::{EditFrame, rejected};
use super::land_fit::Sections;
use super::layout::{
    Craton, Fragment, PlateLayout, Suture, Warping, drowned_margin_rad, join_neighbours,
    scatter_warpings,
};
use super::plates::PlateMap;
use super::provinces::MAX_BLOCKS;
use super::random::{Rng, streams};
use super::sphere::{Rotation, Vec3, add_scaled, cross, km_to_rad, unit, walk};
use super::stroke::{Station, Stroke};

/// Reach from which a mixed continent has mountain belts as strong as generated continents.
const FULL_BELT_REACH_RAD: f64 = km_to_rad(1_800.0);
/// Length of the sections a stroke is made of, relative to the reach of its crust.
const SECTION_LENGTH: f64 = 1.2;

/// Blocks, belts, and warpings laid out along a stroke. They have no fragment yet, and belts count
/// blocks from the first one here.
struct Blueprint {
    cratons: Vec<Craton>,
    /// Section of the stroke that each block belongs to.
    sections: Vec<usize>,
    sutures: Vec<Suture>,
    warpings: Vec<Warping>,
}

/// The blocks of a stroke.
#[derive(Default)]
struct Outline {
    cratons: Vec<Craton>,
    /// Section of the stroke that each block belongs to.
    sections: Vec<usize>,
    /// Blocks that lie across the line from each other.
    pairs: Vec<[usize; 2]>,
}

/// Lays out one stroke.
struct Painter<'a> {
    stroke: &'a Stroke,
    /// Distance from the line to the edge of the crust, drowned margin included (`rad`).
    reach_rad: f64,
    /// Where the sections of the stroke start, and its end (`rad` along the line).
    starts: &'a [f64],
    /// Turns a point of the finished globe into the frame blocks are stored in.
    place: &'a dyn Fn(Vec3) -> Vec3,
}

impl Painter<'_> {
    fn paint(&self, geology: ContinentGeology, rng: &mut Rng) -> Blueprint {
        let Outline {
            mut cratons,
            sections,
            pairs,
        } = self.outline(rng);
        for craton in &mut cratons {
            craton.age_ma = rng.range(1_600.0, 3_400.0);
            craton.shield = match geology {
                ContinentGeology::Mixed => rng.range(-0.9, 1.3).clamp(0.0, 1.0),
                ContinentGeology::AncientShield => 1.0,
                _ => 0.0,
            };
        }
        let (sutures, warpings) = match geology {
            ContinentGeology::Mixed => (
                self.scattered_belts(&cratons, rng),
                self.scattered_warpings(rng),
            ),
            ContinentGeology::OldMountains => {
                let [age_ma, root_km] = [rng.range(250.0, 450.0), rng.range(8.0, 10.0)];
                let belt = |cratons| Suture {
                    cratons,
                    age_ma,
                    root_km,
                    opening: 0.0,
                };
                (pairs.into_iter().map(belt).collect(), Vec::new())
            }
            ContinentGeology::Highland => (Vec::new(), self.even_warping(1.0, 7.0)),
            ContinentGeology::InlandBasin => (Vec::new(), self.even_warping(0.9, -3.2)),
            ContinentGeology::AncientShield | ContinentGeology::Plains => (Vec::new(), Vec::new()),
        };
        Blueprint {
            cratons,
            sections,
            sutures,
            warpings,
        }
    }

    /// Two rows of large blocks along the line, side by side, with small ones at their rims.
    ///
    /// Draws follow the line from its start, so a stroke that grows keeps the shape it has. They do
    /// not depend on the geology, so a user can compare kinds.
    fn outline(&self, rng: &mut Rng) -> Outline {
        let last = self.starts.len() - 2;
        let facing = rng.tangent(self.stroke.start());
        let mut outline = Outline::default();
        for (i, ends) in self.starts.windows(2).enumerate() {
            let cratons = &mut outline.cratons;
            let tips = [i == 0, i == last];
            let stations = [ends[0], ends[1]].map(|s| self.stroke.station(s));
            outline.pairs.push([cratons.len(), cratons.len() + 1]);
            cratons.extend(self.side_by_side(stations, tips, facing, rng));
            // The large blocks still to come go first: a long stroke does without some rim blocks.
            let room = MAX_BLOCKS.saturating_sub(2 * (last - i));
            for _ in 0..usize::from(i == 0) + rng.index(2) {
                let along = ends[0] + (ends[1] - ends[0]) * rng.range(0.0, 1.0);
                let block = self.rim_block(self.stroke.station(along).point, rng);
                if cratons.len() < room {
                    cratons.push(block);
                }
            }
            outline.sections.resize(cratons.len(), i);
        }
        outline
    }

    /// Two large blocks between two places on the line, which overlap along it. `facing` stands in
    /// for the direction of a line that is a single point.
    fn side_by_side(
        &self,
        stations: [Station; 2],
        tips: [bool; 2],
        facing: Vec3,
        rng: &mut Rng,
    ) -> [Craton; 2] {
        // Uneven widths keep a long continent from looking like a ribbon.
        let half_width = self.reach_rad * rng.range(0.82, 1.06);
        [-1.0, 1.0].map(|side| {
            let radius = half_width * rng.range(0.56, 0.74);
            let aside = side * (half_width - radius);
            // Staggered blocks leave bays where they meet.
            let stagger = half_width * rng.range(-0.2, 0.2);
            let mut spine = [-1.0, 1.0].map(|way| {
                let beyond = half_width * rng.range(0.75, 1.0) - radius;
                let i = usize::from(way > 0.0);
                let Station { point, ahead } = stations[i];
                let ahead = ahead.unwrap_or(facing);
                let along = stagger + if tips[i] { way * beyond.max(0.0) } else { 0.0 };
                let across = cross(point, ahead);
                unit(add_scaled(add_scaled(point, across, aside), ahead, along))
            });
            spine = spine.map(self.place);
            standalone_block(spine, radius)
        })
    }

    /// Small block that sticks out from the rim near `site`.
    fn rim_block(&self, site: Vec3, rng: &mut Rng) -> Craton {
        let away = rng.tangent(site);
        // Measured from the coast rather than the edge of the crust, which lies far beyond it where
        // the stroke is narrow.
        let half_width = self.stroke.radius_rad;
        let drowned = self.reach_rad - half_width;
        let middle = walk(site, away, half_width * rng.range(0.8, 1.1));
        let radius = half_width * rng.range(0.18, 0.32) + 0.5 * drowned;
        let half_length = radius * rng.range(0.0, 1.0);
        let dir = rng.tangent(middle);
        let spine = [half_length, -half_length].map(|d| walk(middle, dir, d));
        standalone_block(spine.map(self.place), radius)
    }

    /// Worn belts of any age where blocks meet, as in generated continents.
    fn scattered_belts(&self, cratons: &[Craton], rng: &mut Rng) -> Vec<Suture> {
        // Small blocks raise low belts; full-sized ones would bury a small continent.
        let strength = (self.reach_rad / FULL_BELT_REACH_RAD).min(1.0);
        let mut belts = join_neighbours(cratons, rng);
        for belt in &mut belts {
            belt.root_km *= strength;
        }
        belts
    }

    /// Basins and highlands here and there, as in generated continents.
    fn scattered_warpings(&self, rng: &mut Rng) -> Vec<Warping> {
        let (length, reach) = (self.stroke.length_rad(), self.reach_rad);
        let cap = 0.5 * (1.0 - reach.cos());
        let band = length * reach.sin() / std::f64::consts::TAU;
        let site = |rng: &mut Rng| {
            let point = self.stroke.station(length * rng.range(0.0, 1.0)).point;
            let away = rng.tangent(point);
            // The root spreads the sites evenly over the area.
            let distance = 0.8 * reach * rng.range(0.0, 1.0).sqrt();
            (self.place)(walk(point, away, distance))
        };
        scatter_warpings(0, cap + band, site, rng)
    }

    /// One warping that runs along the whole line and changes the crust by `thickness_km` there.
    fn even_warping(&self, reach: f64, thickness_km: f64) -> Vec<Warping> {
        /// Spacing at which neighbouring bumps add up to a level crest, relative to their reach.
        const SPACING: f64 = 0.6;
        let reach_rad = reach * self.reach_rad;
        let length = self.stroke.length_rad();
        let steps = (length / (SPACING * reach_rad)).ceil();
        let mut warpings: Vec<Warping> = std::iter::successors(Some(0.0), |i| Some(i + 1.0))
            .take_while(|&i| i <= steps)
            .map(|i| {
                let site = self.stroke.station(length * i / steps.max(1.0));
                Warping {
                    center: (self.place)(site.point),
                    fragment: 0,
                    reach_rad,
                    thickness_km: 1.0,
                }
            })
            .collect();
        let height = |q: Vec3| -> f64 { warpings.iter().map(|w| w.change_km(q)).sum() };
        let highest = warpings
            .iter()
            .map(|w| height(w.center))
            .fold(1.0, f64::max);
        for warping in &mut warpings {
            warping.thickness_km = thickness_km / highest;
        }
        warpings
    }
}

const fn standalone_block(spine: [Vec3; 2], radius_rad: f64) -> Craton {
    Craton {
        spine,
        radius_rad,
        fragment: 0,
        shield: 0.0,
        age_ma: 0.0,
        standalone: true,
    }
}

/// Splits a line of `length_rad` into sections of `section_rad` and a last one that is up to half
/// that longer or shorter. Returns where they start, and the end of the line.
fn section_starts(length_rad: f64, section_rad: f64) -> Vec<f64> {
    let starts = (0_u32..).map(|i| f64::from(i) * section_rad);
    let inside = starts.take_while(|&s| s == 0.0 || s < length_rad - 0.5 * section_rad);
    inside.chain([length_rad]).collect()
}

/// Random draws that depend on where a stroke begins but not on its course, width, or geology.
fn placement_rng(layout_seed: u64, start: Vec3) -> Rng {
    // Rounding keeps the same place on every platform; adding zero drops the sign of `-0.0`.
    let place = start
        .map(|c| ((c * 1.0e6).round() + 0.0).to_bits())
        .into_iter()
        .fold(0, |hash, bits| splitmix64(hash ^ bits));
    Rng::new(layout_seed ^ place, streams::ADD_CONTINENT)
}

/// Where the land of a stroke goes.
struct Destination {
    plate: usize,
    /// Painted continent to extend.
    extends: Option<usize>,
}

impl PlateLayout {
    /// Paints land on about as much ground as `stroke` covers. It extends the painted continent that
    /// the stroke touches; otherwise it becomes a continent of its own.
    pub(super) fn paint_continent(
        &mut self,
        frame: &EditFrame,
        stroke: &Stroke,
        geology: ContinentGeology,
    ) -> Result<(), EngineError> {
        let map = PlateMap::of(self);
        let mut rng = placement_rng(self.params.layout_seed, stroke.start());
        let site = rng.point();
        let Destination { plate, extends } = self.destination(frame, &map, stroke);
        let reach_rad = stroke.radius_rad + drowned_margin_rad(&self.params);
        let starts = section_starts(stroke.length_rad(), SECTION_LENGTH * reach_rad);
        let lay_out = |rotation: Rotation, rng: &mut Rng| {
            Painter {
                stroke,
                reach_rad,
                starts: &starts,
                place: &|p| frame.warp.coarse(rotation.apply_inverse(p)),
            }
            .paint(geology, rng)
        };
        let extended = extends.and_then(|index| {
            let added = lay_out(self.fragments[index].rotation, &mut rng);
            let blocks = self.cratons.iter().filter(|c| c.fragment == index).count();
            (blocks + added.cratons.len() <= MAX_BLOCKS).then_some((index, added))
        });
        let mut painted = self.clone();
        let (index, mut added) = if let Some(found) = extended {
            found
        } else {
            let index = self.fragments.len();
            if index >= MAX_FRAGMENTS {
                return Err(rejected("the world holds too many continents already"));
            }
            // Its place in the stored frame decides which part of the irregularity it gets.
            let rotation = Rotation::between(site, stroke.start());
            painted.fragments.push(Fragment {
                rotation,
                plate: Some(plate),
                part: None,
                removed: false,
            });
            (index, lay_out(rotation, &mut rng))
        };
        for craton in &mut added.cratons {
            craton.fragment = index;
        }
        let first = self.cratons.len();
        painted.cratons.append(&mut added.cratons);
        let belts = added.sutures.iter().map(|s| Suture {
            cratons: s.cratons.map(|c| first + c),
            ..*s
        });
        painted.sutures.extend(belts);
        let warpings = added.warpings.iter().map(|w| Warping {
            fragment: index,
            ..*w
        });
        painted.warpings.extend(warpings);
        let sections = Sections {
            starts: &starts,
            of_blocks: &added.sections,
        };
        self.fit_land(frame, &map, &mut painted, stroke, &sections)?;
        painted.limit_motion(frame, plate);
        *self = painted;
        Ok(())
    }

    /// Finds the first continent that `stroke` touches on its way, or else the plate that most of it
    /// lies on.
    fn destination(&self, frame: &EditFrame, map: &PlateMap, stroke: &Stroke) -> Destination {
        // Land ends about where the drowned margin begins.
        let within_rad = stroke.radius_rad - drowned_margin_rad(&self.params);
        let touched = stroke.points().iter().find_map(|&p| {
            let carried = self.fragments.iter().enumerate();
            carried
                .filter_map(|(i, f)| Some((i, f, f.plate?)))
                .filter(|&(i, ..)| map.fragment_gap(i, p) < within_rad)
                .map(|(i, f, plate)| {
                    let q = frame.warp.coarse(f.rotation.apply_inverse(p));
                    (map.fragment_distance(i, q), i, plate)
                })
                .filter(|&(distance, ..)| distance < within_rad)
                .min_by(|a, b| a.0.total_cmp(&b.0))
        });
        if let Some((_, i, plate)) = touched {
            // Parts of a split continent share their blocks, so new ones would show up in each.
            let is_whole = self.fragments[i].part.is_none();
            let mut blocks = self.cratons.iter().filter(|c| c.fragment == i);
            return Destination {
                plate,
                extends: (is_whole && blocks.any(|c| c.standalone)).then_some(i),
            };
        }
        let mut crossed = vec![0_usize; self.plates.len()];
        for &p in stroke.points() {
            crossed[map.plate_at(p)] += 1;
        }
        let most = crossed.iter().max().copied().unwrap_or(0);
        Destination {
            plate: crossed.iter().position(|&n| n == most).unwrap_or(0),
            extends: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use rayon::prelude::*;

    use super::super::sphere::{angle, cells_near, from_lat_lon_deg};
    use super::super::{Archetype, PlateEdit, PlateInfo, TectonicParams, TectonicWorld};
    use super::*;

    type Line = Vec<[f64; 2]>;

    fn paint(line: &[[f64; 2]], width_km: f64, geology: ContinentGeology) -> PlateEdit {
        PlateEdit::PaintContinent {
            points: line.to_vec(),
            width_km,
            geology,
        }
    }

    fn plains(line: &[[f64; 2]], width_km: f64) -> PlateEdit {
        paint(line, width_km, ContinentGeology::Plains)
    }

    fn edited(layout: &PlateLayout, edits: &[PlateEdit]) -> PlateLayout {
        let edited = layout.edited(edits).expect("valid edits");
        edited.validate().expect("valid layout");
        edited
    }

    fn info(layout: &PlateLayout, id: u8) -> PlateInfo {
        let infos = layout.plate_infos();
        *infos.iter().find(|p| p.id == id).expect("plate exists")
    }

    /// Part of a circle around a point on the equator.
    fn arc(radius_deg: f64, degrees: [f64; 2]) -> Line {
        let [from, to] = degrees;
        (0..=24)
            .map(|i| (from + (to - from) * f64::from(i) / 24.0).to_radians())
            .map(|a| [radius_deg * a.sin(), radius_deg * a.cos()])
            .collect()
    }

    fn stroke(line: &[[f64; 2]], width_km: f64) -> Stroke {
        let points: Vec<Vec3> = line
            .iter()
            .map(|&[lat, lon]| from_lat_lon_deg(lat, lon))
            .collect();
        Stroke::new(&points, km_to_rad(0.5 * width_km))
    }

    /// Land of a world, the ground its strokes cover, and the ground where both are, as shares of
    /// the sphere.
    fn measure(world: &TectonicWorld, strokes: &[Stroke]) -> [f64; 3] {
        let cell_rad = (0.12 * strokes[0].radius_rad).min(0.015);
        let cells = cells_near(cell_rad, |p, size_rad| {
            strokes
                .iter()
                .any(|s| s.distance(p) < 3.0 * s.radius_rad + 0.1 + size_rad)
        });
        let found: Vec<[f64; 3]> = cells
            .par_iter()
            .map(|&(p, area)| {
                let is_land = world.elevation_m(&world.sample(p, 0.03)) >= 0.0;
                let is_painted = strokes.iter().any(|s| s.covers(p));
                [is_land, is_painted, is_land && is_painted]
                    .map(|counts| if counts { area } else { 0.0 })
            })
            .collect();
        [0, 1, 2].map(|i| found.iter().map(|parts| parts[i]).sum())
    }

    #[test]
    fn land_covers_about_what_was_painted() {
        let click: Line = vec![[10.0, 20.0]];
        let long: Line = vec![[-35.0, -30.0], [40.0, 25.0]];
        let shapes = [
            (vec![click.clone()], 600.0),
            (vec![click.clone()], 2_200.0),
            (vec![click], 5_000.0),
            (vec![long.clone()], 700.0),
            (vec![long], 2_000.0),
            (vec![arc(28.0, [60.0, 300.0])], 1_500.0),
            // Over the pole, and across the edge of the map.
            (
                vec![vec![[60.0, 170.0], [80.0, -100.0], [55.0, -40.0]]],
                1_500.0,
            ),
            // A second stroke that branches off the first.
            (
                vec![
                    vec![[25.0, -35.0], [25.0, 35.0]],
                    vec![[25.0, 0.0], [-35.0, 5.0]],
                ],
                1_600.0,
            ),
        ];
        for (i, (lines, width_km)) in shapes.into_iter().enumerate() {
            for seed in 0..3 {
                let geology = ContinentGeology::ALL[(i + seed) % 6];
                let edits: Vec<PlateEdit> =
                    lines.iter().map(|l| paint(l, width_km, geology)).collect();
                let mut layout = edited(&PlateLayout::blank_ocean(seed as u64), &edits);
                assert_eq!(layout.fragments.len(), 1, "one continent");
                // Seas inside a basin belong to the painted ground.
                layout.warpings.retain(|w| w.thickness_km > 0.0);
                let world = TectonicWorld::from_layout(layout);
                let strokes: Vec<Stroke> = lines.iter().map(|l| stroke(l, width_km)).collect();
                let [land, painted, both] = measure(&world, &strokes);
                let what = format!("shape {i}, seed {seed}, {geology:?}");
                let ratio = land / painted;
                // Islands are so small that every bay counts.
                let (range, least) = if width_km < 1_000.0 {
                    (0.75..1.3, 0.25)
                } else {
                    (0.88..1.12, 0.6)
                };
                assert!(range.contains(&ratio), "{what}: {ratio} of the area");
                let hit = both / painted;
                assert!(hit > least, "{what}: only {hit} of the stroke is land");
            }
        }
    }

    #[test]
    fn painting_on_leaves_what_is_there_alone() {
        let blank = PlateLayout::blank_ocean(3);
        let first = plains(&[[0.0, -20.0], [0.0, 20.0]], 2_000.0);
        let one = edited(&blank, std::slice::from_ref(&first));
        let branch = paint(
            &[[0.0, 0.0], [40.0, 0.0]],
            1_500.0,
            ContinentGeology::Highland,
        );
        let two = edited(&blank, &[first, branch]);
        assert_eq!(two.fragments, one.fragments);
        assert_eq!(two.cratons[..one.cratons.len()], one.cratons);
        assert!(two.cratons.len() > one.cratons.len());
        assert!(one.warpings.is_empty() && !two.warpings.is_empty());

        // Both ends of the first stroke keep their coasts.
        let [before, after] = [one, two].map(TectonicWorld::from_layout);
        let is_land = |world: &TectonicWorld, p| world.elevation_m(&world.sample(p, 0.03)) >= 0.0;
        let ends = cells_near(0.02, |p, _| {
            [-22.0, 22.0]
                .iter()
                .any(|&lon| angle(p, from_lat_lon_deg(0.0, lon)) < 0.2)
        });
        let changed = ends
            .iter()
            .filter(|&&(p, _)| is_land(&before, p) != is_land(&after, p));
        let share = changed.count() as f64 / ends.len() as f64;
        assert!(share < 0.02, "{share} of the ground at the ends changed");
    }

    #[test]
    fn strokes_apart_make_continents_of_their_own() {
        let blank = PlateLayout::blank_ocean(3);
        let strokes = [
            plains(&[[0.0, -60.0]], 2_000.0),
            plains(&[[0.0, 60.0]], 2_000.0),
        ];
        let both = edited(&blank, &strokes);
        assert_eq!(info(&both, 0).continents, 2);
        // Each new stroke goes to the one it touches.
        let extension = plains(&[[0.0, 60.0], [30.0, 60.0]], 1_500.0);
        let extended = edited(&both, &[extension]);
        assert_eq!(info(&extended, 0).continents, 2);
        let blocks = |layout: &PlateLayout, i: usize| {
            layout.cratons.iter().filter(|c| c.fragment == i).count()
        };
        assert_eq!(blocks(&extended, 0), blocks(&both, 0));
        assert!(blocks(&extended, 1) > blocks(&both, 1));
    }

    #[test]
    fn land_added_to_a_generated_continent_rides_with_it() {
        let before = PlateLayout::generate(&TectonicParams {
            layout_seed: 2,
            ..Archetype::EarthLike.params()
        })
        .expect("layout");
        let at = before.plate_infos()[0];
        // Starts inside the continent and ends far out.
        let line = [[at.lat_deg, at.lon_deg], [at.lat_deg, at.lon_deg + 75.0]];
        let after = edited(&before, &[plains(&line, 1_500.0)]);
        assert_eq!(info(&after, at.id).continents, at.continents + 1);
        assert_eq!(after.cratons[..before.cratons.len()], before.cratons);
    }

    #[test]
    fn halves_of_a_split_continent_do_not_share_new_land() {
        let blank = PlateLayout::blank_ocean(5);
        let split = PlateEdit::SplitPlate {
            plate: 0,
            from_lat_deg: -20.0,
            from_lon_deg: 0.0,
            to_lat_deg: 20.0,
            to_lon_deg: 0.0,
        };
        let halves = edited(&blank, &[plains(&[[0.0, 0.0]], 4_000.0), split]);
        assert_eq!(halves.fragments.len(), 2);
        let more = edited(&halves, &[plains(&[[0.0, 10.0], [0.0, 40.0]], 1_500.0)]);
        assert_eq!(more.fragments.len(), 3);
        assert!(more.fragments[2].part.is_none());
    }

    #[test]
    fn a_growing_stroke_keeps_the_shape_it_has() {
        let blank = PlateLayout::blank_ocean(7);
        let blocks = [60.0, 90.0].map(|end| {
            let layout = edited(&blank, &[plains(&[[0.0, 0.0], [0.0, end]], 1_500.0)]);
            layout.cratons.iter().map(|c| c.spine).collect::<Vec<_>>()
        });
        for (short, long) in blocks[0].iter().zip(&blocks[1]).take(4) {
            for (a, b) in short.iter().zip(long) {
                assert!(angle(*a, *b) < 1.0e-6);
            }
        }
    }

    #[test]
    fn the_longest_and_narrowest_stroke_fits_the_block_limit() {
        let line = [0.0, 60.0, 120.0, 179.5].map(|lon| [0.0, lon]);
        for seed in 0..12 {
            let mut blank = PlateLayout::blank_ocean(seed);
            // Without a drowned margin, sections are shortest and most numerous.
            blank.params.shelf_width = 0.0;
            let layout = edited(&blank, &[plains(&line, 500.0)]);
            assert!(layout.cratons.len() <= MAX_BLOCKS);
        }
    }

    #[test]
    fn bent_continents_are_held_by_their_land() {
        for seed in 0..4 {
            let bent = plains(&arc(30.0, [40.0, 320.0]), 1_500.0);
            let layout = edited(&PlateLayout::blank_ocean(seed), &[bent]);
            let at = info(&layout, 0);
            let world = TectonicWorld::from_layout(layout);
            let handle = from_lat_lon_deg(at.lat_deg, at.lon_deg);
            assert!(angle(handle, from_lat_lon_deg(0.0, 0.0)).to_degrees() > 15.0);
            assert!(world.sample(handle, 0.03).thickness_km > 25.0);
        }
    }

    #[test]
    fn land_may_go_all_around_the_globe() {
        let halves = [[-90.0, 0.0, 80.0], [85.0, 180.0, 260.0]]
            .map(|lons| plains(&lons.map(|lon| [0.0, lon]), 2_000.0));
        let layout = edited(&PlateLayout::blank_ocean(1), &halves);
        let world = TectonicWorld::from_layout(layout);
        let maps = world.rasterize(128, 64).expect("maps");
        assert!(
            maps.base_elevation_m
                .as_slice()
                .iter()
                .all(|e| e.is_finite())
        );
        let land = maps.base_elevation_m.area_weighted_fraction(|e| e >= 0.0);
        assert!((0.1..0.2).contains(&land), "{land}");
    }

    #[test]
    fn strokes_that_cannot_be_painted_are_rejected() {
        let blank = PlateLayout::blank_ocean(1);
        let message = |edits: &[PlateEdit]| blank.edited(edits).expect_err("rejected").to_string();
        let wide = plains(&[[0.0, 0.0]], 5_000.0);
        let within = plains(&[[-3.0, 0.0], [3.0, 0.0]], 1_000.0);
        assert!(message(&[wide, within]).contains("land here already"));
        for edit in [
            plains(&[], 2_000.0),
            plains(&[[f64::NAN, 0.0]], 2_000.0),
            plains(&[[0.0, 0.0]], 100.0),
            plains(&[[0.0, 0.0], [0.0, 100.0], [0.0, -160.0]], 2_000.0),
        ] {
            assert_ne!(message(&[edit]), "");
        }
    }
}
