//! Configurable lumped ports and their GPU descriptor table.
//!
//! Stage 2 supports a list of one-cell `Ez` gap ports. Every port carries a
//! Thevenin source with series resistance `Z0`; at most one port is excited at
//! a time and all other ports are matched-terminated (`V_s = 0`). The GPU
//! descriptor table is fixed-size (`MAX_PORTS`), so Stage 4 can add N-port
//! excitation by populating more entries without rewriting the port kernel.

use bytemuck::{Pod, Zeroable};

use crate::cpml::BoundaryCondition;
use crate::error::CoreError;
use crate::fdtd::SolverConfig;
use crate::grid::Grid;
use crate::material::{MaterialGrid, MaterialId};

/// Maximum number of lumped ports in one solver instance.
pub const MAX_PORTS: usize = 16;

/// Signed gap-edge orientation of a lumped port.
///
/// The positive-axis conventions are:
/// - `XPos`/`XNeg`: gap along `Ex` (`V = -/+ Ex*dx`, loop around `x`),
/// - `YPos`/`YNeg`: gap along `Ey` (`V = -/+ Ey*dx`, loop around `y`),
/// - `ZPos`/`ZNeg`: gap along `Ez` (`V = -/+ Ez*dx`, loop around `z`).
///
/// For a port facing a network along its positive direction, positive current
/// flows into the network, so `a = (V + Z0*I)/(2*sqrt(Z0))` is the incident
/// wave and `b = (V - Z0*I)/(2*sqrt(Z0))` is the reflected/outgoing wave.
/// `ZPos` is the Stage 2 default and preserves its exact kernel behaviour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PortOrientation {
    /// Gap across the positive x edge (`Ex`, `V = -Ex*dx`).
    XPos,
    /// Gap across the negative x edge (inverted polarity).
    XNeg,
    /// Gap across the positive y edge (`Ey`, `V = -Ey*dx`).
    YPos,
    /// Gap across the negative y edge (inverted polarity).
    YNeg,
    /// Gap across the positive z edge (`Ez`, `V = -Ez*dx`).
    ZPos,
    /// Gap across the negative z edge (inverted polarity).
    ZNeg,
}

impl PortOrientation {
    /// All six signed orientations in GPU code order (`+x,-x,+y,-y,+z,-z`).
    pub const ALL: [Self; 6] = [
        Self::XPos,
        Self::XNeg,
        Self::YPos,
        Self::YNeg,
        Self::ZPos,
        Self::ZNeg,
    ];

    /// Compact GPU descriptor code (0..=5).
    #[inline]
    pub const fn code(self) -> u32 {
        match self {
            Self::XPos => 0,
            Self::XNeg => 1,
            Self::YPos => 2,
            Self::YNeg => 3,
            Self::ZPos => 4,
            Self::ZNeg => 5,
        }
    }

    /// Axis index (`0 = x`, `1 = y`, `2 = z`).
    #[inline]
    pub const fn axis_index(self) -> u32 {
        self.code() / 2
    }

    /// `+1.0` for positive orientations, `-1.0` for inverted orientations.
    #[inline]
    pub const fn polarity(self) -> f32 {
        if self.code() & 1 == 0 { 1.0 } else { -1.0 }
    }

    /// Short Touchstone/report tag (`+x`, `-x`, `+y`, `-y`, `+z`, `-z`).
    pub const fn tag(self) -> &'static str {
        match self {
            Self::XPos => "+x",
            Self::XNeg => "-x",
            Self::YPos => "+y",
            Self::YNeg => "-y",
            Self::ZPos => "+z",
            Self::ZNeg => "-z",
        }
    }

    /// Parses a short orientation tag such as `+x`, `x-`, or `z`.
    pub fn parse(input: &str) -> Result<Self, CoreError> {
        let normalized = input.trim().to_ascii_lowercase();
        let parsed = match normalized.as_str() {
            "+x" | "x" | "x+" | "xpos" => Self::XPos,
            "-x" | "x-" | "xneg" => Self::XNeg,
            "+y" | "y" | "y+" | "ypos" => Self::YPos,
            "-y" | "y-" | "yneg" => Self::YNeg,
            "+z" | "z" | "z+" | "zpos" => Self::ZPos,
            "-z" | "z-" | "zneg" => Self::ZNeg,
            _ => {
                return Err(CoreError::InvalidParameter(format!(
                    "invalid port orientation '{input}' (expected +x, -x, +y, -y, +z or -z)"
                )));
            }
        };
        Ok(parsed)
    }
}

/// Host description of one lumped port across a single oriented E-field gap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PortConfig {
    /// Interior cell `(x, y, z)` of the `Ex`/`Ey`/`Ez` gap edge.
    pub cell: [u32; 3],
    /// Series resistance / reference impedance in ohms (typically 50).
    pub resistance_ohm: f32,
    /// Whether this port is driven by `SimParams::port_source_voltage`.
    /// At most one port per solver may be excited.
    pub excited: bool,
    /// Signed gap-edge orientation (defaults to `ZPos`).
    pub orientation: PortOrientation,
}

