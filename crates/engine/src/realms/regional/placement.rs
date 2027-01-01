//! Habitability reconciliation, regional site scoring, Town & Village placement (including
//! border-river twin towns), regional/minor roads, and strict per-province population budgets.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rayon::prelude::*;

use crate::error::EngineError;
use crate::grid::{Grid, to_f32};
use crate::regional::{Cover, Region};

use super::super::borders::ProvinceFinder;
use super::super::bottlenecks::{self, BottleneckConfig};
use super::super::grid::{StepKind, lat_lon_deg_at};
use super::super::ground::relief_scale;
use super::super::names::{Named, Namer};
use super::super::routes::{self, LevelAnchor, LockedLeg, PlaceNode, RouteConfig, VirtualEdge};
use super::super::settlements::{self, PlacementConfig, PlacementHooks, PreSeeded};
use super::super::travel::Travel;
use super::super::{Progress, RouteLevel, RouteWay, SavedRealms, SiteKind, TravelConfig};
use super::clip::PointM;
use super::project::{
    ProjectedContext, RoadMask, fine_cell_clamped, fine_center_m, grow_urban_footprint,
};
use super::stretches::{PlanarLegInput, assemble_planar_routes};
use super::surface::{CLIFF_SLOPE, RegionalSurface, local_slope};
use super::trace::RiverCenterlineIndex;
use super::{
    NO_PROVINCE_ID, ProvinceBudget, RegionalEdits, RegionalEndpoint, RegionalRealmSettings,
    RegionalRoute, RegionalSettlement, SettlementTier, UrbanFootprint,
};

/// Base market-day spacing for regional towns (`days`), before density scaling.
const TOWN_BASE_SPACING_DAYS: f32 = 1.5;
/// Market catchment radius (`days`) for regional towns.
const TOWN_MARKET_DAYS: f32 = 1.8;
/// Minimum weighted rural catchment for an automatic regional town.
const TOWN_FEWEST_PEOPLE: f64 = 4_500.0;
/// Share of a town's weighted rural catchment that lives inside the town.
const TOWN_SHARE: f64 = 0.08;
/// Maximum share of a province's remaining non-city population allocated to regional towns.
const MAX_TOWN_RURAL_SHARE: f64 = 0.35;
/// Minimum displayed population of a placed regional town.
const MIN_TOWN_POP: f64 = 400.0;

/// Share of a village's weighted rural catchment that lives inside the village.
const VILLAGE_SHARE: f64 = 0.22;
/// Maximum combined share of a province's remaining non-city population in towns + villages.
const MAX_NUCLEATED_RURAL_SHARE: f64 = 0.85;
/// Minimum displayed population of a placed regional village/hamlet.
const MIN_VILLAGE_POP: f64 = 40.0;

/// Minimum discharge (`m³/s`) for a regional river crossing town/village site.
const CROSSING_RIVER_M3PS: f32 = 30.0;
/// Minimum discharge (`m³/s`) for a regional stream confluence / lake outlet site.
const STREAM_M3PS: f32 = 15.0;
/// Minimum local pass prominence (`m`) at regional scale (`5 km` reach).
const REGIONAL_PASS_M: f32 = 90.0;
/// Minimum coastal land share for a sheltered fishing cove.
const COVE_LAND_SHARE: f32 = 0.55;

/// Seed salts and modest variation amplitudes keeping geography primary over random jitter.
const TOWN_CHANCE: f64 = 0.10;
const VILLAGE_CHANCE: f64 = 0.12;
const TOWN_CHANCE_SALT: u64 = 0x746f_776e_706c;
const VILLAGE_CHANCE_SALT: u64 = 0x7669_6c6c_706c;

/// Slope (`m/m`) at which settlement site desirability halves compared with flat ground.
const COMFORTABLE_SLOPE: f32 = 0.08;
/// Floor on the smooth slope multiplier for steep but still buildable hillsides.
const MIN_SLOPE_FACTOR: f64 = 0.55;
/// Minimum share of the mainstem discharge required for a non-navigable tributary to qualify as
/// a regional confluence rather than a minor creek joining a large river.
const CONFLUENCE_TRIB_SHARE: f32 = 0.15;
/// Physical edge margin (`m`) keeping auto-placed settlements slightly inside open frame borders.
const TOWN_EDGE_MARGIN_M: f64 = 2_000.0;
const VILLAGE_EDGE_MARGIN_M: f64 = 3_000.0;
/// Maximum additive synergy bonus from compatible secondary site cues (e.g. river + road).
const MAX_SECONDARY_SYNERGY: f64 = 0.25;
const SECONDARY_SYNERGY_WEIGHT: f64 = 0.35;

/// Output of the regional placement and routing stages.
pub(super) struct PlacementOutput {
    pub(super) settlements: Vec<RegionalSettlement>,
    pub(super) settlement_footprints: Vec<(u32, UrbanFootprint)>,
    pub(super) routes: Vec<RegionalRoute>,
    pub(super) people_per_km2: Grid<f32>,
    pub(super) budgets: Vec<ProvinceBudget>,
    pub(super) next_id: u32,
}

/// Reconciled regional cell populations, density raster, and per-province world budgets.
pub(super) struct ReconciledHabitability {
    people: Vec<f64>,
    people_per_km2: Grid<f32>,
    budgets: BTreeMap<Option<u32>, f64>,
}

impl ReconciledHabitability {
    pub(super) fn into_parts(self) -> (Vec<f64>, Grid<f32>, BTreeMap<Option<u32>, f64>) {
        (self.people, self.people_per_km2, self.budgets)
    }
}

/// Reconciles regional habitability to the world's in-frame province totals.
pub(super) fn reconcile_habitability(
    region: &Region,
    surface: &RegionalSurface,
    province_of_coarse: &[u32],
    world_density: &Grid<f32>,
) -> Result<ReconciledHabitability, EngineError> {
    let grid = &surface.ground.grid;
    let n = grid.len();

    // 1. Integrate world `people_per_km2` over the un-bent pre-image of each regional travel cell.
    let world_people: Vec<f64> = (0..n)
        .into_par_iter()
        .map(|c| {
            if surface.ground.water[c] {
                return 0.0;
            }
            let unbent = region.unbent_unit(grid.unit(c));
            let (lat, lon) = lat_lon_deg_at(unbent);
            f64::from(world_density.sample_bilinear(lat, lon).max(0.0)) * grid.area_km2(c)
        })
        .collect();

    let mut world_sum: BTreeMap<Option<u32>, f64> = BTreeMap::new();
    let mut raw_sum: BTreeMap<Option<u32>, f64> = BTreeMap::new();
    let mut buildable_area: BTreeMap<Option<u32>, f64> = BTreeMap::new();

    for c in 0..n {
        let key = province_key(province_of_coarse[c]);
        *world_sum.entry(key).or_default() += world_people[c];
        let raw_p = f64::from(surface.raw_density[c]) * grid.area_km2(c);
        *raw_sum.entry(key).or_default() += raw_p;
        if surface.ground.buildable[c] {
            *buildable_area.entry(key).or_default() += grid.area_km2(c);
        }
    }

    let mut reconciled_people = vec![0.0_f64; n];
    for c in 0..n {
        let key = province_key(province_of_coarse[c]);
        let budget = world_sum.get(&key).copied().unwrap_or(0.0);
        if budget <= 0.0 {
            continue;
        }
        let rsum = raw_sum.get(&key).copied().unwrap_or(0.0);
        if rsum > 0.0 {
            reconciled_people[c] =
                f64::from(surface.raw_density[c]) * grid.area_km2(c) * (budget / rsum);
        } else if surface.ground.buildable[c] {
            let area = buildable_area.get(&key).copied().unwrap_or(0.0);
            if area > 0.0 {
                reconciled_people[c] = budget * (grid.area_km2(c) / area);
            }
        }
    }

    // Recompute achieved budget per province (in case a province slice is 100% unbuildable water/cliff).
    let mut actual_budget: BTreeMap<Option<u32>, f64> = BTreeMap::new();
    for c in 0..n {
        let key = province_key(province_of_coarse[c]);
        *actual_budget.entry(key).or_default() += reconciled_people[c];
    }

    let (tw, th) = (grid.geom.w, grid.geom.h);
    let people_per_km2 = Grid::from_par_fn(tw, th, |x, y| {
        let c = y * tw + x;
        to_f32(reconciled_people[c] / grid.area_km2(c).max(1.0e-9))
    })?;

    Ok(ReconciledHabitability {
        people: reconciled_people,
        people_per_km2,
        budgets: actual_budget,
    })
}

