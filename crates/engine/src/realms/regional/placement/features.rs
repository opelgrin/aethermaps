//! What makes a travel cell a good place for a town or a village.

use rayon::prelude::*;

use crate::grid::to_f32;
use crate::realms::SiteKind;
use crate::realms::grid::StepKind;
use crate::realms::ground::{Ground, relief_scale};
use crate::realms::regional::NO_PROVINCE_ID;
use crate::realms::regional::project::ProjectedContext;
use crate::realms::regional::surface::RegionalSurface;
use crate::realms::travel::Travel;
use crate::regional::{Cover, Region};

/// Minimum discharge (`m³/s`) for a regional river crossing town/village site.
const CROSSING_RIVER_M3PS: f32 = 30.0;
/// Minimum discharge (`m³/s`) for a regional stream confluence / lake outlet site.
pub(super) const STREAM_M3PS: f32 = 15.0;
/// Discharge (`m³/s`) from which a river makes a border crossing worth a settlement without a road.
const BORDER_RIVER_M3PS: f32 = 250.0;
/// Minimum local pass prominence (`m`) at regional scale (`5 km` reach).
const REGIONAL_PASS_M: f32 = 90.0;
/// Minimum coastal land share for a sheltered fishing cove.
const COVE_LAND_SHARE: f32 = 0.55;
/// Slope (`m/m`) at which settlement site desirability halves compared with flat ground.
const COMFORTABLE_SLOPE: f32 = 0.08;
/// Floor on the smooth slope multiplier for steep but still buildable hillsides.
const MIN_SLOPE_FACTOR: f64 = 0.55;
/// Minimum share of the mainstem discharge required for a non-navigable tributary to qualify as
/// a regional confluence rather than a minor creek joining a large river.
const CONFLUENCE_TRIB_SHARE: f32 = 0.15;
/// Maximum additive synergy bonus from compatible secondary site cues (e.g. river + road).
const MAX_SECONDARY_SYNERGY: f64 = 0.25;
const SECONDARY_SYNERGY_WEIGHT: f64 = 0.35;
/// Most relief (`m`) of a valley floor, and least of the steep land beside it, over the reach that
/// world maps measure relief on.
const VALLEY_FLAT_M: f32 = 140.0;
const VALLEY_STEEP_M: f32 = 350.0;

/// Terrain, water, road, and border cues of each travel cell.
pub(super) struct RegionalSiteFeatures<'a> {
    surface: &'a RegionalSurface,
    projected: &'a ProjectedContext<'a>,
    cues: Vec<CellCues>,
    twin_city_bank: Vec<bool>,
}

/// Cues that a cell gets from the cells around it.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent cues that can all hold in one cell"
)]
#[derive(Default, Clone, Copy)]
struct CellCues {
    river_crossing: bool,
    border_crossing: bool,
    border_river_bank: bool,
    near_marsh: bool,
    lake_outlet: bool,
    valley_mouth: bool,
}

/// The best kind of site that a cell offers, and what its other cues add.
struct BestSite {
    kind: SiteKind,
    bonus: f64,
    secondary: f64,
}

impl BestSite {
    fn offer(&mut self, kind: SiteKind, bonus: f64) {
        let lesser = if bonus > self.bonus {
            self.kind = kind;
            std::mem::replace(&mut self.bonus, bonus)
        } else {
            bonus
        };
        if lesser > 1.0 {
            self.secondary += SECONDARY_SYNERGY_WEIGHT * (lesser - 1.0);
        }
    }
}

impl<'a> RegionalSiteFeatures<'a> {
    pub(super) fn build(
        region: &Region,
        surface: &'a RegionalSurface,
        projected: &'a ProjectedContext<'a>,
    ) -> Self {
        let cues: Vec<CellCues> = (0..surface.ground.grid.len())
            .into_par_iter()
            .map(|c| cell_cues(surface, projected, c))
            .collect();
        let twin_city_bank = find_twin_city_banks(region, &surface.ground, projected, &cues);
        Self {
            surface,
            projected,
            cues,
            twin_city_bank,
        }
    }

    /// Whether a cell lies on a river with another province on its other side.
    pub(super) fn is_border_river_bank(&self, cell: usize) -> bool {
        self.cues[cell].border_river_bank
    }

