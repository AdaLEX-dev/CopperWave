//! GPU Yee-grid FDTD solver: buffer allocation, compute pipelines, CPML and
//! lumped-port stepping, benchmark timing and readback.

use std::num::NonZeroU64;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use wgpu::util::DeviceExt;

use crate::constants::{B580_PEAK_BANDWIDTH_GBS, C0, EFFECTIVE_BYTES_PER_CELL_STEP, EPS0, MU0};
use crate::cpml::{
    BoundaryCondition, CPML_PSI_TERMS_PER_FACE, CpmlCoeffs, CpmlConfig, CpmlPsiLayout,
};
use crate::error::CoreError;
use crate::gpu::GpuContext;
use crate::grid::Grid;
use crate::material::MaterialGrid;
use crate::params::SimParams;
use crate::port::{PortConfig, PortSeries, PortTable};

/// WGSL source for the Stage 1 interior passes and the 12 CPML face kernels.
const FDTD_WGSL: &str = include_str!("shaders/fdtd.wgsl");

/// WGSL source for the lumped-port kernel (uses its own compact bind group).
const PORT_WGSL: &str = include_str!("shaders/port.wgsl");

const FIELD_LABELS: [&str; 6] = [
    "copperwave-ex",
    "copperwave-ey",
    "copperwave-ez",
    "copperwave-hx",
    "copperwave-hy",
    "copperwave-hz",
];

/// Face pipeline labels and WGSL entry points in dispatch order:
/// x-lo, x-hi, y-lo, y-hi, z-lo, z-hi.
const H_FACE_ENTRIES: [(&str, &str); 6] = [
    ("copperwave-h-face-x-lo", "update_h_face_x_lo"),
    ("copperwave-h-face-x-hi", "update_h_face_x_hi"),
    ("copperwave-h-face-y-lo", "update_h_face_y_lo"),
    ("copperwave-h-face-y-hi", "update_h_face_y_hi"),
    ("copperwave-h-face-z-lo", "update_h_face_z_lo"),
    ("copperwave-h-face-z-hi", "update_h_face_z_hi"),
];

const E_FACE_ENTRIES: [(&str, &str); 6] = [
    ("copperwave-e-face-x-lo", "update_e_face_x_lo"),
    ("copperwave-e-face-x-hi", "update_e_face_x_hi"),
    ("copperwave-e-face-y-lo", "update_e_face_y_lo"),
    ("copperwave-e-face-y-hi", "update_e_face_y_hi"),
    ("copperwave-e-face-z-lo", "update_e_face_z_lo"),
    ("copperwave-e-face-z-hi", "update_e_face_z_hi"),
];

/// Physical discretization and boundary parameters of the solver.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolverConfig {
    /// Uniform Yee cell edge length in meters.
    pub dx_m: f64,
    /// Normalized 3D Courant number `S = c0 * dt / dx`. Must satisfy
    /// `0 < S <= 1`; the timestep is `dt = S * dx / (c0 * sqrt(3))`.
    pub courant: f64,
    /// Outer boundary treatment: Stage 1 PEC cavity or Stage 2 CPML.
    pub boundary: BoundaryCondition,
    /// CPML parameters (used when `boundary == BoundaryCondition::Cpml`).
    pub cpml: CpmlConfig,
}

impl Default for SolverConfig {
    fn default() -> Self {
        Self {
            dx_m: 1.0e-3,
            courant: 0.95,
            boundary: BoundaryCondition::Pec,
            cpml: CpmlConfig::default(),
        }
    }
}

impl SolverConfig {
    /// Creates a Stage 1 PEC configuration and validates it.
    pub fn new(dx_m: f64, courant: f64) -> Result<Self, CoreError> {
        let config = Self {
            dx_m,
            courant,
            ..Self::default()
        };
        config.validate()?;
        Ok(config)
    }

    /// Checks that the cell size, Courant number and CPML parameters are
    /// physically admissible.
    pub fn validate(&self) -> Result<(), CoreError> {
        if !self.dx_m.is_finite() || self.dx_m <= 0.0 {
            return Err(CoreError::InvalidParameter(format!(
                "dx_m must be finite and positive, got {}",
                self.dx_m
            )));
        }
        if !self.courant.is_finite() || self.courant <= 0.0 || self.courant > 1.0 {
            return Err(CoreError::InvalidParameter(format!(
                "courant number must lie in (0, 1] for 3D Yee stability, got {}",
                self.courant
            )));
        }
        self.cpml.validate()?;
        Ok(())
    }

    /// Timestep in seconds.
    #[inline]
    pub fn dt_s(&self) -> f64 {
        self.courant * self.dx_m / (C0 * 3.0_f64.sqrt())
    }

    /// Vacuum E-update coefficient `dt / (eps0 * dx)` in V/(m*A).
    #[inline]
    pub fn ce_base(&self) -> f32 {
        (self.dt_s() / (EPS0 * self.dx_m)) as f32
    }

    /// H-update coefficient `dt / (mu0 * dx)` in A/(m*V).
    #[inline]
    pub fn ch(&self) -> f32 {
        (self.dt_s() / (MU0 * self.dx_m)) as f32
    }
}

/// Identifies one of the six staggered field buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FieldComponent {
    /// x-directed electric field.
    Ex,
    /// y-directed electric field.
    Ey,
    /// z-directed electric field.
    Ez,
    /// x-directed magnetic field.
    Hx,
    /// y-directed magnetic field.
    Hy,
    /// z-directed magnetic field.
    Hz,
}

impl FieldComponent {
    /// All field components in binding-buffer order.
    pub const ALL: [Self; 6] = [Self::Ex, Self::Ey, Self::Ez, Self::Hx, Self::Hy, Self::Hz];

    /// Index into the solver's six field buffers (also `binding - 1`).
    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::Ex => 0,
            Self::Ey => 1,
            Self::Ez => 2,
            Self::Hx => 3,
            Self::Hy => 4,
            Self::Hz => 5,
        }
    }
}