/// Runs town placement (with twin border-river towns), regional roads, village placement,
/// minor tracks, urban footprints for large towns, and exact per-province budget reconciliation.
#[expect(
    clippy::too_many_arguments,
    reason = "top-level regional placement orchestrator combining surface, projection, travel, and edits"
)]
pub(super) fn place_and_route(
    region: &Region,
    surface: &RegionalSurface,
    travel: &mut Travel<'_>,
    projected: &mut ProjectedContext,
    world: &SavedRealms,
    reconciled_people: &[f64],
    people_per_km2: Grid<f32>,
    province_budgets: &BTreeMap<Option<u32>, f64>,
    settings: RegionalRealmSettings,
    edits: &RegionalEdits,
    keep_only_fixed: bool,
    id_floor: u32,
    progress: Progress<'_>,
) -> Result<PlacementOutput, EngineError> {
    let (fixed_towns, fixed_villages) =
        split_fixed_settlements(&surface.ground.grid, region.projection(), edits);
    let mut remaining = reconciled_people.to_vec();
    let features = RegionalSiteFeatures::build(region, surface, projected, &world.provinces);

    let (town_sites, town_trade) = place_all_towns(
        surface,
        travel,
        projected,
        world,
        &features,
        &mut remaining,
        &fixed_towns,
        settings,
        keep_only_fixed,
        progress,
    )?;
    progress(0.5)?;

    let mut graph = build_hub_graph(
        surface,
        projected,
        world,
        &town_sites,
        &town_trade,
        &fixed_towns,
        id_floor,
    );
    let (town_links, regional_road_cells) = connect_towns(surface, travel, &graph);
    progress(0.65)?;

    let (village_sites, village_trade) = place_all_villages(
        region,
        surface,
        travel,
        projected,
        world,
        &features,
        &regional_road_cells,
        &town_sites,
        &town_trade,
        &mut remaining,
        &fixed_villages,
        settings,
        keep_only_fixed,
        progress,
    )?;
    progress(0.85)?;

    let (settlements, budgets, next_id) = build_settlements_and_budgets(
        region,
        surface,
        projected,
        world,
        province_budgets,
        &town_sites,
        &town_trade,
        &fixed_towns,
        &village_sites,
        &village_trade,
        &fixed_villages,
        settings.seed,
        id_floor,
    );
    let all_links = connect_villages_and_rank(
        surface,
        travel,
        world,
        &mut graph,
        &settlements,
        &village_sites,
        town_links,
    );

    let regional_routes = assemble_shared_regional_routes(
        region,
        surface,
        projected,
        &graph,
        &settlements,
        &all_links,
    );
    let settlement_footprints = grow_town_footprints(
        region,
        surface,
        world,
        &projected.political.routes,
        &regional_routes,
        &settlements,
    );
    progress(1.0)?;

    Ok(PlacementOutput {
        settlements,
        settlement_footprints,
        routes: regional_routes,
        people_per_km2,
        budgets,
        next_id,
    })
}

fn connect_towns(
    surface: &RegionalSurface,
    travel: &mut Travel<'_>,
    graph: &RegionalGraph,
) -> (Vec<routes::Link>, Vec<bool>) {
    for node in &graph.places {
        if node.is_port && node.gate_way != Some(RouteWay::Road) {
            travel.harbour[node.cell] = true;
        }
    }
    let town_links = routes::connect_network(
        travel,
        &graph.places,
        &graph.locked_legs,
        &graph.external_pops,
        &graph.virtual_edges,
        RouteConfig::regional_towns(),
    );
    let mut regional_road_cells = vec![false; surface.ground.grid.len()];
    for link in town_links.iter().filter(|l| l.way == RouteWay::Road) {
        for pair in link.cells.windows(2) {
            travel.mark_regional_road_step(pair[0], pair[1]);
            for &c in pair {
                if !surface.ground.water[c] {
                    regional_road_cells[c] = true;
                }
            }
        }
    }
    (town_links, regional_road_cells)
}

fn connect_villages_and_rank(
    surface: &RegionalSurface,
    travel: &mut Travel<'_>,
    world: &SavedRealms,
    graph: &mut RegionalGraph,
    settlements: &[RegionalSettlement],
    village_sites: &[settlements::Site],
    town_links: Vec<routes::Link>,
) -> Vec<routes::Link> {
    let pop_by_id: HashMap<u32, f64> = settlements.iter().map(|s| (s.id, s.population)).collect();
    let village_ids: Vec<u32> = settlements
        .iter()
        .filter(|s| s.tier == SettlementTier::Village)
        .map(|s| s.id)
        .collect();
    for (site, &vid) in village_sites.iter().zip(&village_ids) {
        let is_port = is_regional_port(surface, site.cell);
        if is_port {
            travel.harbour[site.cell] = true;
        }
        graph.places.push(PlaceNode {
            cell: site.cell,
            population: pop_by_id.get(&vid).copied().unwrap_or(MIN_VILLAGE_POP),
            is_port,
            gate_way: None,
        });
        graph.endpoints.push(RegionalEndpoint::Regional(vid));
    }
    let mut all_locked = graph.locked_legs.clone();
    for link in &town_links {
        all_locked.push(LockedLeg {
            nodes: link.cities,
            days: link.days,
        });
    }
    let village_links = routes::connect_network(
        travel,
        &graph.places,
        &all_locked,
        &graph.external_pops,
        &graph.virtual_edges,
        RouteConfig::regional_villages(),
    );
    let mut all_links = town_links;
    all_links.extend(village_links);
    let anchor = world_level_anchor(world);
    routes::assign_regional_levels(
        &mut all_links,
        graph.places.len(),
        RouteConfig::regional_villages(),
        anchor,
    );
    all_links
}

type FixedList<'a> = Vec<(usize, &'a super::FixedRegionalSettlement)>;

fn split_fixed_settlements<'a>(
    grid: &super::super::grid::TravelGrid,
    projection: crate::regional::Projection,
    edits: &'a RegionalEdits,
) -> (FixedList<'a>, FixedList<'a>) {
    let mut towns = Vec::new();
    let mut villages = Vec::new();
    for f in &edits.settlements {
        let (e, n) = projection.lat_lon_to_map(f.lat_deg, f.lon_deg);
        let Some(cell) = grid.cell_at_map(e, n) else {
            continue;
        };
        match f.tier {
            SettlementTier::Town => towns.push((cell, f)),
            SettlementTier::Village => villages.push((cell, f)),
        }
    }
    (towns, villages)
}

/// Places Step A towns and, on full generation, ports-only Step B town bottlenecks.
#[expect(
    clippy::too_many_arguments,
    reason = "orchestrates town Step A placement and Step B port bottleneck pass"
)]
fn place_all_towns(
    surface: &RegionalSurface,
    travel: &mut Travel<'_>,
    projected: &ProjectedContext,
    world: &SavedRealms,
    features: &RegionalSiteFeatures,
    remaining: &mut [f64],
    fixed_towns: &[(usize, &super::FixedRegionalSettlement)],
    settings: RegionalRealmSettings,
    keep_only_fixed: bool,
    progress: Progress<'_>,
) -> Result<(Vec<settlements::Site>, Vec<f64>), EngineError> {
    let mut town_sites = place_towns(
        surface,
        travel,
        projected,
        features,
        remaining,
        fixed_towns,
        settings,
        keep_only_fixed,
        progress,
    )?;
    let mut town_trade = vec![0.0_f64; town_sites.len()];
    if !keep_only_fixed {
        place_town_port_bottlenecks(
            surface,
            travel,
            projected,
            world,
            features,
            &mut town_sites,
            &mut town_trade,
            remaining,
            settings,
        );
    }
    Ok((town_sites, town_trade))
}

/// Places Step A villages and, on full generation, ports-only Step B village bottlenecks.
#[expect(
    clippy::too_many_arguments,
    reason = "orchestrates village Step A placement and Step B port bottleneck pass"
)]
fn place_all_villages(
    region: &Region,
    surface: &RegionalSurface,
    travel: &mut Travel<'_>,
    projected: &ProjectedContext,
    world: &SavedRealms,
    features: &RegionalSiteFeatures,
    regional_road_cells: &[bool],
    town_sites: &[settlements::Site],
    town_trade: &[f64],
    remaining: &mut [f64],
    fixed_villages: &[(usize, &super::FixedRegionalSettlement)],
    settings: RegionalRealmSettings,
    keep_only_fixed: bool,
    progress: Progress<'_>,
) -> Result<(Vec<settlements::Site>, Vec<f64>), EngineError> {
    let mut village_sites = place_villages(
        region,
        surface,
        travel,
        projected,
        features,
        regional_road_cells,
        town_sites,
        remaining,
        fixed_villages,
        settings,
        keep_only_fixed,
        progress,
    )?;
    let mut village_trade = vec![0.0_f64; village_sites.len()];
    if !keep_only_fixed {
        place_village_port_bottlenecks(
            region,
            surface,
            travel,
            projected,
            world,
            features,
            regional_road_cells,
            town_sites,
            town_trade,
            &mut village_sites,
            &mut village_trade,
            remaining,
            settings,
        );
    }
    Ok((village_sites, village_trade))
}

