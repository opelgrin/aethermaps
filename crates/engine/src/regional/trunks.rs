//! The world's main rivers, which every region has to reproduce.

use serde::Deserialize;

use crate::d8::{D8_OFFSETS, d8_neighbor};
use crate::erosion::local_relief;
use crate::error::EngineError;
use crate::grid::Grid;
use crate::hydrology::{HydrologyMaps, LakeKind};
use crate::math::cell_u32;
use crate::noise::SphericalNoise;

use super::frame::{Vec3, distance_km, normalized};

/// Discharge (`m³/s`) from which a river of the world is reproduced by its regions.
pub const MAIN_RIVER_M3PS: f32 = 20.0;
/// Depth of a river below the average height of its world cell, relative to the relief around it.
const BED_DEPTH: f64 = 0.25;
/// Lowest bed of a river on land (`m`).
const LOWEST_BED_M: f64 = 0.5;
/// Gentlest slope of a river, except where it is held up: `1 cm` per km.
const GENTLEST_M_PER_KM: f64 = 0.01;
/// Slope where the sea or a lake holds a river up, just enough to know which way it flows.
const HELD_UP_M_PER_KM: f64 = 1.0e-4;
/// Lowest level of a river in the last world cell before the sea (`m`).
const MOUTH_M: f64 = 0.1;
/// Rounds of smoothing that turn steps between world cells into a natural course.
const SMOOTHING_ROUNDS: u32 = 2;

const NOWHERE: u32 = u32::MAX;

/// What a main river runs through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub(super) enum Course {
    Valley,
    Lake,
    Sea,
}

impl Course {
    const ALL: [Self; 3] = [Self::Valley, Self::Lake, Self::Sea];

    /// Number of this course in project files.
    const fn id(self) -> u8 {
        match self {
            Self::Valley => 0,
            Self::Lake => 1,
            Self::Sea => 2,
        }
    }
}

/// One world cell on the way of a main river.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub(super) struct RiverPoint {
    /// Place on the smooth world, before it is bent.
    pub(super) source: Vec3,
    /// Level of the river (`m`), falling downstream.
    pub(super) bed_m: f64,
    /// Discharge leaving the cell (`m³/s`).
    pub(super) discharge_m3ps: f64,
    pub(super) course: Course,
}

/// A river from its first main cell to the sea, a lake without outlet, or a larger river. The last
/// point is where it ends.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(super) struct MainRiver {
    pub(super) points: Vec<RiverPoint>,
    /// Whether the water stays at the last point instead of flowing on.
    pub(super) ends_inland: bool,
}

/// Bytes of a river in a project file before its points: `(u32 points, u8 ends inland)`.
const RIVER_HEAD_BYTES: usize = 5;
/// Bytes of a point in a project file: `(3 × f64 place, f64 bed, f64 discharge, u8 course)`.
const RIVER_POINT_BYTES: usize = 5 * 8 + 1;
/// Most bytes that rivers take per world cell. Each cell lies within one river at most, and may be
/// the start of one, which then has a head and an end point on top.
pub(super) const MAX_RIVER_BYTES_PER_WORLD_CELL: usize = RIVER_HEAD_BYTES + 2 * RIVER_POINT_BYTES;

/// Encodes rivers as exact little-endian bytes.
pub(super) fn encode_rivers(rivers: &[MainRiver]) -> Vec<u8> {
    let points: usize = rivers.iter().map(|river| river.points.len()).sum();
    let mut out = Vec::with_capacity(rivers.len() * RIVER_HEAD_BYTES + points * RIVER_POINT_BYTES);
    for river in rivers {
        out.extend_from_slice(&cell_u32(river.points.len()).to_le_bytes());
        out.push(u8::from(river.ends_inland));
        for point in &river.points {
            let [x, y, z] = point.source;
            for value in [x, y, z, point.bed_m, point.discharge_m3ps] {
                out.extend_from_slice(&value.to_le_bytes());
            }
            out.push(point.course.id());
        }
    }
    out
}

/// Reads what [`encode_rivers`] wrote; `None` if the bytes are damaged.
pub(super) fn decode_rivers(mut bytes: &[u8]) -> Option<Vec<MainRiver>> {
    let mut rivers = Vec::new();
    while !bytes.is_empty() {
        let (&[a, b, c, d, inland], rest) = bytes.split_first_chunk::<RIVER_HEAD_BYTES>()?;
        let count = usize::try_from(u32::from_le_bytes([a, b, c, d])).ok()?;
        let (points, rest) = rest.split_at_checked(count.checked_mul(RIVER_POINT_BYTES)?)?;
        let (points, _) = points.as_chunks::<RIVER_POINT_BYTES>();
        rivers.push(MainRiver {
            points: points.iter().map(decode_point).collect::<Option<_>>()?,
            ends_inland: match inland {
                0 => false,
                1 => true,
                _ => return None,
            },
        });
        bytes = rest;
    }
    Some(rivers)
}

