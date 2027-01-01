//! The political map as part of a world.

use std::io::Cursor;

use zip::ZipArchive;

use super::*;
use crate::climate::{NoopObserver, SimConfig};
use crate::terrain::SyntheticWorldKind;
use crate::world_state::LayerId;

pub(super) fn simulated_archipelago() -> WorldState {
    let mut state = WorldState::new_synthetic(SyntheticWorldKind::Archipelago, 128, 64, Some(7))
        .expect("archipelago");
    state
        .run_simulation(
            PlanetParams::default(),
            Some(SimConfig::new(36, 18)),
            &mut NoopObserver,
        )
        .expect("simulation");
    state
}

#[test]
fn realms_require_fresh_simulation_and_track_permanent_ids() {
    let mut state =
        WorldState::new_synthetic(SyntheticWorldKind::Archipelago, 64, 32, Some(3)).expect("world");
    assert_eq!(
        state.generate_realms(RealmSettings::default(), None),
        Err(EngineError::SimulationRequired)
    );
    assert_eq!(state.update_realms(), Err(EngineError::NoRealms));

    state
        .run_simulation(
            PlanetParams::default(),
            Some(SimConfig::new(36, 18)),
            &mut NoopObserver,
        )
        .expect("sim");
    let meta1 = state
        .generate_realms(RealmSettings::default(), None)
        .expect("generate");
    let summary1 = meta1.realms.expect("realms meta");
    assert!(!summary1.outdated);
    assert!(summary1.city_count > 0);
    let first_ids = state.realms().expect("saved").next_ids;
    let first_city_ids: std::collections::HashSet<u32> = state
        .realms()
        .expect("saved")
        .cities
        .iter()
        .map(|c| c.id)
        .collect();

    // Generating again allocates strictly higher IDs for unfixed items.
    state
        .generate_realms(
            RealmSettings {
                seed: 2,
                ..RealmSettings::default()
            },
            None,
        )
        .expect("regenerate");
    let second = state.realms().expect("saved");
    assert!(second.next_ids.city >= first_ids.city);
    assert!(second.next_ids.province >= first_ids.province);
    assert!(second.next_ids.realm >= first_ids.realm);
    assert!(
        second
            .cities
            .iter()
            .all(|c| !first_city_ids.contains(&c.id))
    );

    // Changing climate params marks both sim and realms outdated.
    let mut params = state.params;
    params.moisture_factor = 1.2;
    state.set_planet_params(params, None).expect("params");
    assert!(state.meta().realms.expect("meta").outdated);
    assert_eq!(
        state.generate_realms(RealmSettings::default(), None),
        Err(EngineError::SimulationOutdated)
    );
}

#[test]
fn realms_save_load_without_population_grid_and_stay_fresh_on_reload() {
    let mut state = simulated_archipelago();
    state
        .generate_realms(RealmSettings::default(), None)
        .expect("generate");
    let before = state.realms().expect("saved").clone();
    let finder_before = before.finder();
    let probe_city = &before.cities[0];
    let prov_before = finder_before.at(probe_city.lat_deg, probe_city.lon_deg);

    let bytes = state.save_project_bytes().expect("save bytes");
    let zip = ZipArchive::new(Cursor::new(&bytes)).expect("zip");
    assert!(zip.index_for_name("realms/index.json").is_some());
    assert!(zip.index_for_name("realms/lines.bin.zst").is_some());
    for i in 0..zip.len() {
        let name = zip
            .name_for_index(i)
            .expect("index valid")
            .expect("valid utf-8");
        assert!(
            !name.contains("population") && !name.contains("people"),
            "population grid must not be saved, found {name}"
        );
    }

    let mut loaded = WorldState::new_procedural("Empty", 32, 16, 1).expect("empty");
    let meta = loaded.load_project_bytes(&bytes).expect("load");
    let realms_meta = meta.realms.expect("realms loaded");
    assert!(
        !realms_meta.outdated,
        "reloading a saved project must not mark realms outdated"
    );
    let after = loaded.realms().expect("saved after load");
    assert_eq!(after.cities, before.cities);
    assert_eq!(after.provinces, before.provinces);
    assert_eq!(after.realms, before.realms);
    assert_eq!(after.routes, before.routes);
    assert_eq!(after.borders, before.borders);
    assert_eq!(after.settings, before.settings);
    assert_eq!(after.edits, before.edits);
    assert_eq!(after.input_hash, before.input_hash);
    assert_eq!(after.next_ids, before.next_ids);
    assert_eq!(
        after.finder().at(probe_city.lat_deg, probe_city.lon_deg),
        prov_before
    );

    // Population grid is recomputed on demand after re-simulating.
    assert_eq!(
        loaded.realms_population_grid(),
        Err(EngineError::SimulationRequired)
    );
    loaded
        .run_simulation(loaded.params, Some(loaded.sim_config), &mut NoopObserver)
        .expect("re-sim");
    let pop = loaded.realms_population_grid().expect("pop grid");
    assert_eq!(
        (pop.width(), pop.height()),
        (loaded.elevation.width(), loaded.elevation.height())
    );
    assert!(!loaded.meta().realms.expect("meta").outdated);
}