/// Runs ports-only Step B bottleneck placement for regional towns (never called on `Update`).
#[expect(
    clippy::too_many_arguments,
    reason = "Step B port-bottleneck stage combining surface, travel, world anchors, and town sites"
)]
fn place_town_port_bottlenecks(
    surface: &RegionalSurface,
    travel: &mut Travel<'_>,
    projected: &ProjectedContext,
    world: &SavedRealms,
    features: &RegionalSiteFeatures,
    town_sites: &mut Vec<settlements::Site>,
    town_trade: &mut Vec<f64>,
    remaining: &mut [f64],
    settings: RegionalRealmSettings,
) {
    let town_spacing = (TOWN_BASE_SPACING_DAYS / settings.town_density.sqrt()).clamp(0.8, 2.5);
    let (mut existing_sites, mut existing_ports, mut cells, mut pops) =
        world_city_seeds(surface, projected, world, TOWN_SHARE);
    for (s, &pt) in town_sites.iter().zip(town_trade.iter()) {
        existing_sites.push(*s);
        existing_ports.push(is_regional_port(surface, s.cell));
        cells.push(s.cell);
        pops.push((s.people * TOWN_SHARE).max(MIN_TOWN_POP) + pt);
    }
    if cells.len() < 2 {
        return;
    }
    let exploratory = routes::exploratory_pass_with_config(
        travel,
        &cells,
        &pops,
        town_spacing,
        RouteConfig::regional_towns(),
    );
    let (tw, th) = (travel.ground.grid.geom.w, travel.ground.grid.geom.h);
    let margin = edge_margin_cells(travel.ground.grid.cell_m(), TOWN_EDGE_MARGIN_M);
    let edge_margin = |c: usize| {
        let (x, y) = (c % tw, c / tw);
        x < margin || y < margin || x + margin >= tw || y + margin >= th
    };
    let scorer = |t: &Travel<'_>, cell: usize| features.score_cell(t, cell, true, None);
    let cfg = BottleneckConfig {
        spacing_days: town_spacing,
        closest_share: 0.4,
        market_days: TOWN_MARKET_DAYS,
        tier_share: TOWN_SHARE,
        min_population: TOWN_SHARE * (TOWN_FEWEST_PEOPLE / f64::from(settings.town_density)),
        trade_cfg: routes::TradeConfig::default(),
        enable_corridors: false,
    };
    let spawned = bottlenecks::place_bottlenecks(
        travel,
        remaining,
        &existing_sites,
        &existing_ports,
        &exploratory,
        cfg,
        &|c| projected.footprint_blocked[c] || surface.coarse_submerged[c] || edge_margin(c),
        &scorer,
        &|_, c| is_regional_port(surface, c),
    );
    for bn in spawned {
        town_sites.push(bn.site);
        town_trade.push(bn.trade_population);
    }
}

/// Runs ports-only Step B bottleneck placement for regional villages (never called on `Update`).
#[expect(
    clippy::too_many_arguments,
    reason = "Step B port-bottleneck stage combining surface, travel, roads, towns, and village sites"
)]
fn place_village_port_bottlenecks(
    region: &Region,
    surface: &RegionalSurface,
    travel: &mut Travel<'_>,
    projected: &ProjectedContext,
    world: &SavedRealms,
    features: &RegionalSiteFeatures,
    regional_road_cells: &[bool],
    town_sites: &[settlements::Site],
    town_trade: &[f64],
    village_sites: &mut Vec<settlements::Site>,
    village_trade: &mut Vec<f64>,
    remaining: &mut [f64],
    settings: RegionalRealmSettings,
) {
    let extent_km = (region.frame.width_km * region.frame.height_km).sqrt();
    let (village_spacing, village_fewest) =
        village_scale_for_extent(extent_km, settings.village_density);
    let village_market = (village_spacing * 1.4).max(0.35);
    let (mut existing_sites, mut existing_ports, mut cells, mut pops) =
        world_city_seeds(surface, projected, world, VILLAGE_SHARE);
    for (s, &pt) in town_sites.iter().zip(town_trade) {
        existing_sites.push(*s);
        existing_ports.push(is_regional_port(surface, s.cell));
        cells.push(s.cell);
        pops.push((s.people * TOWN_SHARE).max(MIN_TOWN_POP) + pt);
    }
    for (s, &pt) in village_sites.iter().zip(village_trade.iter()) {
        existing_sites.push(*s);
        existing_ports.push(is_regional_port(surface, s.cell));
        cells.push(s.cell);
        pops.push((s.people * VILLAGE_SHARE).max(MIN_VILLAGE_POP) + pt);
    }
    if cells.len() < 2 {
        return;
    }
    let exploratory = routes::exploratory_pass_with_config(
        travel,
        &cells,
        &pops,
        village_spacing,
        RouteConfig::regional_villages(),
    );
    let (tw, th) = (travel.ground.grid.geom.w, travel.ground.grid.geom.h);
    let margin = edge_margin_cells(travel.ground.grid.cell_m(), VILLAGE_EDGE_MARGIN_M);
    let edge_margin = |c: usize| {
        let (x, y) = (c % tw, c / tw);
        x < margin || y < margin || x + margin >= tw || y + margin >= th
    };
    let scorer = |t: &Travel<'_>, cell: usize| {
        features.score_cell(t, cell, false, Some(regional_road_cells))
    };
    let cfg = BottleneckConfig {
        spacing_days: village_spacing,
        closest_share: 0.45,
        market_days: village_market,
        tier_share: VILLAGE_SHARE,
        min_population: VILLAGE_SHARE * village_fewest,
        trade_cfg: routes::TradeConfig::default(),
        enable_corridors: false,
    };
    let spawned = bottlenecks::place_bottlenecks(
        travel,
        remaining,
        &existing_sites,
        &existing_ports,
        &exploratory,
        cfg,
        &|c| projected.footprint_blocked[c] || surface.coarse_submerged[c] || edge_margin(c),
        &scorer,
        &|_, c| is_regional_port(surface, c),
    );
    for bn in spawned {
        village_sites.push(bn.site);
        village_trade.push(bn.trade_population);
    }
}

fn world_city_seeds(
    surface: &RegionalSurface,
    projected: &ProjectedContext,
    world: &SavedRealms,
    share: f64,
) -> (Vec<settlements::Site>, Vec<bool>, Vec<usize>, Vec<f64>) {
    let pop_by_id: HashMap<u32, f64> = world.cities.iter().map(|c| (c.id, c.population)).collect();
    let sites: Vec<settlements::Site> = projected
        .political
        .cities
        .iter()
        .enumerate()
        .map(|(i, c)| settlements::Site {
            cell: projected.city_coarse_cells[i],
            kind: SiteKind::Plain,
            people: pop_by_id.get(&c.city_id).copied().unwrap_or(10_000.0) / share,
        })
        .collect();
    let ports: Vec<bool> = projected
        .city_coarse_cells
        .iter()
        .map(|&c| is_regional_port(surface, c))
        .collect();
    let cells: Vec<usize> = sites.iter().map(|s| s.cell).collect();
    let pops: Vec<f64> = sites.iter().map(|s| s.people * share).collect();
    (sites, ports, cells, pops)
}

#[expect(
    clippy::too_many_arguments,
    reason = "town placement stage combining terrain, world anchors, and twin-town border rules"
)]
fn place_towns(
    surface: &RegionalSurface,
    travel: &Travel<'_>,
    projected: &ProjectedContext,
    features: &RegionalSiteFeatures,
    remaining: &mut [f64],
    fixed_towns: &[(usize, &super::FixedRegionalSettlement)],
    settings: RegionalRealmSettings,
    keep_only_fixed: bool,
    progress: Progress<'_>,
) -> Result<Vec<settlements::Site>, EngineError> {
    let town_spacing = (TOWN_BASE_SPACING_DAYS / settings.town_density.sqrt()).clamp(0.8, 2.5);
    let pre_seeded_cities: Vec<PreSeeded> = projected
        .city_coarse_cells
        .iter()
        .map(|&cell| PreSeeded {
            cell,
            market_days: TOWN_MARKET_DAYS,
            block_days: town_spacing,
        })
        .collect();

    // Border-river twin town rule: exclusion and market depletion do not cross a border river
    // onto the opposite province's bridgehead bank.
    let can_block_town = |anchor_cell: usize, candidate_cell: usize| -> bool {
        let anchor_prov = projected.province_of_coarse[anchor_cell];
        let cand_prov = projected.province_of_coarse[candidate_cell];
        !(anchor_prov != cand_prov
            && anchor_prov != NO_PROVINCE_ID
            && cand_prov != NO_PROVINCE_ID
            && features.border_river_bank[candidate_cell])
    };

    let fixed_cells: Vec<usize> = fixed_towns.iter().map(|(c, _)| *c).collect();
    let town_scorer = |t: &Travel<'_>, cell: usize| features.score_cell(t, cell, true, None);
    if keep_only_fixed {
        return Ok(settlements::place_at_with(
            travel,
            remaining,
            &fixed_cells,
            TOWN_MARKET_DAYS,
            &pre_seeded_cities,
            &town_scorer,
        ));
    }
    let town_cfg = PlacementConfig {
        market_days: TOWN_MARKET_DAYS,
        fewest_people: TOWN_FEWEST_PEOPLE / f64::from(settings.town_density),
        patch_km: (f64::from(town_spacing) * 7.5).clamp(5.0, 20.0),
        spacing_days: town_spacing,
        closest_share: 0.4,
        influence_km: f64::from(town_spacing) * 70.0,
        chance: TOWN_CHANCE,
        chance_km: 80.0,
        chance_salt: TOWN_CHANCE_SALT,
        seed: settings.seed,
    };
    let (tw, th) = (travel.ground.grid.geom.w, travel.ground.grid.geom.h);
    let margin = edge_margin_cells(travel.ground.grid.cell_m(), TOWN_EDGE_MARGIN_M);
    let edge_margin = |c: usize| {
        let (x, y) = (c % tw, c / tw);
        x < margin || y < margin || x + margin >= tw || y + margin >= th
    };
    let hooks = PlacementHooks {
        is_closed: &|c| {
            projected.footprint_blocked[c] || surface.coarse_submerged[c] || edge_margin(c)
        },
        scorer: &town_scorer,
        can_block: &can_block_town,
    };
    settlements::place_with_config(
        travel,
        remaining,
        town_cfg,
        &pre_seeded_cities,
        &fixed_cells,
        &hooks,
        &mut |s| progress(0.2 + 0.3 * s),
    )
}

