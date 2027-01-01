//! The two tiers of regional settlements, towns and villages, and what sets them apart.

use crate::grid::to_f32;
use crate::realms::grid::TravelGrid;
use crate::realms::regional::{
    FixedRegionalSettlement, RegionalEdits, RegionalRealmSettings, SettlementTier,
};
use crate::realms::routes::RouteConfig;
use crate::realms::settlements::{PlacementConfig, PreSeeded, Site};
use crate::regional::{Projection, RegionFrame};

/// Base market-day spacing for regional towns (`days`), before density scaling.
const TOWN_BASE_SPACING_DAYS: f32 = 1.5;
/// Market catchment radius (`days`) for regional towns.
const TOWN_MARKET_DAYS: f32 = 1.8;
/// Minimum weighted rural catchment for an automatic regional town.
const TOWN_FEWEST_PEOPLE: f64 = 4_500.0;
/// Share of a town's weighted rural catchment that lives inside the town.
const TOWN_SHARE: f64 = 0.08;
/// Minimum displayed population of a placed regional town.
const MIN_TOWN_POP: f64 = 400.0;

/// Share of a village's weighted rural catchment that lives inside the village.
const VILLAGE_SHARE: f64 = 0.22;
/// Minimum displayed population of a placed regional village/hamlet.
const MIN_VILLAGE_POP: f64 = 40.0;

/// Seed salts and modest variation amplitudes keeping geography primary over random jitter.
const TOWN_CHANCE: f64 = 0.10;
const VILLAGE_CHANCE: f64 = 0.12;
const TOWN_CHANCE_SALT: u64 = 0x746f_776e_706c;
const VILLAGE_CHANCE_SALT: u64 = 0x7669_6c6c_706c;

/// Physical edge margin (`m`) keeping auto-placed settlements slightly inside open frame borders.
const TOWN_EDGE_MARGIN_M: f64 = 2_000.0;
const VILLAGE_EDGE_MARGIN_M: f64 = 3_000.0;

/// Everything that differs between placing towns and placing villages.
pub(super) struct TierPlan {
    pub(super) tier: SettlementTier,
    /// Share of a settlement's weighted rural catchment that lives inside it.
    pub(super) share: f64,
    /// Minimum displayed population.
    pub(super) min_population: f64,
    edge_margin_m: f64,
    pub(super) sites: PlacementConfig,
    pub(super) routes: RouteConfig,
    /// How world cities, and towns for villages, keep settlements of this tier away.
    city_anchor: AnchorRule,
    town_anchor: AnchorRule,
}

/// How a higher-tier settlement affects the sites around it.
#[derive(Clone, Copy)]
struct AnchorRule {
    /// Reach within which it takes food from the land (`days`), or zero.
    market_days: f32,
    block_days: f32,
}

impl AnchorRule {
    const fn at(self, cell: usize) -> PreSeeded {
        PreSeeded {
            cell,
            market_days: self.market_days,
            block_days: self.block_days,
        }
    }
}

impl TierPlan {
    pub(super) fn towns(settings: RegionalRealmSettings) -> Self {
        let spacing = (TOWN_BASE_SPACING_DAYS / settings.town_density.sqrt()).clamp(0.8, 2.5);
        let city_anchor = AnchorRule {
            market_days: TOWN_MARKET_DAYS,
            block_days: spacing,
        };
        Self {
            tier: SettlementTier::Town,
            share: TOWN_SHARE,
            min_population: MIN_TOWN_POP,
            edge_margin_m: TOWN_EDGE_MARGIN_M,
            sites: PlacementConfig {
                market_days: TOWN_MARKET_DAYS,
                fewest_people: TOWN_FEWEST_PEOPLE / f64::from(settings.town_density),
                patch_km: (f64::from(spacing) * 7.5).clamp(5.0, 20.0),
                spacing_days: spacing,
                closest_share: 0.4,
                influence_km: f64::from(spacing) * 70.0,
                chance: TOWN_CHANCE,
                chance_km: 80.0,
                chance_salt: TOWN_CHANCE_SALT,
                seed: settings.seed,
            },
            routes: RouteConfig::regional_towns(),
            city_anchor,
            town_anchor: city_anchor,
        }
    }

