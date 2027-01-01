//! What the user changes on a political map, and what stays of it.

use std::collections::{HashMap, HashSet};

use super::tests::simulated_archipelago;
use super::*;
use crate::climate::{NoopObserver, SimConfig};
use crate::realms::{City, MAX_NAME_CHARS, Province, Realm};
use crate::terrain::SyntheticWorldKind;

/// A world with enough cities to rearrange.
fn world() -> WorldState {
    let mut state = simulated_archipelago();
    state.generate_realms(settings(1), None).expect("generate");
    state
}

fn settings(seed: u64) -> RealmSettings {
    RealmSettings {
        seed,
        city_spacing_days: 4.0,
        ..RealmSettings::default()
    }
}

fn map(state: &WorldState) -> &SavedRealms {
    state.realms().expect("a political map")
}

fn city(map: &SavedRealms, id: u32) -> &City {
    map.cities.iter().find(|c| c.id == id).expect("city")
}

fn province(map: &SavedRealms, id: u32) -> &Province {
    map.provinces.iter().find(|p| p.id == id).expect("province")
}

fn realm(map: &SavedRealms, id: u32) -> &Realm {
    map.realms.iter().find(|r| r.id == id).expect("realm")
}

/// Id of a city that governs nothing, and lies in a realm.
fn common_city(map: &SavedRealms) -> u32 {
    let is_common = |c: &&City| {
        let home = province(map, c.province);
        home.capital != c.id && home.realm.is_some()
    };
    map.cities.iter().find(is_common).expect("common city").id
}

/// Id of the realm with the most provinces.
fn large_realm(map: &SavedRealms) -> u32 {
    let count = |r: &&Realm| provinces_of(map, r.id).len();
    map.realms.iter().max_by_key(count).expect("realm").id
}

fn provinces_of(map: &SavedRealms, realm: u32) -> HashSet<u32> {
    let ruled = map.provinces.iter().filter(|p| p.realm == Some(realm));
    ruled.map(|p| p.id).collect()
}

fn cities_of(map: &SavedRealms, realm: u32) -> HashMap<u32, (String, u32)> {
    let ruled = provinces_of(map, realm);
    let cities = map.cities.iter().filter(|c| ruled.contains(&c.province));
    cities
        .map(|c| (c.id, (c.name.clone(), c.province)))
        .collect()
}

/// A dry place (`deg`) without a city near it, inside a province or outside of all.
fn free_place(state: &WorldState, is_ruled: bool) -> (f64, f64) {
    let map = map(state);
    let finder = map.finder();
    let is_free = |&(lat, lon): &(f64, f64)| {
        let is_near = |c: &City| (c.lat_deg - lat).abs() < 3.0 && (c.lon_deg - lon).abs() < 3.0;
        state.is_dry(lat, lon)
            && finder.at(lat, lon).is_some() == is_ruled
            && !map.cities.iter().any(is_near)
    };
    let row = |y: i32| (-179..180).map(move |x| (f64::from(y), f64::from(x)));
    let mut places = (-80..=80).flat_map(row);
    places.find(is_free).expect("a free place")
}

/// Everything on the map refers to something on the map, and who governs also belongs.
fn check(map: &SavedRealms) {
    let ids = |all: Vec<u32>| {
        let count = all.len();
        let ids: HashSet<u32> = all.into_iter().collect();
        assert_eq!(ids.len(), count, "ids are unique");
        ids
    };
    let cities = ids(map.cities.iter().map(|c| c.id).collect());
    let provinces = ids(map.provinces.iter().map(|p| p.id).collect());
    let realms = ids(map.realms.iter().map(|r| r.id).collect());
    assert!(cities.iter().all(|&id| id < map.next_ids.city));
    assert!(provinces.iter().all(|&id| id < map.next_ids.province));
    assert!(realms.iter().all(|&id| id < map.next_ids.realm));
    assert!(map.cities.iter().all(|c| provinces.contains(&c.province)));
    for p in &map.provinces {
        assert_eq!(city(map, p.capital).province, p.id, "{}", p.name);
        assert!(p.realm.is_none_or(|r| realms.contains(&r)));
    }
    for r in &map.realms {
        let seat = province(map, city(map, r.capital).province);
        assert_eq!((seat.capital, seat.realm), (r.capital, Some(r.id)));
        let above = std::iter::successors(Some(r), |r| Some(realm(map, r.overlord?)));
        assert!(above.take(map.realms.len() + 1).count() <= map.realms.len());
        let overlord = r.overlord.map(|id| realm(map, id));
        assert!(overlord.is_none_or(|o| o.color == r.color || r.overlord.is_none()));
    }
    let edits = &map.edits;
    assert!(edits.cities.iter().all(|c| cities.contains(&c.id)));
    assert!(edits.provinces.iter().all(|p| provinces.contains(&p.id)));
    assert!(edits.realms.iter().all(|r| realms.contains(&r.id)));
    assert!(edits.locked.iter().all(|r| realms.contains(r)));
    for c in &edits.cities {
        let on_map = city(map, c.id);
        assert_eq!((c.lat_deg, c.lon_deg), (on_map.lat_deg, on_map.lon_deg));
        assert_eq!(c.name.as_ref(), Some(&on_map.name));
        assert!(on_map.is_fixed);
    }
}