/// World-anchored traffic thresholds (`0.15 × world Common median`) on the unified scale.
fn world_level_anchor(world: &SavedRealms) -> LevelAnchor {
    let median_common = |way: RouteWay| {
        let vals: Vec<f64> = world
            .routes
            .iter()
            .filter(|r| r.way == way && r.level == RouteLevel::Common)
            .map(|r| r.traffic)
            .collect();
        routes::median(&vals)
    };
    LevelAnchor {
        road_floor: 0.15 * median_common(RouteWay::Road),
        boat_floor: 0.15 * median_common(RouteWay::Boat),
    }
}

/// Shared graph state holding world cities, frame-edge gates, towns, villages, locked higher-tier
/// legs, and virtual external world city nodes.
pub(super) struct RegionalGraph {
    places: Vec<PlaceNode>,
    endpoints: Vec<RegionalEndpoint>,
    endpoint_positions: Vec<Option<PointM>>,
    locked_legs: Vec<LockedLeg>,
    pub(super) external_pops: Vec<f64>,
    pub(super) virtual_edges: Vec<VirtualEdge>,
}

pub(super) fn build_hub_graph(
    surface: &RegionalSurface,
    projected: &ProjectedContext,
    world: &SavedRealms,
    town_sites: &[settlements::Site],
    town_trade: &[f64],
    fixed_towns: &[(usize, &super::FixedRegionalSettlement)],
    id_floor: u32,
) -> RegionalGraph {
    let city_by_id: HashMap<u32, &super::super::City> =
        world.cities.iter().map(|c| (c.id, c)).collect();
    let mut graph = RegionalGraph {
        places: Vec::new(),
        endpoints: Vec::new(),
        endpoint_positions: Vec::new(),
        locked_legs: Vec::new(),
        external_pops: Vec::new(),
        virtual_edges: Vec::new(),
    };
    let mut node_of_city: HashMap<u32, usize> = HashMap::new();
    for (idx, city) in projected.political.cities.iter().enumerate() {
        let c = projected.city_coarse_cells[idx];
        let info = city_by_id.get(&city.city_id);
        let node = graph.places.len();
        node_of_city.insert(city.city_id, node);
        graph.places.push(PlaceNode {
            cell: c,
            population: info.map_or(10_000.0, |i| i.population),
            is_port: info.is_some_and(|i| i.is_port) || is_regional_port(surface, c),
            gate_way: None,
        });
        graph
            .endpoints
            .push(RegionalEndpoint::WorldCity(city.city_id));
        graph
            .endpoint_positions
            .push(Some((city.east_m, city.north_m)));
    }

    let gate_node_of = add_gates_and_virtual_cities(surface, projected, &city_by_id, &mut graph);
    lock_world_legs(projected, &node_of_city, &gate_node_of, &mut graph);
    append_town_nodes(
        town_sites,
        town_trade,
        fixed_towns,
        surface,
        id_floor,
        &mut graph,
    );
    graph
}

fn add_gates_and_virtual_cities(
    surface: &RegionalSurface,
    projected: &ProjectedContext,
    city_by_id: &HashMap<u32, &super::super::City>,
    graph: &mut RegionalGraph,
) -> HashMap<(u32, usize), usize> {
    let mut ext_idx_of_city: HashMap<u32, usize> = HashMap::new();
    let mut gate_node_of: HashMap<(u32, usize), usize> = HashMap::new();
    let mut gate_best_days: HashMap<(u32, RouteWay, usize), usize> = HashMap::new();
    for gate in &projected.gates {
        let ext_idx = *ext_idx_of_city
            .entry(gate.external_city_id)
            .or_insert_with(|| {
                let idx = graph.external_pops.len();
                let pop = city_by_id
                    .get(&gate.external_city_id)
                    .map_or(10_000.0, |i| i.population);
                graph.external_pops.push(pop);
                idx
            });
        let dedup_key = (gate.external_city_id, gate.way, gate.coarse_cell);
        if let Some(&ve_idx) = gate_best_days.get(&dedup_key) {
            if gate.remaining_days < graph.virtual_edges[ve_idx].days {
                graph.virtual_edges[ve_idx].days = gate.remaining_days;
            }
            continue;
        }
        let gate_node = graph.places.len();
        gate_node_of.insert((gate.external_city_id, gate.coarse_cell), gate_node);
        // Open-water sea gates remain locked anchors for world shipping lanes and carry external
        // city traffic into in-frame ports, without attracting direct spokes from coastal villages.
        let is_connectable_port =
            gate.way == RouteWay::Boat && !surface.ground.water[gate.coarse_cell];
        graph.places.push(PlaceNode {
            cell: gate.coarse_cell,
            population: 0.0,
            is_port: is_connectable_port,
            gate_way: Some(gate.way),
        });
        graph
            .endpoints
            .push(RegionalEndpoint::WorldCity(gate.external_city_id));
        graph.endpoint_positions.push(Some(gate.map_m));
        let ve_idx = graph.virtual_edges.len();
        graph.virtual_edges.push(VirtualEdge {
            gate_node,
            external_node: ext_idx,
            days: gate.remaining_days,
        });
        gate_best_days.insert(dedup_key, ve_idx);
    }
    gate_node_of
}

fn lock_world_legs(
    projected: &ProjectedContext,
    node_of_city: &HashMap<u32, usize>,
    gate_node_of: &HashMap<(u32, usize), usize>,
    graph: &mut RegionalGraph,
) {
    let find_node = |ep: RegionalEndpoint, cell: usize| -> Option<usize> {
        match ep {
            RegionalEndpoint::WorldCity(cid) => node_of_city
                .get(&cid)
                .copied()
                .or_else(|| gate_node_of.get(&(cid, cell)).copied()),
            RegionalEndpoint::Regional(_) => None,
        }
    };
    for leg in &projected.world_legs {
        let (Some(&first), Some(&last)) = (leg.cells.first(), leg.cells.last()) else {
            continue;
        };
        if let (Some(na), Some(nb)) = (
            find_node(leg.endpoints[0], first),
            find_node(leg.endpoints[1], last),
        ) && na != nb
        {
            graph.locked_legs.push(LockedLeg {
                nodes: [na, nb],
                days: leg.days,
            });
        }
    }
}

fn append_town_nodes(
    town_sites: &[settlements::Site],
    town_trade: &[f64],
    fixed_towns: &[(usize, &super::FixedRegionalSettlement)],
    surface: &RegionalSurface,
    id_floor: u32,
    graph: &mut RegionalGraph,
) {
    let next_auto = fixed_towns
        .iter()
        .map(|(_, f)| f.id + 1)
        .max()
        .unwrap_or(0)
        .max(id_floor);
    let mut auto_offset = 0_u32;
    for (i, site) in town_sites.iter().enumerate() {
        let id = if let Some((_, f)) = fixed_towns.get(i) {
            f.id
        } else {
            let assigned = next_auto + auto_offset;
            auto_offset += 1;
            assigned
        };
        let p_trade = town_trade.get(i).copied().unwrap_or(0.0);
        graph.places.push(PlaceNode {
            cell: site.cell,
            population: (site.people * TOWN_SHARE).max(MIN_TOWN_POP) + p_trade,
            is_port: is_regional_port(surface, site.cell),
            gate_way: None,
        });
        graph.endpoints.push(RegionalEndpoint::Regional(id));
        graph.endpoint_positions.push(None);
    }
}

