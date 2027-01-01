//! Thread-safe, cancellable [`WorldState`] session shared by the desktop shell (`src-tauri`) and
//! the local HTTP dev bridge (`aether-cli serve-dev`).
//!
//! Simulations snapshot their inputs under a short lock, run lock-free, and only commit if no
//! newer simulation or terrain mutation superseded them (tracked by a monotonic generation).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use crate::climate::{SimConfig, SimObserver, SimProgress};
use crate::erosion::{ErosionObserver, ErosionProgress, GlobalErosionConfig};
use crate::error::EngineError;
use crate::params::PlanetParams;
use crate::realms::{
    RealmEdit, RealmEdits, RealmSettings, RegionFocus, RegionalEdit, RegionalRealmSettings,
};
use crate::regional::{RegionFrame, build_region, reopen_region};
use crate::tectonics::EditReplay;
use crate::world_build::{WorldBuildObserver, WorldBuildProgress};
use crate::world_state::{
    ErosionRunResult, NewWorldSpec, PlateEditRequest, PlatePreviewRequest, PreparedRealms,
    PreparedRegion, RealmsProgress, RealmsStep, RealmsTask, RegionMap, RegionProgress,
    RegionRealmsView, RegionSpec, SimProgressEvent, SimSummary, WorldMeta, WorldState,
    build_from_plates, build_world, execute_global_erosion, execute_simulation,
    preview_plates_wire,
};

/// Authoritative world plus the generation counters used for cooperative cancellation.
#[derive(Debug)]
pub struct WorldSession {
    world: Mutex<WorldState>,
    sim_generation: AtomicU64,
    /// Counts world builds. They are separate from simulations because the open world stays usable
    /// until a build finishes.
    build_generation: AtomicU64,
    /// Counts regional maps that were begun. Each works on a copy of the world, so changes of the
    /// terrain do not stop them.
    region_generation: AtomicU64,
    /// Counts political maps that were begun. Like regional maps, they do not hold up the world.
    realms_generation: AtomicU64,
    /// Where the last plate preview got to, so that the next one need not start over.
    plate_replay: Mutex<EditReplay>,
}