fn edit(state: &mut WorldState, edit: &RealmEdit) {
    state
        .edit_realms(edit)
        .unwrap_or_else(|e| panic!("{edit:?}: {e}"));
    check(map(state));
}

fn refuse(state: &mut WorldState, edit: &RealmEdit) {
    let before = map(state).clone();
    let result = state.edit_realms(edit);
    assert!(
        matches!(result, Err(EngineError::InvalidRealmEdit { .. })),
        "{edit:?}: {result:?}"
    );
    assert_eq!(map(state), &before);
}

#[test]
fn updating_an_unchanged_world_changes_nothing() {
    let mut state = world();
    let mut before = map(&state).clone();
    assert!(before.cities.len() > 20, "{} cities", before.cities.len());
    assert!(before.realms.len() > 2, "{} realms", before.realms.len());
    state.update_realms().expect("update");
    before.revision += 1;
    let after = map(&state);
    assert_eq!(after.cities, before.cities);
    assert_eq!(after.provinces, before.provinces);
    assert_eq!(after.realms, before.realms);
    assert_eq!(after, &before);
}

#[test]
fn a_kingdom_that_the_user_arranged_survives_another_seed() {
    let mut state = world();
    let kingdom = large_realm(map(&state));
    let name = "Kingdom of the Heron".to_owned();
    edit(&mut state, &RealmEdit::RenameRealm { id: kingdom, name });
    let capital = common_city_of(map(&state), kingdom);
    let name = "Heronsgate".to_owned();
    edit(&mut state, &RealmEdit::RenameCity { id: capital, name });
    edit(&mut state, &RealmEdit::SetRealmCapital { city: capital });
    let taken = map(&state)
        .provinces
        .iter()
        .find(|p| p.realm != Some(kingdom))
        .expect("a province of others")
        .id;
    let realm = Some(kingdom);
    edit(&mut state, &RealmEdit::AssignProvince { id: taken, realm });
    let (lat_deg, lon_deg) = free_place(&state, true);
    edit(&mut state, &RealmEdit::AddCity { lat_deg, lon_deg });
    let color = 7;
    edit(
        &mut state,
        &RealmEdit::SetColor {
            realm: kingdom,
            color,
        },
    );
    let locked = true;
    edit(
        &mut state,
        &RealmEdit::SetLocked {
            realm: kingdom,
            locked,
        },
    );

    let before = map(&state).clone();
    for seed in 2..5 {
        state.generate_realms(settings(seed), None).expect("again");
        let after = map(&state);
        check(after);
        assert_eq!(realm_facts(after, kingdom), realm_facts(&before, kingdom));
        assert_eq!(provinces_of(after, kingdom), provinces_of(&before, kingdom));
        assert_eq!(cities_of(after, kingdom), cities_of(&before, kingdom));
        let kept = shared_land(&before, after, kingdom);
        assert!(kept > 0.85, "seed {seed} keeps {kept} of the land");
        let others = |m: &SavedRealms| -> HashSet<u32> {
            let own = cities_of(m, kingdom);
            let ids = m.cities.iter().map(|c| c.id);
            ids.filter(|id| !own.contains_key(id)).collect()
        };
        let kept: HashSet<u32> = map(&state).edits.cities.iter().map(|c| c.id).collect();
        assert!(
            others(after)
                .intersection(&others(&before))
                .all(|id| kept.contains(id)),
            "all others are new"
        );
    }

    let locked = false;
    let realm = kingdom;
    edit(&mut state, &RealmEdit::SetLocked { realm, locked });
    let fixed = map(&state).cities.iter().filter(|c| c.is_fixed).count();
    assert!(fixed < cities_of(&before, kingdom).len(), "{fixed} stay");
}