/// Memory-footprint and dispatch-layout report for a solver instance.
#[derive(Clone, Debug, PartialEq)]
pub struct MemoryStats {
    /// Active interior cells.
    pub interior_cells: u64,
    /// Cells allocated per padded field buffer.
    pub padded_cells: u64,
    /// Bytes per padded FP32 field buffer.
    pub field_buffer_bytes: u64,
    /// Bytes for the packed 2-bit material mask.
    pub material_buffer_bytes: u64,
    /// Bytes for the per-step dynamic uniform schedule.
    pub params_buffer_bytes: u64,
    /// Sum of all persistent simulation buffers held on the GPU.
    pub total_device_bytes: u64,
    /// Padded row stride in bytes (multiple of 32).
    pub row_stride_bytes: u64,
    /// Byte offset of the first interior cell inside a row.
    pub interior_offset_bytes: u64,
    /// Number of per-step parameter slots allocated.
    pub param_slots: usize,
    /// Byte stride between consecutive parameter slots.
    pub param_stride_bytes: u64,
    /// Workgroups dispatched per interior pass for the interior domain.
    pub workgroups_per_dispatch: [u32; 3],
    /// Active outer boundary condition.
    pub boundary: BoundaryCondition,
    /// CPML thickness in cells (`0` for PEC).
    pub cpml_cells: u32,
    /// Bytes of compact face-only CPML `psi` storage (`0` for PEC).
    pub cpml_psi_buffer_bytes: u64,
    /// Bytes of the CPML coefficient LUT uniform buffer (`0` for PEC).
    pub cpml_coeff_buffer_bytes: u64,
    /// Number of compact CPML `psi` face slabs (`24` for CPML, `0` for PEC).
    pub cpml_psi_slabs: u32,
    /// Number of configured lumped ports.
    pub port_count: u32,
    /// Bytes of the port V/I time-series storage buffer.
    pub port_vi_buffer_bytes: u64,
    /// Bytes of the port descriptor uniform buffer.
    pub port_table_bytes: u64,
}

/// Wall-clock benchmark result for a run of `steps` timesteps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StepTiming {
    /// Number of timesteps executed.
    pub steps: u32,
    /// Wall-clock time from queue submission to the device becoming idle.
    pub elapsed: Duration,
    /// Active cell-updates (`steps * nx * ny * nz`).
    pub cell_updates: u64,
    /// Effective throughput in million cell-updates per second.
    pub mcells_per_sec: f64,
    /// Total algorithmic traffic at 48.25 bytes per cell-update, in GB.
    pub traffic_gb: f64,
    /// Algorithmic traffic divided by wall-clock time, in GB/s.
    pub effective_gb_per_sec: f64,
    /// Effective bandwidth as a percentage of the Arc B580's 456 GB/s peak.
    pub percent_of_b580_peak: f64,
}

/// Alias emphasizing that [`StepTiming`] is the benchmark record.
pub type BenchmarkTiming = StepTiming;

/// Summary of a chunked, ping-pong GPU field-capture run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaptureSummary {
    /// Number of frames delivered to the callback.
    pub frames_emitted: usize,
    /// Number of FDTD timesteps advanced during capture.
    pub steps_executed: u32,
    /// Wall-clock time for capture including GPU/readback synchronization.
    pub elapsed: Duration,
    /// Total field-buffer bytes copied GPU-to-staging (two staging buffers).
    pub readback_bytes: u64,
}

struct FieldBuffers {
    fields: [wgpu::Buffer; 6],
    /// Kept alive alongside the bind group for clarity and future rebinding.
    _materials: wgpu::Buffer,
    params: wgpu::Buffer,
}

struct CpmlRuntime {
    /// Compact face-only psi storage.
    _psi: wgpu::Buffer,
    /// 1536-byte CPML coefficient LUT uniform buffer.
    _coeffs: wgpu::Buffer,
    h_face_pipelines: [wgpu::ComputePipeline; 6],
    e_face_pipelines: [wgpu::ComputePipeline; 6],
    face_workgroups: [[u32; 3]; 6],
}

struct PortRuntime {
    _table_buffer: wgpu::Buffer,
    vi: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    pipeline: wgpu::ComputePipeline,
    table: PortTable,
    capacity: usize,
}

/// A complete GPU FDTD solver for one grid, material assignment, boundary
/// condition, optional lumped-port table and parameter schedule capacity.
///
/// Field storage is a structure-of-arrays layout: six independent FP32 storage
/// buffers plus a packed material buffer. In PEC mode each timestep dispatches
/// the clean Stage 1 `update_h` / `update_e` pair. In CPML mode it also runs
/// six compact boundary-slab H corrections and six E corrections after the
/// corresponding interior pass. All steps of a run are recorded into one
/// command buffer and submitted as a single GPU batch.
pub struct FdtdSolver {
    device: wgpu::Device,
    queue: wgpu::Queue,
    grid: Grid,
    buffers: FieldBuffers,
    bind_group: wgpu::BindGroup,
    h_pipeline: wgpu::ComputePipeline,
    e_pipeline: wgpu::ComputePipeline,
    cpml: Option<CpmlRuntime>,
    ports: Option<PortRuntime>,
    cpml_cells: u32,
    dx_m: f32,
    param_capacity: usize,
    param_stride: usize,
    workgroups: [u32; 3],
    memory: MemoryStats,
}

impl FdtdSolver {
    /// Creates a solver without lumped ports. Equivalent to
    /// [`FdtdSolver::new_with_ports`] with an empty port slice.
    pub fn new(
        gpu: &GpuContext,
        grid: Grid,
        materials: &MaterialGrid,
        config: &SolverConfig,
        param_capacity: usize,
    ) -> Result<Self, CoreError> {
        Self::new_with_ports(gpu, grid, materials, config, param_capacity, &[])
    }