fn decode_point(bytes: &[u8; RIVER_POINT_BYTES]) -> Option<RiverPoint> {
    let (values, course) = bytes.as_chunks::<8>();
    let mut numbers = [0.0; 5];
    for (number, &value) in numbers.iter_mut().zip(values) {
        *number = f64::from_le_bytes(value);
    }
    let [x, y, z, bed_m, discharge_m3ps] = numbers;
    numbers.iter().all(|n| n.is_finite()).then_some(RiverPoint {
        source: [x, y, z],
        bed_m,
        discharge_m3ps,
        course: Course::ALL.into_iter().find(|c| [c.id()] == *course)?,
    })
}

/// The world's rivers as a graph over its cells.
struct WorldRivers<'a> {
    elevation_m: &'a Grid<f32>,
    hydrology: &'a HydrologyMaps,
    /// Downstream cell, or [`NOWHERE`].
    next: Vec<u32>,
    /// Cells of main rivers, upstream before downstream.
    order: Vec<u32>,
    is_main: Vec<bool>,
}

/// All main rivers of a world.
#[derive(Debug)]
pub(crate) struct MainRivers(pub(super) Vec<MainRiver>);

impl MainRivers {
    /// `elevation_m` is relative to sea level.
    pub(crate) fn trace(
        elevation_m: &Grid<f32>,
        hydrology: &HydrologyMaps,
    ) -> Result<Self, EngineError> {
        let world = WorldRivers::new(elevation_m, hydrology);
        let beds_m = world.beds(&local_relief(elevation_m, 0.0)?);
        Ok(Self(world.trace(&beds_m)))
    }
}

impl<'a> WorldRivers<'a> {
    fn new(elevation_m: &'a Grid<f32>, hydrology: &'a HydrologyMaps) -> Self {
        let (w, h) = (elevation_m.width(), elevation_m.height());
        let next: Vec<u32> = hydrology
            .flow_dir
            .as_slice()
            .iter()
            .enumerate()
            .map(|(i, &dir)| {
                let dir = usize::from(dir);
                if dir >= D8_OFFSETS.len() {
                    return NOWHERE;
                }
                d8_neighbor(i % w, i / w, dir, w, h).map_or(NOWHERE, |(x, y)| cell_u32(y * w + x))
            })
            .collect();
        let mut world = Self {
            elevation_m,
            hydrology,
            next,
            order: Vec::new(),
            is_main: vec![false; w * h],
        };
        world.find_main_cells();
        world
    }

    fn is_land(&self, cell: usize) -> bool {
        self.elevation_m.as_slice()[cell] >= 0.0
    }

    fn lake(&self, cell: usize) -> Option<LakeKind> {
        LakeKind::from_id(self.hydrology.lake_mask.as_slice()[cell])
            .filter(|kind| matches!(kind, LakeKind::Freshwater | LakeKind::Endorheic))
    }

    /// Next cell on land.
    fn next_on_land(&self, cell: usize) -> Option<usize> {
        let next = self.next[cell];
        (next != NOWHERE && self.is_land(next as usize)).then_some(next as usize)
    }

    /// Marks cells with enough water and everything downstream of them, and sorts them.
    fn find_main_cells(&mut self) {
        let discharge = self.hydrology.discharge_m3ps.as_slice();
        for (start, &flow_m3ps) in discharge.iter().enumerate() {
            if flow_m3ps < MAIN_RIVER_M3PS || !self.is_land(start) {
                continue;
            }
            let mut cell = Some(start);
            while let Some(c) = cell.filter(|&c| !self.is_main[c]) {
                self.is_main[c] = true;
                cell = self.next_on_land(c);
            }
        }
        let main = || (0..self.is_main.len()).filter(|&c| self.is_main[c]);
        let mut waiting = vec![0_u8; self.is_main.len()];
        for next in main().filter_map(|c| self.next_on_land(c)) {
            waiting[next] += 1;
        }
        let mut order: Vec<u32> = main().filter(|&c| waiting[c] == 0).map(cell_u32).collect();
        let mut head = 0;
        while let Some(&cell) = order.get(head) {
            head += 1;
            if let Some(next) = self.next_on_land(cell as usize) {
                waiting[next] -= 1;
                if waiting[next] == 0 {
                    order.push(cell_u32(next));
                }
            }
        }
        self.order = order;
    }

    /// Point in the middle of a world cell.
    fn middle(&self, cell: usize) -> Vec3 {
        let w = self.elevation_m.width();
        SphericalNoise::unit_sphere(
            self.elevation_m.lat_rad(cell / w),
            self.elevation_m.lon_rad(cell % w),
        )
    }

