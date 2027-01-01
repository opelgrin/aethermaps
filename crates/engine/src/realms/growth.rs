//! Grows realms from their capitals, one whole province at a time, then lets dominant empires draw
//! exposed small neighbours into vassalage.

use std::collections::{BTreeMap, BTreeSet};

use crate::math::cell_u32;
use crate::noise::SphericalNoise;

use super::RealmSettings;
use super::grid::great_circle_km;
use super::neighbors::{Borders, Link, Neighbor, join_neighbors};
use super::shortest::shorten_days;
use super::travel::NOBODY;

/// Speed (`km/day`) across borders that no route crosses.
const WILD_KM_PER_DAY: f64 = 15.0;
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
/// Maximum provinces for a realm to become a vassal across the sea.
const MAX_MARITIME_VASSAL_PROVINCES: usize = 2;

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

pub(super) struct Realms {
    /// Province index of the capital of each realm.
    pub(super) capitals: Vec<usize>,
    /// Realm index of each province, or [`NOBODY`].
    pub(super) realm_of: Vec<u32>,
    /// Overlord realm index of each realm, if vassal.
    pub(super) overlord_of: Vec<Option<usize>>,
}

pub(super) fn grow(
    territories: &[Territory],
    borders: &Borders,
    links: &[Link],
    settings: &RealmSettings,
    decisions: &Decisions,
) -> Realms {
    let units: Vec<[f64; 3]> = territories.iter().map(|t| t.unit).collect();
    let neighbors = join_neighbors(&units, borders, links, WILD_KM_PER_DAY, f64::INFINITY);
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
    let reach = reach_of_capitals(territories, &realms.capitals, decisions);
    let mut pinned_by_realm: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (&province, &realm) in &decisions.provinces {
        if let Some(realm) = realm.filter(|_| realms.realm_of[province] == NOBODY) {
            realms.realm_of[province] = cell_u32(realm);
            if reach[realm].is_some() {
                pinned_by_realm.entry(realm).or_default().push(province);
            }
        }
    }
    for (realm, provinces) in pinned_by_realm {
        let dist = province_distances(realms.capitals[realm], &neighbors, f64::INFINITY);
        for province in provinces {
            days[province] = dist[province];
        }
    }
    let wilderness = f64::from(settings.wilderness.clamp(0.0, 1.0));
    let total_km2: f64 = territories.iter().map(|t| t.area_km2).sum();
    let limit_km2 = (1.0 - wilderness) * total_km2;
    let ruled = territories.iter().zip(&realms.realm_of);
    let mut claimed_km2: f64 = ruled
        .filter(|&(_, &realm)| realm != NOBODY)
        .map(|(t, _)| t.area_km2)
        .sum();
    let open: Vec<usize> = (0..territories.len())
        .filter(|province| !decisions.provinces.contains_key(province))
        .collect();
    while let Some(claim) = easiest_claim(
        open.iter().copied(),
        territories,
        &neighbors,
        &realms,
        &days,
        &reach,
    ) {
        claimed_km2 += territories[claim.province].area_km2;
        if wilderness > 0.0 && claimed_km2 > limit_km2 {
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
                if realms.realm_of[n.index] == NOBODY {
                    stack.push(n.index);
                } else {
                    touches_realm = true;
                }
            }
        }
        if pocket.len() > MAX_HOLE_PROVINCES || touches_frontier || has_fixed || !touches_realm {
            continue;
        }
        while let Some(claim) = easiest_claim(
            pocket.iter().copied(),
            territories,
            neighbors,
            realms,
            days,
            reach,
        ) {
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

    let contacts = Contacts::new(neighbors, &realms.realm_of, count);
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
            let days = cap_days[o][realms.capitals[v]];
            if o == v
                || realms.overlord_of[o].is_some()
                || prov_count[o] < MIN_EMPIRE_PROVINCES
                || pop[o] < VASSAL_POWER_RATIO * pop[v]
                || days > MAX_VASSAL_CAPITAL_DAYS
                || !contacts.is_exposed(v, o, days, prov_count[v])
            {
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

/// Where realms meet.
struct Contacts {
    /// Common land border (`km`) of each pair of realms, in both orders.
    shared_km: BTreeMap<(usize, usize), f64>,
    /// Land border (`km`) of each realm with all others.
    total_km: Vec<f64>,
    /// Pairs that a sea route joins, in both orders.
    by_sea: BTreeSet<(usize, usize)>,
}

impl Contacts {
    fn new(neighbors: &[Vec<Neighbor>], realm_of: &[u32], realms: usize) -> Self {
        let mut contacts = Self {
            shared_km: BTreeMap::new(),
            total_km: vec![0.0; realms],
            by_sea: BTreeSet::new(),
        };
        for (near, &a) in neighbors.iter().zip(realm_of) {
            for n in near {
                let b = realm_of[n.index];
                if a == NOBODY || b == NOBODY || a == b {
                    continue;
                }
                let (a, b) = (a as usize, b as usize);
                if n.border_km > 0.0 {
                    *contacts.shared_km.entry((a, b)).or_default() += n.border_km;
                    contacts.total_km[a] += n.border_km;
                } else {
                    contacts.by_sea.insert((a, b));
                }
            }
        }
        contacts
    }

    /// Whether `realm`, with this number of provinces, lies open to an `empire` whose capital is
    /// `days` from its own.
    fn is_exposed(&self, realm: usize, empire: usize, days: f64, provinces: usize) -> bool {
        let pair = (realm, empire);
        let border_km = self.shared_km.get(&pair).copied().unwrap_or(0.0);
        let total_km = self.total_km[realm];
        let by_land = total_km > 0.0 && border_km >= VASSAL_BORDER_SHARE * total_km;
        let by_sea = self.by_sea.contains(&pair)
            && provinces <= MAX_MARITIME_VASSAL_PROVINCES
            && days <= MAX_MARITIME_VASSAL_DAYS;
        by_land || by_sea
    }
}

/// Index of the realm at the top of each realm's chain of overlords, or of itself. Overlords never
/// form a cycle, but a damaged project must not hang the app.
pub(super) fn sovereigns(count: usize, overlord_of: impl Fn(usize) -> Option<usize>) -> Vec<usize> {
    let top = |realm: usize| {
        std::iter::successors(Some(realm), |&r| overlord_of(r))
            .take(count)
            .last()
            .unwrap_or(realm)
    };
    (0..count).map(top).collect()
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

/// Days from `start` to every province within `limit_days`, infinite to all others.
fn province_distances(start: usize, neighbors: &[Vec<Neighbor>], limit_days: f64) -> Vec<f64> {
    let mut dist = vec![f64::INFINITY; neighbors.len()];
    shorten_days(start, None, limit_days, &mut dist, |p| {
        neighbors[p].iter().map(|n| (n.index, n.days))
    });
    dist
}

/// The cheapest claim of any realm to one of `provinces` that nobody rules.
fn easiest_claim(
    provinces: impl IntoIterator<Item = usize>,
    territories: &[Territory],
    neighbors: &[Vec<Neighbor>],
    realms: &Realms,
    days: &[f64],
    reach: &[Option<f64>],
) -> Option<Claim> {
    let mut best: Option<(f64, Claim)> = None;
    for province in provinces {
        if realms.realm_of[province] != NOBODY {
            continue;
        }
        for (realm, way_days) in offers_for(&neighbors[province], &realms.realm_of, days) {
            if !way_days.is_finite() {
                continue;
            }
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
    for n in neighbors.iter().filter(|n| realm_of[n.index] != NOBODY) {
        *common_km.entry(realm_of[n.index] as usize).or_default() += n.border_km;
    }
    let mut offers = BTreeMap::new();
    for n in neighbors.iter().filter(|n| realm_of[n.index] != NOBODY) {
        let realm = realm_of[n.index] as usize;
        let compact = common_km[&realm] / around_km.max(1.0);
        let last = n.days * (1.0 - TRADE_BONUS * n.trade) * (1.0 - COMPACT_BONUS * compact);
        let way = days[n.index] + last;
        let slot = offers.entry(realm).or_insert(way);
        *slot = slot.min(way);
    }
    offers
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
    let mut is_capital = vec![false; territories.len()];
    for &c in &decisions.capitals {
        is_capital[c] = true;
    }
    let mut order: Vec<usize> = (0..territories.len())
        .filter(|&prov| !decisions.provinces.contains_key(&prov) && !is_capital[prov])
        .collect();
    order.sort_unstable_by(|&a, &b| worth[b].total_cmp(&worth[a]).then(a.cmp(&b)));
    let land_km2: f64 = territories.iter().map(|t| t.area_km2).sum();
    let mut spacing_km = CAPITAL_SPACING * (land_km2 / count.max(1) as f64).sqrt();
    let target = count.min(capitals.len() + order.len());
    while capitals.len() < target && spacing_km > 1.0 {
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

#[cfg(test)]
mod tests {
    use super::super::neighbors::chain;
    use super::*;

    fn territory(lon_deg: f64, area_km2: f64) -> Territory {
        let (s, c) = lon_deg.to_radians().sin_cos();
        Territory {
            unit: [c, s, 0.0],
            city_population: 100_000.0,
            population: 100_000.0,
            area_km2,
            frontier: true,
        }
    }

    fn settings(realms: Option<u32>, wilderness: f32) -> RealmSettings {
        RealmSettings {
            realms,
            wilderness,
            ..RealmSettings::default()
        }
    }

    #[test]
    fn capital_distances_pass_through_days_that_round_up() {
        // 0.1 is larger as `f32` than as `f64`.
        let dist = province_distances(0, &chain(4, 0.1), 0.25);
        assert_eq!(dist, [0.0, 0.1, 0.2, f64::INFINITY]);
    }

    #[test]
    fn fixed_capitals_do_not_crowd_out_new_realms() {
        let territories: Vec<Territory> = (0..5)
            .map(|i| territory(f64::from(i) * 15.0, 100.0))
            .collect();
        let decisions = Decisions {
            capitals: vec![0, 1, 2],
            provinces: [(0, Some(0)), (1, Some(1)), (2, Some(2))]
                .into_iter()
                .collect(),
            closed: vec![true, true, true],
            ..Decisions::default()
        };
        let capitals = choose_capitals(&territories, &settings(Some(5), 0.0), &decisions);
        assert_eq!(capitals.len(), 5);
        assert_eq!(&capitals[..3], &[0, 1, 2]);

        // Fixed but unlocked capitals are not in `decisions.provinces`; they must not be counted
        // as extra eligible provinces either.
        let unlocked = Decisions {
            capitals: vec![0, 1, 2],
            ..Decisions::default()
        };
        let capitals = choose_capitals(&territories, &settings(Some(5), 0.0), &unlocked);
        assert_eq!(capitals.len(), 5);
        let unique: BTreeSet<usize> = capitals.iter().copied().collect();
        assert_eq!(unique.len(), 5);
    }

    #[test]
    fn wilderness_zero_claims_all_reachable_provinces_despite_rounding() {
        // Summing in index order yields `1e16` (`(1e16 + 1.0) + 1.0 == 1e16`), while claiming the
        // two `1.0` provinces before `1e16` rounds up to `1e16 + 2.0 > limit_km2`.
        let territories = vec![
            Territory {
                city_population: 500_000.0,
                ..territory(0.0, 1.0)
            },
            territory(2.0, 1.0),
            territory(4.0, 1.0e16),
        ];
        let mut borders = Borders::new();
        borders.insert((0, 1), 100.0);
        borders.insert((1, 2), 100.0);
        let decisions = Decisions {
            capitals: vec![0],
            keep_only_capitals: true,
            ..Decisions::default()
        };
        let realms = grow(
            &territories,
            &borders,
            &[],
            &settings(Some(1), 0.0),
            &decisions,
        );
        assert_eq!(realms.realm_of, [0, 0, 0]);
    }

    #[test]
    fn pinned_provinces_keep_distance_from_capital_and_exclaves_do_not_grow() {
        // Provinces 0-1-2-3 in a line; 4-5 is a disconnected island.
        let territories = vec![
            territory(0.0, 100.0),
            territory(5.0, 100.0),
            territory(10.0, 100.0),
            territory(15.0, 100.0),
            territory(40.0, 100.0),
            territory(42.0, 100.0),
        ];
        let mut borders = Borders::new();
        borders.insert((0, 1), 100.0);
        borders.insert((1, 2), 100.0);
        borders.insert((2, 3), 100.0);
        borders.insert((4, 5), 100.0);
        // Set travel days explicitly via links (sea/road links override wild time when shorter).
        let links = vec![
            Link {
                ends: [0, 1],
                days: 25.0,
                traffic: 0.0,
                is_sea: false,
            },
            Link {
                ends: [1, 2],
                days: 5.0,
                traffic: 0.0,
                is_sea: false,
            },
            Link {
                ends: [2, 3],
                days: 8.0,
                traffic: 0.0,
                is_sea: false,
            },
        ];
        let decisions = Decisions {
            capitals: vec![0, 3],
            provinces: [(1, Some(0)), (4, Some(0))].into_iter().collect(),
            keep_only_capitals: true,
            ..Decisions::default()
        };
        let realms = grow(
            &territories,
            &borders,
            &links,
            &settings(Some(2), 0.0),
            &decisions,
        );
        // Realm 1 (8 days from 3) beats realm 0 (~30 days via pinned province 1).
        assert_eq!(realms.realm_of[2], 1);
        // Unreachable pinned exclave 4 stays pinned to realm 0, but does not absorb 5.
        assert_eq!(realms.realm_of[4], 0);
        assert_eq!(realms.realm_of[5], NOBODY);
    }
}
