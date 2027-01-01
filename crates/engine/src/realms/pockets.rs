//! Tidies what each city rules: closes small gaps between cities, hands small pieces of land that
//! a city only reaches by ship to the cities they are joined to, and divides the waters.

use crate::d8::FloodQueue;
use crate::math::cell_u32;

use super::grid::StepKind;
use super::ground::Ground;
use super::travel::{Direction, NOBODY, Travel};

/// Largest pocket (`km²`) that the cities around it take. Mountains, jungles, and the middle of
/// islands and lakes stay below it on every preset world; deserts, ice sheets, and inland seas lie
/// well above.
const MAX_POCKET_KM2: f64 = 150_000.0;

/// The city that rules each cell, and its travel time from there (`days`).
pub(super) struct Claims {
    pub(super) city_of: Vec<u32>,
    pub(super) days: Vec<f32>,
}

/// Connected cells with the same owner.
struct Patch {
    cells: Vec<usize>,
    area_km2: f64,
}

impl Claims {
    /// Gives places too far from any city to the cities all around them.
    pub(super) fn close_gaps(&mut self, travel: &Travel<'_>) {
        let ground = travel.ground;
        // Water counts, so that a gap open to the sea is as large as the sea.
        let mut pocket = vec![false; self.city_of.len()];
        for patch in patches(ground, |c| self.city_of[c] == NOBODY, |_, _| true) {
            if patch.area_km2 <= MAX_POCKET_KM2 {
                for cell in patch.cells {
                    pocket[cell] = true;
                }
            }
        }
        self.spread_into(travel, &pocket, |_| true);
    }

    /// Hands land that is cut off from its city, but not from others, to those others. Islands
    /// without a city of their own, and coasts that border on the wilderness, stay as they are.
    pub(super) fn join_detached_land(&mut self, travel: &Travel<'_>, city_cells: &[usize]) {
        let ground = travel.ground;
        let city_of = &self.city_of;
        let ruled = |c: usize| !ground.water[c] && city_of[c] != NOBODY;
        let pieces = patches(ground, ruled, |a, b| city_of[a] == city_of[b]);
        let mut at_home = vec![false; city_of.len()];
        let mut is_city = vec![false; city_of.len()];
        for &cell in city_cells {
            is_city[cell] = true;
        }
        let (home, detached): (Vec<Patch>, Vec<Patch>) = pieces
            .into_iter()
            .partition(|p| p.cells.iter().any(|&c| is_city[c]));
        for &cell in home.iter().flat_map(|p| &p.cells) {
            at_home[cell] = true;
        }
        let mut pocket = vec![false; city_of.len()];
        for piece in detached.iter().filter(|p| p.area_km2 <= MAX_POCKET_KM2) {
            let (mut joined, mut wild) = (false, false);
            for &cell in &piece.cells {
                for_each_side(ground, cell, |to| {
                    joined |= at_home[to];
                    wild |= !ground.water[to] && city_of[to] == NOBODY;
                });
            }
            if joined && !wild {
                for &cell in &piece.cells {
                    pocket[cell] = true;
                }
            }
        }
        self.spread_into(travel, &pocket, |c| at_home[c]);
    }

    /// The city that rules each cell, or [`NOBODY`]. Waters belong to the city that rules the
    /// nearest shore, whoever sails there first: up to `offshore_km` from it, and in the middle of
    /// lakes and bays that are small enough.
    pub(super) fn with_waters(&self, ground: &Ground, offshore_km: f32) -> Vec<u32> {
        let ruler = |cell: usize| self.city_of[ground.shore_cell[cell] as usize];
        let mut owners: Vec<u32> = ground
            .shore_km
            .iter()
            .enumerate()
            .map(|(cell, &km)| {
                if km > offshore_km {
                    NOBODY
                } else {
                    ruler(cell)
                }
            })
            .collect();
        // Land counts, so that a lake in the wilderness is as large as the wilderness.
        for patch in patches(ground, |c| owners[c] == NOBODY, |_, _| true) {
            if patch.area_km2 <= MAX_POCKET_KM2 {
                for cell in patch.cells {
                    owners[cell] = ruler(cell);
                }
            }
        }
        owners
    }

    /// Clears `pocket`, then lets cities travel on into it from the cells they rule, where `from`
    /// allows it.
    fn spread_into(&mut self, travel: &Travel<'_>, pocket: &[bool], from: impl Fn(usize) -> bool) {
        let grid = &travel.ground.grid;
        let mut queue = FloodQueue::default();
        for cell in (0..pocket.len()).filter(|&c| pocket[c]) {
            self.city_of[cell] = NOBODY;
            self.days[cell] = f32::INFINITY;
        }
        for cell in (0..pocket.len()).filter(|&c| self.city_of[c] != NOBODY && from(c)) {
            let mut beside = false;
            grid.for_each_step(cell, |step| beside |= pocket[step.to as usize]);
            if beside {
                queue.push(self.days[cell], cell_u32(cell));
            }
        }
        while let Some((days, node)) = queue.pop() {
            let cell = node as usize;
            if days > self.days[cell] {
                continue;
            }
            travel.for_each_way(cell, Direction::RoundTrip, |next, step_days| {
                let (to, total) = (next as usize, days + step_days);
                // Boats on rivers are nodes beyond the cells; the way along the bank will do.
                if to < pocket.len() && pocket[to] && total < self.days[to] {
                    self.days[to] = total;
                    self.city_of[to] = self.city_of[cell];
                    queue.push(total, next);
                }
            });
        }
    }
}

/// Groups the cells that `belong` into patches of cells that share sides and are `alike`.
fn patches(
    ground: &Ground,
    belongs: impl Fn(usize) -> bool,
    alike: impl Fn(usize, usize) -> bool,
) -> Vec<Patch> {
    let mut seen = vec![false; ground.grid.len()];
    let mut found = Vec::new();
    for start in 0..seen.len() {
        if seen[start] || !belongs(start) {
            continue;
        }
        seen[start] = true;
        let mut cells = vec![start];
        let mut area_km2 = 0.0;
        let mut next = 0;
        while let Some(&cell) = cells.get(next) {
            next += 1;
            area_km2 += ground.grid.area_km2(cell);
            for_each_side(ground, cell, |to| {
                if !seen[to] && belongs(to) && alike(cell, to) {
                    seen[to] = true;
                    cells.push(to);
                }
            });
        }
        found.push(Patch { cells, area_km2 });
    }
    found
}

fn for_each_side(ground: &Ground, cell: usize, mut visit: impl FnMut(usize)) {
    ground.grid.for_each_step(cell, |step| {
        if step.kind == StepKind::Side {
            visit(step.to as usize);
        }
    });
}