fn common_city_of(map: &SavedRealms, realm: u32) -> u32 {
    let own = cities_of(map, realm);
    let capital = self::realm(map, realm).capital;
    let mut ids: Vec<u32> = own.into_keys().filter(|&id| id != capital).collect();
    ids.sort_unstable();
    ids[0]
}

fn realm_facts(map: &SavedRealms, id: u32) -> (String, u32, u8, Option<u32>) {
    let r = realm(map, id);
    (r.name.clone(), r.capital, r.color, r.overlord)
}

/// Share of the land of a realm that it holds on both maps.
fn shared_land(before: &SavedRealms, after: &SavedRealms, realm: u32) -> f64 {
    let (old, new) = (before.finder(), after.finder());
    let (own, still) = (provinces_of(before, realm), provinces_of(after, realm));
    let (mut held, mut kept) = (0.0, 0.0);
    for y in -89..90 {
        let lat = f64::from(y);
        for x in -180..180 {
            let lon = f64::from(x);
            if old.at(lat, lon).is_some_and(|p| own.contains(&p)) {
                held += lat.to_radians().cos();
                if new.at(lat, lon).is_some_and(|p| still.contains(&p)) {
                    kept += lat.to_radians().cos();
                }
            }
        }
    }
    kept / held
}

#[test]
fn cities_move_come_and_go_and_leave_the_rest_alone() {
    let mut state = world();
    let before = map(&state).clone();
    let moved = common_city(&before);
    let (lat_deg, lon_deg) = free_place(&state, true);
    let id = moved;
    edit(
        &mut state,
        &RealmEdit::MoveCity {
            id,
            lat_deg,
            lon_deg,
        },
    );
    let after = map(&state);
    let there = before.finder().at(lat_deg, lon_deg).expect("a province");
    assert_eq!(city(after, moved).province, there);
    for old in before.cities.iter().filter(|c| c.id != moved) {
        let new = city(after, old.id);
        assert_eq!((new.lat_deg, new.lon_deg), (old.lat_deg, old.lon_deg));
        assert_eq!((&new.name, new.province), (&old.name, old.province));
        assert!(!new.is_fixed);
    }

    let (lat_deg, lon_deg) = free_place(&state, false);
    let id = map(&state).next_ids.city;
    let province_id = map(&state).next_ids.province;
    edit(&mut state, &RealmEdit::AddCity { lat_deg, lon_deg });
    let after = map(&state);
    assert_eq!(city(after, id).province, province_id);
    assert_eq!(province(after, province_id).realm, None);
    assert!(province(after, province_id).area_km2 > 0.0);

    edit(&mut state, &RealmEdit::RemoveCity { id });
    assert!(map(&state).cities.iter().all(|c| c.id != id));
    assert!(map(&state).provinces.iter().all(|p| p.id != province_id));

    // Without its capital, a realm goes on from another city.
    let kingdom = large_realm(map(&state));
    let id = realm(map(&state), kingdom).capital;
    edit(&mut state, &RealmEdit::RemoveCity { id });
    assert_ne!(realm(map(&state), kingdom).capital, id);
}

