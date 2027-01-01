//! The political layer of regions as part of a world.

use crate::climate::{NoopObserver, SimConfig};
use crate::params::PlanetParams;
use crate::realms::{RealmEdit, RealmSettings, RegionFocus, RegionalEdit, RegionalRealmSettings};
use crate::regional::{RegionDetail, RegionSettings, with_test_working_cells};
use crate::world_state::{LayerId, RegionSpec, WorldState};

fn build_world_with_open_region() -> (WorldState, u32, u32) {
    let mut world = WorldState::new_procedural("RegionRealmsTest", 256, 128, 7).expect("world");
    world
        .run_simulation(
            PlanetParams::default(),
            Some(SimConfig::new(36, 18)),
            &mut NoopObserver,
        )
        .expect("sim");
    world
        .generate_realms(RealmSettings::default())
        .expect("world realms");
    let city = world
        .realms()
        .expect("realms")
        .cities
        .iter()
        .max_by(|a, b| a.population.total_cmp(&b.population))
        .expect("city");
    let (city_id, prov_id) = (city.id, city.province);
    let frame = world
        .frame_for_focus(RegionFocus::Province(prov_id))
        .unwrap_or(crate::regional::RegionFrame {
            center_lat_deg: city.lat_deg,
            center_lon_deg: city.lon_deg,
            width_km: 420.0,
            height_km: 320.0,
        });
    let spec = RegionSpec {
        name: "Focus Province".to_owned(),
        frame,
        detail: RegionDetail::Draft,
        settings: RegionSettings::default(),
        focus: Some(RegionFocus::Province(prov_id)),
    };
    let prep = world.prepare_region(spec).expect("prepare");
    let built = prep.build(&mut |_| Ok(())).expect("build");
    world.commit_region(prep, built).expect("commit");
    (world, city_id, prov_id)
}

#[test]
fn every_change_to_a_region_raises_its_revision() {
    with_test_working_cells(20_000, || {
        let (mut world, _, _) = build_world_with_open_region();
        let revision = |world: &WorldState| {
            let meta = world.meta().region.expect("region").realms_meta;
            meta.expect("settlements").revision
        };
        let town = |world: &WorldState| {
            let view = world.region_realms_view().expect("view").expect("realms");
            view.settlements[0].settlement.id
        };
        let rename = |world: &mut WorldState, name: &str| {
            let edit = RegionalEdit::Rename {
                settlement: town(world),
                name: name.to_owned(),
            };
            world.edit_region_realms(edit).expect("rename");
        };
        let mut shown = vec![revision(&world)];
        // The first change matters most: a new region has a revision but no history yet.
        rename(&mut world, "Millbrook");
        shown.push(revision(&world));
        world.undo_region_realms().expect("undo");
        shown.push(revision(&world));
        world.redo_region_realms().expect("redo");
        shown.push(revision(&world));
        world
            .generate_region_realms(RegionalRealmSettings::default())
            .expect("generate");
        shown.push(revision(&world));

        assert!(
            shown.is_sorted_by(|a, b| a < b),
            "a change kept an old revision: {shown:?}"
        );

        // So does the first change after opening a saved project.
        let bytes = world.save_project_bytes().expect("save");
        world.load_project_bytes(&bytes).expect("load");
        let id = world.saved_regions()[0].meta().id;
        let prepared = world.prepare_open_region(&id).expect("prepare");
        let region =
            crate::regional::reopen_region(&prepared.snapshot, &prepared.terrain).expect("open");
        world
            .commit_open_region(&id, &prepared, region)
            .expect("commit");
        let opened = revision(&world);
        rename(&mut world, "Oakford");
        assert!(revision(&world) > opened, "opened at {opened}");
    });
}

#[test]
fn first_regeneration_of_a_new_region_reuses_no_ids() {
    with_test_working_cells(20_000, || {
        let (mut world, _, _) = build_world_with_open_region();
        let ids = |world: &WorldState| -> std::collections::HashSet<u32> {
            let saved = world.saved_regions()[0].realms().expect("settlements");
            saved.settlements.iter().map(|s| s.id).collect()
        };
        let before = ids(&world);
        world
            .generate_region_realms(RegionalRealmSettings::default())
            .expect("generate");
        assert!(before.is_disjoint(&ids(&world)));
    });
}

#[test]
fn regional_realms_persist_roundtrip_undo_and_sync_world_renames() {
    with_test_working_cells(40_000, || {
        let (mut world, city_id, prov_id) = build_world_with_open_region();
        // Creating a region on a world with realms auto-generates regional settlements.
        let initial_meta = world.meta();
        let reg_meta = initial_meta.region.as_ref().expect("open region");
        assert_eq!(reg_meta.spec.focus, Some(RegionFocus::Province(prov_id)));
        assert!(
            reg_meta.realms_meta.is_some(),
            "expected settlements auto-generated on region creation"
        );

        // Regenerating with explicit settings also works and updates the region.
        let meta = world
            .generate_region_realms(RegionalRealmSettings::default())
            .expect("gen regional realms");
        let reg_meta = meta.region.as_ref().expect("open region");
        assert!(reg_meta.realms_meta.is_some());

        let view = world.region_realms_view().expect("view").expect("realms");
        assert!(view.has_generated);
        assert!(
            !view.settlements.is_empty(),
            "expected regional settlements"
        );
        assert!(
            !world
                .region_layer_wire_bytes(LayerId::Realms, None)
                .expect("fills")
                .is_empty(),
            "expected regional realms fills"
        );
        assert!(
            !world
                .region_layer_wire_bytes(LayerId::Population, None)
                .expect("pop")
                .is_empty(),
            "expected regional population layer"
        );

        let first_id = view.settlements[0].settlement.id;
        let orig_name = view.settlements[0].settlement.name.clone();
        world
            .edit_region_realms(RegionalEdit::Rename {
                settlement: first_id,
                name: "Millbrook".to_owned(),
            })
            .expect("rename town");
        let renamed = world.region_realms_view().expect("view").expect("realms");
        assert_eq!(renamed.settlements[0].settlement.name, "Millbrook");
        assert!(renamed.undo_depth > 0);
        world.undo_region_realms().expect("undo");
        assert_eq!(
            world
                .region_realms_view()
                .expect("view")
                .expect("realms")
                .settlements[0]
                .settlement
                .name,
            orig_name
        );
        world.redo_region_realms().expect("redo");

        world
            .edit_realms(&RealmEdit::RenameCity {
                id: city_id,
                name: "Grand Capital".to_owned(),
            })
            .expect("rename world city");
        let reg_after = world.meta().region.expect("region");
        assert!(!reg_after.outdated);
        assert!(!reg_after.realms_meta.expect("meta").outdated);

        let bytes = world.save_project_bytes().expect("save");
        let mut reloaded = WorldState::new_procedural("Empty", 256, 128, 1).expect("empty");
        reloaded.load_project_bytes(&bytes).expect("load");
        let saved = &reloaded.saved_regions()[0];
        assert_eq!(
            saved.meta().spec.focus,
            Some(RegionFocus::Province(prov_id))
        );
        let loaded_realms = saved.realms().expect("saved regional realms");
        assert_eq!(loaded_realms.settlements[0].name, "Millbrook");
        assert!(!loaded_realms.outdated);
    });
}