#[test]
fn the_editor_gets_fills_lines_and_names_without_a_simulation() {
    let mut state = simulated_archipelago();
    assert_eq!(state.realms_wire_bytes(), Err(EngineError::NoRealms));
    assert_eq!(
        state.layer_wire_bytes(LayerId::Realms, None),
        Err(EngineError::NoRealms)
    );
    let settings = RealmSettings {
        city_spacing_days: 6.0,
        ..RealmSettings::default()
    };
    state.generate_realms(settings, None).expect("generate");
    // As in a project that was just opened.
    state.cache = None;

    let layer = state
        .layer_wire_bytes(LayerId::Realms, None)
        .expect("fills");
    let count = |bytes: &[u8]| u32::from_le_bytes(bytes[..4].try_into().expect("4 bytes"));
    assert_eq!((count(&layer), count(&layer[4..])), (256, 128));
    let classes = &layer[crate::world_state::LAYER_WIRE_HEADER_BYTES..];
    assert_eq!(classes.len(), 256 * 128);
    let known = 1..u8::try_from(crate::palette::REALM_CLASS_COLORS.len()).expect("few");
    assert!(classes.iter().all(|class| known.contains(class)));

    let saved = state.realms().expect("saved").clone();
    let frame = state.realms_wire_bytes().expect("frame");
    let (lines, info) = (count(&frame) as usize, count(&frame[4..]) as usize);
    assert_eq!(frame.len(), 8 + lines + info);
    assert_eq!(lines % 4, 0, "coordinates stay aligned");
    let first = &saved.borders[0].line;
    assert_eq!(count(&frame[8..]) as usize, first.len());
    assert_eq!(frame[12..16], first[0][0].to_le_bytes());
    let info: serde_json::Value = serde_json::from_slice(&frame[8 + lines..]).expect("JSON");
    assert_eq!(info["cities"][0]["name"], saved.cities[0].name.as_str());
    assert_eq!(info["realms"][0]["color"], saved.realms[0].color);
    assert_eq!(
        info["borders"].as_array().map(Vec::len),
        Some(saved.borders.len())
    );
    assert!(info["realms"][0]["anchor"]["radius_km"].as_f64() > Some(0.0));
}

#[test]
fn sea_level_rise_flags_flooded_cities_and_update_keeps_cities_and_realms() {
    let mut state = simulated_archipelago();
    let settings = RealmSettings {
        city_spacing_days: 6.0,
        ..RealmSettings::default()
    };
    state.generate_realms(settings, None).expect("generate");
    let orig = state.realms().expect("saved").clone();
    assert_ne!(orig.cities.len(), 0);
    assert_eq!(orig.flooded_city_count(), 0);

    // Raise sea level by the max offset to submerge low-lying coastal cities.
    let flooded_params = PlanetParams {
        sea_level_offset_m: 450.0,
        ..state.params
    };
    state
        .set_planet_params(flooded_params, None)
        .expect("sea level");
    let after_rise = state.realms().expect("saved");
    assert!(after_rise.outdated);
    assert_eq!(
        after_rise.cities.len(),
        orig.cities.len(),
        "cities must never be deleted when flooded"
    );
    for (a, b) in after_rise.cities.iter().zip(&orig.cities) {
        assert_eq!((a.lat_deg, a.lon_deg), (b.lat_deg, b.lon_deg));
    }

    // Restoring the exact previous parameters clears outdated automatically.
    let orig_params = PlanetParams {
        sea_level_offset_m: 0.0,
        ..state.params
    };
    state.set_planet_params(orig_params, None).expect("restore");
    assert!(!state.realms().expect("saved").outdated);
    assert_eq!(state.realms().expect("saved").flooded_city_count(), 0);

    // Raise sea level again, re-simulate, and Update: keeps all cities & realms.
    state
        .set_planet_params(flooded_params, None)
        .expect("sea level again");
    state
        .run_simulation(flooded_params, Some(state.sim_config), &mut NoopObserver)
        .expect("re-sim");
    assert!(state.realms().expect("saved").outdated);

    let updated_meta = state.update_realms().expect("update");
    assert!(!updated_meta.realms.as_ref().expect("meta").outdated);
    let updated = state.realms().expect("saved");
    for realm in &updated.realms {
        let before = orig.realms.iter().find(|r| r.id == realm.id);
        assert_eq!(before.map(|r| r.color), Some(realm.color), "{}", realm.name);
    }
    assert_eq!(updated.cities.len(), orig.cities.len());
    assert_eq!(updated.realms.len(), orig.realms.len());
    assert!(
        updated.edits.cities.is_empty(),
        "update must not lock unfixed cities"
    );
    assert!(updated.cities.iter().all(|c| !c.is_fixed));
    for (a, b) in updated.cities.iter().zip(&orig.cities) {
        assert_eq!(a.id, b.id);
        assert_eq!((a.lat_deg, a.lon_deg), (b.lat_deg, b.lon_deg));
    }
    assert!(
        updated.flooded_city_count() > 0,
        "raising sea level by 450 m should flag coastal cities as flooded"
    );
}
