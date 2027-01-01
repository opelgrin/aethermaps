//! Finished settlements, with populations that their provinces can feed.

use std::collections::{BTreeMap, BTreeSet};

use crate::realms::SavedRealms;
use crate::realms::names::{Named, Namer};
use crate::realms::regional::project::CityAnchor;
use crate::realms::regional::{ProvinceBudget, RegionalSettlement, SettlementTier, province_key};

use super::Placement;
use super::snap::snap_regional_settlement;
use super::tiers::PlacedTier;

/// Maximum share of a province's remaining non-city population allocated to regional towns.
const MAX_TOWN_RURAL_SHARE: f64 = 0.35;
/// Maximum combined share of a province's remaining non-city population in towns + villages.
const MAX_NUCLEATED_RURAL_SHARE: f64 = 0.85;

/// Names and locates all towns and then all villages, and limits them to what `province_people`
/// feeds.
pub(super) fn build_settlements_and_budgets(
    ctx: &Placement<'_>,
    province_people: &BTreeMap<Option<u32>, f64>,
    towns: &PlacedTier<'_>,
    villages: &PlacedTier<'_>,
) -> (Vec<RegionalSettlement>, Vec<ProvinceBudget>) {
    let mut namer = Namer::new(
        ctx.run.settings.seed,
        taken_names(ctx.run.world).chain(
            (towns.fixed.iter().chain(&villages.fixed)).filter_map(|(_, f)| f.name.as_deref()),
        ),
    );
    let mut settlements = Vec::with_capacity(towns.sites.len() + villages.sites.len());
    for placed in [towns, villages] {
        push_tier_settlements(ctx, placed, &mut namer, &mut settlements);
    }
    let budgets =
        reconcile_province_budgets(&ctx.projected.cities, province_people, &mut settlements);
    (settlements, budgets)
}

fn taken_names(world: &SavedRealms) -> impl Iterator<Item = &str> {
    let cities = world.cities.iter().map(|c| c.name.as_str());
    cities
        .chain(world.provinces.iter().map(|p| p.name.as_str()))
        .chain(world.realms.iter().map(|r| r.name.as_str()))
}

fn push_tier_settlements(
    ctx: &Placement<'_>,
    placed: &PlacedTier<'_>,
    namer: &mut Namer,
    out: &mut Vec<RegionalSettlement>,
) {
    let plan = &placed.plan;
    let named = match plan.tier {
        SettlementTier::Town => Named::Town,
        SettlementTier::Village => Named::Village,
    };
    for (i, site) in placed.sites.iter().enumerate() {
        let fixed = placed.fixed.get(i).map(|(_, f)| *f);
        let province = province_key(ctx.projected.world_cells.province[site.cell]);
        let (lat_deg, lon_deg) = fixed.map_or_else(
            || {
                let finder = &ctx.projected.finder;
                snap_regional_settlement(ctx.run.region, ctx.surface, site, province, finder)
            },
            |f| (f.lat_deg, f.lon_deg),
        );
        let name = fixed
            .and_then(|f| f.name.clone())
            .unwrap_or_else(|| namer.name(named, (lat_deg, lon_deg)));
        let trade_population = placed.trade[i];
        out.push(RegionalSettlement {
            id: placed.ids[i],
            tier: plan.tier,
            lat_deg,
            lon_deg,
            name,
            population: (site.people * plan.share + trade_population).max(plan.min_population),
            trade_population,
            province,
            site: site.kind,
            people_nearby: site.people,
            is_port: ctx.surface.is_port(site.cell),
            is_fixed: fixed.is_some(),
        });
    }
}

fn reconcile_province_budgets(
    cities: &[CityAnchor<'_>],
    province_people: &BTreeMap<Option<u32>, f64>,
    settlements: &mut [RegionalSettlement],
) -> Vec<ProvinceBudget> {
    /// People of the world cities of a province: those who live off its land, and everyone.
    #[derive(Default, Clone, Copy)]
    struct CityPeople {
        local: f64,
        total: f64,
    }
    let mut city_people: BTreeMap<Option<u32>, CityPeople> = BTreeMap::new();
    for CityAnchor { city, .. } in cities {
        let people = city_people.entry(Some(city.province)).or_default();
        people.local += (city.population - city.trade_population).max(0.0);
        people.total += city.population;
    }

    let mut all_provs: BTreeSet<Option<u32>> = province_people.keys().copied().collect();
    all_provs.extend(settlements.iter().map(|s| s.province));
    all_provs.extend(city_people.keys().copied());

    let mut budgets = Vec::with_capacity(all_provs.len());
    for prov in all_provs {
        let in_frame_pop = province_people.get(&prov).copied().unwrap_or(0.0);
        let city = city_people.get(&prov).copied().unwrap_or_default();
        // World cities deduct only their local food share (`P_local`) from surrounding farmland;
        // `P_trade` lives inside the urban footprint fed by imported trade grain.
        let remaining_rural = (in_frame_pop - city.local).max(0.0);

        let (town_local, town_trade) = scale_tier_in_province(
            settlements,
            prov,
            SettlementTier::Town,
            MAX_TOWN_RURAL_SHARE * remaining_rural,
        );
        let (village_local, village_trade) = scale_tier_in_province(
            settlements,
            prov,
            SettlementTier::Village,
            (MAX_NUCLEATED_RURAL_SHARE * remaining_rural - town_local).max(0.0),
        );
        budgets.push(ProvinceBudget {
            province_id: prov,
            in_frame_population: in_frame_pop,
            world_city_population: city.total,
            world_trade_population: (city.total - city.local).max(0.0),
            regional_trade_population: town_trade + village_trade,
            regional_town_population: town_local + town_trade,
            regional_village_population: village_local + village_trade,
            dispersed_rural_population: (remaining_rural - town_local - village_local).max(0.0),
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
