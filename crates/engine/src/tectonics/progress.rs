//! Turns finished pieces of work into an even overall progress fraction.

use crate::error::EngineError;
use crate::world_build::{WorldBuildObserver, WorldBuildProgress, WorldBuildStage};

/// Relative cost of each stage, measured in release builds. Only the evenness of the progress bar
/// depends on these.
const LAYOUT_WORK: f64 = 1.0;
const HISTORY_WORK: f64 = 6.0;
/// Cost of the first doubling; each further one has four times the cells.
const FIRST_DOUBLING_WORK: f64 = 6.0;

/// Work done so far in one build.
pub(super) struct Progress<'a> {
    observer: &'a mut dyn WorldBuildObserver,
    done: f64,
    total: f64,
}

impl<'a> Progress<'a> {
    /// Progress of a build with a layout, the history, and `doublings` refinements.
    pub(super) fn new(observer: &'a mut dyn WorldBuildObserver, doublings: u32) -> Self {
        let refinement: f64 = (1..=doublings).map(Self::doubling_work).sum();
        Self {
            observer,
            done: 0.0,
            total: LAYOUT_WORK + HISTORY_WORK + refinement,
        }
    }

    fn doubling_work(level: u32) -> f64 {
        FIRST_DOUBLING_WORK * 4.0_f64.powi(level.cast_signed() - 1)
    }

    /// Announces what comes next, or stops the build if it is no longer wanted.
    pub(super) fn begin(
        &mut self,
        stage: WorldBuildStage,
        message: impl Into<String>,
    ) -> Result<(), EngineError> {
        let fraction = crate::grid::to_f32((self.done / self.total).min(1.0));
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

    /// Records a finished `share` of the refinement to `level`.
    pub(super) fn doubling_done(&mut self, level: u32, share: f64) {
        self.done += Self::doubling_work(level) * share;
    }
}