impl PortConfig {
    /// Creates a matched-terminated z-directed port (Stage 2 default).
    pub fn new(cell: [u32; 3], resistance_ohm: f32) -> Self {
        Self {
            cell,
            resistance_ohm,
            excited: false,
            orientation: PortOrientation::ZPos,
        }
    }

    /// Creates a matched-terminated port with an explicit orientation.
    pub fn oriented(cell: [u32; 3], orientation: PortOrientation, resistance_ohm: f32) -> Self {
        Self {
            cell,
            resistance_ohm,
            excited: false,
            orientation,
        }
    }

    /// Sets the signed gap-edge orientation.
    #[must_use]
    pub fn with_orientation(mut self, orientation: PortOrientation) -> Self {
        self.orientation = orientation;
        self
    }

    /// Marks the port as the driven port.
    #[must_use]
    pub fn with_excitation(mut self, excited: bool) -> Self {
        self.excited = excited;
        self
    }
}

/// GPU port descriptor: 32 bytes, identical to WGSL `PortGpu`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct PortGpu {
    /// Gap cell `(x, y, z)` plus orientation code in `.w` (`0..=5`).
    pub cell: [u32; 4],
    /// `[ce_local, dx_m, resistance_ohm, 0]`.
    pub electrical: [f32; 4],
}

/// Uniform port table: 528 bytes, identical to WGSL `PortTable`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct PortTable {
    /// Number of active ports (`<= MAX_PORTS`).
    pub count: u32,
    /// Index of the excited port, or `u32::MAX` when all ports are terminated.
    pub excited_port: u32,
    /// Reserved words for future multi-port excitation metadata.
    pub reserved: [u32; 2],
    /// Fixed-capacity descriptor array.
    pub ports: [PortGpu; MAX_PORTS],
}

impl PortTable {
    /// Validates host port descriptions and builds the GPU table.
    ///
    /// Ports must lie inside the physical core (outside any CPML layer and at
    /// least one cell away from rigid PEC walls), have positive finite
    /// resistance, and not sit inside PEC material. The port's local E-update
    /// coefficient `ce_local = ce_base / eps_r` is precomputed here.
    pub fn build(
        grid: &Grid,
        materials: &MaterialGrid,
        config: &SolverConfig,
        ports: &[PortConfig],
    ) -> Result<Self, CoreError> {
        if ports.len() > MAX_PORTS {
            return Err(CoreError::InvalidParameter(format!(
                "requested {} lumped ports but MAX_PORTS is {MAX_PORTS}",
                ports.len()
            )));
        }
        config.validate()?;
        if materials.dims() != grid.dims() {
            return Err(CoreError::GridMismatch {
                expected: grid.dims(),
                got: materials.dims(),
            });
        }

        // CPML E-field slabs occupy coordinates 1..=N on low faces and
        // extent-N..extent-1 on high faces, so ports stay at least N+1 cells
        // away from every wall and never overlap an absorber or PEC backing.
        let margin = match config.boundary {
            BoundaryCondition::Pec => 1,
            BoundaryCondition::Cpml => config.cpml.cells + 1,
        };
        let mut table = Self::zeroed();
        let mut excited_port = u32::MAX;

        for (index, port) in ports.iter().enumerate() {
            if !port.resistance_ohm.is_finite() || port.resistance_ohm <= 0.0 {
                return Err(CoreError::InvalidParameter(format!(
                    "port {index} resistance must be finite and positive, got {}",
                    port.resistance_ohm
                )));
            }
            let [x, y, z] = port.cell;
            let in_core = x >= margin
                && y >= margin
                && z >= margin
                && x < grid.nx - margin
                && y < grid.ny - margin
                && z < grid.nz - margin;
            if !in_core {
                return Err(CoreError::InvalidParameter(format!(
                    "port {index} cell ({x}, {y}, {z}) must lie inside the physical core \
                     [{margin}, {}-{margin}) x [{margin}, {}-{margin}) x [{margin}, {}-{margin})",
                    grid.nx, grid.ny, grid.nz
                )));
            }
            let material = materials.get(x, y, z)?;
            if material == MaterialId::Pec {
                return Err(CoreError::InvalidParameter(format!(
                    "port {index} cell ({x}, {y}, {z}) lies inside PEC material"
                )));
            }
            if port.excited {
                if excited_port != u32::MAX {
                    return Err(CoreError::InvalidParameter(format!(
                        "ports {excited_port} and {index} are both marked excited; \
                         Stage 2/4 excites one port at a time"
                    )));
                }
                excited_port = index as u32;
            }
            let ce_local = config.ce_base() / material.eps_r();
            table.ports[index] = PortGpu {
                cell: [x, y, z, port.orientation.code()],
                electrical: [ce_local, config.dx_m as f32, port.resistance_ohm, 0.0],
            };
        }

        table.count = ports.len() as u32;
        table.excited_port = excited_port;
        table.reserved = [0, 0];
        Ok(table)
    }
}