impl WorldSession {
    /// Wraps `world` in a new session.
    #[must_use]
    pub fn new(world: WorldState) -> Self {
        Self {
            world: Mutex::new(world),
            sim_generation: AtomicU64::new(0),
            build_generation: AtomicU64::new(0),
            region_generation: AtomicU64::new(0),
            realms_generation: AtomicU64::new(0),
            plate_replay: Mutex::default(),
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, WorldState>, EngineError> {
        self.world.lock().map_err(|_| EngineError::SessionPoisoned)
    }

    fn bump_generation(&self) -> u64 {
        self.sim_generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Runs `f` with exclusive access to the world without affecting in-flight simulations.
    pub fn with_world<T>(
        &self,
        f: impl FnOnce(&mut WorldState) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        f(&mut *self.lock()?)
    }

    /// Cancels any in-flight simulation, then runs a terrain-changing mutation (brush, undo/redo) with exclusive access to the world.
    pub fn mutate_terrain<T>(
        &self,
        f: impl FnOnce(&mut WorldState) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        self.bump_generation();
        self.with_world(f)
    }

    /// Replaces the open world with another one that is at hand (import, project load), cancelling
    /// any in-flight simulation, world build, region, or political map.
    pub fn replace_world<T>(
        &self,
        f: impl FnOnce(&mut WorldState) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        self.cancel_world_build();
        self.mutate_terrain(|w| {
            let replaced = f(w)?;
            self.cancel_region();
            self.cancel_realms();
            Ok(replaced)
        })
    }

    /// Stops an in-flight [`Self::create_world`]; the open world stays as it is.
    pub fn cancel_world_build(&self) {
        self.build_generation.fetch_add(1, Ordering::SeqCst);
    }

    /// Claims the build slot, which supersedes any earlier build.
    fn begin_build<F>(&self, on_progress: F) -> SessionObserver<'_, F> {
        SessionObserver {
            latest: &self.build_generation,
            generation: self.build_generation.fetch_add(1, Ordering::SeqCst) + 1,
            on_progress,
        }
    }

    /// Generates a world and replaces the open one with it, superseding any earlier build.
    ///
    /// The open world stays available, and its simulations keep running, until the new one is
    /// ready. A cancelled build returns [`EngineError::Cancelled`] and changes nothing.
    pub fn create_world(
        &self,
        spec: &NewWorldSpec,
        on_progress: impl FnMut(WorldBuildProgress),
    ) -> Result<WorldMeta, EngineError> {
        let mut observer = self.begin_build(on_progress);
        let built = build_world(spec, &mut observer)?;
        self.with_world(|w| {
            if observer.is_superseded() {
                return Err(EngineError::Cancelled);
            }
            self.bump_generation();
            self.cancel_region();
            self.cancel_realms();
            Ok(w.commit_world(built))
        })
    }

    /// Stops an in-flight [`Self::create_region`]; the region made before stays open.
    pub fn cancel_region(&self) {
        self.region_generation.fetch_add(1, Ordering::SeqCst);
    }

    /// Makes a regional map of the open world, saves it with a permanent ID, and opens it,
    /// superseding any earlier build still in the making. A cancelled one returns
    /// [`EngineError::Cancelled`] and changes nothing.
    pub fn create_region(
        &self,
        spec: RegionSpec,
        on_progress: impl FnMut(RegionProgress),
    ) -> Result<WorldMeta, EngineError> {
        self.run_region_build(|w| w.prepare_region(spec), on_progress)
    }

    /// Rebuilds an existing saved region from the current simulation, keeping its permanent ID and
    /// name. Supersedes any earlier region build in flight; cancellation leaves it unchanged.
    pub fn update_region(
        &self,
        id: &str,
        on_progress: impl FnMut(RegionProgress),
    ) -> Result<WorldMeta, EngineError> {
        self.run_region_build(|w| w.prepare_region_update(id), on_progress)
    }

    fn run_region_build(
        &self,
        prepare: impl FnOnce(&WorldState) -> Result<PreparedRegion, EngineError>,
        on_progress: impl FnMut(RegionProgress),
    ) -> Result<WorldMeta, EngineError> {
        let generation = self.region_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let mut observer = SessionObserver {
            latest: &self.region_generation,
            generation,
            on_progress,
        };
        let prepared = self.with_world(|w| prepare(w))?;
        let terrain_share = if prepared.realms_build.is_some() {
            0.85
        } else {
            1.0
        };
        let (region, terrain) =
            build_region(&prepared.snapshot, prepared.spec.settings, |fraction| {
                observer.forward(RegionProgress {
                    fraction: fraction * terrain_share,
                });
                if observer.is_superseded() {
                    return Err(EngineError::Cancelled);
                }
                Ok(())
            })?;
        let built_realms = if let Some(rb) = prepared.realms_build.as_ref() {
            let mut on_realms = |fraction: f64| {
                observer.forward(RegionProgress {
                    fraction: terrain_share + fraction * (1.0 - terrain_share),
                });
                if observer.is_superseded() {
                    return Err(EngineError::Cancelled);
                }
                Ok(())
            };
            Some(rb.run(&region, &mut on_realms)?)
        } else {
            None
        };
        self.with_world(|w| {
            if observer.is_superseded() {
                return Err(EngineError::Cancelled);
            }
            w.commit_region(prepared, terrain, region, built_realms)
        })
    }

    /// Reopens a saved region by recalculating rivers, climate, and biomes from its stored terrain
    /// and snapshot.
    pub fn open_region(&self, id: &str) -> Result<WorldMeta, EngineError> {
        let prepared = self.with_world(|w| w.prepare_open_region(id))?;
        let region = reopen_region(&prepared.snapshot, &prepared.terrain)?;
        self.with_world(|w| w.commit_open_region(id, &prepared, region))
    }

    /// Renames a saved region.
    pub fn rename_region(&self, id: &str, name: &str) -> Result<WorldMeta, EngineError> {
        self.with_world(|w| w.rename_region(id, name))
    }

    /// Deletes a saved region, closing it if it is currently open.
    pub fn delete_region(&self, id: &str) -> Result<WorldMeta, EngineError> {
        self.with_world(|w| w.delete_region(id))
    }

    /// Stops an in-flight [`Self::generate_realms`] or [`Self::update_realms`]; the world keeps
    /// the political map that it has.
    pub fn cancel_realms(&self) {
        self.realms_generation.fetch_add(1, Ordering::SeqCst);
    }

    /// Generates a fresh political map from the current up-to-date simulation, superseding any
    /// earlier one still in the making. A cancelled run returns [`EngineError::Cancelled`] and
    /// changes nothing. Without `edits`, it keeps those of the current map.
    pub fn generate_realms(
        &self,
        settings: RealmSettings,
        edits: Option<RealmEdits>,
        on_progress: impl FnMut(RealmsProgress),
    ) -> Result<WorldMeta, EngineError> {
        self.run_realms(RealmsTask::Generate(settings, edits), on_progress)
    }

    /// Recomputes the saved political map on the current up-to-date simulation, keeping all
    /// existing cities, provinces, and realms. Supersedes and is cancelled like [`Self::generate_realms`].
    pub fn update_realms(
        &self,
        on_progress: impl FnMut(RealmsProgress),
    ) -> Result<WorldMeta, EngineError> {
        self.run_realms(RealmsTask::Update, on_progress)
    }

    /// Applies one edit of the user to the political map. Edits that move land recompute it, which
    /// needs an up-to-date simulation, and are cancelled like [`Self::generate_realms`]; all others
    /// take effect at once.
    pub fn edit_realms(
        &self,
        edit: &RealmEdit,
        on_progress: impl FnMut(RealmsProgress),
    ) -> Result<WorldMeta, EngineError> {
        let observer = self.begin_realms(on_progress);
        match self.with_world(|w| w.begin_realm_edit(edit))? {
            RealmsStep::Done(meta) => Ok(*meta),
            RealmsStep::Recompute(prepared) => self.finish_realms(observer, *prepared),
        }
    }

    /// Takes back the last change to the political map, and stops one in the making.
    pub fn undo_realms(&self) -> Result<WorldMeta, EngineError> {
        self.with_world(|w| {
            self.cancel_realms();
            Ok(w.undo_realms())
        })
    }

    /// Takes back the last [`Self::undo_realms`], and stops a political map in the making.
    pub fn redo_realms(&self) -> Result<WorldMeta, EngineError> {
        self.with_world(|w| {
            self.cancel_realms();
            Ok(w.redo_realms())
        })
    }

    /// Claims the slot for making a political map, which supersedes any earlier one.
    fn begin_realms<F>(&self, on_progress: F) -> SessionObserver<'_, F> {
        SessionObserver {
            latest: &self.realms_generation,
            generation: self.realms_generation.fetch_add(1, Ordering::SeqCst) + 1,
            on_progress,
        }
    }

    fn run_realms(
        &self,
        task: RealmsTask,
        on_progress: impl FnMut(RealmsProgress),
    ) -> Result<WorldMeta, EngineError> {
        let observer = self.begin_realms(on_progress);
        let prepared = self.with_world(|w| w.prepare_realms(task))?;
        self.finish_realms(observer, prepared)
    }

    fn finish_realms(
        &self,
        mut observer: SessionObserver<'_, impl FnMut(RealmsProgress)>,
        prepared: PreparedRealms,
    ) -> Result<WorldMeta, EngineError> {
        let map = prepared.run(&mut |fraction| {
            observer.forward(RealmsProgress { fraction });
            if observer.is_superseded() {
                return Err(EngineError::Cancelled);
            }
            Ok(())
        })?;
        self.with_world(|w| {
            if observer.is_superseded() {
                return Err(EngineError::Cancelled);
            }
            Ok(w.commit_realms(map))
        })
    }

    /// Removes the political map from this world, and stops one in the making.
    pub fn clear_realms(&self) -> Result<WorldMeta, EngineError> {
        self.with_world(|w| {
            self.cancel_realms();
            Ok(w.clear_realms())
        })
    }

    /// Runs `f` on the open region without holding up the world.
    pub fn with_region<T>(
        &self,
        f: impl FnOnce(&RegionMap) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        let map = self.with_world(|w| w.region())?;
        f(&map)
    }

    /// Computes a regional frame tightly enclosing a world province or realm.
    pub fn frame_for_focus(&self, focus: RegionFocus) -> Result<RegionFrame, EngineError> {
        self.with_world(|w| w.frame_for_focus(focus))
    }

    /// Returns live-projected world features plus any saved regional settlements and routes.
    pub fn region_realms_view(&self) -> Result<Option<RegionRealmsView>, EngineError> {
        self.with_world(|w| w.region_realms_view())
    }

    /// Encodes a regional layer (including `Realms` and `Population`) for the open region.
    pub fn region_layer_wire_bytes(
        &self,
        layer: crate::LayerId,
        month: Option<usize>,
    ) -> Result<Vec<u8>, EngineError> {
        self.with_world(|w| w.region_layer_wire_bytes(layer, month))
    }

    /// Generates regional towns, villages, and roads for the open region.
    pub fn generate_region_realms(
        &self,
        settings: RegionalRealmSettings,
    ) -> Result<WorldMeta, EngineError> {
        self.with_world(|w| w.generate_region_realms(settings))
    }

    /// Updates regional settlements for the open region after world changes.
    pub fn update_region_realms(&self) -> Result<WorldMeta, EngineError> {
        self.with_world(WorldState::update_region_realms)
    }

    /// Applies one regional settlement edit (rename, add, move, remove, set tier).
    pub fn edit_region_realms(&self, edit: RegionalEdit) -> Result<WorldMeta, EngineError> {
        self.with_world(|w| w.edit_region_realms(edit))
    }

    /// Undoes the last regional settlement edit for the open region.
    pub fn undo_region_realms(&self) -> Result<WorldMeta, EngineError> {
        self.with_world(WorldState::undo_region_realms)
    }

    /// Redoes an undone regional settlement edit for the open region.
    pub fn redo_region_realms(&self) -> Result<WorldMeta, EngineError> {
        self.with_world(WorldState::redo_region_realms)
    }

    /// Shows what edits to the open world's plates lead to, without changing it.
    ///
    /// See [`preview_plates_wire`] for the layout of the returned frame.
    pub fn preview_plates(&self, req: &PlatePreviewRequest) -> Result<Vec<u8>, EngineError> {
        let snapshot = self.with_world(|w| w.plates_snapshot())?;
        let replay_slot = || {
            self.plate_replay
                .lock()
                .map_err(|_| EngineError::SessionPoisoned)
        };
        // Taken out while in use, so that a second preview starts over instead of waiting.
        let mut replay = std::mem::take(&mut *replay_slot()?);
        let frame = preview_plates_wire(&snapshot, req, &mut replay);
        *replay_slot()? = replay;
        frame
    }

    /// Edits the plates of the open world and rebuilds its terrain from them in one undo step.
    ///
    /// Like [`Self::create_world`], this supersedes earlier builds and can be stopped with
    /// [`Self::cancel_world_build`]; the open world stays as it is until the terrain is ready.
    pub fn rebuild_plates(
        &self,
        req: &PlateEditRequest,
        on_progress: impl FnMut(WorldBuildProgress),
    ) -> Result<WorldMeta, EngineError> {
        let mut observer = self.begin_build(on_progress);
        let snapshot = self.with_world(|w| w.plates_snapshot())?;
        let built = build_from_plates(&snapshot, req, &mut observer)?;
        self.with_world(|w| {
            if observer.is_superseded() {
                return Err(EngineError::Cancelled);
            }
            self.bump_generation();
            w.commit_plates(built)
        })
    }

    /// Runs a full simulation, superseding any earlier in-flight run.
    ///
    /// Progress events are forwarded to `on_progress` until the run is superseded; a superseded
    /// run returns [`EngineError::Cancelled`] and never commits.
    pub fn run_simulation(
        &self,
        params: PlanetParams,
        sim_config: Option<SimConfig>,
        on_progress: impl FnMut(SimProgressEvent),
    ) -> Result<SimSummary, EngineError> {
        let generation = self.bump_generation();
        // Snapshot immutable terrain/config under a short lock so compute runs lock-free.
        let snapshot = self.with_world(|w| w.prepare_simulation(params, sim_config))?;
        let mut observer = SessionObserver {
            latest: &self.sim_generation,
            generation,
            on_progress,
        };
        let output = execute_simulation(&snapshot, &mut observer)?;
        self.with_world(|w| {
            if observer.is_superseded() {
                return Err(EngineError::Cancelled);
            }
            Ok(w.commit_simulation(output))
        })
    }

    /// Runs a global hydraulic + thermal erosion pass, cancelling any earlier in-flight simulation
    /// or erosion pass and committing as a single Undo step if not superseded.
    pub fn run_global_erosion(
        &self,
        config: GlobalErosionConfig,
        on_progress: impl FnMut(ErosionProgress),
    ) -> Result<ErosionRunResult, EngineError> {
        let generation = self.bump_generation();
        let snapshot = self.with_world(|w| w.prepare_global_erosion(config))?;
        let mut observer = SessionObserver {
            latest: &self.sim_generation,
            generation,
            on_progress,
        };
        let output = execute_global_erosion(snapshot, &mut observer)?;
        self.with_world(|w| {
            if observer.is_superseded() {
                return Err(EngineError::Cancelled);
            }
            w.commit_global_erosion(output)
        })
    }
}

/// Forwards progress of one run until a newer one supersedes it.
struct SessionObserver<'a, F> {
    /// Counter that every newer run advances.
    latest: &'a AtomicU64,
    generation: u64,
    on_progress: F,
}

