//! Grows realms from their capitals, one whole province at a time, then lets dominant empires draw
//! exposed small neighbours into vassalage.

use std::collections::BTreeMap;

use crate::d8::FloodQueue;
use crate::grid::to_f32;
use crate::math::cell_u32;
use crate::noise::SphericalNoise;

use super::RealmSettings;
use super::grid::great_circle_km;
use super::travel::NOBODY;

/// Provinces for each realm when their number is not set.
const PROVINCES_PER_REALM: usize = 8;
/// Most realms without a wish of the user.
const MOST_REALMS: usize = 250;
/// Days of travel that the harshest province seems farther away than it is.
const HARSH_DAYS: f64 = 12.0;
/// Density (`people/km²`) at which half of this delay remains.
const HARSH_DENSITY: f64 = 3.0;
/// How strongly the reach of a realm grows with its capital.
const CAPITAL_REACH: f64 = 0.35;
/// Largest part of the way that strong trade and a long common border save.
const TRADE_BONUS: f64 = 0.35;
const COMPACT_BONUS: f64 = 0.4;
/// Capitals keep this share of the distance that would spread them evenly.
const CAPITAL_SPACING: f64 = 0.8;
/// How much the seed changes the choice of capitals.
const CHANCE: f64 = 0.6;
const CHANCE_SALT: u64 = 0x6361_7069;
/// Largest enclosed pocket of unclaimed provinces absorbed into surrounding realms.
const MAX_HOLE_PROVINCES: usize = 3;

/// Minimum provinces for a realm to act as an imperial overlord.
const MIN_EMPIRE_PROVINCES: usize = 6;
/// Maximum provinces for a realm to naturally become a vassal.
const MAX_VASSAL_PROVINCES: usize = 4;
/// Minimum population ratio (`overlord / vassal`) for natural vassalage.
const VASSAL_POWER_RATIO: f64 = 2.5;
/// Share of a land-bordering realm's perimeter an adjacent empire must hold to draw it in.
const VASSAL_BORDER_SHARE: f64 = 0.25;
/// Longest capital-to-capital travel (`days`) for an empire to hold a land or maritime vassal.
const MAX_VASSAL_CAPITAL_DAYS: f64 = 35.0;
const MAX_MARITIME_VASSAL_DAYS: f64 = 25.0;

/// What realms need to know about a province.
#[derive(Debug, Clone)]
pub(super) struct Territory {
    pub(super) unit: [f64; 3],
    pub(super) city_population: f64,
    pub(super) population: f64,
    pub(super) area_km2: f64,
    /// Whether this province borders unprovinced wilderness land.
    pub(super) frontier: bool,
}

/// Trade and travel link between two distinct provinces.
#[derive(Debug, Clone, Copy)]
pub(super) struct ProvinceLink {
    pub(super) provinces: [usize; 2],
    pub(super) days: f64,
    pub(super) traffic: f64,
    pub(super) is_sea: bool,
}

/// Fixed overlord rule for a fixed realm, by realm index.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum OverlordRule {
    #[default]
    Auto,
    Independent,
    VassalOf(usize),
}

/// What the user decided about realms, by index of province and realm.
#[derive(Debug, Clone, Default)]
pub(super) struct Decisions {
    /// Province index of the capital of each fixed realm.
    pub(super) capitals: Vec<usize>,
    /// Provinces pinned to one of these realms, or to none.
    pub(super) provinces: BTreeMap<usize, Option<usize>>,
    /// Fixed overlord rule for each fixed realm.
    pub(super) overlords: Vec<OverlordRule>,
    /// Which of the fixed realms take no other provinces than those pinned to them.
    pub(super) closed: Vec<bool>,
    /// When `true`, keep only `capitals` and do not choose additional realms.
    pub(super) keep_only_capitals: bool,
}

/// Neighbouring territories with the length of their common border (`km`).
pub(super) type Borders = BTreeMap<(u32, u32), f64>;

pub(super) struct Realms {
    /// Province index of the capital of each realm.
    pub(super) capitals: Vec<usize>,
    /// Realm index of each province, or [`NOBODY`].
    pub(super) realm_of: Vec<u32>,
    /// Overlord realm index of each realm, if vassal.
    pub(super) overlord_of: Vec<Option<usize>>,
}