/// Runs shared-stretch smoothing across projected world legs AND regional town/village legs
/// together, writing back exact polylines and `water_spans` onto both.
fn assemble_shared_regional_routes(
    region: &Region,
    surface: &RegionalSurface,
    projected: &mut ProjectedContext,
    graph: &RegionalGraph,
    settlements: &[RegionalSettlement],
    links: &[routes::Link],
) -> Vec<RegionalRoute> {
    let projection = region.projection();
    let grid = &surface.ground.grid;
    let settled_pos: HashMap<u32, PointM> = settlements
        .iter()
        .map(|s| (s.id, projection.lat_lon_to_map(s.lat_deg, s.lon_deg)))
        .collect();
    let mut place_positions: HashMap<usize, PointM> = HashMap::with_capacity(graph.places.len());
    let pos_of_node = |node: usize| -> PointM {
        if let Some(Some(p)) = graph.endpoint_positions.get(node) {
            return *p;
        }
        if let Some(RegionalEndpoint::Regional(id)) = graph.endpoints.get(node)
            && let Some(&p) = settled_pos.get(id)
        {
            return p;
        }
        grid.cell_center_m(graph.places[node].cell)
            .unwrap_or((0.0, 0.0))
    };
    for (node, place) in graph.places.iter().enumerate() {
        place_positions.insert(place.cell, pos_of_node(node));
    }

    let mut inputs: Vec<PlanarLegInput> =
        Vec::with_capacity(projected.world_legs.len() + links.len());
    for leg in &projected.world_legs {
        inputs.push(PlanarLegInput {
            way: leg.way,
            level: leg.level,
            cells: leg.cells.clone(),
            cell_water_kinds: leg.cell_water_kinds.clone(),
            start_m: leg.start_m,
            end_m: leg.end_m,
        });
    }
    for link in links {
        let [a, b] = link.cities;
        inputs.push(PlanarLegInput {
            way: link.way,
            level: link.level,
            cells: link.cells.clone(),
            cell_water_kinds: link.cell_water_kinds.clone(),
            start_m: pos_of_node(a),
            end_m: pos_of_node(b),
        });
    }

    let nav_floor = TravelConfig::default().navigable_m3ps * 0.5;
    let river_index = RiverCenterlineIndex::build(region, nav_floor);
    let river_banks = super::banks::RiverBankIndex::build(region);
    let assembled = assemble_planar_routes(
        region,
        &surface.ground,
        &river_index,
        &river_banks,
        &inputs,
        &place_positions,
    );
    let world_count = projected.world_legs.len();
    for (leg, out) in projected.world_legs.iter().zip(&assembled[..world_count]) {
        if let Some(slot) = projected.political.routes.get_mut(leg.route_idx) {
            slot.line_m.clone_from(&out.line_m);
            slot.water_spans.clone_from(&out.water_spans);
        }
    }

    links
        .iter()
        .zip(&assembled[world_count..])
        .map(|(link, out)| {
            let line = out
                .line_m
                .iter()
                .map(|&[e, n]| {
                    let (lat, lon) = projection.map_to_lat_lon(f64::from(e), f64::from(n));
                    [to_f32(lat), to_f32(lon)]
                })
                .collect();
            RegionalRoute {
                endpoints: link.cities.map(|n| graph.endpoints[n]),
                way: link.way,
                level: link.level,
                days: link.days,
                traffic: link.traffic,
                water_spans: out.water_spans.clone(),
                line,
            }
        })
        .collect()
}

#[expect(
    clippy::too_many_arguments,
    reason = "village placement stage with physical-extent scaling and road-aware site scoring"
)]
fn place_villages(
    region: &Region,
    surface: &RegionalSurface,
    travel: &Travel<'_>,
    projected: &ProjectedContext,
    features: &RegionalSiteFeatures,
    regional_road_cells: &[bool],
    town_sites: &[settlements::Site],
    remaining: &mut [f64],
    fixed_villages: &[(usize, &super::FixedRegionalSettlement)],
    settings: RegionalRealmSettings,
    keep_only_fixed: bool,
    progress: Progress<'_>,
) -> Result<Vec<settlements::Site>, EngineError> {
    let extent_km = (region.frame.width_km * region.frame.height_km).sqrt();
    let (village_spacing, village_fewest) =
        village_scale_for_extent(extent_km, settings.village_density);
    let village_market = (village_spacing * 1.4).max(0.35);

    let mut pre_seeded: Vec<PreSeeded> = projected
        .city_coarse_cells
        .iter()
        .map(|&cell| PreSeeded {
            cell,
            market_days: 0.0,
            block_days: village_spacing * 1.25,
        })
        .collect();
    pre_seeded.extend(town_sites.iter().map(|s| PreSeeded {
        cell: s.cell,
        market_days: 0.0,
        block_days: village_spacing * 1.15,
    }));

    let fixed_cells: Vec<usize> = fixed_villages.iter().map(|(c, _)| *c).collect();
    let village_scorer = |t: &Travel<'_>, cell: usize| {
        features.score_cell(t, cell, false, Some(regional_road_cells))
    };
    if keep_only_fixed {
        return Ok(settlements::place_at_with(
            travel,
            remaining,
            &fixed_cells,
            village_market,
            &pre_seeded,
            &village_scorer,
        ));
    }
    let patch_km = (f64::from(village_spacing) * 6.5).clamp(2.5, 14.0);
    let village_cfg = PlacementConfig {
        market_days: village_market,
        fewest_people: village_fewest,
        patch_km,
        spacing_days: village_spacing,
        closest_share: 0.45,
        influence_km: f64::from(village_spacing) * 60.0,
        chance: VILLAGE_CHANCE,
        chance_km: (patch_km * 1.8).max(4.0),
        chance_salt: VILLAGE_CHANCE_SALT,
        seed: settings.seed,
    };
    let (tw, th) = (travel.ground.grid.geom.w, travel.ground.grid.geom.h);
    let margin = edge_margin_cells(travel.ground.grid.cell_m(), VILLAGE_EDGE_MARGIN_M);
    let edge_margin = |c: usize| {
        let (x, y) = (c % tw, c / tw);
        x < margin || y < margin || x + margin >= tw || y + margin >= th
    };
    let hooks = PlacementHooks {
        is_closed: &|c| {
            projected.footprint_blocked[c] || surface.coarse_submerged[c] || edge_margin(c)
        },
        scorer: &village_scorer,
        can_block: &|_, _| true,
    };
    settlements::place_with_config(
        travel,
        remaining,
        village_cfg,
        &pre_seeded,
        &fixed_cells,
        &hooks,
        &mut |s| progress(0.65 + 0.22 * s),
    )
}

fn grow_town_footprints(
    region: &Region,
    surface: &RegionalSurface,
    world: &SavedRealms,
    world_routes: &[super::ProjectedWorldRoute],
    regional_routes: &[RegionalRoute],
    settlements: &[RegionalSettlement],
) -> Vec<(u32, UrbanFootprint)> {
    let finder = world.finder();
    let projection = region.projection();
    let road_mask = RoadMask::from_routes(region, world_routes, regional_routes);
    let mut footprints = Vec::new();
    for s in settlements {
        let (e, n) = projection.lat_lon_to_map(s.lat_deg, s.lon_deg);
        let (fx, fy) = fine_cell_clamped(region, e, n);
        let (fp, _) = grow_urban_footprint(
            region,
            (fx, fy),
            s.population,
            s.province,
            &finder,
            Some(&road_mask),
            Some(&surface.banks),
        );
        if let Some(fp) = fp {
            footprints.push((s.id, fp));
        }
    }
    footprints
}

/// Physical-extent scaling for village spacing (`days`) and minimum local catchment (`people`),
/// independent of `cell_m` and `RegionDetail`.
pub(super) fn village_scale_for_extent(extent_km: f64, density: f32) -> (f32, f64) {
    let t = ((extent_km - 120.0) / 1_680.0).clamp(0.0, 1.0);
    let base_days = 0.25 + 0.55 * t;
    let base_fewest = 350.0 + 4_150.0 * t * t;
    let scale = f64::from(density).clamp(0.5, 2.0);
    let spacing = to_f32((base_days / scale.sqrt()).clamp(0.16, 1.2));
    let fewest = (base_fewest / scale).max(150.0);
    (spacing, fewest)
}