    /// Least fall of a river on its way to the next cell (`m`).
    fn least_drop_m(&self, cell: usize, next: usize) -> f64 {
        if self.lake(cell).is_some() && self.lake(next).is_some() {
            return 0.0;
        }
        GENTLEST_M_PER_KM * distance_km(self.middle(cell), self.middle(next))
    }

    /// River level in every main cell (`m`).
    ///
    /// World cells hold average heights, over which a river often has to climb. It cuts a gorge through
    /// such barriers: a bed above the land upstream would dam it up into a lake that the world does
    /// not have.
    fn beds(&self, relief_m: &Grid<f32>) -> Vec<f64> {
        let depth = self.hydrology.lake_depth_m.as_slice();
        let ground: Vec<f64> = (0..self.is_main.len())
            .map(|c| {
                let height = f64::from(self.elevation_m.as_slice()[c]);
                if self.lake(c).is_some() {
                    height + f64::from(depth[c])
                } else {
                    let below = BED_DEPTH * f64::from(relief_m.as_slice()[c]);
                    (height - below).max(LOWEST_BED_M.min(height))
                }
            })
            .collect();
        let mut cut = ground.clone();
        for &cell in &self.order {
            let cell = cell as usize;
            if let Some(next) = self.next_on_land(cell) {
                cut[next] = cut[next].min(cut[cell] - self.least_drop_m(cell, next));
            }
        }
        let mut beds = vec![0.0_f64; ground.len()];
        for &cell in self.order.iter().rev() {
            let cell = cell as usize;
            let next = self.next_on_land(cell);
            let level = if self.lake(cell).is_some() {
                ground[cell]
            } else {
                cut[cell]
            };
            // The water downstream may stand as high: the sea, or another part of the same lake.
            let held_up_m = next.map_or(MOUTH_M, |next| {
                beds[next] + HELD_UP_M_PER_KM * distance_km(self.middle(cell), self.middle(next))
            });
            beds[cell] = level.max(held_up_m);
        }
        beds
    }

    /// Largest main river that flows into every cell, or [`NOWHERE`].
    fn main_tributaries(&self) -> Vec<u32> {
        let discharge = self.hydrology.discharge_m3ps.as_slice();
        let mut from = vec![NOWHERE; self.is_main.len()];
        for &cell in &self.order {
            let next = self.next[cell as usize];
            if next == NOWHERE {
                continue;
            }
            let best = &mut from[next as usize];
            if *best == NOWHERE || discharge[cell as usize] > discharge[*best as usize] {
                *best = cell;
            }
        }
        from
    }

    /// Smooth course through the main cells: every point moves towards its neighbours on the river.
    fn smooth_places(&self, tributaries: &[u32]) -> Vec<Vec3> {
        let mut places: Vec<Vec3> = (0..self.is_main.len())
            .map(|c| {
                let next_to_main = tributaries[c] != NOWHERE;
                if self.is_main[c] || next_to_main {
                    self.middle(c)
                } else {
                    [0.0; 3]
                }
            })
            .collect();
        for _ in 0..SMOOTHING_ROUNDS {
            let before = places.clone();
            for &cell in &self.order {
                let c = cell as usize;
                let (from, to) = (tributaries[c], self.next[c]);
                if from != NOWHERE && to != NOWHERE {
                    let (a, b, d) = (before[from as usize], before[c], before[to as usize]);
                    places[c] =
                        normalized([0, 1, 2].map(|k| 0.25 * a[k] + 0.5 * b[k] + 0.25 * d[k]));
                }
            }
        }
        places
    }

    fn trace(&self, beds_m: &[f64]) -> Vec<MainRiver> {
        let tributaries = self.main_tributaries();
        let places = self.smooth_places(&tributaries);
        let discharge = self.hydrology.discharge_m3ps.as_slice();
        let point = |c: usize, discharge_m3ps: f64| RiverPoint {
            source: places[c],
            bed_m: beds_m[c],
            discharge_m3ps,
            course: if !self.is_land(c) {
                Course::Sea
            } else if self.lake(c).is_some() {
                Course::Lake
            } else {
                Course::Valley
            },
        };
        let starts = self
            .order
            .iter()
            .filter(|&&c| tributaries[c as usize] == NOWHERE);
        starts
            .map(|&start| {
                let mut points = Vec::new();
                let mut cell = start as usize;
                loop {
                    let q = f64::from(discharge[cell]);
                    points.push(point(cell, q));
                    let next = self.next[cell];
                    if next == NOWHERE {
                        return MainRiver {
                            points,
                            ends_inland: true,
                        };
                    }
                    let joins = tributaries[next as usize] != cell_u32(cell);
                    if joins || !self.is_land(next as usize) {
                        points.push(point(next as usize, q));
                        return MainRiver {
                            points,
                            ends_inland: false,
                        };
                    }
                    cell = next as usize;
                }
            })
            .collect()
    }
}
