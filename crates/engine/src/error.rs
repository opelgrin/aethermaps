use serde::Serialize;
use thiserror::Error;

/// Shell-level code for a malformed request (bad query, body or header) that never reached the engine.
pub const CODE_BAD_REQUEST: &str = "bad_request";
/// Shell-level code for a route or resource that does not exist.
pub const CODE_NOT_FOUND: &str = "not_found";
/// Shell-level code for a failure outside the engine (worker crash, I/O in the shell).
pub const CODE_INTERNAL: &str = "internal";

/// Wire shape shared by every shell for a failed command: a stable machine-readable `code` plus a
/// human-readable `message`. Clients branch on `code` and only ever display `message`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ErrorPayload {
    pub code: &'static str,
    pub message: String,
    /// Position of the plate edit at fault in the list that was sent, if it was one of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edit_index: Option<usize>,
}

impl ErrorPayload {
    /// Builds a payload for a shell-level failure (see the `CODE_*` constants).
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            edit_index: None,
        }
    }
}

impl From<&EngineError> for ErrorPayload {
    fn from(err: &EngineError) -> Self {
        Self {
            edit_index: err.edit_index(),
            ..Self::new(err.code(), err.to_string())
        }
    }
}

impl From<EngineError> for ErrorPayload {
    fn from(err: EngineError) -> Self {
        Self::from(&err)
    }
}

/// Errors returned by `aether-engine` operations.
#[derive(Debug, Error, Clone, PartialEq)]
pub enum EngineError {
    /// Grid dimensions must both be non-zero.
    #[error("invalid grid dimensions: {width}x{height} (both must be > 0)")]
    InvalidDimensions { width: usize, height: usize },

    /// Flat buffer length did not match `width * height`.
    #[error("buffer length mismatch: expected {expected}, got {actual}")]
    BufferLengthMismatch { expected: usize, actual: usize },

    /// A planetary parameter was non-finite or outside its supported physical bounds.
    #[error("parameter `{name}` value {value} is outside allowed range [{min}, {max}]")]
    InvalidParameter {
        name: &'static str,
        value: f32,
        min: f32,
        max: f32,
    },

    /// Input raster contained `NaN` or `Inf`.
    #[error("non-finite floating-point value encountered in {context}")]
    NonFiniteValue { context: &'static str },

    /// Two grids that must share identical dimensions had mismatched shapes.
    #[error(
        "grid dimension mismatch in {context}: expected {expected_width}x{expected_height}, got {actual_width}x{actual_height}"
    )]
    GridDimensionMismatch {
        context: &'static str,
        expected_width: usize,
        expected_height: usize,
        actual_width: usize,
        actual_height: usize,
    },

    /// An iterative PDE solve stopped before reaching its residual tolerance.
    #[error(
        "PDE solve did not converge in {context}: {iterations} iterations, relative residual {relative_residual:e}"
    )]
    SolverNotConverged {
        context: &'static str,
        iterations: usize,
        relative_residual: f64,
    },

    /// Simulation was cancelled by the caller's observer.
    #[error("simulation cancelled")]
    Cancelled,

    /// A thread panicked while holding the shared [`crate::WorldSession`] lock.
    #[error("world state lock poisoned")]
    SessionPoisoned,

    /// Requested climate or hydrology output before running a simulation.
    #[error("climate simulation has not been run yet")]
    SimulationRequired,

    /// Needed a simulation of the terrain and settings as they are now.
    #[error("the climate simulation is older than the terrain or settings; run it again")]
    SimulationOutdated,

    /// No region has been made from the open world.
    #[error("no regional map is open")]
    NoRegion,

    /// No political map has been generated for the open world.
    #[error("no political map has been generated yet")]
    NoRealms,

    /// Change to the political map that makes no sense there.
    #[error("{detail}")]
    InvalidRealmEdit { detail: String },

    /// Requested a saved regional map that does not exist.
    #[error("regional map `{id}` was not found")]
    RegionNotFound { id: String },

    /// Requested an unknown raster layer identifier.
    #[error("unknown layer identifier: `{name}`")]
    UnknownLayer { name: String },

    /// Malformed or unsupported heightmap image input.
    #[error("invalid heightmap image: {detail}")]
    InvalidImage { detail: String },

    /// Malformed, corrupt, or unsupported `.aether` project archive.
    #[error("invalid project archive: {detail}")]
    InvalidProject { detail: String },

    /// Plate layout or plate edit that no world can be built from.
    #[error("invalid plates: {detail}")]
    InvalidPlates { detail: String },

    /// One of several plate edits could not be applied. Reads like the error that `source` holds.
    #[error("{source}")]
    RejectedEdit {
        /// Position of the edit in the list.
        index: usize,
        source: Box<Self>,
    },

    /// The open world has no plates.
    #[error("this world has no plates to edit")]
    NoPlates,

    /// Export operation failed (invalid option, crop bounds, or I/O error).
    #[error("export failed: {detail}")]
    ExportFailed { detail: String },

    /// Requested an editor operation scheduled for a later milestone.
    #[error("{feature} is not yet implemented")]
    NotImplemented { feature: &'static str },
}

