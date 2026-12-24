//! Progress reporting and cancellation while a new world is being generated.

use serde::{Deserialize, Serialize};

/// Named stage of world generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorldBuildStage {
    /// The whole terrain of a generator that runs in a single step.
    Terrain,
    /// Tectonic worlds: plates, continents, and their history.
    Layout,
    /// Tectonic worlds: mountains rise while rivers wear them down.
    Mountains,
    /// Tectonic worlds: finer valleys and coastlines.
    Valleys,
}

impl WorldBuildStage {
    /// Stages of a tectonic world, in order.
    pub const TECTONIC: [Self; 3] = [Self::Layout, Self::Mountains, Self::Valleys];

    /// Short human-readable label for progress bars.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Terrain => "Shaping terrain",
            Self::Layout => "Drifting continents apart",
            Self::Mountains => "Raising and wearing down mountains",
            Self::Valleys => "Carving valleys and coasts",
        }
    }

    /// Position (from 1) of this stage and the number of stages it belongs to.
    #[must_use]
    pub const fn step(self) -> (u32, u32) {
        match self {
            Self::Terrain => (1, 1),
            Self::Layout => (1, 3),
            Self::Mountains => (2, 3),
            Self::Valleys => (3, 3),
        }
    }
}

/// Progress update emitted while a world is generated.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldBuildProgress {
    /// Stage being worked on.
    pub stage: WorldBuildStage,
    /// Human-readable stage label.
    pub stage_label: String,
    /// Position of the stage, from 1.
    pub step: u32,
    /// Number of stages this world goes through.
    pub steps: u32,
    /// Share of the whole build that is done, in `[0.0, 1.0]`.
    pub fraction: f32,
    /// What the stage is doing right now; may be empty.
    pub message: String,
}

impl WorldBuildProgress {
    /// Update for `stage` with the given overall fraction.
    #[must_use]
    pub fn new(stage: WorldBuildStage, fraction: f32, message: impl Into<String>) -> Self {
        let (step, steps) = stage.step();
        Self {
            stage,
            stage_label: stage.label().to_string(),
            step,
            steps,
            fraction,
            message: message.into(),
        }
    }
}

/// Cooperative progress and cancellation hook for world generation.
pub trait WorldBuildObserver {
    /// Receives a progress update.
    fn on_progress(&mut self, _progress: WorldBuildProgress) {}

    /// Returns `true` once the caller no longer wants the world.
    fn is_cancelled(&self) -> bool {
        false
    }
}

/// [`WorldBuildObserver`] that ignores progress and never cancels.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopWorldBuildObserver;

impl WorldBuildObserver for NoopWorldBuildObserver {}
