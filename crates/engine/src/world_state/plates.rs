//! Editing the plates of the open world: previews of a list of edits, and rebuilding from them.

use serde::{Deserialize, Serialize};

use crate::elevation::WorldElevation;
use crate::error::EngineError;
use crate::grid::{Grid, extend_f32_slice_le_bytes, to_f32};
use crate::tectonics::{
    BoundaryRole, BoundarySegment, EditReplay, PlateEdit, PlateInfo, PlateLayout, Rotation,
    TectonicWorld, WorldPlates, lat_lon_deg, rebuild_tectonic_world,
};
use crate::world_build::WorldBuildObserver;

use super::WorldState;
use super::types::{WorldMeta, check_preview_size, default_preview_height, default_preview_width};
use super::wire::push_layer_wire_header;

/// Changes to the plates the open world was built from.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlateEditRequest {
    /// Edits in the order they were made, starting from the world's own plates.
    #[serde(default)]
    pub edits: Vec<PlateEdit>,
    /// Holds the sea at this level, as reported by an earlier preview (`km` of crust). Without it,
    /// the ocean covers the share the world was generated with.
    #[serde(default)]
    pub sea_level_crust_km: Option<f64>,
}

impl PlateEditRequest {
    fn check(&self) -> Result<(), EngineError> {
        if self.sea_level_crust_km.is_some_and(|km| !km.is_finite()) {
            return Err(EngineError::NonFiniteValue {
                context: "sea_level_crust_km",
            });
        }
        Ok(())
    }
}

/// Request for a quick look at edited plates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlatePreviewRequest {
    /// Edits to show.
    #[serde(flatten)]
    pub request: PlateEditRequest,
    /// Preview grid width (bounded to `16..=512`).
    #[serde(default = "default_preview_width")]
    pub width: usize,
    /// Preview grid height (bounded to `8..=256`).
    #[serde(default = "default_preview_height")]
    pub height: usize,
}

/// Plates of the open world, copied so that work on them needs no lock.
#[derive(Debug, Clone)]
pub(crate) struct PlatesSnapshot {
    plates: WorldPlates,
    edit_size: (usize, usize),
    sea_level_offset_m: f32,
    terrain_revision: u64,
}

/// Terrain built from edited plates, ready for [`WorldState::commit_plates`].
#[derive(Debug)]
pub(crate) struct RebuiltTerrain {
    elevation: WorldElevation,
    layout: PlateLayout,
    terrain_revision: u64,
}

/// Everything in a preview besides its rasters and boundaries.
#[derive(Debug, Serialize)]
struct PreviewInfo {
    plates: Vec<PlateInfo>,
    /// Identifier of the plate that the next edit to add or split one creates.
    next_plate_id: u8,
    sea_level_crust_km: f64,
    /// Share of the surface under water, before the world's sea-level offset.
    ocean_fraction: f64,
    /// Share the world started with. `None` if it had no continents, and so no share worth keeping.
    original_ocean_fraction: Option<f32>,
    /// Whether rebuilding would discard changes made to the terrain by other means.
    sculpted: bool,
}

/// Bytes in front of the rasters of a plate preview: width, height, boundary count, info length.
const PREVIEW_HEADER_BYTES: usize = 16;
/// `f32` values per boundary segment: both ends as latitude and longitude, closing and sliding speed.
const SEGMENT_FLOATS: usize = 6;
/// `u8` values per boundary segment: setting, lower plate, upper plate.
const SEGMENT_CLASSES: usize = 3;