#[expect(
    clippy::too_many_arguments,
    reason = "materializes town and village records and reconciles per-province population budgets"
)]
fn build_settlements_and_budgets(
    region: &Region,
    surface: &RegionalSurface,
    projected: &ProjectedContext,
    world: &SavedRealms,
    province_budgets: &BTreeMap<Option<u32>, f64>,
    town_sites: &[settlements::Site],
    town_trade: &[f64],
    fixed_towns: &[(usize, &super::FixedRegionalSettlement)],
    village_sites: &[settlements::Site],
    village_trade: &[f64],
    fixed_villages: &[(usize, &super::FixedRegionalSettlement)],
    seed: u64,
    id_floor: u32,
) -> (Vec<RegionalSettlement>, Vec<ProvinceBudget>, u32) {
    let taken_world = world
        .cities
        .iter()
        .map(|c| c.name.as_str())
        .chain(world.provinces.iter().map(|p| p.name.as_str()))
        .chain(world.realms.iter().map(|r| r.name.as_str()));
    let taken_fixed = fixed_towns
        .iter()
        .chain(fixed_villages.iter())
        .filter_map(|(_, f)| f.name.as_deref());
    let mut namer = Namer::new(seed, taken_world.chain(taken_fixed));
    let finder = world.finder();

    let mut next_id = fixed_towns
        .iter()
        .chain(fixed_villages.iter())
        .map(|(_, f)| f.id + 1)
        .max()
        .unwrap_or(0)
        .max(id_floor);

    let mut settlements = Vec::with_capacity(town_sites.len() + village_sites.len());
    push_tier_settlements(
        region,
        surface,
        projected,
        &finder,
        town_sites,
        town_trade,
        fixed_towns,
        SettlementTier::Town,
        &mut namer,
        &mut next_id,
        &mut settlements,
    );
    push_tier_settlements(
        region,
        surface,
        projected,
        &finder,
        village_sites,
        village_trade,
        fixed_villages,
        SettlementTier::Village,
        &mut namer,
        &mut next_id,
        &mut settlements,
    );
    let budgets = reconcile_province_budgets(projected, world, province_budgets, &mut settlements);
    (settlements, budgets, next_id)
}

#[expect(
    clippy::too_many_arguments,
    reason = "shared builder for town and village settlement records"
)]
fn push_tier_settlements(
    region: &Region,
    surface: &RegionalSurface,
    projected: &ProjectedContext,
    finder: &ProvinceFinder,
    sites: &[settlements::Site],
    trade_pops: &[f64],
    fixed_list: &[(usize, &super::FixedRegionalSettlement)],
    tier: SettlementTier,
    namer: &mut Namer,
    next_id: &mut u32,
    out: &mut Vec<RegionalSettlement>,
) {
    let (share, floor, named) = match tier {
        SettlementTier::Town => (TOWN_SHARE, MIN_TOWN_POP, Named::Town),
        SettlementTier::Village => (VILLAGE_SHARE, MIN_VILLAGE_POP, Named::Village),
    };
    for (i, site) in sites.iter().enumerate() {
        let fixed = fixed_list.get(i).map(|(_, f)| *f);
        let id = fixed.map_or_else(
            || {
                let id = *next_id;
                *next_id += 1;
                id
            },
            |f| f.id,
        );
        let province = province_key(projected.province_of_coarse[site.cell]);
        let (lat_deg, lon_deg) = fixed.map_or_else(
            || snap_regional_settlement(region, surface, site.cell, site.kind, province, finder),
            |f| (f.lat_deg, f.lon_deg),
        );
        let name = fixed
            .and_then(|f| f.name.clone())
            .unwrap_or_else(|| namer.name(named, (lat_deg, lon_deg)));
        let trade_population = trade_pops.get(i).copied().unwrap_or(0.0);
        let p_local = if trade_population > 0.0 {
            site.people * share
        } else {
            (site.people * share).max(floor)
        };
        out.push(RegionalSettlement {
            id,
            tier,
            lat_deg,
            lon_deg,
            name,
            population: (p_local + trade_population).max(floor),
            trade_population,
            province,
            site: site.kind,
            people_nearby: site.people,
            is_port: is_regional_port(surface, site.cell),
            is_fixed: fixed.is_some(),
        });
    }
}

/// Refines an auto-placed regional settlement from its coarse travel-cell center onto the best
/// dry, gentle fine-grid cell in its local block matching its `SiteKind` and province.
fn snap_regional_settlement(
    region: &Region,
    surface: &RegionalSurface,
    coarse_cell: usize,
    site: SiteKind,
    province: Option<u32>,
    finder: &ProvinceFinder,
) -> (f64, f64) {
    let grid = &surface.ground.grid;
    let tw = grid.geom.w;
    let (cx, cy) = (coarse_cell % tw, coarse_cell / tw);
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let stride = surface.stride.max(1);
    let center_fx = (cx * stride + stride / 2).min(fw - 1);
    let center_fy = (cy * stride + stride / 2).min(fh - 1);
    let radius = stride.clamp(1, 8).cast_signed();

    let elev = region.elevation_m.as_slice();
    let cover = region.cover.as_slice();
    let discharge = region.discharge_m3ps.as_slice();
    let cell_m = to_f32(region.cell_m);
    let projection = region.projection();

    let mut best: Option<(f64, usize, usize)> = None;
    let mut best_any: Option<(f64, usize, usize)> = None;
    let x0 = cx * stride;
    let y0 = cy * stride;
    let x1 = (x0 + stride).min(fw);
    let y1 = (y0 + stride).min(fh);

    let mut eval_cell = |fx: usize, fy: usize, dist_norm: f64| -> bool {
        let idx = fy * fw + fx;
        if Cover::from_id(cover[idx]).unwrap_or(Cover::Land) != Cover::Land
            || surface.banks.is_wetted(fx, fy)
        {
            return false;
        }
        let slope = local_slope(elev, fw, fh, fx, fy, cell_m);
        if slope >= CLIFF_SLOPE {
            return false;
        }
        let q = discharge[idx].max(surface.banks.adjacent_river_q(fx, fy));
        let score =
            fine_site_score(region, &surface.banks, site, fx, fy, q, slope) - 0.08 * dist_norm;
        if best_any.is_none_or(|(b, _, _)| score > b) {
            best_any = Some((score, fx, fy));
        }
        if let Some(pid) = province {
            let (pe, pn) = fine_center_m(region, fx, fy);
            let (lat, lon) = lat_lon_deg_at(region.unbent_unit(projection.to_globe(pe, pn)));
            if finder.at(lat, lon) != Some(pid) {
                return true;
            }
        }
        if best.is_none_or(|(b, _, _)| score > b) {
            best = Some((score, fx, fy));
        }
        true
    };

    // First search strictly inside the settlement's own coarse travel cell so saved positions
    // round-trip back to the exact same coarse cell during recompute / Update.
    let mut found_in_block = false;
    for fy in y0..y1 {
        for fx in x0..x1 {
            let d =
                (fx as f64 - center_fx as f64).hypot(fy as f64 - center_fy as f64) / stride as f64;
            found_in_block |= eval_cell(fx, fy, d);
        }
    }
    if !found_in_block {
        for dy in -radius..=radius {
            let fy = (center_fy.cast_signed() + dy)
                .clamp(0, fh.cast_signed() - 1)
                .cast_unsigned();
            for dx in -radius..=radius {
                let fx = (center_fx.cast_signed() + dx)
                    .clamp(0, fw.cast_signed() - 1)
                    .cast_unsigned();
                let _ = eval_cell(fx, fy, (dx as f64).hypot(dy as f64) / radius as f64);
            }
        }
    }

    match best.or(best_any) {
        Some((_, fx, fy)) => {
            let (pe, pn) = fine_center_m(region, fx, fy);
            projection.map_to_lat_lon(pe, pn)
        }
        None => grid.lat_lon_deg(coarse_cell),
    }
}

fn fine_site_score(
    region: &Region,
    banks: &super::banks::WettedChannelMask,
    site: SiteKind,
    fx: usize,
    fy: usize,
    q: f32,
    slope: f32,
) -> f64 {
    let (fw, fh) = (region.elevation_m.width(), region.elevation_m.height());
    let cover = region.cover.as_slice();
    let discharge = region.discharge_m3ps.as_slice();
    let mut touches_sea = false;
    let mut touches_lake = false;
    let mut touches_marsh = false;
    let mut touches_river = q >= STREAM_M3PS || banks.borders_wetted(fx, fy);
    for dy in -1_isize..=1 {
        for dx in -1_isize..=1 {
            if dx == 0 && dy == 0 {
                continue;
            }
            let (nx, ny) = (fx.cast_signed() + dx, fy.cast_signed() + dy);
            if nx < 0 || ny < 0 || nx >= fw.cast_signed() || ny >= fh.cast_signed() {
                continue;
            }
            let ni = ny.cast_unsigned() * fw + nx.cast_unsigned();
            match Cover::from_id(cover[ni]).unwrap_or(Cover::Land) {
                Cover::Sea => touches_sea = true,
                Cover::Lake | Cover::ClosedLake => touches_lake = true,
                Cover::Marsh => touches_marsh = true,
                Cover::Land if discharge[ni] >= STREAM_M3PS => touches_river = true,
                _ => {}
            }
        }
    }
    let feature = match site {
        SiteKind::River
        | SiteKind::Confluence
        | SiteKind::HeadOfNavigation
        | SiteKind::RiverCrossing
        | SiteKind::BorderCrossing => {
            let bank = if touches_river { 1.5 } else { 0.0 };
            bank + f64::from(q).max(0.0).sqrt() * 0.015
        }
        SiteKind::RiverMouth => {
            f64::from(u8::from(touches_sea || touches_lake)) + f64::from(u8::from(touches_river))
        }
        SiteKind::Coast | SiteKind::ShelteredCoast | SiteKind::FishingCove => {
            if touches_sea {
                1.5
            } else {
                0.0
            }
        }
        SiteKind::LakeShore | SiteKind::LakeOutlet => {
            if touches_lake {
                1.5
            } else {
                0.0
            }
        }
        SiteKind::MarshEdge => {
            if touches_marsh {
                1.2
            } else {
                0.0
            }
        }
        _ => {
            if touches_river {
                0.2
            } else {
                0.0
            }
        }
    };
    feature - f64::from(slope) * 4.0
}

