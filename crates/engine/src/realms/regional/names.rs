//! Places for the names of provinces and realms on a regional map.

use std::collections::BTreeMap;

use super::super::SavedRealms;
use super::super::display::{NAMELESS, NameAnchor, farthest_from_edges};
use super::super::grid::TravelGrid;
use super::super::ground::Ground;
use super::ProjectedName;

/// Columns and rows from a cell to the eight around it.
const AROUND: [(isize, isize); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (-1, 0),
    (1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];

/// Names of the provinces and realms on a map, each on dry land and far from the edges of what the
/// map shows of it. `province_of` holds the province of each cell of `ground`.
pub(super) fn place_names(
    ground: &Ground,
    province_of: &[u32],
    world: &SavedRealms,
) -> (Vec<ProjectedName>, Vec<ProjectedName>) {
    let realm_of: BTreeMap<u32, u32> = world
        .provinces
        .iter()
        .filter_map(|p| Some((p.id, p.realm?)))
        .collect();
    let on_land = |cell: usize| (!ground.water[cell]).then_some(province_of[cell]);
    let names = |ids: Vec<u32>, land_of: &(dyn Fn(u32) -> Option<u32> + Sync)| {
        let index: BTreeMap<u32, u32> = ids.iter().copied().zip(0..).collect();
        let land: Vec<u32> = (0..ground.grid.len())
            .map(|cell| {
                let id = on_land(cell).and_then(land_of);
                id.and_then(|id| index.get(&id).copied())
                    .unwrap_or(NAMELESS)
            })
            .collect();
        anchors_on_map(&ground.grid, &land, &ids)
    };
    rayon::join(
        || names(world.provinces.iter().map(|p| p.id).collect(), &Some),
        || {
            names(world.realms.iter().map(|r| r.id).collect(), &|province| {
                realm_of.get(&province).copied()
            })
        },
    )
}

fn anchors_on_map(grid: &TravelGrid, land: &[u32], ids: &[u32]) -> Vec<ProjectedName> {
    let Some(cell_m) = grid.cell_m() else {
        return Vec::new();
    };
    let (w, h) = (grid.geom.w, grid.geom.h);
    let farthest = farthest_from_edges(land, ids.len(), |cell, visit| {
        for (dx, dy) in AROUND {
            let x = (cell % w).checked_add_signed(dx).filter(|&x| x < w);
            let y = (cell / w).checked_add_signed(dy).filter(|&y| y < h);
            let to = x.zip(y).map(|(x, y)| y * w + x);
            visit(to, cell_m * (dx as f64).hypot(dy as f64));
        }
    });
    let named = ids.iter().zip(farthest);
    named
        .filter_map(|(&id, farthest)| {
            let (cell, radius_km) = farthest?;
            let (lat_deg, lon_deg) = grid.lat_lon_deg(cell);
            let anchor = NameAnchor {
                lat_deg,
                lon_deg,
                radius_km,
            };
            Some(ProjectedName { id, anchor })
        })
        .collect()
}
