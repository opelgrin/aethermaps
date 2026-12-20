use thiserror::Error;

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

    /// Requested an unknown raster layer identifier.
    #[error("unknown layer identifier: `{name}`")]
    UnknownLayer { name: String },

    /// Malformed or unsupported heightmap image input.
    #[error("invalid heightmap image: {detail}")]
    InvalidImage { detail: String },

    /// Malformed, corrupt, or unsupported `.aether` project archive.
    #[error("invalid project archive: {detail}")]
    InvalidProject { detail: String },

    /// Export operation failed (invalid option, crop bounds, or I/O error).
    #[error("export failed: {detail}")]
    ExportFailed { detail: String },

    /// Requested an editor operation scheduled for a later milestone.
    #[error("{feature} is not yet implemented")]
    NotImplemented { feature: &'static str },
}