/// Converts a physical edge margin (`m`) to coarse travel-grid cells (minimum 1).
fn edge_margin_cells(cell_m: Option<f64>, margin_m: f64) -> usize {
    let cm = cell_m.unwrap_or(1_000.0).max(1.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive cell margin count"
    )]
    let cells = (margin_m / cm).round().clamp(1.0, 6.0) as usize;
    cells
}

fn reconcile_province_budgets(
    projected: &ProjectedContext,
    world: &SavedRealms,
    province_budgets: &BTreeMap<Option<u32>, f64>,
    settlements: &mut [RegionalSettlement],
) -> Vec<ProvinceBudget> {
    let world_city_local: HashMap<u32, f64> = world
        .cities
        .iter()
        .map(|c| (c.id, (c.population - c.trade_population).max(0.0)))
        .collect();
    let world_city_total: HashMap<u32, f64> =
        world.cities.iter().map(|c| (c.id, c.population)).collect();
    let mut city_local_by_prov: BTreeMap<Option<u32>, f64> = BTreeMap::new();
    let mut city_total_by_prov: BTreeMap<Option<u32>, f64> = BTreeMap::new();
    for city in &projected.political.cities {
        *city_local_by_prov.entry(Some(city.province)).or_default() +=
            world_city_local.get(&city.city_id).copied().unwrap_or(0.0);
        *city_total_by_prov.entry(Some(city.province)).or_default() +=
            world_city_total.get(&city.city_id).copied().unwrap_or(0.0);
    }

    let mut all_provs: BTreeSet<Option<u32>> = province_budgets.keys().copied().collect();
    all_provs.extend(settlements.iter().map(|s| s.province));
    all_provs.extend(city_total_by_prov.keys().copied());

    let mut budgets = Vec::with_capacity(all_provs.len());
    for prov in all_provs {
        let in_frame_pop = province_budgets.get(&prov).copied().unwrap_or(0.0);
        let world_local = city_local_by_prov.get(&prov).copied().unwrap_or(0.0);
        let world_total = city_total_by_prov.get(&prov).copied().unwrap_or(0.0);
        let world_trade = (world_total - world_local).max(0.0);
        // World cities deduct only their local food share (`P_local`) from surrounding farmland;
        // `P_trade` lives inside the urban footprint fed by imported trade grain.
        let remaining_rural = (in_frame_pop - world_local).max(0.0);

        let (town_local, town_trade_total) = scale_tier_in_province(
            settlements,
            prov,
            SettlementTier::Town,
            MAX_TOWN_RURAL_SHARE * remaining_rural,
        );
        let (village_local, village_trade_total) = scale_tier_in_province(
            settlements,
            prov,
            SettlementTier::Village,
            (MAX_NUCLEATED_RURAL_SHARE * remaining_rural - town_local).max(0.0),
        );
        let regional_trade = town_trade_total + village_trade_total;
        let dispersed_rural = (remaining_rural - town_local - village_local).max(0.0);
        budgets.push(ProvinceBudget {
            province_id: prov,
            in_frame_population: in_frame_pop,
            world_city_population: world_total,
            world_trade_population: world_trade,
            regional_trade_population: regional_trade,
            regional_town_population: town_local + town_trade_total,
            regional_village_population: village_local + village_trade_total,
            dispersed_rural_population: dispersed_rural,
        });
    }
    budgets
}

/// Scales only the local-food share (`P_local = population - trade_population`) of regional
/// settlements against `cap`, returning `(scaled_local_sum, trade_sum)`.
fn scale_tier_in_province(
    settlements: &mut [RegionalSettlement],
    prov: Option<u32>,
    tier: SettlementTier,
    cap: f64,
) -> (f64, f64) {
    let raw_local: f64 = settlements
        .iter()
        .filter(|s| s.province == prov && s.tier == tier)
        .map(|s| (s.population - s.trade_population).max(0.0))
        .sum();
    let scale = if raw_local > cap && raw_local > 0.0 {
        cap / raw_local
    } else {
        1.0
    };
    let mut local_total = 0.0;
    let mut trade_total = 0.0;
    for s in settlements
        .iter_mut()
        .filter(|s| s.province == prov && s.tier == tier)
    {
        let p_local = (s.population - s.trade_population).max(0.0) * scale;
        s.population = p_local + s.trade_population;
        local_total += p_local;
        trade_total += s.trade_population;
    }
    (local_total, trade_total)
}

pub(super) fn is_regional_port(surface: &RegionalSurface, cell: usize) -> bool {
    let ground = &surface.ground;
    if ground.discharge_m3ps[cell] >= TravelConfig::default().navigable_m3ps
        || surface.coarse_borders_nav[cell]
    {
        return true;
    }
    let mut on_water = false;
    ground.grid.for_each_step(cell, |step| {
        if step.kind == StepKind::Side && ground.water[step.to as usize] {
            on_water = true;
        }
    });
    on_water
}

const fn province_key(id: u32) -> Option<u32> {
    if id == NO_PROVINCE_ID { None } else { Some(id) }
}

/// Precomputed local terrain, water, road, and border cues for regional settlement scoring.
struct RegionalSiteFeatures {
    on_main_road: Vec<bool>,
    on_world_road: Vec<bool>,
    crossroads: Vec<bool>,
    river_crossing: Vec<bool>,
    border_crossing: Vec<bool>,
    border_river_bank: Vec<bool>,
    twin_city_bank: Vec<bool>,
    near_marsh: Vec<bool>,
    lake_outlet: Vec<bool>,
    valley_mouth: Vec<bool>,
    mean_slope: Vec<f32>,
    herding: Vec<bool>,
    oasis: Vec<bool>,
    lake_water: Vec<bool>,
    sea_water: Vec<bool>,
}

impl RegionalSiteFeatures {
    fn build(
        region: &Region,
        surface: &RegionalSurface,
        projected: &ProjectedContext,
        provinces: &[super::super::Province],
    ) -> Self {
        let ground = &surface.ground;
        let grid = &ground.grid;
        let n = grid.len();
        let realm_of_prov: HashMap<u32, Option<u32>> =
            provinces.iter().map(|p| (p.id, p.realm)).collect();
        let rel_scale = to_f32(relief_scale(surface.relief_reach_m));
        let valley_flat_m = 140.0 * rel_scale;
        let valley_steep_m = 350.0 * rel_scale;

        let mut river_crossing = vec![false; n];
        let mut border_crossing = vec![false; n];
        let mut border_river_bank = vec![false; n];
        let mut near_marsh = vec![false; n];
        let mut lake_outlet = vec![false; n];
        let mut valley_mouth = vec![false; n];

        for c in 0..n {
            if !ground.buildable[c] {
                continue;
            }
            let on_road = projected.main_road_cells[c] || projected.world_road_cells[c];
            let q = ground.discharge_m3ps[c];
            let my_prov = projected.province_of_coarse[c];
            let my_realm = realm_of_prov.get(&my_prov).copied().flatten();

            let mut adj_river_q = q;
            let mut touches_other_prov = false;
            let mut touches_other_realm = false;
            let mut touches_marsh = false;
            let mut touches_lake = false;
            let mut touches_steep = false;
            let mut road_leaves_river = false;

            grid.for_each_step(c, |step| {
                if step.kind == StepKind::Long {
                    return;
                }
                let to = step.to as usize;
                adj_river_q = adj_river_q.max(ground.discharge_m3ps[to]);
                let to_on_road = projected.main_road_cells[to] || projected.world_road_cells[to];
                if on_road
                    && to_on_road
                    && (ground.discharge_m3ps[to] < CROSSING_RIVER_M3PS || !ground.linked(c, to))
                {
                    road_leaves_river = true;
                }
                let other_prov = projected.province_of_coarse[to];
                if my_prov != NO_PROVINCE_ID
                    && other_prov != NO_PROVINCE_ID
                    && other_prov != my_prov
                {
                    touches_other_prov = true;
                    let other_realm = realm_of_prov.get(&other_prov).copied().flatten();
                    if other_realm != my_realm {
                        touches_other_realm = true;
                    }
                }
                if surface.cover[to] == Cover::Marsh {
                    touches_marsh = true;
                }
                if surface.lake_water[to] {
                    touches_lake = true;
                }
                if ground.relief_m[to] >= valley_steep_m {
                    touches_steep = true;
                }
            });

            // Only mark actual crossings where a road steps across a river cell rather than
            // tagging every parallel bank cell of a valley highway.
            if on_road && q >= CROSSING_RIVER_M3PS && road_leaves_river {
                river_crossing[c] = true;
            }
            if touches_other_prov && adj_river_q >= CROSSING_RIVER_M3PS {
                border_river_bank[c] = true;
            }
            if (on_road || q >= 250.0) && (touches_other_realm || touches_other_prov) {
                border_crossing[c] = true;
            }
            near_marsh[c] = touches_marsh;
            lake_outlet[c] = touches_lake && adj_river_q >= STREAM_M3PS;
            valley_mouth[c] =
                ground.relief_m[c] <= valley_flat_m && touches_steep && adj_river_q >= STREAM_M3PS;
        }

        // Identify opposite-bank bridgeheads right across a border river from a world city where
        // a world road actually connects across the river (or falls right beside the bank).
        let twin_city_bank = find_twin_city_banks(region, ground, projected, &border_river_bank);

        Self {
            on_main_road: projected.main_road_cells.clone(),
            on_world_road: projected.world_road_cells.clone(),
            crossroads: projected.world_route_junctions.clone(),
            river_crossing,
            border_crossing,
            border_river_bank,
            twin_city_bank,
            near_marsh,
            lake_outlet,
            valley_mouth,
            mean_slope: surface.mean_slope.clone(),
            herding: surface.herding.clone(),
            oasis: surface.oasis.clone(),
            lake_water: surface.lake_water.clone(),
            sea_water: surface.sea_water.clone(),
        }
    }