    /// Allocates GPU buffers and compiles the WGSL compute pipelines.
    ///
    /// `param_capacity` is the number of timesteps that can be scheduled in the
    /// dynamic uniform buffer; it must be at least the number of steps in any
    /// single [`FdtdSolver::run_range`] call. `ports` may contain up to
    /// [`crate::port::MAX_PORTS`] lumped ports; at most one may be excited.
    pub fn new_with_ports(
        gpu: &GpuContext,
        grid: Grid,
        materials: &MaterialGrid,
        config: &SolverConfig,
        param_capacity: usize,
        ports: &[PortConfig],
    ) -> Result<Self, CoreError> {
        config.validate()?;
        if materials.dims() != grid.dims() {
            return Err(CoreError::GridMismatch {
                expected: grid.dims(),
                got: materials.dims(),
            });
        }
        if param_capacity == 0 {
            return Err(CoreError::InvalidParameter(
                "param_capacity must be at least 1".to_owned(),
            ));
        }

        let use_cpml = config.boundary == BoundaryCondition::Cpml;
        if use_cpml {
            let n = config.cpml.cells;
            if grid.nx <= 2 * n || grid.ny <= 2 * n || grid.nz <= 2 * n {
                return Err(CoreError::InvalidParameter(format!(
                    "grid {}x{}x{} is too small for {} CPML cells per face; \
                     every dimension must exceed {}",
                    grid.nx,
                    grid.ny,
                    grid.nz,
                    n,
                    2 * n
                )));
            }
        }

        let device = gpu.device.clone();
        let queue = gpu.queue.clone();
        let limits = device.limits();

        let padded_cells = grid.padded_cells();
        let field_bytes = padded_cells * 4;
        if field_bytes > limits.max_storage_buffer_binding_size {
            return Err(CoreError::InvalidParameter(format!(
                "field buffer ({field_bytes} bytes) exceeds max_storage_buffer_binding_size ({})",
                limits.max_storage_buffer_binding_size
            )));
        }
        if field_bytes > limits.max_buffer_size {
            return Err(CoreError::InvalidParameter(format!(
                "field buffer ({field_bytes} bytes) exceeds max_buffer_size ({})",
                limits.max_buffer_size
            )));
        }

        let packed_materials = materials.pack_bytes();
        let material_bytes = packed_materials.len();
        if material_bytes == 0 || material_bytes > limits.max_storage_buffer_binding_size as usize {
            return Err(CoreError::InvalidParameter(format!(
                "packed material buffer ({material_bytes} bytes) is empty or exceeds device limits"
            )));
        }

        let param_align = limits.min_uniform_buffer_offset_alignment.max(1) as usize;
        let param_stride = align_up_usize(std::mem::size_of::<SimParams>(), param_align);
        let params_bytes = param_stride.checked_mul(param_capacity).ok_or_else(|| {
            CoreError::InvalidParameter("parameter buffer size overflow".to_owned())
        })?;
        if params_bytes > u32::MAX as usize {
            return Err(CoreError::InvalidParameter(format!(
                "parameter buffer ({params_bytes} bytes) exceeds the 32-bit dynamic-offset range"
            )));
        }
        if params_bytes as u64 > limits.max_buffer_size {
            return Err(CoreError::InvalidParameter(format!(
                "parameter buffer ({params_bytes} bytes) exceeds max_buffer_size"
            )));
        }

        // Validate ports and CPML plans before allocating any device buffers.
        let port_table = if ports.is_empty() {
            None
        } else {
            Some(PortTable::build(&grid, materials, config, ports)?)
        };
        let cpml_plan = if use_cpml {
            let layout = CpmlPsiLayout::new(grid.nx, grid.ny, grid.nz, config.cpml.cells)?;
            if layout.total_bytes > limits.max_storage_buffer_binding_size
                || layout.total_bytes > limits.max_buffer_size
            {
                return Err(CoreError::InvalidParameter(format!(
                    "CPML psi buffer ({} bytes) exceeds device storage limits",
                    layout.total_bytes
                )));
            }
            let coeffs = config.cpml.build_coeffs(config.dt_s(), config.dx_m)?;
            Some((layout, coeffs))
        } else {
            None
        };

        let field_usage = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST;
        let zero_field = vec![0u8; field_bytes as usize];
        let make_field = |label: &str| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: &zero_field,
                usage: field_usage,
            })
        };
        let fields = [
            make_field(FIELD_LABELS[0]),
            make_field(FIELD_LABELS[1]),
            make_field(FIELD_LABELS[2]),
            make_field(FIELD_LABELS[3]),
            make_field(FIELD_LABELS[4]),
            make_field(FIELD_LABELS[5]),
        ];
        drop(zero_field);

        let material_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("copperwave-materials"),
            contents: &packed_materials,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });

        let params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("copperwave-step-params"),
            size: params_bytes as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let fdtd_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("copperwave-fdtd-shader"),
            source: wgpu::ShaderSource::Wgsl(FDTD_WGSL.into()),
        });

        // Main bind group, base pipelines, optional CPML runtime.
        let (bind_group, h_pipeline, e_pipeline, cpml_runtime, cpml_psi_bytes, cpml_coeff_bytes) =
            if let Some((layout, coeffs)) = cpml_plan {
                let full_bgl = create_full_bind_group_layout(&device);
                let full_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("copperwave-fdtd-full-pipeline-layout"),
                    bind_group_layouts: &[Some(&full_bgl)],
                    immediate_size: 0,
                });

                let zero_psi = vec![0u8; layout.total_bytes as usize];
                let psi_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("copperwave-cpml-psi"),
                    contents: &zero_psi,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                });
                drop(zero_psi);
                let coeff_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("copperwave-cpml-coeffs"),
                    contents: bytemuck::bytes_of(&coeffs),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                });

                let h_pipeline = make_compute_pipeline(
                    &device,
                    &full_pl,
                    &fdtd_shader,
                    "copperwave-update-h-full",
                    "update_h",
                );
                let e_pipeline = make_compute_pipeline(
                    &device,
                    &full_pl,
                    &fdtd_shader,
                    "copperwave-update-e-full",
                    "update_e",
                );

                let bind_group = create_full_bind_group(
                    &device,
                    &full_bgl,
                    &params_buffer,
                    &fields,
                    &material_buffer,
                    &psi_buffer,
                    &coeff_buffer,
                );

                let h_face_pipelines = std::array::from_fn(|index| {
                    make_compute_pipeline(
                        &device,
                        &full_pl,
                        &fdtd_shader,
                        H_FACE_ENTRIES[index].0,
                        H_FACE_ENTRIES[index].1,
                    )
                });
                let e_face_pipelines = std::array::from_fn(|index| {
                    make_compute_pipeline(
                        &device,
                        &full_pl,
                        &fdtd_shader,
                        E_FACE_ENTRIES[index].0,
                        E_FACE_ENTRIES[index].1,
                    )
                });
                let face_workgroups = cpml_face_workgroups(&grid, config.cpml.cells);
                let runtime = CpmlRuntime {
                    _psi: psi_buffer,
                    _coeffs: coeff_buffer,
                    h_face_pipelines,
                    e_face_pipelines,
                    face_workgroups,
                };
                (
                    bind_group,
                    h_pipeline,
                    e_pipeline,
                    Some(runtime),
                    layout.total_bytes,
                    std::mem::size_of::<CpmlCoeffs>() as u64,
                )
            } else {
                let legacy_bgl = create_legacy_bind_group_layout(&device);
                let legacy_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("copperwave-fdtd-legacy-pipeline-layout"),
                    bind_group_layouts: &[Some(&legacy_bgl)],
                    immediate_size: 0,
                });
                let h_pipeline = make_compute_pipeline(
                    &device,
                    &legacy_pl,
                    &fdtd_shader,
                    "copperwave-update-h",
                    "update_h",
                );
                let e_pipeline = make_compute_pipeline(
                    &device,
                    &legacy_pl,
                    &fdtd_shader,
                    "copperwave-update-e",
                    "update_e",
                );
                let bind_group = create_legacy_bind_group(
                    &device,
                    &legacy_bgl,
                    &params_buffer,
                    &fields,
                    &material_buffer,
                );
                (bind_group, h_pipeline, e_pipeline, None, 0, 0)
            };

        // Optional lumped-port runtime with a compact dedicated bind group.
        let (ports_runtime, port_vi_bytes, port_table_bytes) = if let Some(table) = port_table {
            let port_count = table.count as usize;
            let table_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("copperwave-port-table"),
                contents: bytemuck::bytes_of(&table),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let vi_bytes = param_capacity
                .checked_mul(port_count)
                .and_then(|v| v.checked_mul(2))
                .and_then(|v| v.checked_mul(4))
                .ok_or_else(|| {
                    CoreError::InvalidParameter("port time-series buffer size overflow".to_owned())
                })?;
            let zero_vi = vec![0u8; vi_bytes];
            let vi_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("copperwave-port-vi"),
                contents: &zero_vi,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            });
            drop(zero_vi);

            let port_bgl = create_port_bind_group_layout(&device);
            let port_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("copperwave-port-pipeline-layout"),
                bind_group_layouts: &[Some(&port_bgl)],
                immediate_size: 0,
            });
            let port_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("copperwave-port-shader"),
                source: wgpu::ShaderSource::Wgsl(PORT_WGSL.into()),
            });
            let pipeline = make_compute_pipeline(
                &device,
                &port_pl,
                &port_shader,
                "copperwave-update-ports",
                "update_ports",
            );
            let port_bind_group = create_port_bind_group(
                &device,
                &port_bgl,
                &params_buffer,
                &fields,
                &table_buffer,
                &vi_buffer,
            );
            let runtime = PortRuntime {
                _table_buffer: table_buffer,
                vi: vi_buffer,
                bind_group: port_bind_group,
                pipeline,
                table,
                capacity: param_capacity,
            };
            (
                Some(runtime),
                vi_bytes as u64,
                std::mem::size_of::<PortTable>() as u64,
            )
        } else {
            (None, 0, 0)
        };

        let workgroups = grid.workgroup_count();
        let interior_cells = grid.interior_cells();
        let port_count = port_table.map_or(0, |t| t.count);
        let total_device_bytes = 6 * field_bytes
            + material_bytes as u64
            + params_bytes as u64
            + cpml_psi_bytes
            + cpml_coeff_bytes
            + port_vi_bytes
            + port_table_bytes;
        let cpml_psi_slabs = if cpml_runtime.is_some() {
            2 * 3 * CPML_PSI_TERMS_PER_FACE as u32
        } else {
            0
        };
        let memory = MemoryStats {
            interior_cells,
            padded_cells,
            field_buffer_bytes: field_bytes,
            material_buffer_bytes: material_bytes as u64,
            params_buffer_bytes: params_bytes as u64,
            total_device_bytes,
            row_stride_bytes: grid.row_stride_bytes(),
            interior_offset_bytes: grid.interior_row_offset_bytes(),
            param_slots: param_capacity,
            param_stride_bytes: param_stride as u64,
            workgroups_per_dispatch: workgroups,
            boundary: config.boundary,
            cpml_cells: if use_cpml { config.cpml.cells } else { 0 },
            cpml_psi_buffer_bytes: cpml_psi_bytes,
            cpml_coeff_buffer_bytes: cpml_coeff_bytes,
            cpml_psi_slabs,
            port_count,
            port_vi_buffer_bytes: port_vi_bytes,
            port_table_bytes,
        };

        Ok(Self {
            device,
            queue,
            grid,
            buffers: FieldBuffers {
                fields,
                _materials: material_buffer,
                params: params_buffer,
            },
            bind_group,
            h_pipeline,
            e_pipeline,
            cpml: cpml_runtime,
            ports: ports_runtime,
            cpml_cells: if use_cpml { config.cpml.cells } else { 0 },
            dx_m: config.dx_m as f32,
            param_capacity,
            param_stride,
            workgroups,
            memory,
        })
    }

    /// Grid geometry used by this solver.
    #[inline]
    pub fn grid(&self) -> Grid {
        self.grid
    }

    /// Memory and dispatch layout summary.
    #[inline]
    pub fn memory_stats(&self) -> &MemoryStats {
        &self.memory
    }

    /// Active outer boundary condition.
    #[inline]
    pub fn boundary(&self) -> BoundaryCondition {
        self.memory.boundary
    }

    /// Number of configured lumped ports.
    #[inline]
    pub fn port_count(&self) -> usize {
        self.memory.port_count as usize
    }

    /// Default soft-source cell at the center of the interior domain.
    #[inline]
    pub fn center_cell(&self) -> [u32; 3] {
        self.grid.center()
    }

    /// Uploads one uniform parameter block per timestep into the dynamic
    /// uniform schedule. `params.len()` must not exceed the capacity passed to
    /// [`FdtdSolver::new_with_ports`].
    ///
    /// The solver fills the schedule-owned fields (`cpml_cells`, `time_slot`,
    /// `dx_m`) automatically; callers control the excitation amplitudes and
    /// source coordinates via [`SimParams::for_step`] plus field updates.
    pub fn upload_params(&self, params: &[SimParams]) -> Result<(), CoreError> {
        if params.len() > self.param_capacity {
            return Err(CoreError::ParameterRange {
                first: 0,
                count: params.len(),
                capacity: self.param_capacity,
            });
        }
        if params.is_empty() {
            return Ok(());
        }

        let mut bytes = vec![0u8; params.len() * self.param_stride];
        for (slot, step_params) in params.iter().enumerate() {
            let mut sanitized = *step_params;
            sanitized.cpml_cells = self.cpml_cells;
            sanitized.time_slot = slot as u32;
            sanitized.dx_m = self.dx_m;
            let start = slot * self.param_stride;
            let end = start + std::mem::size_of::<SimParams>();
            bytes[start..end].copy_from_slice(bytemuck::bytes_of(&sanitized));
        }
        self.queue.write_buffer(&self.buffers.params, 0, &bytes);
        Ok(())
    }

    /// Executes `steps` timesteps starting at parameter slot `first_slot` and
    /// waits for the Vulkan device to become idle.
    ///
    /// The returned wall-clock duration covers queue submission through device
    /// completion. Command-buffer recording and parameter upload are excluded.
    pub fn run_range(&self, first_slot: usize, steps: u32) -> Result<StepTiming, CoreError> {
        if steps == 0 {
            return Err(CoreError::InvalidParameter(
                "steps must be at least 1".to_owned(),
            ));
        }
        let count = steps as usize;
        let end = first_slot
            .checked_add(count)
            .ok_or(CoreError::ParameterRange {
                first: first_slot,
                count,
                capacity: self.param_capacity,
            })?;
        if end > self.param_capacity {
            return Err(CoreError::ParameterRange {
                first: first_slot,
                count,
                capacity: self.param_capacity,
            });
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("copperwave-run-encoder"),
            });
        self.record_steps(&mut encoder, first_slot, steps);
        let command_buffer = encoder.finish();

        let start = Instant::now();
        self.queue.submit(Some(command_buffer));
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| CoreError::Poll(error.to_string()))?;
        let elapsed = start.elapsed();

        Ok(self.timing(steps, elapsed))
    }

    fn record_steps(&self, encoder: &mut wgpu::CommandEncoder, first_slot: usize, steps: u32) {
        let [gx, gy, gz] = self.workgroups;
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("copperwave-fdtd-pass"),
            timestamp_writes: None,
        });
        for local_step in 0..steps as usize {
            let offset = ((first_slot + local_step) * self.param_stride) as u32;
            pass.set_bind_group(0, &self.bind_group, &[offset]);

            // Faraday update: base interior pass, then CPML H face slabs.
            pass.set_pipeline(&self.h_pipeline);
            pass.dispatch_workgroups(gx, gy, gz);
            if let Some(cpml) = &self.cpml {
                for (pipeline, workgroups) in cpml
                    .h_face_pipelines
                    .iter()
                    .zip(cpml.face_workgroups.iter())
                {
                    pass.set_pipeline(pipeline);
                    pass.dispatch_workgroups(workgroups[0], workgroups[1], workgroups[2]);
                }
            }

            // Ampere update: base interior pass, then CPML E face slabs.
            pass.set_pipeline(&self.e_pipeline);
            pass.dispatch_workgroups(gx, gy, gz);
            if let Some(cpml) = &self.cpml {
                for (pipeline, workgroups) in cpml
                    .e_face_pipelines
                    .iter()
                    .zip(cpml.face_workgroups.iter())
                {
                    pass.set_pipeline(pipeline);
                    pass.dispatch_workgroups(workgroups[0], workgroups[1], workgroups[2]);
                }
            }

            // Lumped-port updates, loop currents and V/I time-series write.
            if let Some(ports) = &self.ports {
                pass.set_pipeline(&ports.pipeline);
                pass.set_bind_group(0, &ports.bind_group, &[offset]);
                pass.dispatch_workgroups(ports.table.count.div_ceil(32), 1, 1);
            }
        }
    }

    fn timing(&self, steps: u32, elapsed: Duration) -> StepTiming {
        let cell_updates = u64::from(steps) * self.memory.interior_cells;
        let seconds = elapsed.as_secs_f64().max(f64::MIN_POSITIVE);
        let mcells_per_sec = cell_updates as f64 / seconds / 1.0e6;
        let traffic_bytes = cell_updates as f64 * EFFECTIVE_BYTES_PER_CELL_STEP;
        let traffic_gb = traffic_bytes / 1.0e9;
        let effective_gb_per_sec = traffic_bytes / seconds / 1.0e9;
        StepTiming {
            steps,
            elapsed,
            cell_updates,
            mcells_per_sec,
            traffic_gb,
            effective_gb_per_sec,
            percent_of_b580_peak: effective_gb_per_sec / B580_PEAK_BANDWIDTH_GBS * 100.0,
        }
    }

    fn read_buffer_f32(&self, source: &wgpu::Buffer, byte_len: u64) -> Result<Vec<f32>, CoreError> {
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("copperwave-readback"),
            size: byte_len,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("copperwave-readback-encoder"),
            });
        encoder.copy_buffer_to_buffer(source, 0, &staging, 0, byte_len);
        self.queue.submit(Some(encoder.finish()));

        let slice = staging.slice(..);
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| CoreError::Poll(error.to_string()))?;
        let map_result = receiver
            .recv()
            .map_err(|_| CoreError::ReadbackChannelClosed)?;
        map_result.map_err(|error| CoreError::BufferMap(error.to_string()))?;

        let data = slice
            .get_mapped_range()
            .map_err(|error| CoreError::MapRange(error.to_string()))?;
        let values: Vec<f32> = bytemuck::cast_slice::<u8, f32>(&data).to_vec();
        drop(data);
        staging.unmap();
        Ok(values)
    }

    /// Copies one padded field buffer from GPU memory into a host `Vec<f32>`.
    pub fn read_field(&self, component: FieldComponent) -> Result<Vec<f32>, CoreError> {
        let byte_len = self.memory.field_buffer_bytes;
        self.read_buffer_f32(&self.buffers.fields[component.index()], byte_len)
    }

    /// Copies the padded `Ez` field buffer from GPU memory into host memory.
    pub fn read_ez(&self) -> Result<Vec<f32>, CoreError> {
        self.read_field(FieldComponent::Ez)
    }

    /// Reads all lumped-port V/I waveforms for parameter slots
    /// `[first_slot, first_slot + steps)` with a single GPU-to-host transfer.
    pub fn read_port_waveforms(
        &self,
        first_slot: usize,
        steps: u32,
    ) -> Result<Vec<PortSeries>, CoreError> {
        let runtime = self.ports.as_ref().ok_or_else(|| {
            CoreError::InvalidParameter("no lumped ports are configured on this solver".to_owned())
        })?;
        if steps == 0 {
            return Err(CoreError::InvalidParameter(
                "steps must be at least 1".to_owned(),
            ));
        }
        let count_steps = steps as usize;
        let end = first_slot
            .checked_add(count_steps)
            .ok_or(CoreError::ParameterRange {
                first: first_slot,
                count: count_steps,
                capacity: runtime.capacity,
            })?;
        if end > runtime.capacity {
            return Err(CoreError::ParameterRange {
                first: first_slot,
                count: count_steps,
                capacity: runtime.capacity,
            });
        }

        let port_count = runtime.table.count as usize;
        let slots = runtime.capacity;
        let byte_len = (slots * port_count * 2 * std::mem::size_of::<f32>()) as u64;
        let flat = self.read_buffer_f32(&runtime.vi, byte_len)?;
        let mut waveforms = Vec::with_capacity(port_count);
        for (port, descriptor) in runtime.table.ports.iter().take(port_count).enumerate() {
            let descriptor = *descriptor;
            let mut voltage = Vec::with_capacity(count_steps);
            let mut current = Vec::with_capacity(count_steps);
            for slot in first_slot..end {
                let vi_index = (slot * port_count + port) * 2;
                voltage.push(flat[vi_index]);
                current.push(flat[vi_index + 1]);
            }
            waveforms.push(PortSeries {
                port,
                cell: [descriptor.cell[0], descriptor.cell[1], descriptor.cell[2]],
                orientation: crate::port::PortOrientation::ALL
                    .get(descriptor.cell[3] as usize)
                    .copied()
                    .unwrap_or(crate::port::PortOrientation::ZPos),
                resistance_ohm: descriptor.electrical[2],
                voltage,
                current,
            });
        }
        Ok(waveforms)
    }

    /// Executes `total_steps` timesteps in chunks of at most `frame_stride_steps`
    /// and delivers the padded field buffer of `component` to `on_frame` after
    /// every chunk without per-step host synchronization.
    ///
    /// Two staging buffers are used in a ping-pong pattern: while chunk `k` is
    /// recorded/submitted, the mapped buffer of chunk `k-1` is read back and
    /// passed to the callback in order. The callback receives
    /// `(frame_index, cumulative_step, padded_field_values)`; returning `false`
    /// stops capture early. Benchmark timing in [`Self::run_range`] is untouched.
    pub fn run_with_field_capture<F>(
        &self,
        first_slot: usize,
        total_steps: u32,
        frame_stride_steps: u32,
        component: FieldComponent,
        mut on_frame: F,
    ) -> Result<CaptureSummary, CoreError>
    where
        F: FnMut(usize, u32, &[f32]) -> bool,
    {
        if total_steps == 0 {
            return Err(CoreError::InvalidParameter(
                "capture total_steps must be at least 1".to_owned(),
            ));
        }
        if frame_stride_steps == 0 {
            return Err(CoreError::InvalidParameter(
                "capture frame_stride_steps must be at least 1".to_owned(),
            ));
        }
        let end =
            first_slot
                .checked_add(total_steps as usize)
                .ok_or(CoreError::ParameterRange {
                    first: first_slot,
                    count: total_steps as usize,
                    capacity: self.param_capacity,
                })?;
        if end > self.param_capacity {
            return Err(CoreError::ParameterRange {
                first: first_slot,
                count: total_steps as usize,
                capacity: self.param_capacity,
            });
        }
        let byte_len = self.memory.field_buffer_bytes;
        let staging = [
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("copperwave-capture-staging-0"),
                size: byte_len,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("copperwave-capture-staging-1"),
                size: byte_len,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        ];
        struct PendingFrame {
            buffer_index: usize,
            frame_index: usize,
            step: u32,
            receiver: mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
        }
        let start = Instant::now();
        let mut pending: Option<PendingFrame> = None;
        let mut frames_emitted = 0usize;
        let mut local_step = 0u32;
        let mut chunk_index = 0usize;
        let mut readback_bytes = 0u64;
        let mut aborted = false;
        while local_step < total_steps {
            let chunk_steps = frame_stride_steps.min(total_steps - local_step);
            let buffer_index = chunk_index % 2;
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("copperwave-capture-encoder"),
                });
            self.record_steps(&mut encoder, first_slot + local_step as usize, chunk_steps);
            encoder.copy_buffer_to_buffer(
                &self.buffers.fields[component.index()],
                0,
                &staging[buffer_index],
                0,
                byte_len,
            );
            self.queue.submit(Some(encoder.finish()));
            local_step += chunk_steps;
            readback_bytes += byte_len;

            let slice = staging[buffer_index].slice(..);
            let (sender, receiver) = mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
            let current = PendingFrame {
                buffer_index,
                frame_index: chunk_index,
                step: local_step,
                receiver,
            };

            if let Some(previous) = pending.take() {
                self.device
                    .poll(wgpu::PollType::wait_indefinitely())
                    .map_err(|error| CoreError::Poll(error.to_string()))?;
                let map_result = previous
                    .receiver
                    .recv()
                    .map_err(|_| CoreError::ReadbackChannelClosed)?;
                map_result.map_err(|error| CoreError::BufferMap(error.to_string()))?;
                let range = staging[previous.buffer_index]
                    .slice(..)
                    .get_mapped_range()
                    .map_err(|error| CoreError::MapRange(error.to_string()))?;
                let values = bytemuck::cast_slice::<u8, f32>(&range);
                let keep_going = on_frame(previous.frame_index, previous.step, values);
                drop(range);
                staging[previous.buffer_index].unmap();
                frames_emitted += 1;
                pending = Some(current);
                if !keep_going {
                    aborted = true;
                    break;
                }
            } else {
                pending = Some(current);
            }
            chunk_index += 1;
        }
        if aborted {
            // Drain and unmap the most recently submitted staging buffer.
            if let Some(last) = pending.take() {
                self.device
                    .poll(wgpu::PollType::wait_indefinitely())
                    .map_err(|error| CoreError::Poll(error.to_string()))?;
                let map_result = last
                    .receiver
                    .recv()
                    .map_err(|_| CoreError::ReadbackChannelClosed)?;
                map_result.map_err(|error| CoreError::BufferMap(error.to_string()))?;
                staging[last.buffer_index].unmap();
            }
            return Ok(CaptureSummary {
                frames_emitted,
                steps_executed: local_step,
                elapsed: start.elapsed(),
                readback_bytes: readback_bytes.saturating_sub(byte_len),
            });
        }
        if let Some(last) = pending.take() {
            self.device
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|error| CoreError::Poll(error.to_string()))?;
            let map_result = last
                .receiver
                .recv()
                .map_err(|_| CoreError::ReadbackChannelClosed)?;
            map_result.map_err(|error| CoreError::BufferMap(error.to_string()))?;
            let range = staging[last.buffer_index]
                .slice(..)
                .get_mapped_range()
                .map_err(|error| CoreError::MapRange(error.to_string()))?;
            let values = bytemuck::cast_slice::<u8, f32>(&range);
            on_frame(last.frame_index, last.step, values);
            drop(range);
            staging[last.buffer_index].unmap();
            frames_emitted += 1;
        }
        Ok(CaptureSummary {
            frames_emitted,
            steps_executed: local_step,
            elapsed: start.elapsed(),
            readback_bytes,
        })
    }
}