struct Neighbor {
    province: usize,
    border_km: f64,
    days: f64,
    /// Trade between the two provinces, from 0 to 1.
    trade: f64,
}

pub(super) fn grow(
    territories: &[Territory],
    borders: &Borders,
    links: &[ProvinceLink],
    settings: &RealmSettings,
    decisions: &Decisions,
) -> Realms {
    let neighbors = find_neighbors(territories, borders, links);
    let capitals = choose_capitals(territories, settings, decisions);
    let mut realms = Realms {
        realm_of: vec![NOBODY; territories.len()],
        overlord_of: vec![None; capitals.len()],
        capitals,
    };
    let mut days = vec![0.0; territories.len()];
    for (realm, &capital) in realms.capitals.iter().enumerate() {
        realms.realm_of[capital] = cell_u32(realm);
    }
    for (&province, &realm) in &decisions.provinces {
        if let Some(realm) = realm.filter(|_| realms.realm_of[province] == NOBODY) {
            realms.realm_of[province] = cell_u32(realm);
        }
    }
    let total_km2: f64 = territories.iter().map(|t| t.area_km2).sum();
    let limit_km2 = (1.0 - f64::from(settings.wilderness.clamp(0.0, 1.0))) * total_km2;
    let ruled = territories.iter().zip(&realms.realm_of);
    let mut claimed_km2: f64 = ruled
        .filter(|&(_, &realm)| realm != NOBODY)
        .map(|(t, _)| t.area_km2)
        .sum();
    let reach = reach_of_capitals(territories, &realms.capitals, decisions);
    while let Some(claim) =
        easiest_claim(territories, &neighbors, &realms, &days, &reach, decisions)
    {
        claimed_km2 += territories[claim.province].area_km2;
        if claimed_km2 > limit_km2 {
            break;
        }
        days[claim.province] = claim.days;
        realms.realm_of[claim.province] = cell_u32(claim.realm);
    }
    close_interior_holes(
        territories,
        &neighbors,
        &mut realms,
        &mut days,
        &reach,
        decisions,
    );
    assign_overlords(territories, &neighbors, &mut realms, decisions);
    realms
}

/// Absorbs small unclaimed pockets that are completely surrounded by claimed realms and do not
/// touch unprovinced wilderness, leaving outer frontiers intact.
fn close_interior_holes(
    territories: &[Territory],
    neighbors: &[Vec<Neighbor>],
    realms: &mut Realms,
    days: &mut [f64],
    reach: &[Option<f64>],
    decisions: &Decisions,
) {
    let mut seen = vec![false; territories.len()];
    for start in 0..territories.len() {
        if seen[start] || realms.realm_of[start] != NOBODY {
            continue;
        }
        let mut stack = vec![start];
        let mut pocket = Vec::new();
        let mut touches_frontier = false;
        let mut has_fixed = false;
        let mut touches_realm = false;
        while let Some(p) = stack.pop() {
            if std::mem::replace(&mut seen[p], true) {
                continue;
            }
            pocket.push(p);
            touches_frontier |= territories[p].frontier;
            has_fixed |= decisions.provinces.contains_key(&p);
            for n in neighbors[p].iter().filter(|n| n.border_km > 0.0) {
                if realms.realm_of[n.province] == NOBODY {
                    stack.push(n.province);
                } else {
                    touches_realm = true;
                }
            }
        }
        if pocket.len() > MAX_HOLE_PROVINCES || touches_frontier || has_fixed || !touches_realm {
            continue;
        }
        while let Some(claim) =
            easiest_claim_in(&pocket, territories, neighbors, realms, days, reach)
        {
            days[claim.province] = claim.days;
            realms.realm_of[claim.province] = cell_u32(claim.realm);
        }
    }
}

