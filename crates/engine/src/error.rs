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
}