/// Evaluates edited plates into one binary frame.
///
/// Little-endian, in this order: `[width, height, segment_count, info_bytes]` (`u32`), the crust's
/// effective height (`f32`, `m`), [`SEGMENT_FLOATS`] per boundary segment (`f32`), plate identifiers
/// (`u8` raster), [`SEGMENT_CLASSES`] per boundary segment (`u8`), and [`PreviewInfo`] as JSON.
pub(crate) fn preview_plates_wire(
    snapshot: &PlatesSnapshot,
    req: &PlatePreviewRequest,
    replay: &mut EditReplay,
) -> Result<Vec<u8>, EngineError> {
    check_preview_size(req.width, req.height)?;
    req.request.check()?;
    let original = &snapshot.plates.layout;
    let layout = replay.replay(original, &req.request.edits, req.request.sea_level_crust_km)?;
    let plates = layout.plate_infos();
    let next_plate_id = layout.next_plate_id();
    let world = TectonicWorld::from_layout_at(layout, req.request.sea_level_crust_km);
    let maps = world.rasterize(req.width, req.height)?;
    let info = PreviewInfo {
        plates,
        next_plate_id,
        sea_level_crust_km: world.sea_level_crust_km(),
        ocean_fraction: maps.base_elevation_m.area_weighted_fraction(|e| e < 0.0),
        original_ocean_fraction: original
            .has_continents()
            .then_some(original.params.ocean_fraction),
        sculpted: snapshot.plates.sculpted,
    };
    let info = serde_json::to_vec(&info).map_err(|err| EngineError::InvalidPlates {
        detail: format!("cannot describe the plates: {err}"),
    })?;
    let elevation = effective(&maps.base_elevation_m, snapshot.sea_level_offset_m);
    Ok(encode_preview(&world, &elevation, &maps.plate, &info))
}

fn effective(base_m: &Grid<f32>, sea_level_offset_m: f32) -> Vec<f32> {
    let cells = base_m.as_slice().iter();
    cells.map(|e| e - sea_level_offset_m).collect()
}

fn encode_preview(
    world: &TectonicWorld,
    elevation_m: &[f32],
    plate: &Grid<u8>,
    info: &[u8],
) -> Vec<u8> {
    let segments = world.boundaries();
    let roles = world.boundary_roles();
    let mut frame = Vec::with_capacity(
        PREVIEW_HEADER_BYTES
            + 5 * elevation_m.len()
            + (4 * SEGMENT_FLOATS + SEGMENT_CLASSES) * segments.len()
            + info.len(),
    );
    push_layer_wire_header(&mut frame, plate.width(), plate.height());
    push_layer_wire_header(&mut frame, segments.len(), info.len());
    extend_f32_slice_le_bytes(&mut frame, elevation_m);
    let globe = world.globe_rotation();
    for segment in segments {
        extend_f32_slice_le_bytes(&mut frame, &segment_floats(segment, globe));
    }
    frame.extend_from_slice(plate.as_slice());
    for role in roles {
        frame.extend_from_slice(&segment_classes(*role, world.layout()));
    }
    frame.extend_from_slice(info);
    frame
}

fn segment_floats(segment: &BoundarySegment, globe: Rotation) -> [f32; SEGMENT_FLOATS] {
    let [start, end] = segment.ends.map(|p| lat_lon_deg(globe.apply(p)));
    [
        start.0,
        start.1,
        end.0,
        end.1,
        segment.convergence_cm_yr,
        segment.shear_cm_yr,
    ]
    .map(to_f32)
}

fn segment_classes(role: BoundaryRole, layout: &PlateLayout) -> [u8; SEGMENT_CLASSES] {
    let [lower, upper] = [role.lower, role.upper].map(|plate| layout.plates[plate].id);
    [role.setting as u8, lower, upper]
}

/// Builds finished terrain from edited plates without touching any session.
pub(crate) fn build_from_plates(
    snapshot: &PlatesSnapshot,
    req: &PlateEditRequest,
    observer: &mut dyn WorldBuildObserver,
) -> Result<RebuiltTerrain, EngineError> {
    req.check()?;
    let layout = snapshot
        .plates
        .layout
        .edited_at(&req.edits, req.sea_level_crust_km)?;
    let (elevation, layout) =
        rebuild_tectonic_world(layout, req.sea_level_crust_km, snapshot.edit_size, observer)?;
    Ok(RebuiltTerrain {
        elevation,
        layout,
        terrain_revision: snapshot.terrain_revision,
    })
}