/// Host-side voltage and current waveform of one lumped port.
#[derive(Clone, Debug, PartialEq)]
pub struct PortSeries {
    /// Port index in the solver's port table.
    pub port: usize,
    /// Gap cell `(x, y, z)`.
    pub cell: [u32; 3],
    /// Signed gap-edge orientation of the port.
    pub orientation: PortOrientation,
    /// Series / reference resistance in ohms.
    pub resistance_ohm: f32,
    /// Port voltage `V(t) = -/+ E_axis * dx` in volts, one sample per timestep.
    pub voltage: Vec<f32>,
    /// Port current `I(t) = loop_integral(H) * dx` in amperes, one sample per
    /// timestep.
    pub current: Vec<f32>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;

    #[test]
    fn gpu_struct_sizes_match_wgsl_layout() {
        assert_eq!(size_of::<PortGpu>(), 32);
        assert_eq!(size_of::<PortTable>(), 16 + MAX_PORTS * 32);
        assert_eq!(size_of::<PortTable>(), 528);
    }

    #[test]
    fn table_builds_ports_with_local_ce() {
        let grid = Grid::new(24, 24, 24).unwrap();
        let mut materials = MaterialGrid::vacuum(&grid);
        materials.set(10, 12, 12, MaterialId::Fr4).unwrap();
        let config = SolverConfig::new(1.0e-3, 0.95).unwrap();
        let ports = [
            PortConfig::new([12, 12, 12], 50.0).with_excitation(true),
            PortConfig::new([10, 12, 12], 75.0),
        ];
        let table = PortTable::build(&grid, &materials, &config, &ports).unwrap();
        assert_eq!(table.count, 2);
        assert_eq!(table.excited_port, 0);
        assert_eq!(table.ports[0].cell[..3], [12, 12, 12]);
        assert_eq!(table.ports[0].cell[3], PortOrientation::ZPos.code());
        assert_eq!(table.ports[0].electrical[0], config.ce_base());
        assert_eq!(table.ports[0].electrical[1], 1.0e-3);
        assert_eq!(table.ports[0].electrical[2], 50.0);
        assert!((table.ports[1].electrical[0] - config.ce_base() / 4.4).abs() < 1.0e-4);
        assert_eq!(table.ports[1].electrical[2], 75.0);
    }

    #[test]
    fn orientations_parse_and_round_trip() {
        for orientation in PortOrientation::ALL {
            assert_eq!(
                PortOrientation::parse(orientation.tag()).unwrap(),
                orientation
            );
        }
        assert_eq!(PortOrientation::parse("X-").unwrap(), PortOrientation::XNeg);
        assert_eq!(PortOrientation::XPos.axis_index(), 0);
        assert_eq!(PortOrientation::YNeg.axis_index(), 1);
        assert_eq!(PortOrientation::ZPos.axis_index(), 2);
        assert_eq!(PortOrientation::XNeg.polarity(), -1.0);
        assert!(PortOrientation::parse("diagonal").is_err());
        let oriented = PortConfig::oriented([9, 9, 9], PortOrientation::XNeg, 50.0);
        assert_eq!(oriented.orientation, PortOrientation::XNeg);
        assert_eq!(oriented.cell, [9, 9, 9]);
    }

    #[test]
    fn invalid_ports_are_rejected() {
        let grid = Grid::new(24, 24, 24).unwrap();
        let mut materials = MaterialGrid::vacuum(&grid);
        let config = SolverConfig::new(1.0e-3, 0.95).unwrap();

        // Wall / margin violation.
        let bad_wall = [PortConfig::new([0, 12, 12], 50.0)];
        assert!(PortTable::build(&grid, &materials, &config, &bad_wall).is_err());

        // Zero resistance.
        let bad_r = [PortConfig::new([12, 12, 12], 0.0)];
        assert!(PortTable::build(&grid, &materials, &config, &bad_r).is_err());

        // PEC material at port cell.
        materials.set(12, 12, 12, MaterialId::Pec).unwrap();
        let bad_pec = [PortConfig::new([12, 12, 12], 50.0)];
        assert!(PortTable::build(&grid, &materials, &config, &bad_pec).is_err());

        // Two excited ports.
        materials.set(12, 12, 12, MaterialId::Vacuum).unwrap();
        let two_excited = [
            PortConfig::new([12, 12, 12], 50.0).with_excitation(true),
            PortConfig::new([9, 9, 9], 50.0).with_excitation(true),
        ];
        assert!(PortTable::build(&grid, &materials, &config, &two_excited).is_err());

        // CPML margin excludes cells inside the absorber.
        let mut cpml = SolverConfig::new(1.0e-3, 0.95).unwrap();
        cpml.boundary = BoundaryCondition::Cpml;
        cpml.cpml = crate::cpml::CpmlConfig {
            cells: 4,
            ..Default::default()
        };
        let in_cpml = [PortConfig::new([2, 12, 12], 50.0)];
        assert!(PortTable::build(&grid, &materials, &cpml, &in_cpml).is_err());
    }
}