    pub(super) fn score_cell(
        &self,
        travel: &Travel<'_>,
        cell: usize,
        is_town: bool,
        regional_roads: Option<&[bool]>,
    ) -> (SiteKind, f64) {
        let ground = travel.ground;
        let cues = self.cues[cell];
        let mut best = BestSite {
            kind: if self.surface.herding[cell] {
                SiteKind::Pasture
            } else {
                SiteKind::Plain
            },
            bonus: 1.0,
            secondary: 0.0,
        };

        let on_reg_road = regional_roads.is_some_and(|r| r[cell]);
        let on_main = self.projected.main_road_cells[cell];
        let on_any_road = on_main || self.projected.world_road_cells[cell] || on_reg_road;

        if self.twin_city_bank[cell] && is_town {
            best.offer(SiteKind::BorderCrossing, 2.0);
        }
        if cues.border_crossing {
            best.offer(SiteKind::BorderCrossing, if is_town { 1.65 } else { 1.35 });
        }
        let is_reg_crossing =
            on_reg_road && regional_roads.is_some_and(|r| is_road_river_crossing(ground, cell, r));
        if cues.river_crossing || is_reg_crossing {
            best.offer(SiteKind::RiverCrossing, if is_town { 1.75 } else { 1.48 });
        }
        if self.projected.world_route_junctions[cell] || (on_main && on_reg_road) {
            best.offer(SiteKind::Crossroads, if is_town { 1.68 } else { 1.4 });
        }
        match (on_main, is_town) {
            (true, true) => best.offer(SiteKind::Waystation, 1.32),
            (true, false) => best.offer(SiteKind::Roadside, 1.28),
            (false, false) if on_any_road => best.offer(SiteKind::Roadside, 1.2),
            (false, _) => {}
        }

        if ground.setting[cell].pass_m >= REGIONAL_PASS_M {
            best.offer(SiteKind::Pass, 1.5);
        }
        if cues.valley_mouth {
            best.offer(SiteKind::ValleyMouth, 1.42);
        }
        if self.surface.oasis[cell] {
            best.offer(SiteKind::Oasis, 1.48);
        }
        if cues.near_marsh {
            best.offer(SiteKind::MarshEdge, 1.18);
        }
        if cues.lake_outlet {
            best.offer(SiteKind::LakeOutlet, 1.46);
        }
        offer_water_sites(
            travel,
            cell,
            is_town,
            self.water_cues(travel, cell, is_town),
            &mut best,
        );

        // Smooth preference for gentler valley floors over steep hillsides.
        let slope = self.surface.mean_slope[cell];
        let slope_factor = (1.0 / f64::from(1.0 + (slope / COMFORTABLE_SLOPE).powi(2)))
            .clamp(MIN_SLOPE_FACTOR, 1.0);
        let total = (best.bonus + best.secondary.min(MAX_SECONDARY_SYNERGY)) * slope_factor;
        (best.kind, total)
    }

    fn water_cues(&self, travel: &Travel<'_>, cell: usize, is_town: bool) -> WaterCues {
        let ground = travel.ground;
        let stream_floor = if is_town {
            CROSSING_RIVER_M3PS
        } else {
            STREAM_M3PS
        };
        let here_q = ground.discharge_m3ps[cell];
        let mut cues = WaterCues {
            stream_floor,
            ..WaterCues::default()
        };
        ground.grid.for_each_step(cell, |step| {
            let to = step.to as usize;
            if step.kind == StepKind::Side {
                cues.on_sea |= self.surface.cover[to] == Cover::Sea;
                cues.on_lake |= self.surface.cover[to] == Cover::Lake;
            }
            let joins = step.kind != StepKind::Long && ground.receiver[to] as usize == cell;
            if joins {
                let to_q = ground.discharge_m3ps[to];
                let to_nav = travel.is_navigable(to);
                cues.upstream_navigable |= to_nav;
                if to_q >= stream_floor && (to_nav || to_q >= CONFLUENCE_TRIB_SHARE * here_q) {
                    cues.tributaries += 1;
                }
            }
        });
        cues
    }
}

fn cell_cues(surface: &RegionalSurface, projected: &ProjectedContext<'_>, c: usize) -> CellCues {
    let ground = &surface.ground;
    if !ground.buildable[c] {
        return CellCues::default();
    }
    let scale = to_f32(relief_scale(surface.relief_reach_m));
    let on_world_road = |c: usize| projected.main_road_cells[c] || projected.world_road_cells[c];
    let province = &projected.world_cells.province;

    let on_road = on_world_road(c);
    let q = ground.discharge_m3ps[c];
    let mut adj_river_q = q;
    let mut touches_other_land = false;
    let mut touches_marsh = false;
    let mut touches_lake = false;
    let mut touches_steep = false;
    let mut road_leaves_river = false;
    ground.grid.for_each_step(c, |step| {
        if step.kind == StepKind::Long {
            return;
        }
        let to = step.to as usize;
        adj_river_q = adj_river_q.max(ground.discharge_m3ps[to]);
        road_leaves_river |= on_road && on_world_road(to) && leaves_river(ground, c, to);
        touches_other_land |= province[c] != NO_PROVINCE_ID
            && province[to] != NO_PROVINCE_ID
            && province[to] != province[c];
        touches_marsh |= surface.cover[to] == Cover::Marsh;
        touches_lake |= surface.cover[to] == Cover::Lake;
        touches_steep |= ground.relief_m[to] >= VALLEY_STEEP_M * scale;
    });
    CellCues {
        // Only actual crossings where a road steps across a river cell, rather than every parallel
        // bank cell of a valley highway.
        river_crossing: on_road && q >= CROSSING_RIVER_M3PS && road_leaves_river,
        border_crossing: (on_road || q >= BORDER_RIVER_M3PS) && touches_other_land,
        border_river_bank: touches_other_land && adj_river_q >= CROSSING_RIVER_M3PS,
        near_marsh: touches_marsh,
        lake_outlet: touches_lake && adj_river_q >= STREAM_M3PS,
        valley_mouth: ground.relief_m[c] <= VALLEY_FLAT_M * scale
            && touches_steep
            && adj_river_q >= STREAM_M3PS,
    }
}

