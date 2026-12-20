//! Per-timestep uniform parameters shared with `fdtd.wgsl` and `port.wgsl`.
//!
//! The Rust struct is layout-identical to the WGSL `SimParams` block: sixteen
//! 4-byte scalars from Stage 1 followed by eight Stage 2 scalars (96 bytes
//! total). A single uniform buffer holds one copy per timestep, addressed
//! through a dynamic offset; this lets the host record hundreds of steps into
//! one command buffer without per-step synchronization.

use bytemuck::{Pod, Zeroable};

use crate::grid::Grid;

/// Uniform block consumed by the FDTD and lumped-port compute entry points.
///
/// The first 64 bytes are unchanged from Stage 1. `FdtdSolver::upload_params`
/// fills `cpml_cells`, `time_slot` and `dx_m` automatically for each slot so
/// callers only need to provide excitation amplitudes.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct SimParams {
    /// Interior extent along x.
    pub nx: u32,
    /// Interior extent along y.
    pub ny: u32,
    /// Interior extent along z.
    pub nz: u32,
    /// Padded x-stride (row stride in cells).
    pub sx: u32,
    /// Padded y-stride in cells.
    pub sy: u32,
    /// Padded z-stride in cells.
    pub sz: u32,
    /// Left ghost margin along x.
    pub halo_x: u32,
    /// Left ghost margin along y.
    pub halo_y: u32,
    /// Left ghost margin along z.
    pub halo_z: u32,
    /// Soft-source cell x coordinate.
    pub source_x: u32,
    /// Soft-source cell y coordinate.
    pub source_y: u32,
    /// Soft-source cell z coordinate.
    pub source_z: u32,
    /// `dt / (eps0 * dx)` for vacuum, before the relative-permittivity divide.
    pub ce_base: f32,
    /// `dt / (mu0 * dx)` for the non-magnetic H update.
    pub ch: f32,
    /// Soft-source Ez increment applied during this timestep (V/m).
    pub source_ez: f32,
    /// Reserved scalar kept for 16-byte-clean Stage 1 layout compatibility.
    pub reserved: f32,
    /// CPML thickness in cells (`0` when the boundary is PEC).
    pub cpml_cells: u32,
    /// Global parameter-slot index used to address port V/I time series.
    pub time_slot: u32,
    /// Uniform Yee cell size in meters.
    pub dx_m: f32,
    /// Thevenin source voltage of the excited lumped port for this step (V).
    pub port_source_voltage: f32,
    /// Reserved scalar for future solver extensions.
    pub reserved0: f32,
    /// Reserved scalar for future solver extensions.
    pub reserved1: f32,
    /// Reserved scalar for future solver extensions.
    pub reserved2: f32,
    /// Reserved scalar for future solver extensions.
    pub reserved3: f32,
}

impl SimParams {
    /// Builds the uniform block for one timestep with Stage 1 defaults for the
    /// Stage 2 fields. [`crate::FdtdSolver::upload_params`] overrides
    /// `cpml_cells`, `time_slot` and `dx_m` when the schedule is uploaded.
    pub fn for_step(grid: &Grid, ce_base: f32, ch: f32, source: [u32; 3], source_ez: f32) -> Self {
        Self {
            nx: grid.nx,
            ny: grid.ny,
            nz: grid.nz,
            sx: grid.sx,
            sy: grid.sy,
            sz: grid.sz,
            halo_x: crate::constants::HALO_X,
            halo_y: crate::constants::HALO_Y,
            halo_z: crate::constants::HALO_Z,
            source_x: source[0],
            source_y: source[1],
            source_z: source[2],
            ce_base,
            ch,
            source_ez,
            reserved: 0.0,
            cpml_cells: 0,
            time_slot: 0,
            dx_m: 0.0,
            port_source_voltage: 0.0,
            reserved0: 0.0,
            reserved1: 0.0,
            reserved2: 0.0,
            reserved3: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn layout_matches_wgsl_uniform_block() {
        assert_eq!(size_of::<SimParams>(), 96);
        assert_eq!(offset_of!(SimParams, nx), 0);
        assert_eq!(offset_of!(SimParams, sx), 12);
        assert_eq!(offset_of!(SimParams, halo_x), 24);
        assert_eq!(offset_of!(SimParams, source_x), 36);
        assert_eq!(offset_of!(SimParams, ce_base), 48);
        assert_eq!(offset_of!(SimParams, ch), 52);
        assert_eq!(offset_of!(SimParams, source_ez), 56);
        assert_eq!(offset_of!(SimParams, reserved), 60);
        assert_eq!(offset_of!(SimParams, cpml_cells), 64);
        assert_eq!(offset_of!(SimParams, time_slot), 68);
        assert_eq!(offset_of!(SimParams, dx_m), 72);
        assert_eq!(offset_of!(SimParams, port_source_voltage), 76);
        assert_eq!(offset_of!(SimParams, reserved0), 80);
        assert_eq!(offset_of!(SimParams, reserved3), 92);
    }

    #[test]
    fn constructor_mirrors_grid() {
        let grid = Grid::new(16, 12, 8).unwrap();
        let params = SimParams::for_step(&grid, 376.73, 0.00265, [8, 6, 4], 0.25);
        assert_eq!(
            [params.nx, params.ny, params.nz],
            [grid.nx, grid.ny, grid.nz]
        );
        assert_eq!(
            [params.sx, params.sy, params.sz],
            [grid.sx, grid.sy, grid.sz]
        );
        assert_eq!([params.halo_x, params.halo_y, params.halo_z], [8, 1, 1]);
        assert_eq!(
            [params.source_x, params.source_y, params.source_z],
            [8, 6, 4]
        );
        assert_eq!(params.ce_base, 376.73);
        assert_eq!(params.ch, 0.00265);
        assert_eq!(params.source_ez, 0.25);
        assert_eq!(params.reserved, 0.0);
        assert_eq!(params.cpml_cells, 0);
        assert_eq!(params.time_slot, 0);
        assert_eq!(params.dx_m, 0.0);
        assert_eq!(params.port_source_voltage, 0.0);
    }
}