    fn score_cell(
        &self,
        travel: &Travel<'_>,
        cell: usize,
        is_town: bool,
        regional_roads: Option<&[bool]>,
    ) -> (SiteKind, f64) {
        let ground = travel.ground;
        let mut best = if self.herding[cell] {
            (SiteKind::Pasture, 1.0)
        } else {
            (SiteKind::Plain, 1.0)
        };
        let mut secondary = 0.0_f64;
        let mut offer = |kind, bonus: f64| {
            if bonus > best.1 {
                if best.1 > 1.0 {
                    secondary += SECONDARY_SYNERGY_WEIGHT * (best.1 - 1.0);
                }
                best = (kind, bonus);
            } else if bonus > 1.0 {
                secondary += SECONDARY_SYNERGY_WEIGHT * (bonus - 1.0);
            }
        };

        let on_reg_road = regional_roads.is_some_and(|r| r[cell]);
        let on_main = self.on_main_road[cell];
        let on_any_road = on_main || self.on_world_road[cell] || on_reg_road;

        if self.twin_city_bank[cell] && is_town {
            offer(SiteKind::BorderCrossing, 2.0);
        }
        if self.border_crossing[cell] {
            offer(SiteKind::BorderCrossing, if is_town { 1.65 } else { 1.35 });
        }
        let is_reg_crossing =
            on_reg_road && regional_roads.is_some_and(|r| is_road_river_crossing(ground, cell, r));
        if self.river_crossing[cell] || is_reg_crossing {
            offer(SiteKind::RiverCrossing, if is_town { 1.75 } else { 1.48 });
        }
        if self.crossroads[cell] || (on_main && on_reg_road) {
            offer(SiteKind::Crossroads, if is_town { 1.68 } else { 1.4 });
        }
        if on_main {
            offer(
                if is_town {
                    SiteKind::Waystation
                } else {
                    SiteKind::Roadside
                },
                if is_town { 1.32 } else { 1.28 },
            );
        } else if on_any_road && !is_town {
            offer(SiteKind::Roadside, 1.2);
        }

        if ground.setting[cell].pass_m >= REGIONAL_PASS_M {
            offer(SiteKind::Pass, 1.5);
        }
        if self.valley_mouth[cell] {
            offer(SiteKind::ValleyMouth, 1.42);
        }
        if self.oasis[cell] {
            offer(SiteKind::Oasis, 1.48);
        }
        if self.near_marsh[cell] {
            offer(SiteKind::MarshEdge, 1.18);
        }
        if self.lake_outlet[cell] {
            offer(SiteKind::LakeOutlet, 1.46);
        }

        let cues = self.water_cues(travel, cell, is_town);
        let (kind, water_bonus) =
            score_water_site(travel, cell, is_town, cues, best, &mut secondary);
        // Smooth preference for gentler valley floors over steep hillsides.
        let slope = self.mean_slope[cell];
        let slope_factor = (1.0 / f64::from(1.0 + (slope / COMFORTABLE_SLOPE).powi(2)))
            .clamp(MIN_SLOPE_FACTOR, 1.0);
        let total = (water_bonus + secondary.min(MAX_SECONDARY_SYNERGY)) * slope_factor;
        (kind, total)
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
            if step.kind == StepKind::Side && ground.water[to] {
                cues.on_sea |= self.sea_water[to];
                cues.on_lake |= self.lake_water[to];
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

#[derive(Default, Clone, Copy)]
struct WaterCues {
    on_sea: bool,
    on_lake: bool,
    tributaries: u32,
    upstream_navigable: bool,
    stream_floor: f32,
}

fn find_twin_city_banks(
    region: &Region,
    ground: &super::super::ground::Ground,
    projected: &ProjectedContext,
    border_river_bank: &[bool],
) -> Vec<bool> {
    let grid = &ground.grid;
    let n = grid.len();
    let mut twin_city_bank = vec![false; n];
    let twin_reach_km =
        (0.35 * region.world_cell_m() * 1.0e-3).max(grid.cell_m().unwrap_or(500.0) * 4.0e-3);
    let any_world_road = |cell: usize| -> bool {
        if projected.main_road_cells[cell] || projected.world_road_cells[cell] {
            return true;
        }
        let mut near = false;
        grid.for_each_step(cell, |s| {
            if s.kind != StepKind::Long {
                let to = s.to as usize;
                near |= projected.main_road_cells[to] || projected.world_road_cells[to];
            }
        });
        near
    };
    for &city_cell in &projected.city_coarse_cells {
        let city_prov = projected.province_of_coarse[city_cell];
        if city_prov == NO_PROVINCE_ID {
            continue;
        }
        for c in 0..n {
            if !border_river_bank[c] || projected.province_of_coarse[c] == city_prov {
                continue;
            }
            if grid.distance_km(city_cell, c) <= twin_reach_km && any_world_road(c) {
                twin_city_bank[c] = true;
            }
        }
    }
    twin_city_bank
}

fn is_road_river_crossing(
    ground: &super::super::ground::Ground,
    cell: usize,
    road_cells: &[bool],
) -> bool {
    if ground.discharge_m3ps[cell] < CROSSING_RIVER_M3PS {
        return false;
    }
    let mut crosses = false;
    ground.grid.for_each_step(cell, |step| {
        if step.kind != StepKind::Long {
            let to = step.to as usize;
            if road_cells[to]
                && (ground.discharge_m3ps[to] < CROSSING_RIVER_M3PS || !ground.linked(cell, to))
            {
                crosses = true;
            }
        }
    });
    crosses
}

fn score_water_site(
    travel: &Travel<'_>,
    cell: usize,
    is_town: bool,
    cues: WaterCues,
    mut best: (SiteKind, f64),
    secondary: &mut f64,
) -> (SiteKind, f64) {
    let ground = travel.ground;
    let mut offer = |kind, bonus: f64| {
        if bonus > best.1 {
            if best.1 > 1.0 {
                *secondary += SECONDARY_SYNERGY_WEIGHT * (best.1 - 1.0);
            }
            best = (kind, bonus);
        } else if bonus > 1.0 {
            *secondary += SECONDARY_SYNERGY_WEIGHT * (bonus - 1.0);
        }
    };
    if cues.on_sea {
        offer(SiteKind::Coast, 1.15);
        if ground.setting[cell].land_share >= COVE_LAND_SHARE {
            let (kind, bonus) = if is_town {
                (SiteKind::ShelteredCoast, 1.4)
            } else {
                (SiteKind::FishingCove, 1.48)
            };
            offer(kind, bonus);
        }
    }
    if cues.on_lake {
        offer(SiteKind::LakeShore, 1.25);
    }
    let q = ground.discharge_m3ps[cell];
    if q >= cues.stream_floor {
        // Scale river desirability smoothly with discharge so major rivers pull settlements
        // much more strongly than minor creeks.
        let size = ((f64::from(q) / f64::from(cues.stream_floor)).log10() / 2.0).clamp(0.0, 1.0);
        offer(SiteKind::River, 1.24 + 0.28 * size);
        if travel.is_navigable(cell) && !cues.upstream_navigable {
            offer(SiteKind::HeadOfNavigation, 1.38);
        }
        if cues.tributaries > 1 {
            offer(SiteKind::Confluence, 1.52 + 0.14 * size);
        }
        let rec = ground.receiver[cell] as usize;
        if rec < ground.water.len() && ground.water[rec] {
            offer(SiteKind::RiverMouth, 1.55 + 0.25 * size);
        }
    }
    best
}
