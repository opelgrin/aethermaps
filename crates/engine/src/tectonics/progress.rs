//! Turns finished pieces of work into an even overall progress fraction.

use crate::error::EngineError;
use crate::world_build::{WorldBuildObserver, WorldBuildProgress, WorldBuildStage};

/// Relative cost of each stage, measured in release builds. Only the evenness of the progress bar
/// depends on these.
const LAYOUT_WORK: f64 = 1.0;
const HISTORY_WORK: f64 = 45.0;
const DETAIL_WORK: f64 = 45.0;
const TOTAL_WORK: f64 = LAYOUT_WORK + HISTORY_WORK + DETAIL_WORK;

/// Work done so far in one build.
pub(super) struct Progress<'a> {
    observer: &'a mut dyn WorldBuildObserver,
    done: f64,
}

impl<'a> Progress<'a> {
    /// Progress of a build that has not started.
    pub(super) fn new(observer: &'a mut dyn WorldBuildObserver) -> Self {
        Self {
            observer,
            done: 0.0,
        }
    }

    /// Announces what comes next, or stops the build if it is no longer wanted.
    pub(super) fn begin(
        &mut self,
        stage: WorldBuildStage,
        message: impl Into<String>,
    ) -> Result<(), EngineError> {
        let fraction = crate::grid::to_f32((self.done / TOTAL_WORK).min(1.0));
        self.observer
            .on_progress(WorldBuildProgress::new(stage, fraction, message));
        if self.observer.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        Ok(())
    }

    /// Records the finished layout.
    pub(super) const fn layout_done(&mut self) {
        self.done += LAYOUT_WORK;
    }

    /// Records a finished `share` of the uplift history.
    pub(super) const fn history_done(&mut self, share: f64) {
        self.done += HISTORY_WORK * share;
    }

    /// Records a finished `share` of the finest map's detail.
    pub(super) const fn detail_done(&mut self, share: f64) {
        self.done += DETAIL_WORK * share;
    }
}