/// Assigns user-fixed overlords (rejecting cycles), then lets dominant empires draw exposed small
/// neighbours into vassalage.
fn assign_overlords(
    territories: &[Territory],
    neighbors: &[Vec<Neighbor>],
    realms: &mut Realms,
    decisions: &Decisions,
) {
    let count = realms.capitals.len();
    for (r, &rule) in decisions.overlords.iter().enumerate() {
        if let OverlordRule::VassalOf(overlord) = rule
            && overlord < count
            && !creates_cycle(&realms.overlord_of, r, overlord)
        {
            realms.overlord_of[r] = Some(overlord);
        }
    }
    let mut prov_count = vec![0_usize; count];
    let mut pop = vec![0.0_f64; count];
    for (p, &r) in realms.realm_of.iter().enumerate() {
        if r != NOBODY {
            prov_count[r as usize] += 1;
            pop[r as usize] += territories[p].population;
        }
    }
    let mut has_vassals = vec![false; count];
    for overlord in realms.overlord_of.iter().flatten() {
        has_vassals[*overlord] = true;
    }

    // Realm-to-realm land border lengths (`km`) and sea connectivity.
    let mut shared_km: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    let mut sea_linked: BTreeMap<(usize, usize), bool> = BTreeMap::new();
    let mut total_border_km = vec![0.0_f64; count];
    for (p, near) in neighbors.iter().enumerate() {
        let ra = realms.realm_of[p];
        if ra == NOBODY {
            continue;
        }
        let ra = ra as usize;
        for n in near {
            let rb = realms.realm_of[n.province];
            if rb == NOBODY || rb as usize == ra {
                continue;
            }
            let rb = rb as usize;
            if n.border_km > 0.0 {
                *shared_km.entry((ra, rb)).or_default() += n.border_km;
                total_border_km[ra] += n.border_km;
            } else {
                sea_linked.insert((ra, rb), true);
            }
        }
    }

    let cap_days: Vec<Vec<f64>> = realms
        .capitals
        .iter()
        .map(|&cap| province_distances(cap, neighbors, MAX_VASSAL_CAPITAL_DAYS))
        .collect();

    for v in 0..count {
        let fixed = decisions
            .overlords
            .get(v)
            .copied()
            .unwrap_or(OverlordRule::Auto);
        if fixed != OverlordRule::Auto
            || realms.overlord_of[v].is_some()
            || has_vassals[v]
            || prov_count[v] == 0
            || prov_count[v] > MAX_VASSAL_PROVINCES
        {
            continue;
        }
        let mut best: Option<(f64, usize)> = None;
        for o in 0..count {
            if o == v
                || realms.overlord_of[o].is_some()
                || prov_count[o] < MIN_EMPIRE_PROVINCES
                || pop[o] < VASSAL_POWER_RATIO * pop[v]
            {
                continue;
            }
            let days = cap_days[o][realms.capitals[v]];
            if days > MAX_VASSAL_CAPITAL_DAYS {
                continue;
            }
            let border = shared_km.get(&(v, o)).copied().unwrap_or(0.0);
            let sea = sea_linked.contains_key(&(v, o));
            let exposed_land =
                total_border_km[v] > 0.0 && border >= VASSAL_BORDER_SHARE * total_border_km[v];
            let exposed_sea = sea && prov_count[v] <= 2 && days <= MAX_MARITIME_VASSAL_DAYS;
            if !exposed_land && !exposed_sea {
                continue;
            }
            let pull = pop[o] / (1.0 + days);
            if best.as_ref().is_none_or(|&(top, _)| pull > top) {
                best = Some((pull, o));
            }
        }
        if let Some((_, overlord)) = best {
            realms.overlord_of[v] = Some(overlord);
            has_vassals[overlord] = true;
        }
    }
}

const fn creates_cycle(overlord_of: &[Option<usize>], vassal: usize, mut candidate: usize) -> bool {
    let mut steps = 0;
    while steps <= overlord_of.len() {
        if candidate == vassal {
            return true;
        }
        let Some(next) = overlord_of[candidate] else {
            return false;
        };
        candidate = next;
        steps += 1;
    }
    true
}

