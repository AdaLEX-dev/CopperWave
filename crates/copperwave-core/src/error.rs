//! Error types for `copperwave-core`.

use thiserror::Error;

/// Errors returned by the CopperWave core engine.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid grid dimensions {nx}x{ny}x{nz}: {reason}")]
    InvalidGrid {
        nx: u32,
        ny: u32,
        nz: u32,
        reason: String,
    },

    #[error("grid dimensions mismatch: solver is {expected:?}, material grid is {got:?}")]
    GridMismatch { expected: [u32; 3], got: [u32; 3] },

    #[error("coordinate ({x}, {y}, {z}) is outside material grid {dims:?}")]
    MaterialOutOfBounds {
        x: u32,
        y: u32,
        z: u32,
        dims: [u32; 3],
    },

    #[error("invalid material ID {0}: expected 0 (vacuum), 1 (FR-4) or 2 (PEC)")]
    InvalidMaterial(u8),

    #[error("invalid solver parameter: {0}")]
    InvalidParameter(String),

    #[error("no Vulkan adapter available: {0}")]
    AdapterUnavailable(String),

    #[error("failed to create Vulkan device: {0}")]
    DeviceRequest(String),

    #[error("GPU device poll failed: {0}")]
    Poll(String),

    #[error("GPU buffer mapping failed: {0}")]
    BufferMap(String),

    #[error("GPU mapped-range access failed: {0}")]
    MapRange(String),

    #[error("GPU readback callback channel closed unexpectedly")]
    ReadbackChannelClosed,

    #[error("non-finite field value {value} at padded index {index}; simulation diverged")]
    NonFiniteField { index: usize, value: f32 },

    #[error("slice factor {slice_z} is outside grid depth {nz}")]
    InvalidSlice { slice_z: u32, nz: u32 },

    #[error("requested parameter slots [{first}, {first} + {count}) exceed capacity {capacity}")]
    ParameterRange {
        first: usize,
        count: usize,
        capacity: usize,
    },

    #[error("buffer size mismatch: expected {expected} bytes, received {actual}")]
    BufferSize { expected: usize, actual: usize },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