    pub(super) fn villages(settings: RegionalRealmSettings, frame: &RegionFrame) -> Self {
        let extent_km = (frame.width_km * frame.height_km).sqrt();
        let (spacing, fewest_people) =
            village_scale_for_extent(extent_km, settings.village_density);
        let patch_km = (f64::from(spacing) * 6.5).clamp(2.5, 14.0);
        let block = |share: f32| AnchorRule {
            market_days: 0.0,
            block_days: spacing * share,
        };
        Self {
            tier: SettlementTier::Village,
            share: VILLAGE_SHARE,
            min_population: MIN_VILLAGE_POP,
            edge_margin_m: VILLAGE_EDGE_MARGIN_M,
            sites: PlacementConfig {
                market_days: (spacing * 1.4).max(0.35),
                fewest_people,
                patch_km,
                spacing_days: spacing,
                closest_share: 0.45,
                influence_km: f64::from(spacing) * 60.0,
                chance: VILLAGE_CHANCE,
                chance_km: (patch_km * 1.8).max(4.0),
                chance_salt: VILLAGE_CHANCE_SALT,
                seed: settings.seed,
            },
            routes: RouteConfig::regional_villages(),
            city_anchor: block(1.25),
            town_anchor: block(1.15),
        }
    }

    /// People of a settlement who live off the land around it.
    pub(super) fn local_population(&self, site: &Site) -> f64 {
        (site.people * self.share).max(self.min_population)
    }

    /// World cities and towns as anchors that stand before this tier is placed.
    pub(super) fn anchors(
        &self,
        cities: impl Iterator<Item = usize>,
        towns: impl Iterator<Item = usize>,
    ) -> Vec<PreSeeded> {
        cities
            .map(|cell| self.city_anchor.at(cell))
            .chain(towns.map(|cell| self.town_anchor.at(cell)))
            .collect()
    }

    /// Whether a cell is too close to the open edge of the map for new settlements.
    pub(super) fn is_near_edge(&self, grid: &TravelGrid, cell: usize) -> bool {
        let margin = edge_margin_cells(grid.cell_m(), self.edge_margin_m);
        let (w, h) = (grid.geom.w, grid.geom.h);
        let (x, y) = (cell % w, cell / w);
        x < margin || y < margin || x + margin >= w || y + margin >= h
    }
}

/// Settlements of one tier. Those that the user fixed come first, in the order of `fixed`.
pub(super) struct PlacedTier<'a> {
    pub(super) plan: TierPlan,
    pub(super) fixed: FixedList<'a>,
    pub(super) ids: Vec<u32>,
    pub(super) sites: Vec<Site>,
    /// People of each settlement who live off trade.
    pub(super) trade: Vec<f64>,
}

impl<'a> PlacedTier<'a> {
    pub(super) fn new(
        plan: TierPlan,
        fixed: FixedList<'a>,
        sites: Vec<Site>,
        next_id: &mut u32,
    ) -> Self {
        let mut placed = Self {
            plan,
            fixed,
            ids: Vec::with_capacity(sites.len()),
            sites: Vec::with_capacity(sites.len()),
            trade: Vec::with_capacity(sites.len()),
        };
        for site in sites {
            placed.push(site, 0.0, next_id);
        }
        placed
    }

    pub(super) fn push(&mut self, site: Site, trade: f64, next_id: &mut u32) {
        let id = self.fixed.get(self.sites.len()).map_or_else(
            || {
                let id = *next_id;
                *next_id += 1;
                id
            },
            |(_, fixed)| fixed.id,
        );
        self.ids.push(id);
        self.sites.push(site);
        self.trade.push(trade);
    }

    /// Population of each settlement before its province limits it.
    pub(super) fn populations(&self) -> impl Iterator<Item = f64> {
        let sites = self.sites.iter().zip(&self.trade);
        sites.map(|(site, trade)| self.plan.local_population(site) + trade)
    }
}

/// Settlements that the user fixed, with their travel cells.
pub(super) type FixedList<'a> = Vec<(usize, &'a FixedRegionalSettlement)>;

/// Fixed towns and fixed villages on the map.
pub(super) fn split_fixed_settlements<'a>(
    grid: &TravelGrid,
    projection: Projection,
    edits: &'a RegionalEdits,
) -> (FixedList<'a>, FixedList<'a>) {
    let on_map = edits.settlements.iter().filter_map(|f| {
        let (e, n) = projection.lat_lon_to_map(f.lat_deg, f.lon_deg);
        Some((grid.cell_at_map(e, n)?, f))
    });
    on_map.partition(|(_, f)| f.tier == SettlementTier::Town)
}

/// Physical-extent scaling for village spacing (`days`) and minimum local catchment (`people`),
/// independent of `cell_m` and `RegionDetail`.
fn village_scale_for_extent(extent_km: f64, density: f32) -> (f32, f64) {
    let t = ((extent_km - 120.0) / 1_680.0).clamp(0.0, 1.0);
    let base_days = 0.25 + 0.55 * t;
    let base_fewest = 350.0 + 4_150.0 * t * t;
    let scale = f64::from(density).clamp(0.5, 2.0);
    let spacing = to_f32((base_days / scale.sqrt()).clamp(0.16, 1.2));
    let fewest = (base_fewest / scale).max(150.0);
    (spacing, fewest)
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
