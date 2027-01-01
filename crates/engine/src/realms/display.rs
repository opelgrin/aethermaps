//! What the editor needs to show a saved political map: fills, places for names, and one binary
//! frame with all lines, cities, and lands.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::d8::{FloodQueue, d8_neighbor_indices, precompute_row_d8_distances};
use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::math::cell_u32;
use crate::palette::{UNCLAIMED_CLASS, realm_class};

use super::archive::{BorderRecord, RouteRecord};
use super::{City, Province, Realm, SavedRealms};

/// Size of the grid on which places for names are found, about 55 km between columns.
const NAME_GRID: (usize, usize) = (720, 360);
/// Belongs to no land that gets a name.
pub(super) const NAMELESS: u32 = u32::MAX;
/// Bytes in front of the lines of a political map frame.
const FRAME_HEAD_BYTES: usize = 8;

/// Where the name of a land fits best: the place farthest from its edges.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NameAnchor {
    pub lat_deg: f64,
    pub lon_deg: f64,
    /// Distance to the closest edge or shore (`km`).
    pub radius_km: f64,
}

#[derive(Serialize)]
struct Named<'a, T> {
    #[serde(flatten)]
    land: &'a T,
    /// Missing where no land is left above the sea, or too little to find it.
    anchor: Option<NameAnchor>,
}

/// Places for the names of a list of lands, in its order.
type Anchors = Vec<Option<NameAnchor>>;

/// Everything of a political map except its lines.
#[derive(Serialize)]
struct FrameInfo<'a> {
    revision: u64,
    cities: &'a [City],
    provinces: Vec<Named<'a, Province>>,
    realms: Vec<Named<'a, Realm>>,
    borders: Vec<BorderRecord>,
    routes: Vec<RouteRecord>,
    kept: Kept,
}

/// Ids of what the next generated map keeps. Cities carry a flag of their own.
#[derive(Serialize)]
struct Kept {
    provinces: Vec<u32>,
    realms: Vec<u32>,
    /// Realms that the user locked.
    locked: Vec<u32>,
}

impl SavedRealms {
    /// Class in [`crate::palette::REALM_CLASS_COLORS`] of each province that a realm holds. Other
    /// land is [`UNCLAIMED_CLASS`].
    pub(super) fn class_of_province(&self) -> HashMap<u32, u8> {
        let class_of_realm: HashMap<u32, u8> = self
            .realms
            .iter()
            .map(|r| (r.id, realm_class(r.color, r.overlord.is_some())))
            .collect();
        self.provinces
            .iter()
            .filter_map(|p| Some((p.id, *class_of_realm.get(&p.realm?)?)))
            .collect()
    }

    /// Fills of the realms layer as classes in [`crate::palette::REALM_CLASS_COLORS`].
    pub(crate) fn class_grid(
        &self,
        (width, height): (usize, usize),
    ) -> Result<Grid<u8>, EngineError> {
        let finder = self.finder();
        let class_of_province = self.class_of_province();
        let blank = Grid::new(width, height, UNCLAIMED_CLASS)?;
        Grid::from_par_rows(width, height, UNCLAIMED_CLASS, |y, out| {
            let row = finder.row(blank.lat_deg(y));
            for (x, class) in out.iter_mut().enumerate() {
                *class = row
                    .at(blank.lon_deg(x))
                    .and_then(|id| class_of_province.get(&id).copied())
                    .unwrap_or(UNCLAIMED_CLASS);
            }
        })
    }

    /// Encodes the whole map for the editor as `[line bytes: u32, info bytes: u32]`, the lines of
    /// borders and then routes as in the project archive, and the rest as JSON.
    ///
    /// `is_land` tells whether a place (`deg`) lies above the sea now; names keep to land.
    pub(crate) fn encode_frame(
        &self,
        is_land: impl Fn(f64, f64) -> bool + Sync,
    ) -> Result<Vec<u8>, EngineError> {
        let (index, lines) = self.encode_archive();
        let (province_anchors, realm_anchors) = self.name_anchors(is_land)?;
        let pinned = self.pinned();
        let info = FrameInfo {
            revision: self.revision,
            cities: &self.cities,
            provinces: name(&self.provinces, province_anchors),
            realms: name(&self.realms, realm_anchors),
            borders: index.borders,
            routes: index.routes,
            kept: Kept {
                provinces: pinned.provinces.iter().map(|p| p.id).collect(),
                realms: pinned.realms.iter().map(|r| r.id).collect(),
                locked: self.edits.locked.iter().copied().collect(),
            },
        };
        let info = serde_json::to_vec(&info).map_err(|e| EngineError::InvalidProject {
            detail: format!("political map does not serialize: {e}"),
        })?;
        let mut out = Vec::with_capacity(FRAME_HEAD_BYTES + lines.len() + info.len());
        out.extend_from_slice(&cell_u32(lines.len()).to_le_bytes());
        out.extend_from_slice(&cell_u32(info.len()).to_le_bytes());
        out.extend_from_slice(&lines);
        out.extend_from_slice(&info);
        Ok(out)
    }

