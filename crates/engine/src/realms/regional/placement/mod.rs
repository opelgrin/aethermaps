//! Places towns and villages on a regional map, connects them, and counts their people.
//!
//! - `habitability`: how many people of the world live in each travel cell
//! - `tiers`, `features`, `sites`: what towns and villages look for, and where they end up
//! - `graph`, `lines`: the routes between them, and how these are drawn
//! - `snap`, `records`: exact places, names, and populations within province budgets

mod features;
mod graph;
mod habitability;
mod lines;
mod records;
mod sites;
mod snap;
mod tiers;

use crate::error::EngineError;
use crate::realms::Progress;
use crate::realms::travel::Travel;

use super::footprint::settlement_footprints;
use super::project::ProjectedContext;
use super::surface::RegionalSurface;
use super::{
    ProvinceBudget, RegionalRoute, RegionalRun, RegionalSettlement, SettlementTier, UrbanFootprint,
};
use features::RegionalSiteFeatures;
use sites::{TownNetwork, place_tier};
use tiers::{TierPlan, split_fixed_settlements};

pub(super) use graph::RegionalGraph;
pub(super) use habitability::{ReconciledHabitability, reconcile_habitability};

/// Output of the regional placement and routing stages.
pub(super) struct PlacementOutput {
    pub(super) settlements: Vec<RegionalSettlement>,
    pub(super) settlement_footprints: Vec<(u32, UrbanFootprint)>,
    pub(super) routes: Vec<RegionalRoute>,
    pub(super) budgets: Vec<ProvinceBudget>,
    pub(super) next_id: u32,
}

/// What all placement stages read.
struct Placement<'a> {
    run: &'a RegionalRun<'a>,
    surface: &'a RegionalSurface,
    projected: &'a ProjectedContext<'a>,
    features: RegionalSiteFeatures<'a>,
}

/// What each tier leaves for the next one.
struct PlacementState<'t, 'g> {
    travel: &'t mut Travel<'g>,
    /// People in each travel cell whom no settlement has drawn on yet.
    remaining: Vec<f64>,
    next_id: u32,
}

/// Runs town placement (with twin border-river towns), regional roads, village placement,
/// minor tracks, urban footprints for large towns, and exact per-province budget reconciliation.
///
/// Also redraws the world routes of `projected`, so that they line up with the regional ones.
pub(super) fn place_and_route(
    run: &RegionalRun<'_>,
    surface: &RegionalSurface,
    travel: &mut Travel<'_>,
    projected: &mut ProjectedContext<'_>,
    habitability: &ReconciledHabitability,
    progress: Progress<'_>,
) -> Result<PlacementOutput, EngineError> {
    let (region, world) = (run.region, run.world);
    let (fixed_towns, fixed_villages) =
        split_fixed_settlements(&surface.ground.grid, region.projection(), run.edits);
    let fixed = fixed_towns.iter().chain(&fixed_villages);
    let mut state = PlacementState {
        travel,
        remaining: habitability.people.clone(),
        next_id: fixed.map(|(_, f)| f.id + 1).fold(run.id_floor, u32::max),
    };
    let ctx = Placement {
        run,
        surface,
        projected,
        features: RegionalSiteFeatures::build(region, surface, projected),
    };

    let plan = TierPlan::towns(run.settings);
    let towns = place_tier(&ctx, &mut state, plan, fixed_towns, None, &mut |s| {
        progress(0.2 + 0.3 * s)
    })?;
    progress(0.5)?;

    let mut graph = RegionalGraph::of_world(surface, projected, world);
    for ((&id, site), population) in towns
        .ids
        .iter()
        .zip(&towns.sites)
        .zip(towns.local_populations())
    {
        graph.push_settlement(id, site.cell, population, surface.is_port(site.cell));
    }
    let (town_links, road_cells) = graph.connect_towns(state.travel);
    progress(0.65)?;

    let plan = TierPlan::villages(run.settings, &region.frame);
    let network = TownNetwork {
        towns: &towns,
        road_cells: &road_cells,
    };
    let villages = place_tier(
        &ctx,
        &mut state,
        plan,
        fixed_villages,
        Some(network),
        &mut |s| progress(0.65 + 0.22 * s),
    )?;
    progress(0.85)?;

    let (mut settlements, mut budgets) =
        records::build_settlements_and_budgets(&ctx, &habitability.budgets, &towns, &villages);
    for (site, s) in villages.sites.iter().zip(&settlements[towns.sites.len()..]) {
        graph.push_settlement(s.id, site.cell, s.population, s.is_port);
    }
    let links = graph.connect_villages(state.travel, world, town_links);
    let trade = graph.trade_populations(&links, &settlements, |tier| match tier {
        SettlementTier::Town => towns.plan.trade,
        SettlementTier::Village => villages.plan.trade,
    });
    records::add_trade(&mut settlements, &mut budgets, &trade);
    let next_id = state.next_id;

    let routes = lines::assemble_shared_regional_routes(
        region,
        surface,
        projected,
        &graph,
        &settlements,
        &links,
    );
    let settlement_footprints = settlement_footprints(
        region,
        &projected.finder,
        &surface.banks,
        &projected.political.routes,
        &routes,
        &settlements,
    );
    progress(1.0)?;

    Ok(PlacementOutput {
        settlements,
        settlement_footprints,
        routes,
        budgets,
        next_id,
    })
}