impl<F> SessionObserver<'_, F> {
    fn is_superseded(&self) -> bool {
        self.latest.load(Ordering::Acquire) != self.generation
    }

    fn forward<P>(&mut self, progress: P)
    where
        F: FnMut(P),
    {
        if !self.is_superseded() {
            (self.on_progress)(progress);
        }
    }
}

impl<F: FnMut(WorldBuildProgress)> WorldBuildObserver for SessionObserver<'_, F> {
    fn on_progress(&mut self, progress: WorldBuildProgress) {
        self.forward(progress);
    }

    fn is_cancelled(&self) -> bool {
        self.is_superseded()
    }
}

impl<F: FnMut(ErosionProgress)> ErosionObserver for SessionObserver<'_, F> {
    fn on_progress(&mut self, progress: ErosionProgress) {
        self.forward(progress);
    }

    fn is_cancelled(&self) -> bool {
        self.is_superseded()
    }
}

impl<F: FnMut(SimProgressEvent)> SimObserver for SessionObserver<'_, F> {
    fn on_progress(&mut self, progress: SimProgress) {
        self.forward(SimProgressEvent::from(progress));
    }

    fn is_cancelled(&self) -> bool {
        self.is_superseded()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regional::{RegionDetail, RegionFrame, RegionSettings};
    use crate::tectonics::TectonicParams;
    use crate::world_state::{LayerId, NewWorldTerrain};

    fn small_session() -> WorldSession {
        WorldSession::new(
            WorldState::new_procedural("Session Test", 32, 16, 7).expect("procedural world"),
        )
    }

    #[test]
    fn simulation_commits_and_reports_progress() {
        let session = small_session();
        let mut events = 0_usize;
        let summary = session
            .run_simulation(
                PlanetParams::default(),
                Some(SimConfig::new(36, 18)),
                |_| events += 1,
            )
            .expect("simulation succeeds");
        assert!(events > 0);
        assert_eq!(summary.sim_width, 36);
        assert!(
            session
                .with_world(|w| Ok(w.meta().has_simulation))
                .expect("meta")
        );
    }

    #[test]
    fn terrain_mutation_cancels_in_flight_simulation() {
        let session = small_session();
        let result = session.run_simulation(
            PlanetParams::default(),
            Some(SimConfig::new(36, 18)),
            |_| {
                // Simulate a brush stroke arriving mid-run from another request.
                session.mutate_terrain(|_| Ok(())).expect("mutation");
            },
        );
        assert_eq!(result, Err(EngineError::Cancelled));
        assert!(
            !session
                .with_world(|w| Ok(w.meta().has_simulation))
                .expect("meta")
        );
    }

    fn build_spec(terrain: NewWorldTerrain, width: usize) -> NewWorldSpec {
        NewWorldSpec {
            terrain,
            width,
            height: width / 2,
            sim_width: None,
            sim_height: None,
            params: None,
        }
    }

    #[test]
    fn cancelled_or_failed_builds_leave_the_open_world_untouched() {
        let session = small_session();
        let open_world = || {
            session
                .with_world(|w| Ok((w.meta(), w.layer_wire_bytes(LayerId::Elevation, None))))
                .expect("open world")
        };
        let before = open_world();
        let tectonic = |width| {
            let terrain = NewWorldTerrain::Tectonic {
                name: "Unwanted".to_string(),
                tectonics: TectonicParams::default(),
            };
            build_spec(terrain, width)
        };

        let result = session.create_world(&tectonic(1024), |_| session.cancel_world_build());
        assert_eq!(result, Err(EngineError::Cancelled));
        assert_eq!(open_world(), before);

        // Generators without intermediate steps are dropped when they finish.
        let noise = NewWorldTerrain::Procedural {
            name: "Unwanted".to_string(),
            seed: 3,
            custom: None,
        };
        let result = session.create_world(&build_spec(noise, 64), |_| {
            session.replace_world(|_| Ok(())).expect("project load");
        });
        assert_eq!(result, Err(EngineError::Cancelled));
        assert_eq!(open_world(), before);

        let result = session.create_world(&tectonic(64), |_| {});
        assert!(matches!(result, Err(EngineError::InvalidDimensions { .. })));
        assert_eq!(open_world(), before);
    }

    #[test]
    fn simulations_survive_a_cancelled_build_but_not_a_finished_one() {
        for finish in [false, true] {
            let session = small_session();
            let terrain = NewWorldTerrain::BlankOcean {
                name: "Next".to_string(),
                depth_m: None,
                seed: 0,
            };
            let spec = build_spec(terrain, 32);
            let mut built = false;
            let result = session.run_simulation(
                PlanetParams::default(),
                Some(SimConfig::new(36, 18)),
                |_| {
                    if !built {
                        built = true;
                        let created = session.create_world(&spec, |_| {
                            if !finish {
                                session.cancel_world_build();
                            }
                        });
                        assert_eq!(created.is_ok(), finish);
                    }
                },
            );
            assert_eq!(result.is_ok(), !finish);
        }
    }

    #[test]
    fn param_edits_during_a_run_survive_its_commit() {
        let session = small_session();
        let edited = PlanetParams {
            sea_level_offset_m: 120.0,
            ..PlanetParams::default()
        };
        let mut edited_once = false;
        session
            .run_simulation(
                PlanetParams::default(),
                Some(SimConfig::new(36, 18)),
                |_| {
                    // A debounced slider sync arriving mid-run must not cancel or be reverted.
                    if !edited_once {
                        edited_once = true;
                        session
                            .with_world(|w| w.set_planet_params(edited, None))
                            .expect("param update");
                    }
                },
            )
            .expect("simulation still commits");
        let meta = session.with_world(|w| Ok(w.meta())).expect("meta");
        assert_eq!(meta.params, edited, "mid-run edit must not be clobbered");
        assert!(meta.has_simulation);
        assert!(
            meta.simulation_stale,
            "result predates the edit, so it is stale"
        );
    }

    #[test]
    fn sim_config_pairs_must_be_complete_and_valid() {
        assert_eq!(SimConfig::from_optional(None, None), Ok(None));
        assert_eq!(
            SimConfig::from_optional(Some(36), Some(18)),
            Ok(Some(SimConfig::new(36, 18)))
        );
        assert!(SimConfig::from_optional(Some(36), None).is_err());
        assert!(SimConfig::from_optional(Some(1), Some(1)).is_err());
    }

    #[test]
    fn global_erosion_uses_cached_rain_marks_stale_and_undoes_in_one_step() {
        let session = WorldSession::new(
            WorldState::new_synthetic(
                crate::SyntheticWorldKind::Cordillera,
                128,
                64,
                Some(crate::SyntheticWorldKind::Cordillera.default_seed()),
            )
            .expect("cordillera"),
        );
        session
            .run_simulation(
                PlanetParams::default(),
                Some(SimConfig::new(36, 18)),
                |_| {},
            )
            .expect("initial simulation");
        let elev_before = session
            .with_world(|w| w.layer_wire_bytes(LayerId::Elevation, None))
            .expect("elev before");

        let mut progress_count = 0_usize;
        let res = session
            .run_global_erosion(
                GlobalErosionConfig {
                    iterations: 6,
                    ..GlobalErosionConfig::default()
                },
                |_| progress_count += 1,
            )
            .expect("erosion succeeds");
        assert!(progress_count >= 6);
        assert!(res.summary.used_simulated_weather);
        assert!(res.meta.undo_depth > 0);
        assert!(res.meta.simulation_stale);

        let elev_after = session
            .with_world(|w| w.layer_wire_bytes(LayerId::Elevation, None))
            .expect("elev after");
        assert_ne!(elev_before, elev_after);

        // Single undo restores the exact pre-erosion elevation buffer.
        session
            .mutate_terrain(|w| Ok(w.undo_patch()))
            .expect("undo")
            .expect("patch returned");
        let elev_undone = session
            .with_world(|w| w.layer_wire_bytes(LayerId::Elevation, None))
            .expect("elev undone");
        assert_eq!(elev_before, elev_undone);
    }

    fn region_spec(center_lon_deg: f64) -> RegionSpec {
        RegionSpec {
            name: "  Test Region ".to_string(),
            frame: RegionFrame {
                center_lat_deg: 10.0,
                center_lon_deg,
                width_km: 1_600.0,
                height_km: 1_200.0,
            },
            detail: RegionDetail::Draft,
            settings: RegionSettings::default(),
            focus: None,
        }
    }

    #[test]
    fn regions_need_a_current_simulation_and_keep_their_world() {
        crate::regional::with_test_working_cells(25_000, || {
            let session = small_session();
            let create = || session.create_region(region_spec(20.0), |_| {});
            assert_eq!(create(), Err(EngineError::SimulationRequired));
            assert!(session.with_region(|_| Ok(())).is_err());

            let simulate = || {
                session
                    .run_simulation(
                        PlanetParams::default(),
                        Some(SimConfig::new(36, 18)),
                        |_| {},
                    )
                    .expect("simulation")
            };
            simulate();
            let spec = region_spec(20.0);
            let world_cell_m = crate::grid::EARTH_RADIUS_M * std::f64::consts::PI / 16.0;
            let expected_cell_m = spec.frame.cell_m_for(spec.detail, world_cell_m);
            let meta = create().expect("region").region.expect("open region");
            assert_eq!(meta.spec.name, "Test Region");
            assert!((meta.cell_m - expected_cell_m).abs() < f64::EPSILON);
            assert_eq!(
                (meta.width, meta.height),
                spec.frame.cells_for(expected_cell_m)
            );

            let heights = || {
                session
                    .with_region(|r| r.layer_wire_bytes(LayerId::Elevation, None))
                    .expect("heights")
            };
            for layer in LayerId::ALL {
                let served = session.with_region(|r| r.layer_wire_bytes(layer, None));
                assert_eq!(
                    served.is_ok(),
                    RegionMap::LAYERS.contains(&layer),
                    "{layer:?}"
                );
            }
            let before = heights();
            session
                .mutate_terrain(|w| {
                    let stroke = serde_json::json!({
                        "kind": "raise", "lat_deg": 10.0, "lon_deg": 20.0,
                        "radius_km": 1_500.0, "strength": 1.0,
                    });
                    w.apply_brush_wire_bytes(serde_json::from_value(stroke).expect("stroke"))
                })
                .expect("brush");
            assert_eq!(create(), Err(EngineError::SimulationOutdated));
            assert_eq!(heights(), before, "sculpting the world changed a region");

            session
                .replace_world(|w| {
                    w.create_world(&build_spec(
                        NewWorldTerrain::BlankOcean {
                            name: "Sea".to_string(),
                            depth_m: None,
                            seed: 1,
                        },
                        32,
                    ))
                })
                .expect("new world");
            assert!(session.with_region(|_| Ok(())).is_err());
        });
    }

    #[test]
    fn cancelled_regions_leave_the_open_one_in_place() {
        crate::regional::with_test_working_cells(25_000, || {
            let session = small_session();
            session
                .run_simulation(
                    PlanetParams::default(),
                    Some(SimConfig::new(36, 18)),
                    |_| {},
                )
                .expect("simulation");
            let first = session
                .create_region(region_spec(20.0), |_| {})
                .expect("region");
            let mut reports = 0;
            let cancelled = session.create_region(region_spec(60.0), |_| {
                reports += 1;
                session.cancel_region();
            });
            assert_eq!(cancelled, Err(EngineError::Cancelled));
            assert_eq!(reports, 1);
            let open = session.with_world(|w| Ok(w.meta())).expect("meta");
            assert_eq!(open.region, first.region);
        });
    }

    #[test]
    fn saved_regions_support_open_rename_update_delete_and_outdated() {
        crate::regional::with_test_working_cells(25_000, || {
            let session = small_session();
            let simulate = || {
                session
                    .run_simulation(
                        PlanetParams::default(),
                        Some(SimConfig::new(36, 18)),
                        |_| {},
                    )
                    .expect("simulation")
            };
            simulate();

            let first_meta = session
                .create_region(region_spec(20.0), |_| {})
                .expect("first region");
            let first_id = first_meta.region.as_ref().expect("open").id.clone();
            let first_elev = session
                .with_region(|r| r.layer_wire_bytes(LayerId::Elevation, None))
                .expect("first elev");

            let mut second_spec = region_spec(140.0);
            second_spec.name = "East".to_string();
            let second_meta = session
                .create_region(second_spec, |_| {})
                .expect("second region");
            let second_id = second_meta.region.as_ref().expect("open").id.clone();
            assert_ne!(first_id, second_id);
            assert_eq!(second_meta.regions.len(), 2);
            assert!(!second_meta.regions[0].outdated);
            assert!(!second_meta.regions[1].outdated);

            // Renaming updates both the list and the open region.
            let renamed = session
                .rename_region(&second_id, "  Far East  ")
                .expect("rename");
            assert_eq!(renamed.region.as_ref().expect("open").spec.name, "Far East");
            assert_eq!(renamed.regions[1].spec.name, "Far East");

            // Reopening the first region recalculates identical terrain from saved data.
            let reopened = session.open_region(&first_id).expect("open first");
            assert_eq!(reopened.region.as_ref().expect("open").id, first_id);
            let reopened_elev = session
                .with_region(|r| r.layer_wire_bytes(LayerId::Elevation, None))
                .expect("reopened elev");
            assert_eq!(reopened_elev, first_elev);

            // Re-simulating without any change keeps regions up to date.
            simulate();
            let still_fresh = session.with_world(|w| Ok(w.meta())).expect("meta");
            assert!(still_fresh.regions.iter().all(|r| !r.outdated));

            // Raising terrain inside the first region and re-simulating marks it outdated.
            session
                .mutate_terrain(|w| {
                    let stroke = serde_json::json!({
                        "kind": "raise", "lat_deg": 10.0, "lon_deg": 20.0,
                        "radius_km": 1_500.0, "strength": 1.0,
                    });
                    w.apply_brush_wire_bytes(serde_json::from_value(stroke).expect("stroke"))
                })
                .expect("brush");
            simulate();
            let after_edit = session.with_world(|w| Ok(w.meta())).expect("meta");
            let first_after = after_edit
                .regions
                .iter()
                .find(|r| r.id == first_id)
                .expect("first present");
            assert!(first_after.outdated);
            assert!(after_edit.region.as_ref().expect("open").outdated);

            // Updating preserves permanent ID and name, clears outdated, and refreshes terrain.
            session
                .rename_region(&first_id, "Renamed West")
                .expect("rename first");
            let updated = session.update_region(&first_id, |_| {}).expect("update");
            let updated_open = updated.region.as_ref().expect("open");
            assert_eq!(updated_open.id, first_id);
            assert_eq!(updated_open.spec.name, "Renamed West");
            assert!(!updated_open.outdated);
            assert!(updated_open.revision > first_meta.region.expect("old").revision);

            // Deleting the active region closes it and never reuses its ID.
            let deleted = session.delete_region(&first_id).expect("delete");
            assert!(deleted.region.is_none());
            assert_eq!(deleted.regions.len(), 1);
            assert_eq!(
                session.with_region(|_| Ok(())).err(),
                Some(EngineError::NoRegion)
            );
            assert_eq!(
                session.open_region(&first_id).err(),
                Some(EngineError::RegionNotFound {
                    id: first_id.clone()
                })
            );
            let third = session
                .create_region(region_spec(-20.0), |_| {})
                .expect("third");
            assert_ne!(third.region.expect("third").id, first_id);
        });
    }

    #[test]
    fn regions_opened_in_one_world_never_end_up_in_another() {
        crate::regional::with_test_working_cells(25_000, || {
            let session = small_session();
            session
                .run_simulation(
                    PlanetParams::default(),
                    Some(SimConfig::new(36, 18)),
                    |_| {},
                )
                .expect("simulation");
            let id = session
                .create_region(region_spec(20.0), |_| {})
                .expect("region")
                .region
                .expect("open")
                .id;
            let project = session
                .with_world(|w| w.save_project_bytes())
                .expect("project");

            let prepared = session
                .with_world(|w| w.prepare_open_region(&id))
                .expect("prepared");
            let region = reopen_region(&prepared.snapshot, &prepared.terrain).expect("region");
            // Meanwhile, a world with a region of the same id and revision takes the place of this one.
            let other = session
                .replace_world(|w| w.load_project_bytes(&project))
                .expect("load");
            assert_eq!(other.regions[0].id, id);

            let late = session.with_world(|w| w.commit_open_region(&id, &prepared, region));
            assert_eq!(late, Err(EngineError::Cancelled));
            assert!(session.with_region(|_| Ok(())).is_err());
            assert!(session.open_region(&id).is_ok());
        });
    }

    fn simulated_session() -> WorldSession {
        let session = WorldSession::new(
            WorldState::new_synthetic(
                crate::terrain::SyntheticWorldKind::Archipelago,
                128,
                64,
                Some(7),
            )
            .expect("archipelago"),
        );
        session
            .run_simulation(
                PlanetParams::default(),
                Some(SimConfig::new(36, 18)),
                |_| {},
            )
            .expect("simulation");
        session
    }

    fn realms_revision(session: &WorldSession) -> Option<u64> {
        session
            .with_world(|w| Ok(w.meta().realms.map(|realms| realms.revision)))
            .expect("meta")
    }

    #[test]
    fn realms_report_rising_progress_and_leave_the_world_usable() {
        let session = simulated_session();
        let mut shares = Vec::new();
        let meta = session
            .generate_realms(RealmSettings::default(), None, |p| {
                // The world is not locked meanwhile.
                session.with_world(|w| Ok(w.meta())).expect("meta");
                shares.push(p.fraction);
            })
            .expect("realms");
        assert!(meta.realms.is_some_and(|r| !r.outdated && r.revision == 1));
        assert!(shares.is_sorted(), "{shares:?}");
        assert_eq!(shares.last(), Some(&1.0));
        assert!(shares.len() > 5);
        let updated = session.update_realms(|_| {}).expect("update");
        assert!(updated.realms.is_some_and(|r| r.revision == 2));
    }

    #[test]
    fn cancelled_realms_leave_the_map_as_it_was() {
        let session = simulated_session();
        let cancelled = session.generate_realms(RealmSettings::default(), None, |p| {
            if p.fraction > 0.5 {
                session.cancel_realms();
            }
        });
        assert_eq!(cancelled, Err(EngineError::Cancelled));
        assert_eq!(realms_revision(&session), None);

        session
            .generate_realms(RealmSettings::default(), None, |_| {})
            .expect("realms");
        let cancelled = session.update_realms(|_| session.cancel_realms());
        assert_eq!(cancelled, Err(EngineError::Cancelled));
        assert_eq!(realms_revision(&session), Some(1));
        let replaced = session.generate_realms(RealmSettings::default(), None, |_| {
            session
                .replace_world(|w| {
                    *w = WorldState::new_procedural("Other", 32, 16, 1)?;
                    Ok(())
                })
                .expect("another world");
        });
        assert_eq!(replaced, Err(EngineError::Cancelled));
        assert_eq!(realms_revision(&session), None);
    }

    #[test]
    fn realms_of_a_world_that_changed_meanwhile_are_outdated() {
        let session = simulated_session();
        let meta = session
            .generate_realms(RealmSettings::default(), None, |_| {
                let params = PlanetParams {
                    moisture_factor: 1.2,
                    ..PlanetParams::default()
                };
                session
                    .with_world(|w| w.set_planet_params(params, None))
                    .expect("params");
            })
            .expect("realms");
        assert!(meta.realms.expect("made").outdated);
    }
}