fn align_up_usize(value: usize, alignment: usize) -> usize {
    if alignment <= 1 {
        return value;
    }
    value.div_ceil(alignment) * alignment
}

fn make_compute_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    label: &str,
    entry_point: &str,
) -> wgpu::ComputePipeline {
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        module: shader,
        entry_point: Some(entry_point),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    })
}

/// Flattened 1D workgroup size used by all 12 CPML boundary-slab kernels.
const CPML_FACE_WORKGROUP_SIZE: u64 = 256;

fn cpml_face_workgroups(grid: &Grid, cells: u32) -> [[u32; 3]; 6] {
    let n = u64::from(cells);
    let nx = u64::from(grid.nx);
    let ny = u64::from(grid.ny);
    let nz = u64::from(grid.nz);
    let x_groups = (n * ny * nz).div_ceil(CPML_FACE_WORKGROUP_SIZE) as u32;
    let y_groups = (n * nx * nz).div_ceil(CPML_FACE_WORKGROUP_SIZE) as u32;
    let z_groups = (n * nx * ny).div_ceil(CPML_FACE_WORKGROUP_SIZE) as u32;
    let x_face = [x_groups, 1, 1];
    let y_face = [y_groups, 1, 1];
    let z_face = [z_groups, 1, 1];
    [x_face, x_face, y_face, y_face, z_face, z_face]
}

