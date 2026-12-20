//! # CopperWave Core
//!
//! Vendor-agnostic, GPU-accelerated 3D FDTD electromagnetic solver built on
//! `wgpu` 31 (Vulkan backend) and WGSL compute shaders.
//!
//! Stage 1 provides the halo-padded SoA Yee-grid engine, WGSL `update_h` /
//! `update_e` kernels, 2-bit material mask, dynamic-offset per-step uniforms,
//! benchmark timing and PPM slice rendering.
//!
//! Stage 2 adds:
//! - Roden-Gedney CFS-CPML with 24 compact face-only `psi` slabs and dedicated
//!   boundary-slab dispatches for the six faces (no full-grid `psi` arrays and
//!   no CPML branching in the interior passes),
//! - configurable lumped `Ez` ports with Thevenin impedance, GPU-side Ampere
//!   loop current, and a compact per-step V/I time-series buffer,
//! - multi-port-ready descriptor tables and waveform readback.

pub mod constants;
pub mod cpml;
pub mod error;
pub mod fdtd;
pub mod gpu;
pub mod grid;
pub mod material;
pub mod params;
pub mod port;
pub mod render;
pub mod signal;
pub mod sparam;

pub use constants::{
    B580_PEAK_BANDWIDTH_GBS, C0, EFFECTIVE_BYTES_PER_CELL_STEP, EPS0, HALO_X, HALO_Y, HALO_Z, MU0,
};
pub use cpml::{
    BoundaryCondition, CPML_FACE_COUNT, CPML_PSI_TERMS_PER_FACE, CpmlCoeffs, CpmlConfig,
    CpmlPsiLayout, MAX_CPML_CELLS,
};
pub use error::CoreError;
pub use fdtd::{
    BenchmarkTiming, CaptureSummary, FdtdSolver, FieldComponent, MemoryStats, SolverConfig,
    StepTiming,
};
pub use gpu::GpuContext;
pub use grid::Grid;
pub use material::{MaterialGrid, MaterialId};
pub use params::SimParams;
pub use port::{MAX_PORTS, PortConfig, PortGpu, PortOrientation, PortSeries, PortTable};
pub use render::{
    FieldColorScale, SliceStats, colormap, colormap_with_scale, write_ez_midplane_ppm,
};
pub use rustfft::num_complex::Complex64;
pub use signal::{GaussianPulse, SpectrumSummary};
pub use sparam::{
    ExcitationRun, PassivitySummary, ReciprocitySummary, SParameterColumn, SParameterConfig,
    SParameterResult, SPortMetadata, extract_sparameter_column, extract_sparameters,
};