impl EngineError {
    /// Stable, machine-readable identifier for this error kind (`snake_case`).
    ///
    /// Codes are part of the IPC contract with the UI: never rename one, and never reuse a
    /// retired code for a different meaning. The human-readable text is [`Display`](std::fmt::Display).
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidDimensions { .. } => "invalid_dimensions",
            Self::BufferLengthMismatch { .. } => "buffer_length_mismatch",
            Self::InvalidParameter { .. } => "invalid_parameter",
            Self::NonFiniteValue { .. } => "non_finite_value",
            Self::GridDimensionMismatch { .. } => "grid_dimension_mismatch",
            Self::SolverNotConverged { .. } => "solver_not_converged",
            Self::Cancelled => "cancelled",
            Self::SessionPoisoned => "session_poisoned",
            Self::SimulationRequired => "simulation_required",
            Self::SimulationOutdated => "simulation_outdated",
            Self::NoRegion => "no_region",
            Self::NoRealms => "no_realms",
            Self::InvalidRealmEdit { .. } => "invalid_realm_edit",
            Self::RegionNotFound { .. } => "region_not_found",
            Self::UnknownLayer { .. } => "unknown_layer",
            Self::InvalidImage { .. } => "invalid_image",
            Self::InvalidProject { .. } => "invalid_project",
            Self::InvalidPlates { .. } => "invalid_plates",
            Self::RejectedEdit { source, .. } => source.code(),
            Self::NoPlates => "no_plates",
            Self::ExportFailed { .. } => "export_failed",
            Self::NotImplemented { .. } => "not_implemented",
        }
    }

    /// Position of the plate edit at fault, if the error comes from one of several.
    #[must_use]
    pub const fn edit_index(&self) -> Option<usize> {
        match self {
            Self::RejectedEdit { index, .. } => Some(*index),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every_variant() -> Vec<(EngineError, &'static str)> {
        vec![
            (
                EngineError::InvalidDimensions {
                    width: 0,
                    height: 1,
                },
                "invalid_dimensions",
            ),
            (
                EngineError::BufferLengthMismatch {
                    expected: 2,
                    actual: 1,
                },
                "buffer_length_mismatch",
            ),
            (
                EngineError::InvalidParameter {
                    name: "x",
                    value: 2.0,
                    min: 0.0,
                    max: 1.0,
                },
                "invalid_parameter",
            ),
            (
                EngineError::NonFiniteValue { context: "t" },
                "non_finite_value",
            ),
            (
                EngineError::GridDimensionMismatch {
                    context: "t",
                    expected_width: 1,
                    expected_height: 1,
                    actual_width: 2,
                    actual_height: 2,
                },
                "grid_dimension_mismatch",
            ),
            (
                EngineError::SolverNotConverged {
                    context: "t",
                    iterations: 1,
                    relative_residual: 0.5,
                },
                "solver_not_converged",
            ),
            (EngineError::Cancelled, "cancelled"),
            (EngineError::SessionPoisoned, "session_poisoned"),
            (EngineError::SimulationRequired, "simulation_required"),
            (EngineError::SimulationOutdated, "simulation_outdated"),
            (EngineError::NoRegion, "no_region"),
            (EngineError::NoRealms, "no_realms"),
            (
                EngineError::InvalidRealmEdit { detail: "d".into() },
                "invalid_realm_edit",
            ),
            (
                EngineError::RegionNotFound {
                    id: "region-1".to_string(),
                },
                "region_not_found",
            ),
            (
                EngineError::UnknownLayer { name: "x".into() },
                "unknown_layer",
            ),
            (
                EngineError::InvalidImage { detail: "d".into() },
                "invalid_image",
            ),
            (
                EngineError::InvalidProject { detail: "d".into() },
                "invalid_project",
            ),
            (
                EngineError::InvalidPlates { detail: "d".into() },
                "invalid_plates",
            ),
            (EngineError::NoPlates, "no_plates"),
            (
                EngineError::ExportFailed { detail: "d".into() },
                "export_failed",
            ),
            (
                EngineError::NotImplemented { feature: "f" },
                "not_implemented",
            ),
        ]
    }

    /// Codes are an IPC contract: this table must only ever grow.
    #[test]
    fn codes_are_stable() {
        for (err, code) in every_variant() {
            assert_eq!(err.code(), code, "code for {err:?}");
        }
    }

    #[test]
    fn codes_are_unique_snake_case() {
        let variants = every_variant();
        let mut seen = std::collections::HashSet::new();
        for (err, _) in &variants {
            let code = err.code();
            assert!(
                !code.is_empty() && code.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "`{code}` is not snake_case"
            );
            assert!(seen.insert(code), "duplicate code `{code}`");
        }
        for shell in [CODE_BAD_REQUEST, CODE_NOT_FOUND, CODE_INTERNAL] {
            assert!(seen.insert(shell), "shell code `{shell}` collides");
        }
    }

    #[test]
    fn payload_serializes_code_and_message() {
        let payload = ErrorPayload::from(EngineError::Cancelled);
        assert_eq!(
            serde_json::to_value(&payload).expect("serializes"),
            serde_json::json!({ "code": "cancelled", "message": "simulation cancelled" })
        );
    }

    #[test]
    fn rejected_edits_read_like_their_cause_and_name_the_edit() {
        let source = EngineError::InvalidPlates { detail: "d".into() };
        let payload = ErrorPayload::from(EngineError::RejectedEdit {
            index: 2,
            source: Box::new(source),
        });
        assert_eq!(
            serde_json::to_value(&payload).expect("serializes"),
            serde_json::json!({
                "code": "invalid_plates",
                "message": "invalid plates: d",
                "edit_index": 2,
            })
        );
    }
}