fn storage_entry(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn uniform_entry(
    binding: u32,
    has_dynamic_offset: bool,
    min_size: NonZeroU64,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset,
            min_binding_size: Some(min_size),
        },
        count: None,
    }
}

fn params_binding_size() -> NonZeroU64 {
    NonZeroU64::new(std::mem::size_of::<SimParams>() as u64).expect("SimParams is non-empty")
}

fn cpml_coeff_binding_size() -> NonZeroU64 {
    NonZeroU64::new(std::mem::size_of::<CpmlCoeffs>() as u64).expect("CpmlCoeffs is non-empty")
}

fn port_table_binding_size() -> NonZeroU64 {
    NonZeroU64::new(std::mem::size_of::<PortTable>() as u64).expect("PortTable is non-empty")
}

fn create_legacy_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let entries = [
        uniform_entry(0, true, params_binding_size()),
        storage_entry(1, false),
        storage_entry(2, false),
        storage_entry(3, false),
        storage_entry(4, false),
        storage_entry(5, false),
        storage_entry(6, false),
        storage_entry(7, true),
    ];
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("copperwave-fdtd-legacy-bind-group-layout"),
        entries: &entries,
    })
}

fn create_full_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let entries = [
        uniform_entry(0, true, params_binding_size()),
        storage_entry(1, false),
        storage_entry(2, false),
        storage_entry(3, false),
        storage_entry(4, false),
        storage_entry(5, false),
        storage_entry(6, false),
        storage_entry(7, true),
        storage_entry(8, false),
        uniform_entry(9, false, cpml_coeff_binding_size()),
    ];
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("copperwave-fdtd-full-bind-group-layout"),
        entries: &entries,
    })
}