impl WorldState {
    /// Copies what editing plates needs; fails for worlds without plates.
    pub(crate) fn plates_snapshot(&self) -> Result<PlatesSnapshot, EngineError> {
        Ok(PlatesSnapshot {
            plates: self.plates.clone().ok_or(EngineError::NoPlates)?,
            edit_size: (self.elevation.width(), self.elevation.height()),
            sea_level_offset_m: self.params.sea_level_offset_m,
            terrain_revision: self.terrain_revision,
        })
    }

    /// Replaces terrain and plates with rebuilt ones in a single undo step. Name, settings, and
    /// bookmarks stay.
    pub(crate) fn commit_plates(
        &mut self,
        built: RebuiltTerrain,
    ) -> Result<WorldMeta, EngineError> {
        if self.terrain_revision != built.terrain_revision {
            return Err(EngineError::Cancelled);
        }
        let before = self.plates.take().ok_or(EngineError::NoPlates)?;
        let after = WorldPlates::fresh(built.layout);
        let changed = self.history.record_grid_diff(
            self.elevation.sculpted_grid(),
            built.elevation.sculpted_grid(),
        );
        if changed {
            self.history.tie_plates(before, after.clone());
            self.elevation = built.elevation;
            self.terrain_revision = self.terrain_revision.saturating_add(1);
            // A climate of continents that are no longer there is of no use to anyone.
            self.cache = None;
            self.simulation_stale = true;
            self.refresh_realms_outdated();
        }
        self.plates = Some(after);
        Ok(self.meta())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::climate::{NoopObserver, SimConfig};
    use crate::grid::f32_to_le_bytes;
    use crate::sculpt::BrushStroke;
    use crate::tectonics::{BoundarySetting, ContinentGeology, TectonicParams};
    use crate::world_state::LayerId;

    /// Small world whose terrain stands in for one built from Earth-like plates.
    fn world_with_plates() -> WorldState {
        let mut world = WorldState::new_procedural("Plates", 64, 32, 3).expect("world");
        let layout = PlateLayout::generate(&TectonicParams::default()).expect("layout");
        world.plates = Some(WorldPlates::fresh(layout));
        world
    }

    fn stroke() -> BrushStroke {
        serde_json::from_value(serde_json::json!({
            "lat_deg": 10.0, "lon_deg": 20.0, "radius_km": 2000.0, "strength": 1.0,
            "kind": "raise", "falloff": "smooth"
        }))
        .expect("stroke")
    }

    fn turned_plate() -> PlateEditRequest {
        PlateEditRequest {
            edits: vec![PlateEdit::Turn {
                plate: 0,
                turn_deg: 25.0,
            }],
            sea_level_crust_km: None,
        }
    }

    /// Terrain that a rebuild with [`turned_plate`] might give, without the long build.
    fn rebuilt(world: &WorldState) -> RebuiltTerrain {
        let snapshot = world.plates_snapshot().expect("plates");
        let other = WorldState::new_procedural("Other", 64, 32, 4).expect("world");
        RebuiltTerrain {
            elevation: other.elevation,
            layout: snapshot
                .plates
                .layout
                .edited(&turned_plate().edits)
                .expect("valid edits"),
            terrain_revision: snapshot.terrain_revision,
        }
    }

    /// What a preview says about the world besides its rasters.
    fn preview_info(
        snapshot: &PlatesSnapshot,
        edits: Vec<PlateEdit>,
        sea_level_crust_km: Option<f64>,
    ) -> serde_json::Value {
        let request = PlatePreviewRequest {
            request: PlateEditRequest {
                edits,
                sea_level_crust_km,
            },
            width: 256,
            height: 128,
        };
        let frame =
            preview_plates_wire(snapshot, &request, &mut EditReplay::default()).expect("preview");
        let start = frame.windows(10).rposition(|w| w == b"{\"plates\":");
        serde_json::from_slice(&frame[start.expect("info")..]).expect("JSON")
    }

    fn state_of(world: &mut WorldState) -> (Option<WorldPlates>, Vec<u8>) {
        let elevation = world.layer_wire_bytes(LayerId::Elevation, None);
        (world.plates.clone(), elevation.expect("elevation"))
    }

    #[test]
    fn a_rebuild_is_one_undo_step_that_brings_the_old_plates_back() {
        let mut world = world_with_plates();
        world.apply_brush_wire_bytes(stroke()).expect("stroke");
        let sculpted = state_of(&mut world);
        assert!(sculpted.0.as_ref().is_some_and(|p| p.sculpted));

        world
            .run_simulation(
                world.params,
                Some(SimConfig::new(36, 18)),
                &mut NoopObserver,
            )
            .expect("simulation");
        let built = rebuilt(&world);
        let meta = world.commit_plates(built).expect("commit");
        assert!(meta.simulation_stale && !meta.has_simulation && meta.has_plates);
        assert_eq!(meta.undo_depth, 2);
        let after = state_of(&mut world);
        assert!(after.0.as_ref().is_some_and(|p| !p.sculpted));
        assert_ne!(after, sculpted);

        world.undo_wire_bytes().expect("undo the rebuild");
        assert_eq!(state_of(&mut world), sculpted);
        world.redo_wire_bytes().expect("redo the rebuild");
        assert_eq!(state_of(&mut world), after);

        world.undo_wire_bytes().expect("undo the rebuild");
        world.undo_wire_bytes().expect("undo the stroke");
        let (plates, _) = state_of(&mut world);
        assert!(plates.is_some_and(|p| !p.sculpted));
    }

    #[test]
    fn terrain_changed_during_a_rebuild_is_not_overwritten() {
        let mut world = world_with_plates();
        let built = rebuilt(&world);
        world.apply_brush_wire_bytes(stroke()).expect("stroke");
        let edited = state_of(&mut world);
        assert!(matches!(
            world.commit_plates(built),
            Err(EngineError::Cancelled)
        ));
        assert_eq!(state_of(&mut world), edited);
    }

    #[test]
    fn projects_keep_their_plates_and_other_worlds_have_none() {
        let mut world = world_with_plates();
        world.apply_brush_wire_bytes(stroke()).expect("stroke");
        let bytes = world.save_project_bytes().expect("save");

        let mut other = WorldState::new_procedural("Other", 32, 16, 4).expect("world");
        assert!(!other.meta().has_plates);
        assert!(matches!(
            other.plates_snapshot(),
            Err(EngineError::NoPlates)
        ));
        assert!(other.load_project_bytes(&bytes).expect("load").has_plates);
        assert_eq!(state_of(&mut other), state_of(&mut world));

        let noise = serde_json::from_value(serde_json::json!({
            "mode": "procedural", "name": "Noise", "seed": 5, "width": 64, "height": 32
        }));
        let meta = world.create_world(&noise.expect("spec")).expect("create");
        assert!(!meta.has_plates, "a new world must not keep old plates");
    }

    #[test]
    fn a_blank_ocean_can_be_given_plates() {
        let mut world = world_with_plates();
        let blank = serde_json::from_value(serde_json::json!({
            "mode": "blank_ocean", "name": "Blank", "seed": 9, "width": 64, "height": 32
        }));
        let meta = world.create_world(&blank.expect("spec")).expect("create");
        assert!(meta.has_plates && meta.land_fraction < 1.0e-6);
        let snapshot = world.plates_snapshot().expect("plates");
        assert!(!snapshot.plates.sculpted);
        assert_eq!(*snapshot.plates.layout, PlateLayout::blank_ocean(9));

        let info = |edits: Vec<PlateEdit>| preview_info(&snapshot, edits, None);
        let before = info(Vec::new());
        assert_eq!(before["ocean_fraction"], 1.0);
        assert!(before["original_ocean_fraction"].is_null());
        assert_eq!(before["plates"].as_array().expect("plates").len(), 1);
        let after = info(vec![PlateEdit::PaintContinent {
            points: vec![[10.0, 20.0]],
            width_km: 5_000.0,
            geology: ContinentGeology::Plains,
        }]);
        assert!(after["ocean_fraction"].as_f64().expect("share") < 0.99);

        // Painting comes first for some users: a rebuild then has something to warn about.
        world.apply_brush_wire_bytes(stroke()).expect("stroke");
        assert!(world.plates_snapshot().expect("plates").plates.sculpted);
    }

    #[test]
    fn default_demo_starts_as_a_blank_ocean_with_a_plate() {
        let world = WorldState::new_default_demo().expect("default demo world");
        let meta = world.meta();
        assert!(meta.has_plates);
        assert!(meta.land_fraction < 1.0e-6);
        let snapshot = world.plates_snapshot().expect("plates");
        assert_eq!(*snapshot.plates.layout, PlateLayout::blank_ocean(0));
    }

    #[test]
    fn preview_frames_hold_the_edited_world() {
        let mut world = world_with_plates();
        world.params.sea_level_offset_m = 50.0;
        let snapshot = world.plates_snapshot().expect("plates");
        let request = PlatePreviewRequest {
            request: turned_plate(),
            width: 64,
            height: 32,
        };
        let frame =
            preview_plates_wire(&snapshot, &request, &mut EditReplay::default()).expect("preview");

        let word = |i: usize| {
            let bytes = frame[4 * i..4 * i + 4].try_into().expect("four bytes");
            u32::from_le_bytes(bytes) as usize
        };
        let (cells, segments, info_len) = (word(0) * word(1), word(2), word(3));
        assert_eq!((word(0), word(1)), (64, 32));
        let layout = snapshot.plates.layout.edited(&request.request.edits);
        let expected = TectonicWorld::from_layout(layout.expect("valid edits"));
        let maps = expected.rasterize(64, 32).expect("raster");
        assert_eq!(segments, expected.boundaries().len());

        let (elevation, rest) = frame[PREVIEW_HEADER_BYTES..].split_at(4 * cells);
        let shifted = maps.base_elevation_m.as_slice().iter().map(|e| e - 50.0);
        assert_eq!(elevation, f32_to_le_bytes(shifted));
        let (_, rest) = rest.split_at(4 * SEGMENT_FLOATS * segments);
        let (plate, rest) = rest.split_at(cells);
        assert_eq!(plate, maps.plate.as_slice());
        let (classes, info) = rest.split_at(SEGMENT_CLASSES * segments);
        assert!(
            classes
                .chunks(SEGMENT_CLASSES)
                .all(|c| { usize::from(c[0]) < BoundarySetting::ALL.len() && c[1] != c[2] })
        );
        assert_eq!(info.len(), info_len);
        let info: serde_json::Value = serde_json::from_slice(info).expect("JSON");
        let plates = info["plates"].as_array().expect("plates");
        assert_eq!(plates.len(), expected.layout().plates.len());
        assert!(plates[0]["speed_cm_yr"].is_number() && plates[0]["radius_km"].is_null());
    }

    #[test]
    fn a_held_sea_level_lets_the_ocean_share_change() {
        let world = world_with_plates();
        let snapshot = world.plates_snapshot().expect("plates");
        let info = |sea_level_crust_km: Option<f64>| -> (f64, f64) {
            let info = preview_info(&snapshot, Vec::new(), sea_level_crust_km);
            let number = |key: &str| info[key].as_f64().expect("number");
            (number("sea_level_crust_km"), number("ocean_fraction"))
        };
        let (level, share) = info(None);
        assert!((share - 0.71).abs() < 0.01);
        assert_eq!(info(Some(level)), (level, share));
        let (raised, flooded) = info(Some(level + 1.0));
        assert_eq!(raised, level + 1.0);
        assert!(flooded > share);
    }
}