fn province_distances(start: usize, neighbors: &[Vec<Neighbor>], limit_days: f64) -> Vec<f64> {
    let mut dist = vec![f64::INFINITY; neighbors.len()];
    let mut queue = FloodQueue::default();
    dist[start] = 0.0;
    queue.push(0.0, cell_u32(start));
    while let Some((d, node)) = queue.pop() {
        let p = node as usize;
        let d = f64::from(d);
        if d > dist[p] {
            continue;
        }
        for n in &neighbors[p] {
            let next = d + n.days;
            if next <= limit_days && next < dist[n.province] {
                dist[n.province] = next;
                queue.push(to_f32(next), cell_u32(n.province));
            }
        }
    }
    dist
}

fn easiest_claim_in(
    provinces: &[usize],
    territories: &[Territory],
    neighbors: &[Vec<Neighbor>],
    realms: &Realms,
    days: &[f64],
    reach: &[Option<f64>],
) -> Option<Claim> {
    let mut best: Option<(f64, Claim)> = None;
    for &province in provinces {
        if realms.realm_of[province] != NOBODY {
            continue;
        }
        for (realm, way_days) in offers_for(&neighbors[province], &realms.realm_of, days) {
            let Some(reach) = reach[realm] else { continue };
            let cost = (way_days + harshness(&territories[province])) / reach;
            if best.as_ref().is_none_or(|(least, _)| cost < *least) {
                best = Some((
                    cost,
                    Claim {
                        province,
                        realm,
                        days: way_days,
                    },
                ));
            }
        }
    }
    best.map(|(_, claim)| claim)
}

/// A province that a realm could take next.
struct Claim {
    province: usize,
    realm: usize,
    /// Days from the capital.
    days: f64,
}

fn easiest_claim(
    territories: &[Territory],
    neighbors: &[Vec<Neighbor>],
    realms: &Realms,
    days: &[f64],
    reach: &[Option<f64>],
    decisions: &Decisions,
) -> Option<Claim> {
    let mut best: Option<(f64, Claim)> = None;
    for (province, near) in neighbors.iter().enumerate() {
        if realms.realm_of[province] != NOBODY || decisions.provinces.contains_key(&province) {
            continue;
        }
        for (realm, way_days) in offers_for(near, &realms.realm_of, days) {
            let Some(reach) = reach[realm] else { continue };
            let cost = (way_days + harshness(&territories[province])) / reach;
            if best.as_ref().is_none_or(|(least, _)| cost < *least) {
                let claim = Claim {
                    province,
                    realm,
                    days: way_days,
                };
                best = Some((cost, claim));
            }
        }
    }
    best.map(|(_, claim)| claim)
}

/// How much farther each realm reaches than one with an average province as its capital, or `None`
/// for realms that take no more provinces.
fn reach_of_capitals(
    territories: &[Territory],
    capitals: &[usize],
    decisions: &Decisions,
) -> Vec<Option<f64>> {
    let total: f64 = territories.iter().map(|t| t.city_population).sum();
    let typical = (total / territories.len().max(1) as f64).max(1.0);
    capitals
        .iter()
        .enumerate()
        .map(|(realm, &c)| {
            let is_closed = decisions.closed.get(realm).copied().unwrap_or(false);
            let reach = (territories[c].city_population / typical).powf(CAPITAL_REACH);
            (!is_closed).then_some(reach.clamp(0.6, 2.0))
        })
        .collect()
}

/// Days that poor land adds to the way there.
fn harshness(territory: &Territory) -> f64 {
    let density = territory.population / territory.area_km2.max(1.0);
    HARSH_DAYS / (1.0 + density / HARSH_DENSITY)
}

/// Realms next to `province`, with the days from their capital. Trade and a long common border
/// make the last part of the way shorter.
fn offers_for(neighbors: &[Neighbor], realm_of: &[u32], days: &[f64]) -> BTreeMap<usize, f64> {
    let around_km: f64 = neighbors.iter().map(|n| n.border_km).sum();
    let mut common_km: BTreeMap<usize, f64> = BTreeMap::new();
    for n in neighbors.iter().filter(|n| realm_of[n.province] != NOBODY) {
        *common_km.entry(realm_of[n.province] as usize).or_default() += n.border_km;
    }
    let mut offers = BTreeMap::new();
    for n in neighbors.iter().filter(|n| realm_of[n.province] != NOBODY) {
        let realm = realm_of[n.province] as usize;
        let compact = common_km[&realm] / around_km.max(1.0);
        let last = n.days * (1.0 - TRADE_BONUS * n.trade) * (1.0 - COMPACT_BONUS * compact);
        let way = days[n.province] + last;
        let slot = offers.entry(realm).or_insert(way);
        *slot = slot.min(way);
    }
    offers
}