fn create_port_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let entries = [
        uniform_entry(0, true, params_binding_size()),
        storage_entry(1, false),
        storage_entry(2, false),
        storage_entry(3, false),
        storage_entry(4, true),
        storage_entry(5, true),
        storage_entry(6, true),
        uniform_entry(7, false, port_table_binding_size()),
        storage_entry(8, false),
    ];
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("copperwave-port-bind-group-layout"),
        entries: &entries,
    })
}

fn create_legacy_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    params: &wgpu::Buffer,
    fields: &[wgpu::Buffer; 6],
    materials: &wgpu::Buffer,
) -> wgpu::BindGroup {
    let mut entries: Vec<wgpu::BindGroupEntry<'_>> = Vec::with_capacity(8);
    entries.push(wgpu::BindGroupEntry {
        binding: 0,
        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: params,
            offset: 0,
            size: Some(params_binding_size()),
        }),
    });
    for (index, field) in fields.iter().enumerate() {
        entries.push(wgpu::BindGroupEntry {
            binding: (index + 1) as u32,
            resource: field.as_entire_binding(),
        });
    }
    entries.push(wgpu::BindGroupEntry {
        binding: 7,
        resource: materials.as_entire_binding(),
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("copperwave-fdtd-legacy-bind-group"),
        layout,
        entries: &entries,
    })
}

