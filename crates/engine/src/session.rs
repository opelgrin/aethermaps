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
use crate::world_state::{
    ErosionRunResult, SimProgressEvent, SimSummary, WorldState, execute_global_erosion,
    execute_simulation,
};

/// Authoritative world plus a simulation generation counter used for cooperative cancellation.
#[derive(Debug)]
pub struct WorldSession {
    world: Mutex<WorldState>,
    sim_generation: AtomicU64,
}

impl WorldSession {
    /// Wraps `world` in a new session.
    #[must_use]
    pub const fn new(world: WorldState) -> Self {
        Self {
            world: Mutex::new(world),
            sim_generation: AtomicU64::new(0),
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, WorldState>, EngineError> {
        self.world.lock().map_err(|_| EngineError::SessionPoisoned)
    }

    fn bump_generation(&self) -> u64 {
        self.sim_generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn is_current(&self, generation: u64) -> bool {
        self.sim_generation.load(Ordering::Acquire) == generation
    }

    /// Runs `f` with exclusive access to the world without affecting in-flight simulations.
    pub fn with_world<T>(
        &self,
        f: impl FnOnce(&mut WorldState) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        f(&mut *self.lock()?)
    }

    /// Cancels any in-flight simulation, then runs a terrain-replacing mutation (brush, undo/redo,
    /// new world, import, project load) with exclusive access to the world.
    pub fn mutate_terrain<T>(
        &self,
        f: impl FnOnce(&mut WorldState) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        self.bump_generation();
        self.with_world(f)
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
            session: self,
            generation,
            on_progress,
        };
        let output = execute_simulation(&snapshot, &mut observer)?;
        self.with_world(|w| {
            if !self.is_current(generation) {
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
        let mut observer = SessionErosionObserver {
            session: self,
            generation,
            on_progress,
        };
        let output = execute_global_erosion(&snapshot, &mut observer)?;
        self.with_world(|w| {
            if !self.is_current(generation) {
                return Err(EngineError::Cancelled);
            }
            w.commit_global_erosion(output)
        })
    }
}

struct SessionErosionObserver<'a, F> {
    session: &'a WorldSession,
    generation: u64,
    on_progress: F,
}

impl<F: FnMut(ErosionProgress)> ErosionObserver for SessionErosionObserver<'_, F> {
    fn on_progress(&mut self, progress: ErosionProgress) {
        if !self.is_cancelled() {
            (self.on_progress)(progress);
        }
    }

    fn is_cancelled(&self) -> bool {
        !self.session.is_current(self.generation)
    }
}

struct SessionObserver<'a, F> {
    session: &'a WorldSession,
    generation: u64,
    on_progress: F,
}

impl<F: FnMut(SimProgressEvent)> SimObserver for SessionObserver<'_, F> {
    fn on_progress(&mut self, progress: SimProgress) {
        if !self.is_cancelled() {
            (self.on_progress)(SimProgressEvent::from(progress));
        }
    }

    fn is_cancelled(&self) -> bool {
        !self.session.is_current(self.generation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            .with_world(|w| w.layer_binary(crate::LayerId::Elevation, None))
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
        assert!(res.summary.used_simulated_rain);
        assert!(res.meta.undo_depth > 0);
        assert!(res.meta.simulation_stale);

        let elev_after = session
            .with_world(|w| w.layer_binary(crate::LayerId::Elevation, None))
            .expect("elev after");
        assert_ne!(elev_before.bytes, elev_after.bytes);

        // Single undo restores the exact pre-erosion elevation buffer.
        session
            .mutate_terrain(|w| Ok(w.undo_patch()))
            .expect("undo")
            .expect("patch returned");
        let elev_undone = session
            .with_world(|w| w.layer_binary(crate::LayerId::Elevation, None))
            .expect("elev undone");
        assert_eq!(elev_before.bytes, elev_undone.bytes);
    }
}