/// Provinces that touch by land, or that a sea route joins.
fn find_neighbors(
    territories: &[Territory],
    borders: &Borders,
    links: &[ProvinceLink],
) -> Vec<Vec<Neighbor>> {
    /// Speed (`km/day`) across borders that no route crosses.
    const WILD_KM_PER_DAY: f64 = 15.0;
    let mut traffic: Vec<f64> = links.iter().map(|l| l.traffic).collect();
    traffic.sort_unstable_by(f64::total_cmp);
    let typical = traffic.get(traffic.len() / 2).copied().unwrap_or(1.0);
    let mut joined: BTreeMap<(usize, usize), (f64, f64, f64)> = BTreeMap::new();
    for (&(a, b), &km) in borders {
        let (a, b) = (a as usize, b as usize);
        let apart_km = great_circle_km(territories[a].unit, territories[b].unit);
        joined.insert((a, b), (km, apart_km / WILD_KM_PER_DAY, 0.0));
    }
    for link in links {
        let trade = link.traffic / (link.traffic + typical.max(f64::MIN_POSITIVE));
        let pair = (link.provinces[0], link.provinces[1]);
        if !link.is_sea && !joined.contains_key(&pair) {
            // The way leads through land that belongs to nobody.
            continue;
        }
        let slot = joined.entry(pair).or_insert((0.0, link.days, trade));
        slot.1 = slot.1.min(link.days);
        slot.2 = slot.2.max(trade);
    }
    let mut neighbors: Vec<Vec<Neighbor>> = Vec::new();
    neighbors.resize_with(territories.len(), Vec::new);
    for ((a, b), (border_km, days, trade)) in joined {
        for (from, to) in [(a, b), (b, a)] {
            neighbors[from].push(Neighbor {
                province: to,
                border_km,
                days,
                trade,
            });
        }
    }
    neighbors
}

/// Large provincial capitals far from one another. The user's capitals come first.
fn choose_capitals(
    territories: &[Territory],
    settings: &RealmSettings,
    decisions: &Decisions,
) -> Vec<usize> {
    let count = settings
        .realms
        .map_or_else(|| default_count(territories.len()), |n| n as usize);
    let mut capitals = decisions.capitals.clone();
    if decisions.keep_only_capitals {
        return capitals;
    }
    let chance = SphericalNoise::new(settings.seed ^ CHANCE_SALT);
    let worth: Vec<f64> = territories
        .iter()
        .map(|t| {
            let luck = chance.sample_3d(9.0 * t.unit[0], 9.0 * t.unit[1], 9.0 * t.unit[2]);
            t.city_population * (CHANCE * 2.0 * luck).exp()
        })
        .collect();
    let mut order: Vec<usize> = (0..territories.len())
        .filter(|prov| !decisions.provinces.contains_key(prov))
        .collect();
    order.sort_unstable_by(|&a, &b| worth[b].total_cmp(&worth[a]).then(a.cmp(&b)));
    let land_km2: f64 = territories.iter().map(|t| t.area_km2).sum();
    let mut spacing_km = CAPITAL_SPACING * (land_km2 / count.max(1) as f64).sqrt();
    while capitals.len() < count.min(order.len()) && spacing_km > 1.0 {
        for &prov in &order {
            let unit = territories[prov].unit;
            let apart = capitals
                .iter()
                .all(|&c| great_circle_km(territories[c].unit, unit) >= spacing_km);
            if apart && capitals.len() < count {
                capitals.push(prov);
            }
        }
        spacing_km *= 0.8;
    }
    capitals
}

fn default_count(provinces: usize) -> usize {
    provinces
        .div_ceil(PROVINCES_PER_REALM)
        .clamp(1, MOST_REALMS)
}