#[allow(clippy::too_many_arguments)]
fn create_full_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    params: &wgpu::Buffer,
    fields: &[wgpu::Buffer; 6],
    materials: &wgpu::Buffer,
    psi: &wgpu::Buffer,
    cpml_coeffs: &wgpu::Buffer,
) -> wgpu::BindGroup {
    let mut entries: Vec<wgpu::BindGroupEntry<'_>> = Vec::with_capacity(10);
    entries.push(wgpu::BindGroupEntry {
        binding: 0,
        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: params,
            offset: 0,
            size: Some(params_binding_size()),
        }),
    });
    for (index, field) in fields.iter().enumerate() {
        entries.push(wgpu::BindGroupEntry {
            binding: (index + 1) as u32,
            resource: field.as_entire_binding(),
        });
    }
    entries.push(wgpu::BindGroupEntry {
        binding: 7,
        resource: materials.as_entire_binding(),
    });
    entries.push(wgpu::BindGroupEntry {
        binding: 8,
        resource: psi.as_entire_binding(),
    });
    entries.push(wgpu::BindGroupEntry {
        binding: 9,
        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: cpml_coeffs,
            offset: 0,
            size: Some(cpml_coeff_binding_size()),
        }),
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("copperwave-fdtd-full-bind-group"),
        layout,
        entries: &entries,
    })
}