    /// Places for the names of all provinces and realms, in their order.
    fn name_anchors(
        &self,
        is_land: impl Fn(f64, f64) -> bool + Sync,
    ) -> Result<(Anchors, Anchors), EngineError> {
        let finder = self.finder();
        let index_of_province: HashMap<u32, u32> =
            self.provinces.iter().map(|p| p.id).zip(0..).collect();
        let (width, height) = NAME_GRID;
        let blank = Grid::new(width, height, 0_u8)?;
        let province_at = Grid::from_par_rows(width, height, NAMELESS, |y, out| {
            let lat = blank.lat_deg(y);
            let row = finder.row(lat);
            for (x, slot) in out.iter_mut().enumerate() {
                let lon = blank.lon_deg(x);
                *slot = row
                    .at(lon)
                    .filter(|_| is_land(lat, lon))
                    .and_then(|id| index_of_province.get(&id).copied())
                    .unwrap_or(NAMELESS);
            }
        })?;
        let index_of_realm: HashMap<u32, u32> = self.realms.iter().map(|r| r.id).zip(0..).collect();
        let realm_of_province: Vec<Option<u32>> = self
            .provinces
            .iter()
            .map(|p| index_of_realm.get(&p.realm?).copied())
            .collect();
        let realm_at = province_at.map(|&p| {
            let realm = realm_of_province.get(p as usize).copied().flatten();
            realm.unwrap_or(NAMELESS)
        });
        Ok((
            anchors_on_globe(&province_at, self.provinces.len()),
            anchors_on_globe(&realm_at, self.realms.len()),
        ))
    }
}

fn name<T>(lands: &[T], anchors: Anchors) -> Vec<Named<'_, T>> {
    let named = lands.iter().zip(anchors);
    named.map(|(land, anchor)| Named { land, anchor }).collect()
}

/// Places for the names of `count` lands on a grid of the globe.
fn anchors_on_globe(land_at: &Grid<u32>, count: usize) -> Anchors {
    let (width, height) = (land_at.width(), land_at.height());
    let step_m = precompute_row_d8_distances(land_at);
    let farthest = farthest_from_edges(land_at.as_slice(), count, |cell, visit| {
        for (dir, to) in d8_neighbor_indices(cell, width, height) {
            visit(Some(to), step_m[cell / width][dir]);
        }
    });
    let anchor = |(cell, radius_km): (usize, f64)| NameAnchor {
        lat_deg: land_at.lat_deg(cell / width),
        lon_deg: land_at.lon_deg(cell % width),
        radius_km,
    };
    farthest.into_iter().map(|at| at.map(anchor)).collect()
}

/// For each of `count` lands, the cell that lies farthest from all cells of other lands, the sea,
/// and the edge of the map, with its distance to them (`km`).
///
/// `for_each_step(cell, visit)` visits the cells around a cell with the way there (`m`), and `None`
/// where the map ends.
pub(super) fn farthest_from_edges(
    land: &[u32],
    count: usize,
    for_each_step: impl Fn(usize, &mut dyn FnMut(Option<usize>, f64)),
) -> Vec<Option<(usize, f64)>> {
    let mut edge_km = vec![f32::INFINITY; land.len()];
    let mut queue = FloodQueue::default();
    for cell in (0..land.len()).filter(|&c| land[c] != NAMELESS) {
        let mut nearest_km = f32::INFINITY;
        for_each_step(cell, &mut |to, step_m| {
            if to.is_none_or(|to| land[to] != land[cell]) {
                // The edge runs halfway between the two cells.
                nearest_km = nearest_km.min(to_f32(0.5e-3 * step_m));
            }
        });
        if nearest_km.is_finite() {
            edge_km[cell] = nearest_km;
            queue.push(nearest_km, cell_u32(cell));
        }
    }
    while let Some((km, cell)) = queue.pop() {
        let cell = cell as usize;
        if km > edge_km[cell] {
            continue;
        }
        for_each_step(cell, &mut |to, step_m| {
            let Some(to) = to.filter(|&to| land[to] == land[cell]) else {
                return;
            };
            let there = km + to_f32(1.0e-3 * step_m);
            if there < edge_km[to] {
                edge_km[to] = there;
                queue.push(there, cell_u32(to));
            }
        });
    }
    let mut best: Vec<Option<usize>> = vec![None; count];
    for cell in (0..land.len()).filter(|&c| (land[c] as usize) < count && edge_km[c].is_finite()) {
        let slot = &mut best[land[cell] as usize];
        if slot.is_none_or(|other| edge_km[cell] > edge_km[other]) {
            *slot = Some(cell);
        }
    }
    best.into_iter()
        .map(|cell| cell.map(|c| (c, f64::from(edge_km[c]))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two lands side by side on a flat stretch along the equator.
    fn two_lands() -> Grid<u32> {
        let blank = Grid::new(NAME_GRID.0, NAME_GRID.1, 0_u8).unwrap();
        Grid::from_fn(NAME_GRID.0, NAME_GRID.1, |x, y| {
            let (lat, lon) = (blank.lat_deg(y), blank.lon_deg(x));
            match lon {
                _ if lat.abs() > 10.0 => NAMELESS,
                0.0..20.0 => 0,
                // Beyond the date line, a wide land with a long tail.
                _ if lon > 160.0 || lon < -160.0 => 1,
                -160.0..-100.0 if lat.abs() < 1.0 => 1,
                _ => NAMELESS,
            }
        })
        .unwrap()
    }

    #[test]
    fn names_go_to_the_middle_of_a_land_and_not_of_its_bounding_box() {
        let anchors = anchors_on_globe(&two_lands(), 3);
        let square = anchors[0].unwrap();
        assert!(square.lat_deg.abs() < 1.0 && (square.lon_deg - 10.0).abs() < 1.0);
        let ten_degrees_km = 1_112.0;
        assert!(
            (square.radius_km - ten_degrees_km).abs() < 60.0,
            "{square:?}"
        );
        let tailed = anchors[1].unwrap();
        assert!(tailed.lat_deg.abs() < 1.0);
        assert!(tailed.lon_deg.abs() > 169.0, "{tailed:?}");
        assert_eq!(anchors[2], None, "a land without cells has no place");
    }
}
