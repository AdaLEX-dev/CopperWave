//! Physical constants and target-hardware parameters shared across CopperWave.

/// Speed of light in vacuum (m/s), CODATA 2018 exact value.
pub const C0: f64 = 299_792_458.0;

/// Vacuum permittivity (F/m), CODATA 2018.
pub const EPS0: f64 = 8.854_187_812_8e-12;

/// Vacuum permeability (H/m), CODATA 2018.
pub const MU0: f64 = 1.256_637_062_12e-6;

/// Peak theoretical HBM/GDDR memory bandwidth of the Intel Arc B580 (GB/s).
pub const B580_PEAK_BANDWIDTH_GBS: f64 = 456.0;

/// Left/right ghost margin along the coalesced x axis.
///
/// Eight FP32 elements equal 32 bytes, so placing the first interior cell at
/// `x = HALO_X` aligns every warp row access with a 32-byte memory sector when
/// the row stride (`sx`) is a multiple of eight. The right side keeps at least
/// eight cells too because `sx` is rounded up to that granularity. With the
/// 16-lane x workgroup dimension, each row access is a pair of full 32-byte
/// sectors.
pub const HALO_X: u32 = 8;

/// Ghost margin along y: one cell is enough for the +/-1 stencil neighbor and
/// keeps the cache footprint compact.
pub const HALO_Y: u32 = 1;

/// Ghost margin along z: one cell is enough for the +/-1 stencil neighbor.
pub const HALO_Z: u32 = 1;

/// Compute workgroup size used by both WGSL entry points.
pub const WORKGROUP_SIZE: [u32; 3] = [16, 8, 2];

/// Minimum algorithmic traffic per active cell and timestep, in bytes.
///
/// Six FP32 field arrays are each read once and written once per full step
/// (`6 * 2 * 4 = 48` bytes). The compact material mask stores 16 two-bit IDs
/// per `u32`, which adds `4 / 16 = 0.25` bytes per cell.
///
/// This is a lower-bound algorithmic model: stencil neighbors, cache reuse and
/// padding mean the physical DRAM traffic differs. It is the denominator used
/// consistently for the effective-bandwidth metric in Stage 1.
pub const EFFECTIVE_BYTES_PER_CELL_STEP: f64 = 48.25;