fn create_port_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    params: &wgpu::Buffer,
    fields: &[wgpu::Buffer; 6],
    port_table: &wgpu::Buffer,
    port_vi: &wgpu::Buffer,
) -> wgpu::BindGroup {
    let mut entries: Vec<wgpu::BindGroupEntry<'_>> = Vec::with_capacity(9);
    entries.push(wgpu::BindGroupEntry {
        binding: 0,
        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: params,
            offset: 0,
            size: Some(params_binding_size()),
        }),
    });
    for (index, field) in fields.iter().enumerate() {
        entries.push(wgpu::BindGroupEntry {
            binding: (index + 1) as u32,
            resource: field.as_entire_binding(),
        });
    }
    entries.push(wgpu::BindGroupEntry {
        binding: 7,
        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: port_table,
            offset: 0,
            size: Some(port_table_binding_size()),
        }),
    });
    entries.push(wgpu::BindGroupEntry {
        binding: 8,
        resource: port_vi.as_entire_binding(),
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("copperwave-port-bind-group"),
        layout,
        entries: &entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_courant_stable() {
        let config = SolverConfig::default();
        assert_eq!(config.dx_m, 1.0e-3);
        assert_eq!(config.courant, 0.95);
        assert_eq!(config.boundary, BoundaryCondition::Pec);
        assert_eq!(config.cpml, CpmlConfig::default());
        assert!(
            (config.dt_s() - 1.829_541_541_469_147e-12).abs() < 1.0e-24,
            "unexpected dt: {}",
            config.dt_s()
        );
        // The vacuum leapfrog amplification product ce*ch equals
        // (c0*dt/dx)^2 = S^2 / 3 and must stay below 1/3.
        let ce = f64::from(config.ce_base());
        let ch = f64::from(config.ch());
        let amplification = ce * ch;
        assert!((amplification - 0.95_f64.powi(2) / 3.0).abs() < 1.0e-5);
        assert!(amplification < 1.0 / 3.0);
    }

    #[test]
    fn invalid_configs_are_rejected() {
        assert!(SolverConfig::new(0.0, 0.95).is_err());
        assert!(SolverConfig::new(1.0e-3, 0.0).is_err());
        assert!(SolverConfig::new(1.0e-3, 1.01).is_err());
        assert!(SolverConfig::new(f64::NAN, 0.95).is_err());
        let mut bad = SolverConfig::default();
        bad.cpml.cells = 0;
        assert!(bad.validate().is_err());
    }

    #[test]
    fn cpml_face_workgroup_counts_cover_all_faces() {
        let grid = Grid::new(128, 128, 64).unwrap();
        let groups = cpml_face_workgroups(&grid, 10);
        assert_eq!(groups[0], [320, 1, 1]);
        assert_eq!(groups[1], [320, 1, 1]);
        assert_eq!(groups[2], [320, 1, 1]);
        assert_eq!(groups[3], [320, 1, 1]);
        assert_eq!(groups[4], [640, 1, 1]);
        assert_eq!(groups[5], [640, 1, 1]);
    }

    #[test]
    fn timing_metrics_follow_the_documented_model() {
        let grid = Grid::new(128, 128, 64).unwrap();
        let timing = StepTiming {
            steps: 500,
            elapsed: Duration::from_millis(100),
            cell_updates: 500 * grid.interior_cells(),
            mcells_per_sec: (500 * grid.interior_cells()) as f64 / 0.1 / 1.0e6,
            traffic_gb: (500 * grid.interior_cells()) as f64 * EFFECTIVE_BYTES_PER_CELL_STEP
                / 1.0e9,
            effective_gb_per_sec: (500 * grid.interior_cells()) as f64
                * EFFECTIVE_BYTES_PER_CELL_STEP
                / 0.1
                / 1.0e9,
            percent_of_b580_peak: 0.0,
        };
        assert_eq!(timing.cell_updates, 524_288_000);
        assert!((timing.mcells_per_sec - 5242.88).abs() < 1.0e-6);
        assert!((timing.traffic_gb - 25.296_896).abs() < 1.0e-6);
        assert!((timing.effective_gb_per_sec - 252.968_96).abs() < 1.0e-5);
    }

    #[test]
    fn alignment_helper_rounds_up() {
        assert_eq!(align_up_usize(64, 256), 256);
        assert_eq!(align_up_usize(256, 256), 256);
        assert_eq!(align_up_usize(257, 256), 512);
        assert_eq!(align_up_usize(13, 1), 13);
    }
}
