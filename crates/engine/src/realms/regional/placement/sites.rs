//! Chooses the cells of towns and villages.

use crate::error::EngineError;
use crate::realms::bottlenecks::{self, BottleneckConfig};
use crate::realms::regional::{NO_PROVINCE_ID, SettlementTier};
use crate::realms::routes::{self, TradeConfig};
use crate::realms::settlements::{self, PlacementHooks, Site};
use crate::realms::travel::Travel;
use crate::realms::{Progress, SiteKind};

use super::tiers::{FixedList, PlacedTier, TierPlan};
use super::{Placement, PlacementState};

/// Towns and the roads between them, which villages are placed around.
#[derive(Clone, Copy)]
pub(super) struct TownNetwork<'n> {
    pub(super) towns: &'n PlacedTier<'n>,
    pub(super) road_cells: &'n [bool],
}

/// Places one tier: the settlements that the user fixed, and unless only those are kept, new ones
/// at good sites and then at ports that trade needs.
pub(super) fn place_tier<'e>(
    ctx: &Placement<'_>,
    state: &mut PlacementState<'_, '_>,
    plan: TierPlan,
    fixed: FixedList<'e>,
    network: Option<TownNetwork<'_>>,
    progress: Progress<'_>,
) -> Result<PlacedTier<'e>, EngineError> {
    let (surface, projected) = (ctx.surface, ctx.projected);
    let is_town = plan.tier == SettlementTier::Town;
    let scorer = |t: &Travel<'_>, cell: usize| {
        let roads = network.map(|n| n.road_cells);
        ctx.features.score_cell(t, cell, is_town, roads)
    };
    let towns = network.map_or(&[][..], |n| &n.towns.sites);
    let anchors = plan.anchors(
        projected.cities.iter().map(|c| c.cell),
        towns.iter().map(|s| s.cell),
    );
    let fixed_cells: Vec<usize> = fixed.iter().map(|(c, _)| *c).collect();
    if ctx.run.keep_only_fixed {
        let sites = settlements::place_at_with(
            state.travel,
            &mut state.remaining,
            &fixed_cells,
            plan.sites.market_days,
            &anchors,
            &scorer,
        );
        return Ok(PlacedTier::new(plan, fixed, sites, &mut state.next_id));
    }

    // Towns may face each other across a border river: neither exclusion nor market depletion
    // crosses it onto the bridgehead of the other province.
    let can_block = |anchor: usize, candidate: usize| {
        let [from, to] = [anchor, candidate].map(|c| projected.world_cells.province[c]);
        !is_town
            || from == to
            || from == NO_PROVINCE_ID
            || to == NO_PROVINCE_ID
            || !ctx.features.is_border_river_bank(candidate)
    };
    let is_closed = |c: usize| {
        projected.footprint_blocked[c]
            || surface.coarse_submerged[c]
            || plan.is_near_edge(&surface.ground.grid, c)
    };
    let hooks = PlacementHooks {
        is_closed: &is_closed,
        scorer: &scorer,
        can_block: &can_block,
    };
    let sites = settlements::place_with_config(
        state.travel,
        &mut state.remaining,
        plan.sites,
        &anchors,
        &fixed_cells,
        &hooks,
        progress,
    )?;
    let ports = missing_ports(ctx, state, &plan, network, &sites, &hooks);
    let mut placed = PlacedTier::new(plan, fixed, sites, &mut state.next_id);
    for (site, trade) in ports {
        placed.push(site, trade, &mut state.next_id);
    }
    Ok(placed)
}

/// Ports of a tier that trade between the settlements so far would need, and how many people live
/// off trade in each.
fn missing_ports(
    ctx: &Placement<'_>,
    state: &mut PlacementState<'_, '_>,
    plan: &TierPlan,
    network: Option<TownNetwork<'_>>,
    own: &[Site],
    hooks: &PlacementHooks<'_>,
) -> Vec<(Site, f64)> {
    let mut sites: Vec<Site> = Vec::new();
    let mut populations: Vec<f64> = Vec::new();
    for anchor in &ctx.projected.cities {
        let people = anchor.city.population / plan.share;
        sites.push(Site {
            cell: anchor.cell,
            kind: SiteKind::Plain,
            people,
        });
        populations.push(people * plan.share);
    }
    if let Some(TownNetwork { towns, .. }) = network {
        sites.extend(&towns.sites);
        populations.extend(towns.populations());
    }
    sites.extend(own);
    populations.extend(own.iter().map(|s| plan.local_population(s)));
    if sites.len() < 2 {
        return Vec::new();
    }
    let cells: Vec<usize> = sites.iter().map(|s| s.cell).collect();
    let is_port: Vec<bool> = cells.iter().map(|&c| ctx.surface.is_port(c)).collect();

    let exploratory = routes::exploratory_pass_with_config(
        state.travel,
        &cells,
        &populations,
        plan.sites.spacing_days,
        plan.routes,
    );
    let cfg = BottleneckConfig {
        spacing_days: plan.sites.spacing_days,
        closest_share: plan.sites.closest_share,
        market_days: plan.sites.market_days,
        tier_share: plan.share,
        min_population: plan.share * plan.sites.fewest_people,
        trade_cfg: TradeConfig::default(),
        enable_corridors: false,
    };
    let spawned = bottlenecks::place_bottlenecks(
        state.travel,
        &mut state.remaining,
        &sites,
        &is_port,
        &exploratory,
        cfg,
        hooks.is_closed,
        hooks.scorer,
        &|_, c| ctx.surface.is_port(c),
    );
    spawned
        .into_iter()
        .map(|b| (b.site, b.trade_population))
        .collect()
}
