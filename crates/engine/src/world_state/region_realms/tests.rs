//! The political layer of regions as part of a world.

use std::sync::Arc;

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

fn rename_first_town(world: &mut WorldState, name: &str) {
    let saved = world.saved_regions()[0].realms().expect("settlements");
    let edit = RegionalEdit::Rename {
        settlement: saved.settlements[0].id,
        name: name.to_owned(),
    };
    world.edit_region_realms(edit).expect("rename");
}

#[test]
fn every_change_to_a_region_raises_its_revision() {
    with_test_working_cells(20_000, || {
        let (mut world, _, _) = build_world_with_open_region();
        let revision = |world: &WorldState| {
            let meta = world.meta().region.expect("region").realms_meta;
            meta.expect("settlements").revision
        };
        let mut shown = vec![revision(&world)];
        // The first change matters most: a new region has a revision but no history yet.
        rename_first_town(&mut world, "Millbrook");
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
        rename_first_town(&mut world, "Oakford");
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

#[test]
fn realm_fills_follow_colors_and_overlords() {
    with_test_working_cells(20_000, || {
        let (mut world, _, prov_id) = build_world_with_open_region();
        let fills = |world: &WorldState| {
            world
                .region_layer_wire_bytes(LayerId::Realms, None)
                .expect("fills")
        };
        let projection = |world: &WorldState| {
            let realms = world.realms().expect("realms");
            world.region_world_projection(realms).expect("projection")
        };
        let map = world.realms().expect("realms");
        let province = map.provinces.iter().find(|p| p.id == prov_id);
        let realm = province.and_then(|p| p.realm).expect("ruled province");
        let ruler = map.realms.iter().find(|r| r.id == realm).expect("realm");
        let color = u8::from(ruler.color == 0);
        let (before, projected) = (fills(&world), projection(&world));

        world
            .edit_realms(&RealmEdit::SetColor { realm, color })
            .expect("recolor");
        let recolored = fills(&world);
        assert!(recolored != before, "fills kept the old color");
        // Lines and names do not depend on colors, and take long to make.
        assert!(Arc::ptr_eq(&projection(&world), &projected));

        let map = world.realms().expect("realms");
        let ruler = map.realms.iter().find(|r| r.id == realm).expect("realm");
        let (vassal, overlord) = if ruler.overlord.is_some() {
            (realm, None)
        } else {
            let other = map
                .realms
                .iter()
                .find(|r| r.id != realm && r.overlord.is_none());
            (realm, Some(other.expect("second realm").id))
        };
        world
            .edit_realms(&RealmEdit::SetOverlord {
                realm: vassal,
                overlord,
            })
            .expect("overlord");
        assert!(fills(&world) != recolored, "fills kept the overlord");

        world.undo_realms();
        assert!(fills(&world) == recolored, "fills kept what was undone");
    });
}

#[test]
fn regional_undo_notices_that_the_world_changed() {
    with_test_working_cells(20_000, || {
        let (mut world, _, prov_id) = build_world_with_open_region();
        let outdated = |world: &WorldState| {
            let saved = world.saved_regions()[0].realms().expect("settlements");
            saved.outdated
        };
        rename_first_town(&mut world, "Millbrook");
        world
            .edit_realms(&RealmEdit::AssignProvince {
                id: prov_id,
                realm: None,
            })
            .expect("free province");
        assert!(outdated(&world));
        world.undo_region_realms().expect("undo");
        assert!(outdated(&world));
        world.redo_region_realms().expect("redo");
        assert!(outdated(&world));

        // Once the world is back, so are the settlements that were made from it.
        world.undo_realms();
        world.undo_region_realms().expect("undo");
        assert!(!outdated(&world));
    });
}

#[test]
fn updating_a_region_is_one_undo_step_of_its_settlements() {
    with_test_working_cells(20_000, || {
        let (mut world, _, _) = build_world_with_open_region();
        let settlements = |world: &WorldState| {
            let saved = world.saved_regions()[0].realms().expect("settlements");
            saved.settlements.clone()
        };
        let depths = |world: &WorldState| {
            let view = world.region_realms_view().expect("view").expect("realms");
            (view.undo_depth, view.redo_depth)
        };
        rename_first_town(&mut world, "Millbrook");
        rename_first_town(&mut world, "Oakford");
        world.undo_region_realms().expect("undo");
        let before = settlements(&world);
        assert_eq!(depths(&world), (1, 1));

        let id = world.saved_regions()[0].id().to_owned();
        let prepared = world.prepare_region_update(&id).expect("prepare");
        let built = prepared.build(&mut |_| Ok(())).expect("build");
        world.commit_region(prepared, built).expect("commit");
        assert_eq!(depths(&world), (2, 0));
        let updated = settlements(&world);

        world.undo_region_realms().expect("undo");
        assert_eq!(settlements(&world), before);
        world.redo_region_realms().expect("redo");
        assert_eq!(settlements(&world), updated);
    });
}