#[test]
fn provinces_split_and_join() {
    let mut state = world();
    let split = common_city(map(&state));
    let home = city(map(&state), split).province;
    let ruler = province(map(&state), home).realm;
    let new = map(&state).next_ids.province;
    edit(&mut state, &RealmEdit::SplitProvince { city: split });
    assert_eq!(city(map(&state), split).province, new);
    assert_eq!(province(map(&state), new).realm, ruler);
    refuse(&mut state, &RealmEdit::SplitProvince { city: split });

    let (from, into) = (home, new);
    let joining = map(&state)
        .cities
        .iter()
        .filter(|c| c.province == from)
        .count();
    edit(&mut state, &RealmEdit::MergeProvinces { from, into });
    let after = map(&state);
    assert!(after.provinces.iter().all(|p| p.id != from));
    let members = after.cities.iter().filter(|c| c.province == into).count();
    assert_eq!(members, joining + 1);
    // Another seed keeps the cities that the user put together.
    state.generate_realms(settings(9), None).expect("again");
    let after = map(&state);
    check(after);
    let members = after.cities.iter().filter(|c| c.province == into).count();
    assert!(members > joining, "{members} of {}", joining + 1);
    refuse(
        &mut state,
        &RealmEdit::MergeProvinces {
            from: into,
            into: from,
        },
    );
}

#[test]
fn realms_rise_and_fall() {
    let mut state = world();
    let rebel = common_city(map(&state));
    let id = map(&state).next_ids.realm;
    edit(&mut state, &RealmEdit::CreateRealm { city: rebel });
    assert_eq!(realm(map(&state), id).capital, rebel);
    refuse(&mut state, &RealmEdit::CreateRealm { city: rebel });

    let kingdom = large_realm(map(&state));
    let overlord = Some(kingdom);
    edit(
        &mut state,
        &RealmEdit::SetOverlord {
            realm: id,
            overlord,
        },
    );
    assert_eq!(
        realm(map(&state), id).color,
        realm(map(&state), kingdom).color
    );
    refuse(
        &mut state,
        &RealmEdit::SetOverlord {
            realm: kingdom,
            overlord: Some(id),
        },
    );
    state.generate_realms(settings(5), None).expect("again");
    check(map(&state));
    assert_eq!(realm(map(&state), id).overlord, overlord);

    let freed = provinces_of(map(&state), kingdom);
    edit(&mut state, &RealmEdit::DissolveRealm { id: kingdom });
    assert!(
        freed
            .iter()
            .all(|&p| province(map(&state), p).realm.is_none())
    );
    assert_eq!(realm(map(&state), id).overlord, None);

    // A realm whose last province goes to another ends.
    let own = provinces_of(map(&state), id);
    let other = map(&state).realms.iter().find(|r| r.id != id);
    let realm = Some(other.expect("another realm").id);
    for id in own {
        edit(&mut state, &RealmEdit::AssignProvince { id, realm });
    }
    assert!(map(&state).realms.iter().all(|r| r.id != id));
}

#[test]
fn only_moving_land_needs_a_simulation() {
    let mut state = world();
    let id = common_city(map(&state));
    let params = PlanetParams {
        moisture_factor: 1.2,
        ..state.params
    };
    state.set_planet_params(params, None).expect("params");
    let name = " New Haven ".to_owned();
    let rename = RealmEdit::RenameCity { id, name };
    edit(&mut state, &rename);
    assert_eq!(city(map(&state), id).name, "New Haven");
    assert!(map(&state).outdated);
    edit(&mut state, &RealmEdit::SetProvinceCapital { city: id });
    let remove = RealmEdit::RemoveCity { id };
    assert_eq!(
        state.edit_realms(&remove),
        Err(EngineError::SimulationOutdated)
    );
    state.cache = None;
    assert_eq!(
        state.edit_realms(&remove),
        Err(EngineError::SimulationRequired)
    );
    state.clear_realms();
    assert_eq!(state.edit_realms(&rename), Err(EngineError::NoRealms));
}

#[test]
fn edits_that_make_no_sense_change_nothing() {
    let mut state = world();
    let id = common_city(map(&state));
    let kingdom = large_realm(map(&state));
    for name in ["", "  ", "two\nlines", &"x".repeat(MAX_NAME_CHARS + 1)] {
        let name = name.to_owned();
        refuse(&mut state, &RealmEdit::RenameCity { id, name });
    }
    let name = "Nowhere".to_owned();
    refuse(&mut state, &RealmEdit::RenameProvince { id: 9999, name });
    let (lat_deg, lon_deg) = {
        let mut row =
            (-179..180).flat_map(|x| (-80..80).map(move |y| (f64::from(y), f64::from(x))));
        row.find(|&(lat, lon)| !state.is_dry(lat, lon))
            .expect("sea")
    };
    refuse(&mut state, &RealmEdit::AddCity { lat_deg, lon_deg });
    let lat_deg = f64::NAN;
    refuse(&mut state, &RealmEdit::AddCity { lat_deg, lon_deg });
    let &City {
        lat_deg, lon_deg, ..
    } = &map(&state).cities[0];
    refuse(&mut state, &RealmEdit::AddCity { lat_deg, lon_deg });
    let color = 200;
    refuse(
        &mut state,
        &RealmEdit::SetColor {
            realm: kingdom,
            color,
        },
    );
}

