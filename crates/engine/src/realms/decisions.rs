//! Turns what the user fixed, which names things by ID, into decisions by index.

use std::collections::{BTreeMap, HashMap};

use super::growth::{Decisions, OverlordRule};
use super::provinces::{FixedSeats, ProvincePlan};
use super::{OverlordChoice, RealmEdits};

/// Turns the ids of the user's province decisions into city indices. Fixed provincial capitals and
/// fixed realm capitals anchor provinces.
pub(super) fn fixed_seats(edits: &RealmEdits) -> FixedSeats {
    let index_of: HashMap<u32, usize> = edits.cities.iter().map(|c| c.id).zip(0..).collect();
    let city = |id: u32| index_of.get(&id).copied();
    let mut seats = Vec::new();
    for prov in &edits.provinces {
        if let Some(c) = city(prov.capital)
            && !seats.contains(&c)
        {
            seats.push(c);
        }
    }
    for realm in &edits.realms {
        if let Some(c) = city(realm.capital)
            && !seats.contains(&c)
        {
            seats.push(c);
        }
    }
    let seat_of: HashMap<u32, usize> = edits
        .provinces
        .iter()
        .filter_map(|p| Some((p.id, city(p.capital)?)))
        .collect();
    let members = edits
        .city_provinces
        .iter()
        .filter_map(|(&c, p)| Some((city(c)?, *seat_of.get(p)?)))
        .collect();
    let closed = edits
        .province_realms
        .iter()
        .filter(|(_, realm)| realm.is_some_and(|id| edits.locked.contains(&id)))
        .filter_map(|(p, _)| seat_of.get(p).copied())
        .collect();
    FixedSeats {
        seats,
        members,
        closed,
    }
}

/// Turns the ids of the user's realm decisions into province and realm indices.
pub(super) fn decide(edits: &RealmEdits, plan: &ProvincePlan) -> Decisions {
    let city = |id: u32| edits.cities.iter().position(|c| c.id == id);
    let mut decisions = Decisions::default();
    let mut realm_ids = Vec::new();
    let mut fixed_realm_list = Vec::new();
    for realm in &edits.realms {
        if let Some(c) = city(realm.capital) {
            let prov = plan.province_of_city[c];
            decisions.capitals.push(prov);
            decisions.closed.push(edits.locked.contains(&realm.id));
            realm_ids.push(realm.id);
            fixed_realm_list.push(realm);
        }
    }
    for realm in fixed_realm_list {
        let rule = match realm.overlord {
            OverlordChoice::Auto => OverlordRule::Auto,
            OverlordChoice::Independent => OverlordRule::Independent,
            OverlordChoice::VassalOf(id) => realm_ids
                .iter()
                .position(|&r| r == id)
                .map_or(OverlordRule::Auto, OverlordRule::VassalOf),
        };
        decisions.overlords.push(rule);
    }
    let mut fixed_prov_index = BTreeMap::new();
    for prov in &edits.provinces {
        if let Some(c) = city(prov.capital) {
            fixed_prov_index.insert(prov.id, plan.province_of_city[c]);
        }
    }
    for (&prov_id, realm) in &edits.province_realms {
        let realm = realm.and_then(|id| realm_ids.iter().position(|&r| r == id));
        if let Some(&prov_idx) = fixed_prov_index.get(&prov_id) {
            decisions.provinces.insert(prov_idx, realm);
        }
    }
    decisions
}