/// Whether a step from a river cell ends beside the river, and not further along it.
fn leaves_river(ground: &Ground, from: usize, to: usize) -> bool {
    ground.discharge_m3ps[to] < CROSSING_RIVER_M3PS || !ground.linked(from, to)
}

#[derive(Default, Clone, Copy)]
struct WaterCues {
    on_sea: bool,
    on_lake: bool,
    tributaries: u32,
    upstream_navigable: bool,
    stream_floor: f32,
}

/// Opposite-bank bridgeheads right across a border river from a world city, where a world road
/// connects across the river or falls right beside the bank.
fn find_twin_city_banks(
    region: &Region,
    ground: &Ground,
    projected: &ProjectedContext<'_>,
    cues: &[CellCues],
) -> Vec<bool> {
    let grid = &ground.grid;
    let province = &projected.world_cells.province;
    let twin_reach_km =
        (0.35 * region.world_cell_m() * 1.0e-3).max(grid.cell_m().unwrap_or(500.0) * 4.0e-3);
    let on_world_road = |c: usize| projected.main_road_cells[c] || projected.world_road_cells[c];
    let is_near_road = |cell: usize| {
        let mut near = on_world_road(cell);
        grid.for_each_step(cell, |s| {
            near |= s.kind != StepKind::Long && on_world_road(s.to as usize);
        });
        near
    };
    let mut twin_city_bank = vec![false; grid.len()];
    for city in &projected.cities {
        if province[city.cell] == NO_PROVINCE_ID {
            continue;
        }
        for (c, is_twin) in twin_city_bank.iter_mut().enumerate() {
            *is_twin |= cues[c].border_river_bank
                && province[c] != province[city.cell]
                && grid.distance_km(city.cell, c) <= twin_reach_km
                && is_near_road(c);
        }
    }
    twin_city_bank
}

fn is_road_river_crossing(ground: &Ground, cell: usize, road_cells: &[bool]) -> bool {
    if ground.discharge_m3ps[cell] < CROSSING_RIVER_M3PS {
        return false;
    }
    let mut crosses = false;
    ground.grid.for_each_step(cell, |step| {
        let to = step.to as usize;
        crosses |= step.kind != StepKind::Long && road_cells[to] && leaves_river(ground, cell, to);
    });
    crosses
}

fn offer_water_sites(
    travel: &Travel<'_>,
    cell: usize,
    is_town: bool,
    cues: WaterCues,
    best: &mut BestSite,
) {
    let ground = travel.ground;
    if cues.on_sea {
        best.offer(SiteKind::Coast, 1.15);
        if ground.setting[cell].land_share >= COVE_LAND_SHARE {
            if is_town {
                best.offer(SiteKind::ShelteredCoast, 1.4);
            } else {
                best.offer(SiteKind::FishingCove, 1.48);
            }
        }
    }
    if cues.on_lake {
        best.offer(SiteKind::LakeShore, 1.25);
    }
    let q = ground.discharge_m3ps[cell];
    if q >= cues.stream_floor {
        // Scale river desirability smoothly with discharge so major rivers pull settlements
        // much more strongly than minor creeks.
        let size = ((f64::from(q) / f64::from(cues.stream_floor)).log10() / 2.0).clamp(0.0, 1.0);
        best.offer(SiteKind::River, 1.24 + 0.28 * size);
        if travel.is_navigable(cell) && !cues.upstream_navigable {
            best.offer(SiteKind::HeadOfNavigation, 1.38);
        }
        if cues.tributaries > 1 {
            best.offer(SiteKind::Confluence, 1.52 + 0.14 * size);
        }
        let rec = ground.receiver[cell] as usize;
        if rec < ground.water.len() && ground.water[rec] {
            best.offer(SiteKind::RiverMouth, 1.55 + 0.25 * size);
        }
    }
}