#[test]
fn undo_goes_back_through_edits_and_generated_maps_but_not_the_terrain() {
    let mut state = simulated_archipelago();
    assert_eq!(state.undo_realms().realms, None);
    state.generate_realms(settings(1), None).expect("generate");
    let first = map(&state).clone();
    let (lat_deg, lon_deg) = free_place(&state, true);
    edit(&mut state, &RealmEdit::AddCity { lat_deg, lon_deg });
    let second = map(&state).clone();
    let terrain = (state.meta().undo_depth, state.elevation.clone());

    let same = |a: &SavedRealms, b: &SavedRealms| {
        (&a.cities, &a.provinces, &a.realms, &a.edits, &a.borders)
            == (&b.cities, &b.provinces, &b.realms, &b.edits, &b.borders)
    };
    let meta = state.undo_realms();
    assert_eq!((meta.realms_undo_depth, meta.realms_redo_depth), (1, 1));
    assert!(same(map(&state), &first));
    assert!(map(&state).revision > second.revision, "views reload it");
    // The city that was undone keeps its ID to itself.
    assert_eq!(map(&state).next_ids, second.next_ids);
    assert_eq!(state.undo_realms().realms, None);
    state.redo_realms();
    state.redo_realms();
    assert!(same(map(&state), &second));
    state.undo_realms();
    let meta = state.generate_realms(settings(2), None).expect("again");
    assert_eq!((meta.realms_undo_depth, meta.realms_redo_depth), (2, 0));
    let new = map(&state).cities.iter().map(|c| c.id).min();
    assert!(new >= Some(second.next_ids.city));

    let meta = state.clear_realms();
    assert_eq!((meta.realms, meta.realms_undo_depth), (None, 3));
    assert!(state.undo_realms().realms.is_some());
    assert_eq!((state.meta().undo_depth, state.elevation.clone()), terrain);
}

#[test]
fn edits_are_saved_with_the_project_but_undo_is_not() {
    let mut state = world();
    let kingdom = large_realm(map(&state));
    let locked = true;
    edit(
        &mut state,
        &RealmEdit::SetLocked {
            realm: kingdom,
            locked,
        },
    );
    let before = map(&state).clone();
    let bytes = state.save_project_bytes().expect("save");
    let mut loaded =
        WorldState::new_synthetic(SyntheticWorldKind::Archipelago, 32, 16, Some(1)).expect("world");
    let meta = loaded.load_project_bytes(&bytes).expect("load");
    assert_eq!((meta.realms_undo_depth, meta.realms_redo_depth), (0, 0));
    assert_eq!(map(&loaded).edits, before.edits);
    loaded
        .run_simulation(
            loaded.params,
            Some(SimConfig::new(36, 18)),
            &mut NoopObserver,
        )
        .expect("simulation");
    loaded.generate_realms(settings(3), None).expect("again");
    assert_eq!(
        cities_of(map(&loaded), kingdom),
        cities_of(&before, kingdom)
    );
}

#[test]
fn edits_have_the_names_that_the_editor_sends() {
    let read = |json: &str| serde_json::from_str::<RealmEdit>(json).expect(json);
    let name = "Ash".to_owned();
    assert_eq!(
        read(r#"{"kind":"rename_city","id":3,"name":"Ash"}"#),
        RealmEdit::RenameCity { id: 3, name }
    );
    assert_eq!(
        read(r#"{"kind":"assign_province","id":4,"realm":null}"#),
        RealmEdit::AssignProvince { id: 4, realm: None }
    );
    assert_eq!(
        read(r#"{"kind":"set_overlord","realm":1,"overlord":2}"#),
        RealmEdit::SetOverlord {
            realm: 1,
            overlord: Some(2)
        }
    );
}
