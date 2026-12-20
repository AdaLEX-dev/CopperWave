//! `copperwave` command-line entry point.
//!
//! Stages 1–5 benchmark, diagnostics, KiCad board import and wave renders:
//! allocates a 3D Yee grid on Vulkan, supports rigid PEC walls or face-only
//! Roden-Gedney CFS-CPML, a soft dipole, a single lumped Thevenin port or
//! multi-port S-parameter extraction with Touchstone `.s1p`/`.s2p` export,
//! imports and voxelizes KiCad 10/11 `.kicad_pcb` boards, reports wall-clock
//! throughput and effective bandwidth, exports material and `Ez` PPM slices,
//! and captures chunked 2D/3D wave frames with GIF/PNG/WebM/MP4 export. With
//! the default flags (`--boundary pec --source dipole`, no `--board`, no port
//! map, no render mode) it reproduces the exact Stage 1 PEC benchmark.

mod touchstone;
mod wave_render;

use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};
use copperwave_core::{
    BoundaryCondition, CpmlConfig, ExcitationRun, FdtdSolver, FieldColorScale, FieldComponent,
    GaussianPulse, GpuContext, Grid, MAX_PORTS, MaterialGrid, MaterialId, PortConfig,
    PortOrientation, SParameterConfig, SParameterResult, SimParams, SolverConfig,
    extract_sparameter_column, extract_sparameters, write_ez_midplane_ppm,
};
use copperwave_kicad::{
    BBox2, LayerZRange, MaterialSliceStats, StackupKind, VoxelOptions, VoxelReport,
    parse_kicad_pcb, voxelize_board, write_material_slice_ppm,
};
use touchstone::{TouchstoneFormat, format_touchstone};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum BoundaryArg {
    Pec,
    Cpml,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum SourceArg {
    Dipole,
    Lumped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum ScaleArg {
    #[value(alias = "fixed")]
    Linear,
    #[value(alias = "auto")]
    Symlog,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum FieldArg {
    Ex,
    Ey,
    Ez,
}

impl FieldArg {
    fn component(self) -> FieldComponent {
        match self {
            Self::Ex => FieldComponent::Ex,
            Self::Ey => FieldComponent::Ey,
            Self::Ez => FieldComponent::Ez,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Ex => "EX",
            Self::Ey => "EY",
            Self::Ez => "EZ",
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "copperwave",
    version,
    about = "CopperWave: vendor-agnostic GPU 3D FDTD solver for KiCad PCBs",
    long_about = "Runs the CopperWave Vulkan FDTD benchmark on a 3D Yee grid with PEC or \
face-only CFS-CPML boundaries and a dipole or lumped-port excitation, prints wall-clock \
throughput and effective GB/s, and exports a mid-plane Ez PPM slice. Defaults reproduce \
the Stage 1 PEC dipole benchmark."
)]
struct Cli {
    /// Interior grid dimensions as NXxNYxNZ (examples: 128x128x64, 64,64,32).
    #[arg(long, default_value = "128x128x64", value_parser = parse_grid)]
    grid: [u32; 3],

    /// Number of timed timesteps.
    #[arg(long, default_value_t = 500)]
    steps: u32,

    /// Pipeline/cache warm-up steps executed before timing with a zero source.
    #[arg(long, default_value_t = 16)]
    warmup: u32,

    /// Uniform Yee cell size in millimeters.
    #[arg(long, default_value_t = 1.0)]
    dx_mm: f64,

    /// Normalized 3D Courant number S = c0*dt/dx in (0, 1].
    #[arg(long, default_value_t = 0.95)]
    courant: f64,

    /// Outer boundary: rigid PEC cavity (default outside render mode) or CPML
    /// (default in render mode).
    #[arg(long, value_enum)]
    boundary: Option<BoundaryArg>,

    /// CPML thickness in cells on each of the six faces (1..=32).
    #[arg(long, default_value_t = 10)]
    cpml_cells: u32,

    /// CPML polynomial grading order m.
    #[arg(long, default_value_t = 3)]
    cpml_order: u32,

    /// CPML theoretical normal-incidence reflection R0.
    #[arg(long, default_value_t = 1.0e-8)]
    cpml_r0: f64,

    /// CPML maximum coordinate stretching kappa_max.
    #[arg(long, default_value_t = 5.0)]
    cpml_kappa_max: f64,

    /// CPML CFS shift alpha_max in S/m.
    #[arg(long, default_value_t = 0.05)]
    cpml_alpha_max: f64,

    /// Excitation: center soft dipole (Stage 1 default) or lumped Ez port.
    #[arg(long, value_enum, default_value_t = SourceArg::Dipole)]
    source: SourceArg,

    /// Lumped-port gap cell as X,Y,Z (defaults to the grid center).
    #[arg(long, value_name = "X,Y,Z", value_parser = parse_cell)]
    port_cell: Option<[u32; 3]>,

    /// Soft-dipole source cell as X,Y,Z (defaults to the grid center).
    #[arg(long, value_name = "X,Y,Z", value_parser = parse_cell)]
    source_cell: Option<[u32; 3]>,

    /// Lumped-port series / reference impedance in ohms.
    #[arg(long, default_value_t = 50.0)]
    port_z_ohm: f32,

    /// Optional CSV output for the lumped-port V(t), I(t) waveform.
    #[arg(long, value_name = "FILE")]
    port_out: Option<PathBuf>,

    /// Carrier frequency in GHz.
    #[arg(long, default_value_t = 6.0)]
    frequency_ghz: f64,

    /// Gaussian envelope half-width tau in timesteps (pulse center is 3*tau).
    #[arg(long, default_value_t = 60.0)]
    tau_steps: f64,

    /// Source amplitude: soft Ez increment in V/m for dipole mode, or Thevenin
    /// source voltage in V for lumped-port mode.
    #[arg(long, default_value_t = 1.0)]
    amplitude: f64,

    /// Output path for the mid-plane Ez slice (binary PPM, P6).
    #[arg(long, value_name = "FILE", default_value = "ez_slice.ppm")]
    out: PathBuf,

    /// KiCad 10/11 .kicad_pcb board to parse, voxelize and simulate.
    #[arg(long, value_name = "FILE")]
    board: Option<PathBuf>,

    /// Voxel cell size in millimeters for --board mode (also becomes dx).
    #[arg(long, default_value_t = 0.5)]
    cell_mm: f32,

    /// Air cells between the board bounding box and the reserved CPML margin.
    #[arg(long, default_value_t = 4)]
    board_margin_cells: usize,

    /// Interior z index for the material slice PPM (defaults to the top copper layer).
    #[arg(long)]
    slice_z: Option<usize>,

    /// Output path for the material slice PPM in --board mode.
    #[arg(long, value_name = "FILE")]
    voxel_out: Option<PathBuf>,

    /// GPU-free board dry run: print the VoxelReport and write the material slice PPM.
    #[arg(long)]
    inspect_only: bool,

    /// Write a Touchstone v1.1 `.s2p` (2-port) or `.s1p` (1-port) S-parameter file.
    #[arg(long, value_name = "FILE")]
    touchstone: Option<PathBuf>,

    /// S-parameter sweep start frequency in GHz.
    #[arg(long, default_value_t = 0.1)]
    freq_start_ghz: f64,

    /// S-parameter sweep stop frequency in GHz.
    #[arg(long, default_value_t = 10.0)]
    freq_stop_ghz: f64,

    /// Number of uniformly spaced S-parameter frequency points.
    #[arg(long, default_value_t = 101)]
    freq_points: usize,

    /// Number of lumped ports in S-parameter mode (must match the port map/cells).
    #[arg(long, default_value_t = 2)]
    ports: usize,

    /// Excited port in S-parameter mode: `all` or a 1-based port index.
    #[arg(long, default_value = "all")]
    excite_port: String,

    /// Touchstone data format: RI, DB or MA.
    #[arg(long, default_value = "ri", value_parser = parse_touchstone_format)]
    touchstone_format: TouchstoneFormat,

    /// Companion board.json port map for S-parameter extraction.
    #[arg(long, value_name = "FILE")]
    port_map: Option<PathBuf>,

    /// Explicit interior port cells `X,Y,Z;X,Y,Z` for S-parameter mode.
    #[arg(long, value_name = "CELLS")]
    port_cells: Option<String>,

    /// Signed port orientations matching `--port-cells` (for example `+x,-x`).
    #[arg(long, value_name = "LIST")]
    port_axes: Option<String>,

    /// Stage 5 render mode: 2D x-y wave slice frames (and default frames dir).
    #[arg(long, value_name = "OUT_DIR")]
    render_2d: Option<PathBuf>,

    /// Stage 5 render mode: 3D orthographic multi-slice frames (and default frames dir).
    #[arg(long, value_name = "OUT_DIR")]
    render_3d: Option<PathBuf>,

    /// Output animation frame rate (website clips use 30 or 60).
    #[arg(long, default_value_t = 30)]
    fps: u32,

    /// Render width in pixels (default 640 for 2D, 960 for 3D).
    #[arg(long)]
    width: Option<u32>,

    /// Render height in pixels (default 640 for 2D, 540 for 3D).
    #[arg(long)]
    height: Option<u32>,

    /// Directory for PPM frames (defaults to the --render-2d/--render-3d directory).
    #[arg(long, value_name = "DIR")]
    frames_dir: Option<PathBuf>,

    /// Looping GIF output path (pure-Rust fixed copper/cyan palette encoder).
    #[arg(long, value_name = "FILE")]
    gif: Option<PathBuf>,

    /// WebM VP9 output path (encoded with ffmpeg when available).
    #[arg(long, value_name = "FILE")]
    webm: Option<PathBuf>,

    /// MP4 H.264 output path (yuv420p + faststart, encoded with ffmpeg when available).
    #[arg(long, value_name = "FILE")]
    mp4: Option<PathBuf>,

    /// Crisp PNG poster output path (defaults beside the first video output).
    #[arg(long, value_name = "FILE")]
    poster: Option<PathBuf>,

    /// Wave color scale: symlog (signed dB, default) or linear (fixed clamp).
    #[arg(long, value_enum, default_value_t = ScaleArg::Symlog)]
    scale: ScaleArg,

    /// Rendered clip length in seconds at --fps (frames are sampled across --duration-steps).
    #[arg(long, default_value_t = 8.0)]
    clip_seconds: f64,

    /// Timesteps covered by the rendered animation (defaults to --steps).
    #[arg(long)]
    duration_steps: Option<u32>,

    /// Field component rendered in the 2D/3D slice views.
    #[arg(long, value_enum, default_value_t = FieldArg::Ez)]
    field: FieldArg,

    /// Explicit ffmpeg executable for WebM/MP4 encoding.
    #[arg(long, value_name = "FILE")]
    ffmpeg: Option<PathBuf>,
}

/// One port entry loaded from a board.json companion port map.
#[derive(Clone, Debug)]
struct BoardPortSpec {
    name: String,
    layer: String,
    kicad_xy_mm: [f64; 2],
    orientation: PortOrientation,
    z0_ohm: f32,
    gap_cells: u32,
}

/// A port resolved to an interior Yee cell and validated against the voxel grid.
#[derive(Clone, Debug)]
struct ResolvedPort {
    name: String,
    cell: [u32; 3],
    orientation: PortOrientation,
    z0_ohm: f32,
    layer: Option<String>,
    kicad_xy_mm: Option<[f64; 2]>,
    gap_cells: u32,
}

/// Board-mode metadata retained for the final report block.
struct BoardRun {
    path: PathBuf,
    report: VoxelReport,
    slice_z: u32,
    slice_stats: MaterialSliceStats,
    voxel_out: PathBuf,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    run(cli)
}

fn run(cli: Cli) -> Result<()> {
    if cli.steps == 0 {
        bail!("--steps must be at least 1");
    }

    let board_mode = cli.board.is_some();
    let render_2d = cli.render_2d.is_some();
    let render_3d = cli.render_3d.is_some();
    if render_2d && render_3d {
        bail!("--render-2d and --render-3d are mutually exclusive");
    }
    let render_mode = render_2d || render_3d;
    if render_mode {
        if cli.inspect_only {
            bail!("--inspect-only cannot be combined with render mode");
        }
        if cli.touchstone.is_some()
            || cli.port_map.is_some()
            || cli.port_cells.is_some()
            || cli.port_axes.is_some()
        {
            bail!(
                "S-parameter flags (--touchstone/--port-map/--port-cells/--port-axes) cannot be combined with render mode; use --source lumped --port-cell for board lumped-port renders"
            );
        }
        if cli.fps == 0 || cli.fps > 60 {
            bail!("--fps must lie in 1..=60");
        }
        if let Some(width) = cli.width {
            if !(64..=4096).contains(&width) {
                bail!("--width must lie in 64..=4096");
            }
        }
        if let Some(height) = cli.height {
            if !(64..=4096).contains(&height) {
                bail!("--height must lie in 64..=4096");
            }
        }
        if !cli.clip_seconds.is_finite() || cli.clip_seconds <= 0.0 || cli.clip_seconds > 30.0 {
            bail!("--clip-seconds must be finite and lie in (0, 30]");
        }
        if cli.duration_steps == Some(0) {
            bail!("--duration-steps must be at least 1");
        }
    } else {
        if cli.gif.is_some()
            || cli.webm.is_some()
            || cli.mp4.is_some()
            || cli.poster.is_some()
            || cli.frames_dir.is_some()
            || cli.width.is_some()
            || cli.height.is_some()
            || cli.duration_steps.is_some()
        {
            bail!("render output flags require --render-2d <OUT_DIR> or --render-3d <OUT_DIR>");
        }
    }

    if cli.inspect_only && !board_mode {
        bail!("--inspect-only requires --board <FILE>");
    }
    if !board_mode {
        if cli.slice_z.is_some() && !render_mode {
            bail!("--slice-z requires --board <FILE> or render mode");
        }
        if cli.voxel_out.is_some() {
            bail!("--voxel-out requires --board <FILE>");
        }
    } else if cli.grid != [128, 128, 64] {
        eprintln!(
            "note: --grid is ignored with --board; grid dimensions come from the voxelized board"
        );
    }

    let boundary_arg = cli.boundary.unwrap_or(if render_mode {
        BoundaryArg::Cpml
    } else {
        BoundaryArg::Pec
    });
    let boundary = match boundary_arg {
        BoundaryArg::Pec => BoundaryCondition::Pec,
        BoundaryArg::Cpml => BoundaryCondition::Cpml,
    };
    let cpml_config = CpmlConfig {
        cells: cli.cpml_cells,
        order: cli.cpml_order,
        reflection: cli.cpml_r0,
        kappa_max: cli.cpml_kappa_max,
        alpha_max: cli.cpml_alpha_max,
    };

    let s_param_mode = !render_mode
        && (cli.port_map.is_some() || cli.port_cells.is_some() || cli.touchstone.is_some());
    if s_param_mode {
        if cli.port_map.is_some() && cli.port_cells.is_some() {
            bail!("--port-map and --port-cells are mutually exclusive");
        }
        if cli.touchstone.is_some() && cli.port_map.is_none() && cli.port_cells.is_none() {
            bail!("--touchstone requires --port-map <FILE> or --port-cells <CELLS>");
        }
        if cli.port_map.is_some() && !board_mode {
            bail!("--port-map requires --board <FILE>");
        }
        if cli.port_cell.is_some() {
            bail!(
                "--port-cell is the Stage 2 single-port flag; use --port-map or --port-cells for multi-port S-parameters"
            );
        }
        if cli.port_out.is_some() {
            bail!("--port-out is not supported in multi-port S-parameter mode");
        }
        if cli.ports == 0 || cli.ports > MAX_PORTS {
            bail!("--ports must lie in 1..={MAX_PORTS}");
        }
        let _ = SParameterConfig::new_ghz(cli.freq_start_ghz, cli.freq_stop_ghz, cli.freq_points)
            .context("invalid S-parameter frequency sweep")?;
    } else if cli.excite_port != "all" {
        bail!("--excite-port requires --port-map, --port-cells or --touchstone");
    }

    let lumped = cli.source == SourceArg::Lumped;
    if !s_param_mode {
        if cli.port_cell.is_some() && !lumped {
            bail!("--port-cell requires --source lumped");
        }
        if cli.port_out.is_some() && !lumped {
            bail!("--port-out requires --source lumped");
        }
    }

    let board_port_specs = if let Some(path) = &cli.port_map {
        Some(load_port_map(path, cli.port_z_ohm)?)
    } else {
        None
    };
    let explicit_port_cells = match &cli.port_cells {
        Some(spec) => Some(parse_port_cells(spec)?),
        None => None,
    };
    if let Some(specs) = &board_port_specs {
        if specs.len() != cli.ports {
            bail!(
                "--ports {} does not match {} port(s) in {}",
                cli.ports,
                specs.len(),
                cli.port_map
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default()
            );
        }
    }
    if let Some(cells) = &explicit_port_cells {
        if cells.len() != cli.ports {
            bail!(
                "--ports {} does not match {} cell(s) in --port-cells",
                cli.ports,
                cells.len()
            );
        }
    }
    if s_param_mode {
        let _ = parse_excitation_selection(&cli.excite_port, cli.ports)?;
    }

    let port_core_margin = if boundary == BoundaryCondition::Cpml {
        cli.cpml_cells + 1
    } else {
        1
    };
    let mut resolved_ports: Vec<ResolvedPort> = Vec::new();
    let mut cleared_port_gaps = 0usize;

    // Stage 3 board import / voxelization (GPU-free when --inspect-only).
    let mut board_run: Option<BoardRun> = None;
    let (grid, materials, dx_m) = if let Some(board_path) = &cli.board {
        let text = std::fs::read_to_string(board_path)
            .with_context(|| format!("failed to read KiCad board {}", board_path.display()))?;
        let board = parse_kicad_pcb(&text)
            .with_context(|| format!("failed to parse {}", board_path.display()))?;
        let cpml_margin_cells = if boundary == BoundaryCondition::Cpml {
            cli.cpml_cells
        } else {
            0
        };
        let air_margin_cells =
            u32::try_from(cli.board_margin_cells).context("--board-margin-cells is too large")?;
        let options = VoxelOptions {
            cell_mm: cli.cell_mm,
            air_margin_cells,
            cpml_margin_cells,
            ..Default::default()
        };
        let mut voxelized = voxelize_board(&board, &options)
            .with_context(|| format!("failed to voxelize {}", board_path.display()))?;
        if s_param_mode {
            if let Some(specs) = &board_port_specs {
                resolved_ports = resolve_board_ports(&voxelized.report, specs)
                    .context("failed to resolve board port map against voxel grid")?;
            } else if let Some(cells) = &explicit_port_cells {
                let axes = parse_port_axes_or_default(cli.port_axes.as_deref(), cells.len())?;
                resolved_ports = cells
                    .iter()
                    .enumerate()
                    .map(|(index, &cell)| ResolvedPort {
                        name: format!("P{}", index + 1),
                        cell,
                        orientation: axes[index],
                        z0_ohm: cli.port_z_ohm,
                        layer: None,
                        kicad_xy_mm: None,
                        gap_cells: 1,
                    })
                    .collect();
            }
            validate_ports_in_core(voxelized.grid.dims(), &resolved_ports, port_core_margin)?;
            cleared_port_gaps = clear_port_gap_cells(
                &mut voxelized.materials,
                &mut voxelized.report,
                &resolved_ports,
            )?;
        }
        let slice_z = match cli.slice_z {
            Some(z) => u32::try_from(z).with_context(|| format!("--slice-z {z} is too large"))?,
            None => voxelized.report.default_slice_z(),
        };
        if slice_z >= voxelized.grid.nz {
            bail!(
                "--slice-z {slice_z} is outside voxel grid depth {}",
                voxelized.grid.nz
            );
        }
        let voxel_out = cli
            .voxel_out
            .clone()
            .unwrap_or_else(|| PathBuf::from("voxel_slice.ppm"));
        let slice_stats =
            write_material_slice_ppm(&voxel_out, &voxelized, slice_z).with_context(|| {
                format!("failed to export material slice to {}", voxel_out.display())
            })?;
        if cli.inspect_only {
            println!(
                "CopperWave v{} - Stage 3 KiCad board inspection (GPU-free)",
                env!("CARGO_PKG_VERSION")
            );
            print_board_info(
                board_path,
                &voxelized.report,
                slice_z,
                &voxel_out,
                &slice_stats,
            );
            if s_param_mode {
                print_ports_info(&resolved_ports, cleared_port_gaps);
            }
            return Ok(());
        }
        board_run = Some(BoardRun {
            path: board_path.clone(),
            report: voxelized.report,
            slice_z,
            slice_stats,
            voxel_out,
        });
        (
            voxelized.grid,
            voxelized.materials,
            f64::from(cli.cell_mm) * 1.0e-3,
        )
    } else {
        let grid = Grid::new(cli.grid[0], cli.grid[1], cli.grid[2])
            .context("invalid --grid dimensions")?;
        let materials = MaterialGrid::vacuum(&grid);
        if s_param_mode {
            let cells = explicit_port_cells
                .as_ref()
                .context("S-parameter mode without --board requires --port-cells")?;
            let axes = parse_port_axes_or_default(cli.port_axes.as_deref(), cells.len())?;
            resolved_ports = cells
                .iter()
                .enumerate()
                .map(|(index, &cell)| ResolvedPort {
                    name: format!("P{}", index + 1),
                    cell,
                    orientation: axes[index],
                    z0_ohm: cli.port_z_ohm,
                    layer: None,
                    kicad_xy_mm: None,
                    gap_cells: 1,
                })
                .collect();
            validate_ports_in_core(grid.dims(), &resolved_ports, port_core_margin)?;
        }
        (grid, materials, cli.dx_mm * 1.0e-3)
    };

    if cli.source == SourceArg::Lumped && cli.source_cell.is_some() {
        bail!("--source-cell is only valid with --source dipole; use --port-cell for lumped mode");
    }
    if let Some(cell) = cli.source_cell {
        if cell[0] >= grid.nx || cell[1] >= grid.ny || cell[2] >= grid.nz {
            bail!(
                "--source-cell {},{},{} is outside the interior grid {}x{}x{}",
                cell[0],
                cell[1],
                cell[2],
                grid.nx,
                grid.ny,
                grid.nz
            );
        }
    }

    let dx_mm = if board_mode {
        f64::from(cli.cell_mm)
    } else {
        cli.dx_mm
    };
    let mut solver_config = SolverConfig::new(dx_m, cli.courant).with_context(|| {
        if board_mode {
            "invalid --cell-mm or --courant"
        } else {
            "invalid --dx-mm or --courant"
        }
    })?;
    solver_config.boundary = boundary;
    solver_config.cpml = cpml_config;
    solver_config
        .validate()
        .context("invalid CPML configuration")?;

    let pulse = GaussianPulse::new(cli.frequency_ghz * 1.0e9, cli.tau_steps, cli.amplitude)
        .context("invalid pulse parameters")?;

    if render_mode {
        let gpu = GpuContext::new_vulkan().context("failed to initialize Vulkan compute device")?;
        run_render_mode(
            &cli,
            &gpu,
            grid,
            &materials,
            &solver_config,
            &pulse,
            dx_mm,
            boundary_arg,
            board_run.as_ref(),
        )?;
        return Ok(());
    }

    if s_param_mode {
        let dt = solver_config.dt_s();
        let nyquist_ghz = 0.5 / dt / 1.0e9;
        if cli.freq_stop_ghz >= nyquist_ghz * 0.99 {
            bail!(
                "--freq-stop-ghz {:.3} is at or above the Nyquist limit {:.3} GHz for dt = {:.4} ps",
                cli.freq_stop_ghz,
                nyquist_ghz,
                dt * 1.0e12
            );
        }
        let selection = parse_excitation_selection(&cli.excite_port, resolved_ports.len())?;
        if cli.touchstone.is_some() && selection.len() != resolved_ports.len() {
            bail!(
                "--touchstone requires --excite-port all so that every S-matrix column is simulated"
            );
        }
        let gpu = GpuContext::new_vulkan().context("failed to initialize Vulkan compute device")?;
        run_sparameter_mode(
            &cli,
            &gpu,
            grid,
            &materials,
            &solver_config,
            &pulse,
            dx_mm,
            board_run.as_ref(),
            &resolved_ports,
            cleared_port_gaps,
            &selection,
        )?;
        return Ok(());
    }

    let gpu = GpuContext::new_vulkan().context("failed to initialize Vulkan compute device")?;
    let capacity = cli.warmup as usize + cli.steps as usize;

    let center = grid.center();
    let port_cell = cli.port_cell.unwrap_or(center);
    let ports: Vec<PortConfig> = if lumped {
        vec![PortConfig::new(port_cell, cli.port_z_ohm).with_excitation(true)]
    } else {
        Vec::new()
    };
    let solver =
        FdtdSolver::new_with_ports(&gpu, grid, &materials, &solver_config, capacity, &ports)
            .context("failed to create FDTD solver")?;

    let dt = solver_config.dt_s();
    let dipole_cell = cli.source_cell.unwrap_or(center);
    let base_params = SimParams::for_step(
        &grid,
        solver_config.ce_base(),
        solver_config.ch(),
        dipole_cell,
        0.0,
    );

    let schedule = pulse.schedule(cli.steps, dt);
    let mut params = Vec::with_capacity(capacity);
    for _ in 0..cli.warmup {
        params.push(base_params);
    }
    for &sample in &schedule {
        params.push(if lumped {
            SimParams {
                source_ez: 0.0,
                port_source_voltage: sample,
                ..base_params
            }
        } else {
            SimParams {
                source_ez: sample,
                port_source_voltage: 0.0,
                ..base_params
            }
        });
    }
    solver.upload_params(&params)?;

    let warmup_record = if cli.warmup > 0 {
        let warm = solver
            .run_range(0, cli.warmup)
            .context("warm-up execution failed")?;
        Some((warm.steps, warm.elapsed.as_secs_f64() * 1.0e3))
    } else {
        None
    };

    let timing = solver
        .run_range(cli.warmup as usize, cli.steps)
        .context("benchmark execution failed")?;

    let ez = solver.read_ez().context("Ez readback failed")?;
    if let Some((index, value)) = ez
        .iter()
        .copied()
        .enumerate()
        .find(|(_, value)| !value.is_finite())
    {
        bail!("simulation diverged: non-finite Ez value {value} at padded index {index}");
    }
    let stats = write_ez_midplane_ppm(&cli.out, &grid, &ez)
        .with_context(|| format!("failed to export Ez slice to {}", cli.out.display()))?;

    let port_series = if lumped {
        let waveforms = solver
            .read_port_waveforms(cli.warmup as usize, cli.steps)
            .context("port waveform readback failed")?;
        let series = waveforms
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("lumped-port solver returned no waveforms"))?;
        if let Some((index, value)) = series
            .voltage
            .iter()
            .chain(series.current.iter())
            .copied()
            .enumerate()
            .find(|(_, value)| !value.is_finite())
        {
            bail!("port waveform diverged: non-finite sample {value} at flat index {index}");
        }
        if let Some(path) = &cli.port_out {
            write_port_csv(path, &series, &schedule, cli.warmup, dt)?;
        }
        Some(series)
    } else {
        None
    };

    let memory = solver.memory_stats();
    let spectrum = pulse.spectrum(cli.steps, dt);
    let dc_db = 20.0 * f64::from(spectrum.dc_ratio.max(1.0e-12)).log10();
    let padding_pct = (memory.padded_cells as f64 / memory.interior_cells as f64 - 1.0) * 100.0;
    let output_bytes = std::fs::metadata(&cli.out).map(|m| m.len()).unwrap_or(0);
    let absolute_out = absolute_path(&cli.out);

    let mut dispatch_count = 2u32;
    if solver_config.boundary == BoundaryCondition::Cpml {
        dispatch_count += 12;
    }
    if lumped {
        dispatch_count += 1;
    }

    let stage_title = if board_run.is_some() {
        "Stage 3 KiCad board simulation"
    } else {
        "Stage 2 Vulkan FDTD benchmark"
    };
    println!(
        "CopperWave v{} - {}",
        env!("CARGO_PKG_VERSION"),
        stage_title
    );
    println!("Adapter            : {}", gpu.adapter_summary());
    match solver_config.boundary {
        BoundaryCondition::Pec => {
            println!("Boundary           : PEC cavity walls (Stage 1 baseline)");
        }
        BoundaryCondition::Cpml => {
            println!(
                "Boundary           : CPML {} cells/face (m={}, R0={:.1e}, kappa_max={:.1}, alpha_max={:.3} S/m) | {} face-only psi slabs, {:.2} MiB psi + {:.1} KiB LUT",
                solver_config.cpml.cells,
                solver_config.cpml.order,
                solver_config.cpml.reflection,
                solver_config.cpml.kappa_max,
                solver_config.cpml.alpha_max,
                memory.cpml_psi_slabs,
                memory.cpml_psi_buffer_bytes as f64 / (1024.0 * 1024.0),
                memory.cpml_coeff_buffer_bytes as f64 / 1024.0
            );
        }
    }
    if let Some(run) = &board_run {
        print_board_info(
            &run.path,
            &run.report,
            run.slice_z,
            &run.voxel_out,
            &run.slice_stats,
        );
    }
    println!(
        "Grid               : {} x {} x {} = {} active cells",
        grid.nx, grid.ny, grid.nz, memory.interior_cells
    );
    println!(
        "Padded layout      : {} x {} x {} = {} cells/field (+{:.1}% padding), row stride {} B, interior offset {} B",
        grid.sx,
        grid.sy,
        grid.sz,
        memory.padded_cells,
        padding_pct,
        memory.row_stride_bytes,
        memory.interior_offset_bytes
    );
    let mut memory_parts = vec![
        format!(
            "6 x {:.2} MiB FP32 fields",
            memory.field_buffer_bytes as f64 / (1024.0 * 1024.0)
        ),
        format!(
            "{:.1} KiB packed 2-bit materials",
            memory.material_buffer_bytes as f64 / 1024.0
        ),
        format!(
            "{:.1} KiB params ({} slots x {} B)",
            memory.params_buffer_bytes as f64 / 1024.0,
            memory.param_slots,
            memory.param_stride_bytes
        ),
    ];
    if memory.cpml_psi_buffer_bytes > 0 {
        memory_parts.push(format!(
            "{:.2} MiB face-only CPML psi",
            memory.cpml_psi_buffer_bytes as f64 / (1024.0 * 1024.0)
        ));
        memory_parts.push(format!(
            "{:.1} KiB CPML LUT",
            memory.cpml_coeff_buffer_bytes as f64 / 1024.0
        ));
    }
    if memory.port_count > 0 {
        memory_parts.push(format!(
            "{:.1} KiB port V/I + {:.1} KiB port table",
            memory.port_vi_buffer_bytes as f64 / 1024.0,
            memory.port_table_bytes as f64 / 1024.0
        ));
    }
    println!(
        "Device memory      : {:.2} MiB total = {}",
        memory.total_device_bytes as f64 / (1024.0 * 1024.0),
        memory_parts.join(" + ")
    );
    println!(
        "Discretization     : dx = {:.3} mm, dt = {:.4} ps, CFL S = {:.3}, ce_base = {:.3}, ch = {:.6}",
        dx_mm,
        dt * 1.0e12,
        cli.courant,
        solver_config.ce_base(),
        solver_config.ch()
    );
    if let Some(series) = &port_series {
        println!(
            "Excitation         : lumped port, f0 = {:.3} GHz, tau = {:.1} steps, t0 = {:.1} steps, Vs amplitude = {:.3} V, cell = ({}, {}, {}), Z0 = {:.1} ohm",
            pulse.frequency_hz / 1.0e9,
            pulse.tau_steps,
            pulse.t0_steps,
            pulse.amplitude_v_per_m,
            port_cell[0],
            port_cell[1],
            port_cell[2],
            series.resistance_ohm
        );
    } else {
        println!(
            "Excitation         : dipole, f0 = {:.3} GHz, tau = {:.1} steps, t0 = {:.1} steps, amplitude = {:.3} V/m, cell = ({}, {}, {})",
            pulse.frequency_hz / 1.0e9,
            pulse.tau_steps,
            pulse.t0_steps,
            pulse.amplitude_v_per_m,
            dipole_cell[0],
            dipole_cell[1],
            dipole_cell[2]
        );
    }
    println!(
        "Excitation FFT     : {}-point FFT, peak = {:.3} GHz, -3 dB band = [{:.3}, {:.3}] GHz, DC/peak = {:.1} dB",
        spectrum.fft_len,
        spectrum.peak_frequency_hz / 1.0e9,
        spectrum.lower_3db_hz / 1.0e9,
        spectrum.upper_3db_hz / 1.0e9,
        dc_db
    );
    println!(
        "Dispatch           : {} dispatches/step, {}x{}x{} interior workgroups x 16x8x2 threads",
        dispatch_count,
        memory.workgroups_per_dispatch[0],
        memory.workgroups_per_dispatch[1],
        memory.workgroups_per_dispatch[2]
    );
    if let Some((steps, milliseconds)) = warmup_record {
        println!(
            "Warm-up            : {steps} steps in {milliseconds:.3} ms (excluded from timing, zero source)"
        );
    }
    println!();
    println!(
        "Benchmark          : {} timesteps, {} cell-updates",
        timing.steps, timing.cell_updates
    );
    println!(
        "Wall-clock time    : {:.6} s ({:.3} ms from queue submit to device idle)",
        timing.elapsed.as_secs_f64(),
        timing.elapsed.as_secs_f64() * 1.0e3
    );
    println!("Throughput         : {:.2} MCells/s", timing.mcells_per_sec);
    println!(
        "Effective traffic  : 48.25 B/cell/step (6 FP32 fields read+written, 2-bit material) = {:.3} GB",
        timing.traffic_gb
    );
    println!(
        "Effective bandwidth: {:.2} GB/s ({:.2}% of 456 GB/s Arc B580 peak)",
        timing.effective_gb_per_sec, timing.percent_of_b580_peak
    );
    if let Some(series) = &port_series {
        let peak_v = series
            .voltage
            .iter()
            .fold(0.0f32, |acc, value| acc.max(value.abs()));
        let peak_i = series
            .current
            .iter()
            .fold(0.0f32, |acc, value| acc.max(value.abs()));
        let rms_v = rms(&series.voltage);
        let rms_i = rms(&series.current);
        let ratio = if rms_i > 0.0 { rms_v / rms_i } else { 0.0 };
        println!(
            "Port waveform      : {} samples, peak |V| = {:.5e} V, peak |I| = {:.5e} A, apparent RMS V/I = {:.2} ohm",
            series.voltage.len(),
            peak_v,
            peak_i,
            ratio
        );
        if let Some(path) = &cli.port_out {
            println!("Port CSV           : {}", absolute_path(path).display());
        }
    }
    println!();
    println!(
        "Mid-plane Ez slice : k = {}, {} x {}, min = {:.5e}, max = {:.5e}, max|Ez| = {:.5e}, RMS = {:.5e}",
        grid.nz / 2,
        stats.width,
        stats.height,
        stats.min,
        stats.max,
        stats.max_abs,
        stats.rms
    );
    println!(
        "Wrote              : {} (P6 binary PPM, {} bytes)",
        absolute_out.display(),
        output_bytes
    );
    Ok(())
}

fn parse_touchstone_format(input: &str) -> Result<TouchstoneFormat, String> {
    TouchstoneFormat::parse(input)
}

fn load_port_map(path: &Path, default_z0: f32) -> Result<Vec<BoardPortSpec>> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read port map {}", path.display()))?;
    let root: serde_json::Value = serde_json::from_str(&text)
        .with_context(|| format!("failed to parse port map JSON {}", path.display()))?;
    let entries = root
        .get("ports")
        .and_then(serde_json::Value::as_array)
        .with_context(|| format!("port map {} must contain a 'ports' array", path.display()))?;
    if entries.is_empty() {
        bail!("port map {} contains no ports", path.display());
    }
    let mut specs = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let name = entry
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("P{}", index + 1));
        let layer = entry
            .get("layer")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("F.Cu")
            .to_owned();
        let xy = entry
            .get("kicad_xy_mm")
            .and_then(serde_json::Value::as_array)
            .with_context(|| format!("port {name} is missing 'kicad_xy_mm' [x, y]"))?;
        if xy.len() != 2 {
            bail!("port {name} 'kicad_xy_mm' must contain exactly [x, y]");
        }
        let x = xy[0]
            .as_f64()
            .with_context(|| format!("port {name} kicad_xy_mm[0] is not a number"))?;
        let y = xy[1]
            .as_f64()
            .with_context(|| format!("port {name} kicad_xy_mm[1] is not a number"))?;
        if !x.is_finite() || !y.is_finite() {
            bail!("port {name} has a non-finite kicad_xy_mm coordinate");
        }
        let orientation_text = entry
            .get("orientation")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("+z");
        let orientation = PortOrientation::parse(orientation_text)
            .with_context(|| format!("port {name} has an invalid orientation"))?;
        let z0_ohm = match entry.get("z0_ohm").and_then(serde_json::Value::as_f64) {
            Some(value) => value as f32,
            None => default_z0,
        };
        if !z0_ohm.is_finite() || z0_ohm <= 0.0 {
            bail!("port {name} reference impedance must be finite and positive");
        }
        let gap_cells = match entry.get("gap_cells").and_then(serde_json::Value::as_u64) {
            Some(value) => u32::try_from(value)
                .with_context(|| format!("port {name} gap_cells is too large"))?,
            None => 1,
        };
        if gap_cells == 0 {
            bail!("port {name} gap_cells must be at least 1");
        }
        specs.push(BoardPortSpec {
            name,
            layer,
            kicad_xy_mm: [x, y],
            orientation,
            z0_ohm,
            gap_cells,
        });
    }
    Ok(specs)
}

fn parse_port_cells(input: &str) -> Result<Vec<[u32; 3]>> {
    let mut cells = Vec::new();
    for part in input.split(';') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cell = parse_cell(trimmed).map_err(|message| anyhow::anyhow!(message))?;
        cells.push(cell);
    }
    if cells.is_empty() {
        bail!("--port-cells does not contain any X,Y,Z cell");
    }
    Ok(cells)
}

fn parse_port_axes_or_default(input: Option<&str>, count: usize) -> Result<Vec<PortOrientation>> {
    match input {
        None => Ok(vec![PortOrientation::ZPos; count]),
        Some(list) => {
            let mut axes = Vec::new();
            for part in list.split(',') {
                let trimmed = part.trim();
                if trimmed.is_empty() {
                    continue;
                }
                axes.push(
                    PortOrientation::parse(trimmed)
                        .with_context(|| format!("invalid port orientation '{trimmed}'"))?,
                );
            }
            if axes.len() != count {
                bail!(
                    "--port-axes lists {} orientation(s) but {} port cell(s) were provided",
                    axes.len(),
                    count
                );
            }
            Ok(axes)
        }
    }
}

fn parse_excitation_selection(input: &str, port_count: usize) -> Result<Vec<usize>> {
    let trimmed = input.trim();
    if trimmed.eq_ignore_ascii_case("all") {
        if port_count == 0 {
            bail!("no ports are configured for S-parameter extraction");
        }
        return Ok((0..port_count).collect());
    }
    let index: usize = trimmed.parse().map_err(|_| {
        anyhow::anyhow!("--excite-port must be 'all' or a 1-based port index, got '{input}'")
    })?;
    if index == 0 || index > port_count {
        bail!("--excite-port {index} is outside the configured 1..={port_count} port range");
    }
    Ok(vec![index - 1])
}

fn resolve_board_ports(report: &VoxelReport, specs: &[BoardPortSpec]) -> Result<Vec<ResolvedPort>> {
    let bbox: BBox2 = report.board_bbox_mm;
    let cell = f64::from(report.cell_mm);
    let offset = report.board_offset_cells;
    let span = report.board_span_cells;
    let mut resolved = Vec::with_capacity(specs.len());
    for spec in specs {
        let layer = report.layer(&spec.layer).with_context(|| {
            format!(
                "port {} references layer '{}' which is absent from the board stackup",
                spec.name, spec.layer
            )
        })?;
        if layer.kind != StackupKind::Copper && spec.orientation.axis_index() != 2 {
            bail!(
                "port {} references non-copper layer '{}' but has a planar orientation {}; \
                 only z-directed ports may use a dielectric gap layer",
                spec.name,
                spec.layer,
                spec.orientation.tag()
            );
        }
        let fx = (spec.kicad_xy_mm[0] - f64::from(bbox.min_x)) / cell + f64::from(offset[0]);
        let fy = (f64::from(bbox.max_y) - spec.kicad_xy_mm[1]) / cell + f64::from(offset[1]);
        if !fx.is_finite() || !fy.is_finite() {
            bail!("port {} maps to a non-finite grid coordinate", spec.name);
        }
        let gx = fx.floor();
        let gy = fy.floor();
        let x0 = f64::from(offset[0]);
        let y0 = f64::from(offset[1]);
        let x1 = f64::from(offset[0] + span[0]);
        let y1 = f64::from(offset[1] + span[1]);
        if gx < x0 || gx >= x1 || gy < y0 || gy >= y1 {
            bail!(
                "port {} KiCad point ({:.3}, {:.3}) mm maps outside the board voxel footprint (cell {:.3} mm, offset {:?}, span {:?})",
                spec.name,
                spec.kicad_xy_mm[0],
                spec.kicad_xy_mm[1],
                report.cell_mm,
                offset,
                span
            );
        }
        // A z-directed port on a dielectric layer drives the field gap directly
        // beneath the copper layer above it. For a single-cell prepreg (the
        // Stage 4 benchmark boards) z_start == z_end - 1, so this is unchanged;
        // for thicker two-layer substrates it places the port under F.Cu rather
        // than at the bottom of the board next to B.Cu.
        let z = if layer.kind == StackupKind::Dielectric {
            layer.z_end.saturating_sub(1)
        } else {
            layer.z_start
        };
        if z < offset[2] || z >= offset[2] + span[2] {
            bail!(
                "port {} layer '{}' z index {} lies outside the board voxel span",
                spec.name,
                spec.layer,
                z
            );
        }
        resolved.push(ResolvedPort {
            name: spec.name.clone(),
            cell: [gx as u32, gy as u32, z],
            orientation: spec.orientation,
            z0_ohm: spec.z0_ohm,
            layer: Some(spec.layer.clone()),
            kicad_xy_mm: Some(spec.kicad_xy_mm),
            gap_cells: spec.gap_cells,
        });
    }
    Ok(resolved)
}

fn validate_ports_in_core(dims: [u32; 3], ports: &[ResolvedPort], margin: u32) -> Result<()> {
    if ports.is_empty() {
        bail!("no ports were resolved for S-parameter mode");
    }
    let mut seen = std::collections::HashSet::new();
    for port in ports {
        let [x, y, z] = port.cell;
        let in_core = x >= margin
            && y >= margin
            && z >= margin
            && x < dims[0] - margin
            && y < dims[1] - margin
            && z < dims[2] - margin;
        if !in_core {
            bail!(
                "port {} cell ({x}, {y}, {z}) must lie inside the physical core \
                 [{margin}, {}-{margin}) x [{margin}, {}-{margin}) x [{margin}, {}-{margin})",
                port.name,
                dims[0],
                dims[1],
                dims[2]
            );
        }
        if !seen.insert(port.cell) {
            bail!("port {} reuses gap cell ({x}, {y}, {z})", port.name);
        }
    }
    Ok(())
}

fn port_gap_material(report: &VoxelReport, z: u32) -> MaterialId {
    match report
        .layers
        .iter()
        .find(|layer| z >= layer.z_start && z < layer.z_end)
    {
        Some(layer)
            if layer.kind == StackupKind::Copper
                && (layer.name == "F.Cu" || layer.name == "B.Cu") =>
        {
            MaterialId::Vacuum
        }
        _ => MaterialId::Fr4,
    }
}

fn clear_port_gap_cells(
    materials: &mut MaterialGrid,
    report: &mut VoxelReport,
    ports: &[ResolvedPort],
) -> Result<usize> {
    let total = report.total_cells();
    let dims = materials.dims();
    let mut cleared = 0usize;
    for port in ports {
        let [x, y, z] = port.cell;
        let target = port_gap_material(report, z);
        let count = port.gap_cells.max(1);
        let first_offset = -i64::from((count - 1) / 2);
        let mut cells = Vec::with_capacity(count as usize);
        match port.orientation.axis_index() {
            0 => {
                // x-directed gap: clear a strip across y at the port x cell.
                for step in 0..i64::from(count) {
                    let yy = i64::from(y) + first_offset + step;
                    if yy >= 0 && yy < i64::from(dims[1]) {
                        cells.push((x, yy as u32, z));
                    }
                }
            }
            1 => {
                // y-directed gap: clear a strip across x at the port y cell.
                for step in 0..i64::from(count) {
                    let xx = i64::from(x) + first_offset + step;
                    if xx >= 0 && xx < i64::from(dims[0]) {
                        cells.push((xx as u32, y, z));
                    }
                }
            }
            _ => {
                // z-directed gap: clear a square patch around the gap cell.
                let side = (count as f64).sqrt().ceil() as i64;
                let start = -(side - 1) / 2;
                for dy in 0..side {
                    for dx in 0..side {
                        let xx = i64::from(x) + start + dx;
                        let yy = i64::from(y) + start + dy;
                        if xx >= 0 && xx < i64::from(dims[0]) && yy >= 0 && yy < i64::from(dims[1])
                        {
                            cells.push((xx as u32, yy as u32, z));
                        }
                    }
                }
            }
        }
        for (cx, cy, cz) in cells {
            let old = materials.get(cx, cy, cz)?;
            if old == target {
                continue;
            }
            materials.set(cx, cy, cz, target)?;
            match old {
                MaterialId::Vacuum => report.vacuum_cells -= 1,
                MaterialId::Fr4 => report.fr4_cells -= 1,
                MaterialId::Pec => report.pec_cells -= 1,
            }
            match target {
                MaterialId::Vacuum => report.vacuum_cells += 1,
                MaterialId::Fr4 => report.fr4_cells += 1,
                MaterialId::Pec => report.pec_cells += 1,
            }
            cleared += 1;
        }
    }
    if total > 0 {
        report.copper_fill_fraction = report.pec_cells as f32 / total as f32;
    }
    Ok(cleared)
}

fn print_ports_info(ports: &[ResolvedPort], cleared_port_gaps: usize) {
    println!(
        "Port map           : {} port(s), {} gap cell(s) cleared to non-copper port material",
        ports.len(),
        cleared_port_gaps
    );
    for port in ports {
        let location = match (&port.layer, port.kicad_xy_mm) {
            (Some(layer), Some(xy)) => {
                format!(", layer={layer}, kicad=({:.3}, {:.3}) mm", xy[0], xy[1])
            }
            _ => String::new(),
        };
        println!(
            "  {}               : cell=({}, {}, {}), orient={}, Z0={:.1} ohm{}",
            port.name,
            port.cell[0],
            port.cell[1],
            port.cell[2],
            port.orientation.tag(),
            port.z0_ohm,
            location
        );
    }
}

fn describe_memory(memory: &copperwave_core::MemoryStats) -> String {
    let mut parts = vec![
        format!(
            "6 x {:.2} MiB FP32 fields",
            memory.field_buffer_bytes as f64 / (1024.0 * 1024.0)
        ),
        format!(
            "{:.1} KiB packed 2-bit materials",
            memory.material_buffer_bytes as f64 / 1024.0
        ),
        format!(
            "{:.1} KiB params ({} slots x {} B)",
            memory.params_buffer_bytes as f64 / 1024.0,
            memory.param_slots,
            memory.param_stride_bytes
        ),
    ];
    if memory.cpml_psi_buffer_bytes > 0 {
        parts.push(format!(
            "{:.2} MiB face-only CPML psi",
            memory.cpml_psi_buffer_bytes as f64 / (1024.0 * 1024.0)
        ));
        parts.push(format!(
            "{:.1} KiB CPML LUT",
            memory.cpml_coeff_buffer_bytes as f64 / 1024.0
        ));
    }
    if memory.port_count > 0 {
        parts.push(format!(
            "{:.1} KiB port V/I + {:.1} KiB port table",
            memory.port_vi_buffer_bytes as f64 / 1024.0,
            memory.port_table_bytes as f64 / 1024.0
        ));
    }
    parts.join(" + ")
}

fn format_db(magnitude: f64) -> f64 {
    20.0 * magnitude.max(1.0e-10).log10()
}

fn s_band_summary(
    result: &SParameterResult,
    out_port: usize,
    in_port: usize,
    label: &str,
) -> Option<String> {
    let mut min_db = f64::INFINITY;
    let mut max_db = f64::NEG_INFINITY;
    let mut min_freq = 0.0;
    let mut max_freq = 0.0;
    let mut count = 0usize;
    for (index, &frequency) in result.frequencies_ghz.iter().enumerate() {
        if !result.is_valid(index, out_port, in_port) {
            continue;
        }
        let db = format_db(result.s_at(index, out_port, in_port).norm());
        count += 1;
        if db < min_db {
            min_db = db;
            min_freq = frequency;
        }
        if db > max_db {
            max_db = db;
            max_freq = frequency;
        }
    }
    if count == 0 {
        None
    } else {
        Some(format!(
            "{label} |dB|            : min = {min_db:.2} at {min_freq:.3} GHz, max = {max_db:.2} at {max_freq:.3} GHz ({count} valid points)"
        ))
    }
}

fn print_sparam_magnitudes(result: &SParameterResult) -> Option<(f64, f64)> {
    let mut dip = None;
    if let Some(line) = s_band_summary(result, 0, 0, "S11") {
        println!("{line}");
    }
    let mut best_dip = (f64::INFINITY, 0.0);
    for (index, &frequency) in result.frequencies_ghz.iter().enumerate() {
        if result.is_valid(index, 0, 0) {
            let db = format_db(result.s11(index).norm());
            if db < best_dip.0 {
                best_dip = (db, frequency);
            }
        }
    }
    if best_dip.0.is_finite() {
        dip = Some(best_dip);
    }
    if result.port_count > 1 {
        if let Some(line) = s_band_summary(result, 1, 0, "S21") {
            println!("{line}");
        }
        if let Some(line) = s_band_summary(result, 0, 1, "S12") {
            println!("{line}");
        }
        if let Some(line) = s_band_summary(result, 1, 1, "S22") {
            println!("{line}");
        }
    }
    dip
}

#[allow(clippy::too_many_arguments)]
fn run_sparameter_mode(
    cli: &Cli,
    gpu: &GpuContext,
    grid: Grid,
    materials: &MaterialGrid,
    solver_config: &SolverConfig,
    pulse: &GaussianPulse,
    dx_mm: f64,
    board_run: Option<&BoardRun>,
    ports: &[ResolvedPort],
    cleared_port_gaps: usize,
    selection: &[usize],
) -> Result<()> {
    let port_count = ports.len();
    let sparam_config =
        SParameterConfig::new_ghz(cli.freq_start_ghz, cli.freq_stop_ghz, cli.freq_points)
            .context("invalid S-parameter frequency sweep")?;
    let dt = solver_config.dt_s();
    let capacity = cli.warmup as usize + cli.steps as usize;
    let base_params = SimParams::for_step(
        &grid,
        solver_config.ce_base(),
        solver_config.ch(),
        grid.center(),
        0.0,
    );
    let schedule = pulse.schedule(cli.steps, dt);

    let mut runs: Vec<ExcitationRun> = Vec::with_capacity(selection.len());
    let mut total_elapsed = std::time::Duration::ZERO;
    let mut total_cell_updates = 0u64;
    let mut memory_holder: Option<copperwave_core::MemoryStats> = None;
    let mut warmup_record: Option<(u32, f64)> = None;
    let mut last_slice: Option<(copperwave_core::SliceStats, u64)> = None;
    let mut per_run_lines: Vec<String> = Vec::new();

    for (run_index, &excited) in selection.iter().enumerate() {
        let port_configs: Vec<PortConfig> = ports
            .iter()
            .enumerate()
            .map(|(index, port)| {
                PortConfig::oriented(port.cell, port.orientation, port.z0_ohm)
                    .with_excitation(index == excited)
            })
            .collect();
        let solver = FdtdSolver::new_with_ports(
            gpu,
            grid,
            materials,
            solver_config,
            capacity,
            &port_configs,
        )
        .with_context(|| {
            format!(
                "failed to create FDTD solver for excited port {}",
                ports[excited].name
            )
        })?;
        if memory_holder.is_none() {
            memory_holder = Some(solver.memory_stats().clone());
        }
        let mut params = Vec::with_capacity(capacity);
        for _ in 0..cli.warmup {
            params.push(base_params);
        }
        for &sample in &schedule {
            params.push(SimParams {
                source_ez: 0.0,
                port_source_voltage: sample,
                ..base_params
            });
        }
        solver
            .upload_params(&params)
            .context("failed to upload port excitation schedule")?;
        if cli.warmup > 0 {
            let warm = solver
                .run_range(0, cli.warmup)
                .context("warm-up execution failed")?;
            if warmup_record.is_none() {
                warmup_record = Some((warm.steps, warm.elapsed.as_secs_f64() * 1.0e3));
            }
        }
        let timing = solver
            .run_range(cli.warmup as usize, cli.steps)
            .with_context(|| format!("S-parameter run for port {} failed", ports[excited].name))?;
        total_elapsed += timing.elapsed;
        total_cell_updates += timing.cell_updates;

        let waveforms = solver
            .read_port_waveforms(cli.warmup as usize, cli.steps)
            .context("port waveform readback failed")?;
        for series in &waveforms {
            if let Some((index, value)) = series
                .voltage
                .iter()
                .chain(series.current.iter())
                .copied()
                .enumerate()
                .find(|(_, value)| !value.is_finite())
            {
                bail!(
                    "port waveform diverged while exciting {}: non-finite sample {value} at flat index {index}",
                    ports[excited].name
                );
            }
        }
        let driven = waveforms.get(excited).with_context(|| {
            format!("missing waveform for excited port {}", ports[excited].name)
        })?;
        let peak_v = driven
            .voltage
            .iter()
            .fold(0.0f32, |acc, value| acc.max(value.abs()));
        let peak_i = driven
            .current
            .iter()
            .fold(0.0f32, |acc, value| acc.max(value.abs()));
        per_run_lines.push(format!(
            "  {} excited : {:.3} ms, {:.2} MCells/s, peak |V| = {:.4e} V, peak |I| = {:.4e} A",
            ports[excited].name,
            timing.elapsed.as_secs_f64() * 1.0e3,
            timing.mcells_per_sec,
            peak_v,
            peak_i
        ));

        if run_index + 1 == selection.len() {
            let ez = solver.read_ez().context("Ez readback failed")?;
            if let Some((index, value)) = ez
                .iter()
                .copied()
                .enumerate()
                .find(|(_, value)| !value.is_finite())
            {
                bail!("simulation diverged: non-finite Ez value {value} at padded index {index}");
            }
            let stats = write_ez_midplane_ppm(&cli.out, &grid, &ez)
                .with_context(|| format!("failed to export Ez slice to {}", cli.out.display()))?;
            let bytes = std::fs::metadata(&cli.out).map(|m| m.len()).unwrap_or(0);
            last_slice = Some((stats, bytes));
        }
        runs.push(ExcitationRun {
            excited_port: excited,
            series: waveforms,
        });
    }

    let memory = memory_holder.context("no excitation runs were executed")?;
    let all_excitations = selection.len() == port_count;
    let result = if all_excitations {
        Some(
            extract_sparameters(&sparam_config, dt, &runs)
                .context("S-parameter extraction failed")?,
        )
    } else {
        None
    };
    let column = if !all_excitations {
        Some(
            extract_sparameter_column(&sparam_config, dt, &runs[0])
                .context("S-parameter column extraction failed")?,
        )
    } else {
        None
    };

    let touchstone_written = if let (Some(path), Some(result)) = (&cli.touchstone, &result) {
        let comments = build_touchstone_comments(
            cli,
            board_run,
            result,
            &grid,
            solver_config,
            pulse,
            dx_mm,
            ports,
        );
        let z0 = result
            .ports
            .first()
            .map(|port| port.resistance_ohm)
            .unwrap_or(f64::from(cli.port_z_ohm));
        let text = format_touchstone(result, &comments, cli.touchstone_format, z0)
            .map_err(|message| anyhow::anyhow!(message))
            .context("failed to format Touchstone export")?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(path, text.as_bytes())
            .with_context(|| format!("failed to write Touchstone file {}", path.display()))?;
        Some((
            path.clone(),
            text.len(),
            if port_count == 1 { "s1p" } else { "s2p" },
        ))
    } else {
        None
    };

    let total_seconds = total_elapsed.as_secs_f64().max(f64::MIN_POSITIVE);
    let mcells_per_sec = total_cell_updates as f64 / total_seconds / 1.0e6;
    let traffic_bytes = total_cell_updates as f64 * copperwave_core::EFFECTIVE_BYTES_PER_CELL_STEP;
    let effective_gbs = traffic_bytes / total_seconds / 1.0e9;
    let percent_peak = effective_gbs / copperwave_core::B580_PEAK_BANDWIDTH_GBS * 100.0;
    let padding_pct = (memory.padded_cells as f64 / memory.interior_cells as f64 - 1.0) * 100.0;
    let spectrum = pulse.spectrum(cli.steps, dt);
    let dc_db = 20.0 * f64::from(spectrum.dc_ratio.max(1.0e-12)).log10();

    println!(
        "CopperWave v{} - Stage 4 multi-port S-parameter simulation",
        env!("CARGO_PKG_VERSION")
    );
    println!("Adapter            : {}", gpu.adapter_summary());
    match solver_config.boundary {
        BoundaryCondition::Pec => {
            println!("Boundary           : PEC cavity walls (Stage 1 baseline)");
        }
        BoundaryCondition::Cpml => {
            println!(
                "Boundary           : CPML {} cells/face (m={}, R0={:.1e}, kappa_max={:.1}, alpha_max={:.3} S/m) | {} face-only psi slabs, {:.2} MiB psi + {:.1} KiB LUT",
                solver_config.cpml.cells,
                solver_config.cpml.order,
                solver_config.cpml.reflection,
                solver_config.cpml.kappa_max,
                solver_config.cpml.alpha_max,
                memory.cpml_psi_slabs,
                memory.cpml_psi_buffer_bytes as f64 / (1024.0 * 1024.0),
                memory.cpml_coeff_buffer_bytes as f64 / 1024.0
            );
        }
    }
    if let Some(run) = board_run {
        print_board_info(
            &run.path,
            &run.report,
            run.slice_z,
            &run.voxel_out,
            &run.slice_stats,
        );
    }
    print_ports_info(ports, cleared_port_gaps);
    println!(
        "Grid               : {} x {} x {} = {} active cells",
        grid.nx, grid.ny, grid.nz, memory.interior_cells
    );
    println!(
        "Padded layout      : {} x {} x {} = {} cells/field (+{:.1}% padding), row stride {} B, interior offset {} B",
        grid.sx,
        grid.sy,
        grid.sz,
        memory.padded_cells,
        padding_pct,
        memory.row_stride_bytes,
        memory.interior_offset_bytes
    );
    println!(
        "Device memory      : {:.2} MiB total = {}",
        memory.total_device_bytes as f64 / (1024.0 * 1024.0),
        describe_memory(&memory)
    );
    println!(
        "Discretization     : dx = {:.3} mm, dt = {:.4} ps, CFL S = {:.3}, ce_base = {:.3}, ch = {:.6}",
        dx_mm,
        dt * 1.0e12,
        cli.courant,
        solver_config.ce_base(),
        solver_config.ch()
    );
    println!(
        "Excitation         : Gaussian-modulated Thevenin pulse, f0 = {:.3} GHz, tau = {:.1} steps, t0 = {:.1} steps, Vs amplitude = {:.3} V",
        pulse.frequency_hz / 1.0e9,
        pulse.tau_steps,
        pulse.t0_steps,
        pulse.amplitude_v_per_m
    );
    println!(
        "Excitation FFT     : {}-point FFT, peak = {:.3} GHz, -3 dB band = [{:.3}, {:.3}] GHz, DC/peak = {:.1} dB",
        spectrum.fft_len,
        spectrum.peak_frequency_hz / 1.0e9,
        spectrum.lower_3db_hz / 1.0e9,
        spectrum.upper_3db_hz / 1.0e9,
        dc_db
    );
    if let Some((steps, milliseconds)) = warmup_record {
        println!(
            "Warm-up            : {steps} steps in {milliseconds:.3} ms per excitation run (excluded from timing, zero source)"
        );
    }
    println!(
        "Excitations        : {} run(s) over {} port(s), {} timed steps each",
        selection.len(),
        port_count,
        cli.steps
    );
    for line in &per_run_lines {
        println!("{line}");
    }
    println!();
    println!(
        "Benchmark          : {} excitation(s) x {} timesteps = {} steps, {} cell-updates",
        selection.len(),
        cli.steps,
        selection.len() as u64 * u64::from(cli.steps),
        total_cell_updates
    );
    println!(
        "Wall-clock time    : {:.6} s ({:.3} ms total timed GPU time across {} excitation run(s))",
        total_seconds,
        total_seconds * 1.0e3,
        selection.len()
    );
    println!("Throughput         : {:.2} MCells/s", mcells_per_sec);
    println!(
        "Effective traffic  : 48.25 B/cell/step (6 FP32 fields read+written, 2-bit material) = {:.3} GB",
        traffic_bytes / 1.0e9
    );
    println!(
        "Effective bandwidth: {:.2} GB/s ({:.2}% of 456 GB/s Arc B580 peak)",
        effective_gbs, percent_peak
    );

    if let Some(result) = &result {
        let z0 = result
            .ports
            .first()
            .map(|port| port.resistance_ohm)
            .unwrap_or(f64::from(cli.port_z_ohm));
        let first_freq = result.frequencies_ghz.first().copied().unwrap_or(0.0);
        let last_freq = result.frequencies_ghz.last().copied().unwrap_or(0.0);
        println!();
        println!(
            "S-parameters       : {}-port, {} points, {:.3}-{:.3} GHz, Z0 = {:.1} ohm, valid columns {}/{}, low-energy columns {}",
            result.port_count,
            result.frequencies_ghz.len(),
            first_freq,
            last_freq,
            z0,
            result.valid_columns,
            result.valid_columns + result.low_energy_columns,
            result.low_energy_columns
        );
        let dip = print_sparam_magnitudes(result);
        if let Some((db, frequency)) = dip {
            println!("Return-loss dip    : S11 = {db:.2} dB at {frequency:.3} GHz");
        }
        println!(
            "Passivity          : {} (max column power = {:.4} at {:.3} GHz on port {}; tolerance {:.3})",
            if result.passivity.passive {
                "PASS"
            } else {
                "FAIL"
            },
            result.passivity.max_column_power,
            result.passivity.worst_frequency_ghz,
            result.passivity.worst_input_port + 1,
            result.passivity.tolerance
        );
        if result.port_count > 1 {
            println!(
                "Reciprocity        : {} (max |S21-S12| = {:.5} at {:.3} GHz, RMS = {:.5}, samples {}; tolerance {:.3})",
                if result.reciprocity.reciprocal {
                    "PASS"
                } else {
                    "FAIL"
                },
                result.reciprocity.max_abs_delta,
                result.reciprocity.worst_frequency_ghz,
                result.reciprocity.rms_abs_delta,
                result.reciprocity.samples,
                result.reciprocity.tolerance
            );
        } else {
            println!("Reciprocity        : n/a (1-port)");
        }
        if let Some((path, bytes, kind)) = &touchstone_written {
            println!(
                "Touchstone         : {} ({} Touchstone v1.1 {}-port {}, {} bytes)",
                absolute_path(path).display(),
                cli.touchstone_format.token(),
                result.port_count,
                kind,
                bytes
            );
        }
    } else if let Some(column) = &column {
        let first_freq = column.frequencies_ghz.first().copied().unwrap_or(0.0);
        let last_freq = column.frequencies_ghz.last().copied().unwrap_or(0.0);
        let valid_columns = (0..column.frequencies_ghz.len())
            .filter(|&index| column.valid[index * port_count])
            .count();
        println!();
        println!(
            "S-parameter column : {} excited only, {} points, {:.3}-{:.3} GHz, valid columns {}/{}",
            ports[column.excited_port].name,
            column.frequencies_ghz.len(),
            first_freq,
            last_freq,
            valid_columns,
            column.frequencies_ghz.len()
        );
        for out_port in 0..port_count {
            let label = format!("S{}{}", out_port + 1, column.excited_port + 1);
            let mut min_db = f64::INFINITY;
            let mut max_db = f64::NEG_INFINITY;
            let mut min_freq = 0.0;
            let mut max_freq = 0.0;
            let mut valid_count = 0usize;
            for freq_index in 0..column.frequencies_ghz.len() {
                let index = freq_index * port_count + out_port;
                if !column.valid[index] {
                    continue;
                }
                let db = format_db(column.values[index].norm());
                valid_count += 1;
                if db < min_db {
                    min_db = db;
                    min_freq = column.frequencies_ghz[freq_index];
                }
                if db > max_db {
                    max_db = db;
                    max_freq = column.frequencies_ghz[freq_index];
                }
            }
            if valid_count > 0 {
                println!(
                    "{label} |dB|            : min = {min_db:.2} at {min_freq:.3} GHz, max = {max_db:.2} at {max_freq:.3} GHz ({valid_count} valid points)"
                );
            }
        }
    }

    if let Some((stats, bytes)) = &last_slice {
        println!();
        println!(
            "Mid-plane Ez slice : k = {}, {} x {}, min = {:.5e}, max = {:.5e}, max|Ez| = {:.5e}, RMS = {:.5e}",
            grid.nz / 2,
            stats.width,
            stats.height,
            stats.min,
            stats.max,
            stats.max_abs,
            stats.rms
        );
        println!(
            "Wrote              : {} (P6 binary PPM, {} bytes)",
            absolute_path(&cli.out).display(),
            bytes
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn build_touchstone_comments(
    cli: &Cli,
    board_run: Option<&BoardRun>,
    result: &SParameterResult,
    grid: &Grid,
    solver_config: &SolverConfig,
    pulse: &GaussianPulse,
    dx_mm: f64,
    ports: &[ResolvedPort],
) -> Vec<String> {
    let mut comments = vec![
        format!(
            "CopperWave v{} Touchstone v1.1 export",
            env!("CARGO_PKG_VERSION")
        ),
        format!(
            "format={} reference_impedance_ohm={:.3}",
            cli.touchstone_format.token(),
            result
                .ports
                .first()
                .map(|port| port.resistance_ohm)
                .unwrap_or(f64::from(cli.port_z_ohm))
        ),
    ];
    if let Some(run) = board_run {
        comments.push(format!("board={}", absolute_path(&run.path).display()));
        let stackup: Vec<String> = run
            .report
            .layers
            .iter()
            .map(|layer| {
                format!(
                    "{}[{}..{}]:{:.3}mm",
                    layer.name, layer.z_start, layer.z_end, layer.source_thickness_mm
                )
            })
            .collect();
        comments.push(format!("stackup={}", stackup.join(",")));
        comments.push(format!(
            "voxel_grid={}x{}x{}, padded={}x{}x{}, cell_mm={:.4}, air_margin_cells={}, cpml_margin_cells={}",
            run.report.grid_dims[0],
            run.report.grid_dims[1],
            run.report.grid_dims[2],
            run.report.padded_dims[0],
            run.report.padded_dims[1],
            run.report.padded_dims[2],
            run.report.cell_mm,
            run.report.air_margin_cells,
            run.report.cpml_margin_cells
        ));
    }
    comments.push(format!(
        "grid={}x{}x{}, dx_mm={:.4}, boundary={}, cpml_cells={}, courant={:.3}",
        grid.nx,
        grid.ny,
        grid.nz,
        dx_mm,
        match solver_config.boundary {
            BoundaryCondition::Pec => "pec",
            BoundaryCondition::Cpml => "cpml",
        },
        if solver_config.boundary == BoundaryCondition::Cpml {
            solver_config.cpml.cells
        } else {
            0
        },
        solver_config.courant
    ));
    for port in ports {
        let location = match (&port.layer, port.kicad_xy_mm) {
            (Some(layer), Some(xy)) => {
                format!(" layer={layer} kicad_xy_mm=({:.3},{:.3})", xy[0], xy[1])
            }
            _ => String::new(),
        };
        comments.push(format!(
            "port={} cell=({},{},{}) orient={} z0_ohm={:.3}{}",
            port.name,
            port.cell[0],
            port.cell[1],
            port.cell[2],
            port.orientation.tag(),
            port.z0_ohm,
            location
        ));
    }
    comments.push(format!(
        "sweep_ghz={:.6}..{:.6}, points={}, spacing={}",
        result.frequencies_ghz.first().copied().unwrap_or(0.0),
        result.frequencies_ghz.last().copied().unwrap_or(0.0),
        result.frequencies_ghz.len(),
        if result.frequencies_ghz.len() > 1 {
            "linear"
        } else {
            "single"
        }
    ));
    comments.push(format!(
        "excitation=Gaussian-modulated Thevenin pulse, f0_ghz={:.3}, tau_steps={:.1}, steps={}, warmup_steps={}, amplitude_v={:.3}",
        pulse.frequency_hz / 1.0e9,
        pulse.tau_steps,
        cli.steps,
        cli.warmup,
        pulse.amplitude_v_per_m
    ));
    comments.push(format!(
        "passivity={} max_column_power={:.4}, reciprocity={} max_abs_delta={:.5}",
        if result.passivity.passive {
            "PASS"
        } else {
            "FAIL"
        },
        result.passivity.max_column_power,
        if result.reciprocity.reciprocal {
            "PASS"
        } else {
            "FAIL"
        },
        result.reciprocity.max_abs_delta
    ));
    comments
}

fn board_copper_mask(grid: &Grid, materials: &MaterialGrid, run: &BoardRun) -> Option<Vec<bool>> {
    let z = run.report.top_copper_z()?;
    if z >= grid.nz {
        return None;
    }
    let nx = grid.nx as usize;
    let ny = grid.ny as usize;
    let mut mask = vec![false; nx * ny];
    for y in 0..grid.ny {
        for x in 0..grid.nx {
            if materials.get(x, y, z).ok()? == MaterialId::Pec {
                mask[y as usize * nx + x as usize] = true;
            }
        }
    }
    Some(mask)
}

#[allow(clippy::too_many_arguments)]
fn run_render_mode(
    cli: &Cli,
    gpu: &GpuContext,
    grid: Grid,
    materials: &MaterialGrid,
    solver_config: &SolverConfig,
    pulse: &GaussianPulse,
    dx_mm: f64,
    boundary_arg: BoundaryArg,
    board_run: Option<&BoardRun>,
) -> Result<()> {
    let view_2d = cli.render_2d.is_some();
    let render_dir = cli
        .render_2d
        .clone()
        .or_else(|| cli.render_3d.clone())
        .context("render mode requires --render-2d or --render-3d")?;
    let width = cli.width.unwrap_or(if view_2d { 640 } else { 960 });
    let height = cli.height.unwrap_or(if view_2d { 640 } else { 540 });
    let total_steps = cli.duration_steps.unwrap_or(cli.steps);
    if total_steps == 0 {
        bail!("--duration-steps/--steps must be at least 1 in render mode");
    }
    let frames_target = ((cli.clip_seconds * f64::from(cli.fps)).round() as u32).max(1);
    let frame_stride = ((f64::from(total_steps) / f64::from(frames_target)).round() as u32).max(1);
    let frame_count = total_steps.div_ceil(frame_stride) as usize;
    let clip_seconds = frame_count as f64 / f64::from(cli.fps);
    let dt = solver_config.dt_s();
    let component = cli.field.component();
    let slice_z_2d = if view_2d {
        let z = match cli.slice_z {
            Some(z) => u32::try_from(z).with_context(|| format!("--slice-z {z} is too large"))?,
            // A z-directed dipole has an equatorial null; offset the default
            // slice so the expanding wave rings are clearly visible.
            None => board_run
                .map(|run| run.slice_z)
                .unwrap_or_else(|| (grid.nz / 4).min(grid.nz - 1)),
        };
        if z >= grid.nz {
            bail!("render slice z={z} is outside grid depth {}", grid.nz);
        }
        z
    } else {
        grid.nz / 2
    };
    let plane_z: Vec<u32> = if view_2d {
        vec![slice_z_2d]
    } else if let Some(run) = board_run {
        let top = run.slice_z.min(grid.nz - 1);
        vec![top.saturating_sub(8), top.saturating_sub(4), top]
    } else if grid.nz >= 8 {
        vec![
            (grid.nz / 8).min(grid.nz - 1),
            (grid.nz / 4).min(grid.nz - 1),
            ((3 * grid.nz) / 8).min(grid.nz - 1),
        ]
    } else {
        vec![0, grid.nz / 3, (2 * grid.nz) / 3]
    };
    let copper_mask = board_run.and_then(|run| board_copper_mask(&grid, materials, run));
    let lumped = cli.source == SourceArg::Lumped;
    let port_cell = cli.port_cell.unwrap_or_else(|| grid.center());
    let ports: Vec<PortConfig> = if lumped {
        vec![PortConfig::new(port_cell, cli.port_z_ohm).with_excitation(true)]
    } else {
        Vec::new()
    };
    let capacity = cli.warmup as usize + total_steps as usize;
    let solver = FdtdSolver::new_with_ports(gpu, grid, materials, solver_config, capacity, &ports)
        .context("failed to create FDTD solver for render mode")?;
    let dipole_cell = cli.source_cell.unwrap_or_else(|| grid.center());
    let base_params = SimParams::for_step(
        &grid,
        solver_config.ce_base(),
        solver_config.ch(),
        dipole_cell,
        0.0,
    );
    let schedule = pulse.schedule(total_steps, dt);
    let mut params = Vec::with_capacity(capacity);
    for _ in 0..cli.warmup {
        params.push(base_params);
    }
    for &sample in &schedule {
        params.push(if lumped {
            SimParams {
                source_ez: 0.0,
                port_source_voltage: sample,
                ..base_params
            }
        } else {
            SimParams {
                source_ez: sample,
                port_source_voltage: 0.0,
                ..base_params
            }
        });
    }
    solver
        .upload_params(&params)
        .context("failed to upload render schedule")?;
    let warmup_ms = if cli.warmup > 0 {
        let warm = solver
            .run_range(0, cli.warmup)
            .context("render warm-up execution failed")?;
        warm.elapsed.as_secs_f64() * 1.0e3
    } else {
        0.0
    };

    let mut frames_2d: Vec<(u32, Vec<f32>, f32)> = Vec::new();
    let mut frames_3d: Vec<(u32, Vec<Vec<f32>>, f32)> = Vec::new();
    let mut capture_error: Option<String> = None;
    let capture = solver
        .run_with_field_capture(
            cli.warmup as usize,
            total_steps,
            frame_stride,
            component,
            |_frame_index, step, padded| {
                if view_2d {
                    match wave_render::extract_plane(&grid, padded, slice_z_2d) {
                        Ok(values) => {
                            let frame_rms = wave_render::rms(&values);
                            frames_2d.push((step, values, frame_rms));
                            true
                        }
                        Err(error) => {
                            capture_error = Some(error.to_string());
                            false
                        }
                    }
                } else {
                    let mut planes = Vec::with_capacity(plane_z.len());
                    let mut sum_sq = 0.0f64;
                    for &z in &plane_z {
                        match wave_render::extract_plane(&grid, padded, z) {
                            Ok(values) => {
                                let r = wave_render::rms(&values);
                                sum_sq += f64::from(r) * f64::from(r);
                                planes.push(values);
                            }
                            Err(error) => {
                                capture_error = Some(error.to_string());
                                return false;
                            }
                        }
                    }
                    let frame_rms = (sum_sq / plane_z.len() as f64).sqrt() as f32;
                    frames_3d.push((step, planes, frame_rms));
                    true
                }
            },
        )
        .context("chunked GPU frame capture failed")?;
    if let Some(error) = capture_error {
        bail!("field capture failed: {error}");
    }
    if capture.frames_emitted == 0 {
        bail!("render capture emitted no frames");
    }

    let global_max = if view_2d {
        frames_2d
            .iter()
            .map(|(_, values, _)| wave_render::max_abs(values))
            .fold(0.0f32, f32::max)
    } else {
        frames_3d
            .iter()
            .flat_map(|(_, planes, _)| planes.iter())
            .map(|values| wave_render::max_abs(values))
            .fold(0.0f32, f32::max)
    };
    let reference = global_max.max(1.0e-12);
    let (color_scale, scale_label) = match cli.scale {
        ScaleArg::Symlog => (
            FieldColorScale::Symlog {
                reference,
                floor_db: 40.0,
            },
            "SYMLOG -40..0 DB".to_owned(),
        ),
        ScaleArg::Linear => {
            let clamp = (reference * 0.25).max(1.0e-12);
            (
                FieldColorScale::Linear { clamp },
                format!("LINEAR FIXED CLAMP {:.3E}", clamp),
            )
        }
    };

    let frames_dir = cli.frames_dir.clone().unwrap_or_else(|| render_dir.clone());
    std::fs::create_dir_all(&render_dir)
        .with_context(|| format!("failed to create render directory {}", render_dir.display()))?;
    std::fs::create_dir_all(&frames_dir)
        .with_context(|| format!("failed to create frames directory {}", frames_dir.display()))?;
    if let Ok(entries) = std::fs::read_dir(&frames_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("frame_") && name.ends_with(".ppm") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let ffmpeg = wave_render::find_ffmpeg(cli.ffmpeg.as_deref());
    let mut gif_writer = match &cli.gif {
        Some(path) => Some(wave_render::GifLoopWriter::create(
            path, width, height, cli.fps,
        )?),
        None => None,
    };
    let mode_label = if view_2d {
        if board_run.is_some() {
            "PCB SLICE"
        } else {
            "CPML SLICE"
        }
    } else {
        "MULTI-SLICE"
    };
    let mut best_frame: Option<(f32, Vec<u8>)> = None;
    let render_start = std::time::Instant::now();
    let mut poster_rgb: Option<Vec<u8>> = None;
    for frame_index in 0..capture.frames_emitted {
        let (step, frame_rms, rgb) = if view_2d {
            let (step, values, frame_rms) = &frames_2d[frame_index];
            let caption = wave_render::FrameCaption {
                mode: mode_label,
                field: cli.field.label(),
                scale: &scale_label,
                step: *step,
                frame_index,
                frame_count: capture.frames_emitted,
                step_time_s: f64::from(*step) * dt,
                grid_dims: grid.dims(),
            };
            let rgb = wave_render::render_2d_frame(
                &grid,
                values,
                copper_mask.as_deref(),
                width,
                height,
                color_scale,
                &caption,
            )?;
            (*step, *frame_rms, rgb)
        } else {
            let (step, planes, frame_rms) = &frames_3d[frame_index];
            let caption = wave_render::FrameCaption {
                mode: mode_label,
                field: cli.field.label(),
                scale: &scale_label,
                step: *step,
                frame_index,
                frame_count: capture.frames_emitted,
                step_time_s: f64::from(*step) * dt,
                grid_dims: grid.dims(),
            };
            let rgb = wave_render::render_3d_frame(
                &grid,
                planes,
                &plane_z,
                copper_mask.as_deref(),
                width,
                height,
                color_scale,
                &caption,
            )?;
            (*step, *frame_rms, rgb)
        };
        let _ = step;
        let frame_path = frames_dir.join(format!("frame_{frame_index:05}.ppm"));
        wave_render::write_ppm(&frame_path, width, height, &rgb)?;
        if let Some(writer) = gif_writer.as_mut() {
            writer.write_frame(&rgb)?;
        }
        if best_frame
            .as_ref()
            .is_none_or(|(best_rms, _)| frame_rms > *best_rms)
        {
            best_frame = Some((frame_rms, rgb.clone()));
        }
        if frame_index + 1 == capture.frames_emitted || poster_rgb.is_none() {
            poster_rgb = Some(rgb);
        }
    }
    let render_ms = render_start.elapsed().as_secs_f64() * 1.0e3;
    let gif_frames = gif_writer.as_ref().map(|w| w.frames_written()).unwrap_or(0);
    let gif_palette_colors = gif_writer
        .as_ref()
        .map(|w| w.palette().len() / 3)
        .unwrap_or(0);
    drop(gif_writer);

    let poster_path = if let Some(path) = &cli.poster {
        Some(path.clone())
    } else if (cli.webm.is_some() || cli.mp4.is_some()) && ffmpeg.is_some() {
        cli.webm
            .as_ref()
            .or(cli.mp4.as_ref())
            .and_then(|path| path.parent())
            .map(|parent| {
                if parent.as_os_str().is_empty() {
                    PathBuf::from("wave-poster.png")
                } else {
                    parent.join("wave-poster.png")
                }
            })
    } else {
        None
    };
    let mut poster_bytes = 0u64;
    if let Some(path) = &poster_path {
        let rgb = best_frame
            .as_ref()
            .map(|(_, rgb)| rgb.as_slice())
            .or(poster_rgb.as_deref())
            .context("render produced no poster frame")?;
        wave_render::write_png(path, width, height, rgb)?;
        poster_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    }

    let frames_pattern = frames_dir.join("frame_%05d.ppm");
    let mut video_reports: Vec<wave_render::VideoEncodeReport> = Vec::new();
    let mut video_skipped: Vec<(String, String)> = Vec::new();
    for (codec, path, max_bytes, ladder, label) in [
        (
            wave_render::VideoCodec::Vp9Webm,
            cli.webm.as_ref(),
            1_500_000u64,
            &[33u32, 38, 44, 50, 56][..],
            "WebM",
        ),
        (
            wave_render::VideoCodec::H264Mp4,
            cli.mp4.as_ref(),
            2_500_000u64,
            &[23u32, 28, 34, 40][..],
            "MP4",
        ),
    ] {
        let Some(output) = path else { continue };
        if let Some(ffmpeg) = &ffmpeg {
            let report = wave_render::encode_video_ffmpeg(
                ffmpeg,
                codec,
                cli.fps,
                &frames_pattern,
                output,
                max_bytes,
                ladder,
            )
            .with_context(|| format!("failed to encode {label} {}", output.display()))?;
            video_reports.push(report);
        } else {
            let command = wave_render::ffmpeg_ready_command(
                Path::new("ffmpeg"),
                codec,
                cli.fps,
                &frames_pattern,
                output,
            );
            video_skipped.push((label.to_owned(), command));
        }
    }

    let boundary_text = match boundary_arg {
        BoundaryArg::Pec => "PEC cavity walls",
        BoundaryArg::Cpml => "CPML face-only absorber",
    };
    println!(
        "CopperWave v{} - Stage 5 wave render",
        env!("CARGO_PKG_VERSION")
    );
    println!("Adapter            : {}", gpu.adapter_summary());
    println!("Boundary           : {boundary_text}");
    if let Some(run) = board_run {
        print_board_info(
            &run.path,
            &run.report,
            run.slice_z,
            &run.voxel_out,
            &run.slice_stats,
        );
    }
    println!(
        "Grid               : {} x {} x {} = {} active cells, dx = {:.3} mm, dt = {:.4} ps, CFL S = {:.3}",
        grid.nx,
        grid.ny,
        grid.nz,
        grid.interior_cells(),
        dx_mm,
        dt * 1.0e12,
        cli.courant
    );
    if view_2d {
        println!(
            "View               : 2D x-y slice, {}x{}, field {}, slice z = {}",
            width,
            height,
            cli.field.label(),
            slice_z_2d
        );
    } else {
        println!(
            "View               : 3D orthographic multi-slice, {}x{}, field {}, planes z = {:?}",
            width,
            height,
            cli.field.label(),
            plane_z
        );
    }
    println!(
        "Colormap           : copper/cyan diverging, scale {} (global reference {:.4e}, {} copper overlay)",
        scale_label,
        reference,
        if copper_mask.is_some() {
            "with top-copper"
        } else {
            "no"
        }
    );
    println!(
        "Animation          : {} frames at {} fps ({:.3} s), frame stride {} steps, {} captured steps, warm-up {} steps ({:.3} ms)",
        capture.frames_emitted,
        cli.fps,
        clip_seconds,
        frame_stride,
        total_steps,
        cli.warmup,
        warmup_ms
    );
    println!(
        "Capture            : {:.3} ms chunked ping-pong GPU readback ({:.2} MiB copied to staging), CPU raster {:.3} ms",
        capture.elapsed.as_secs_f64() * 1.0e3,
        capture.readback_bytes as f64 / (1024.0 * 1024.0),
        render_ms
    );
    println!(
        "Frames             : {} PPM files in {} ({}x{})",
        capture.frames_emitted,
        absolute_path(&frames_dir).display(),
        width,
        height
    );
    if let Some(path) = &cli.gif {
        let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        println!(
            "GIF                : {} ({} bytes, {} frames, fixed {}-color copper/cyan palette, loop infinite)",
            absolute_path(path).display(),
            bytes,
            gif_frames,
            gif_palette_colors
        );
    }
    for report in &video_reports {
        let label = match report.codec {
            wave_render::VideoCodec::Vp9Webm => "WebM",
            wave_render::VideoCodec::H264Mp4 => "MP4",
        };
        println!(
            "{}                : {} ({} bytes, CRF {}, {} attempt(s), {} fps)",
            label,
            absolute_path(&report.path).display(),
            report.bytes,
            report.crf,
            report.attempts,
            cli.fps
        );
        println!("  {} command      : {}", label, report.command.join(" "));
    }
    for (label, command) in &video_skipped {
        println!("{label}                : skipped (ffmpeg not found); ready command: {command}");
    }
    if let Some(path) = &poster_path {
        println!(
            "Poster             : {} ({} bytes, PNG {}x{}, peak-energy frame)",
            absolute_path(path).display(),
            poster_bytes,
            width,
            height
        );
    }
    match &ffmpeg {
        Some(path) => println!("FFmpeg             : {}", path.display()),
        None => println!(
            "FFmpeg             : not found on PATH or tool locations (GIF + PPM frames still complete)"
        ),
    }
    Ok(())
}

fn print_board_info(
    board_path: &Path,
    report: &VoxelReport,
    slice_z: u32,
    voxel_out: &Path,
    slice_stats: &MaterialSliceStats,
) {
    let bbox = report.board_bbox_mm;
    println!(
        "Board              : {}",
        absolute_path(board_path).display()
    );
    println!(
        "Board outline      : KiCad mm x=[{:.3}, {:.3}], y=[{:.3}, {:.3}], {} loop(s){}, stackup={}",
        bbox.min_x,
        bbox.max_x,
        bbox.min_y,
        bbox.max_y,
        report.outline_loop_count,
        if report.outline_fallback_bbox {
            " (bbox fallback)"
        } else {
            ""
        },
        report.stackup_source.as_str()
    );
    println!(
        "Voxelization       : cell={:.3} mm, air={} cells, CPML-margin={} cells, board offset=({}, {}, {}), span=({}, {}, {}), grid={}x{}x{}, padded={}x{}x{}, copper fill={:.2}%",
        report.cell_mm,
        report.air_margin_cells,
        report.cpml_margin_cells,
        report.board_offset_cells[0],
        report.board_offset_cells[1],
        report.board_offset_cells[2],
        report.board_span_cells[0],
        report.board_span_cells[1],
        report.board_span_cells[2],
        report.grid_dims[0],
        report.grid_dims[1],
        report.grid_dims[2],
        report.padded_dims[0],
        report.padded_dims[1],
        report.padded_dims[2],
        report.copper_fill_fraction * 100.0
    );
    let layer_descriptions: Vec<String> = report.layers.iter().map(describe_layer).collect();
    println!(
        "Stackup layers     : {}",
        if layer_descriptions.is_empty() {
            "none".to_owned()
        } else {
            layer_descriptions.join(" | ")
        }
    );
    println!(
        "Voxel counts       : vacuum={} FR-4={} PEC={} total={}",
        report.vacuum_cells,
        report.fr4_cells,
        report.pec_cells,
        report.total_cells()
    );
    if report.warnings.is_empty() {
        println!("Warnings           : none");
    } else {
        println!("Warnings           : {}", report.warnings.len());
        for warning in &report.warnings {
            println!("  ! {warning}");
        }
    }
    let layer_name = report
        .layers
        .iter()
        .find(|layer| slice_z >= layer.z_start && slice_z < layer.z_end)
        .map(|layer| layer.name.as_str())
        .unwrap_or("?");
    let bytes = std::fs::metadata(voxel_out).map(|m| m.len()).unwrap_or(0);
    println!(
        "Material slice     : z={} ({}), {}x{}, {} B -> {} [vacuum={} FR-4={} PEC={}]",
        slice_z,
        layer_name,
        slice_stats.width,
        slice_stats.height,
        bytes,
        absolute_path(voxel_out).display(),
        slice_stats.vacuum_cells,
        slice_stats.fr4_cells,
        slice_stats.pec_cells
    );
}

fn describe_layer(layer: &LayerZRange) -> String {
    match layer.kind {
        StackupKind::Copper => format!(
            "{}[{}..{}] copper {:.3}mm/{}z",
            layer.name, layer.z_start, layer.z_end, layer.source_thickness_mm, layer.cells
        ),
        StackupKind::Dielectric => format!(
            "{}[{}..{}] FR-4 {:.3}mm/{}z eps_r={:.2}",
            layer.name,
            layer.z_start,
            layer.z_end,
            layer.source_thickness_mm,
            layer.cells,
            layer.epsilon_r.unwrap_or(4.4)
        ),
        StackupKind::Other => format!(
            "{}[{}..{}] other {:.3}mm/{}z",
            layer.name, layer.z_start, layer.z_end, layer.source_thickness_mm, layer.cells
        ),
    }
}

fn rms(values: &[f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = values.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    (sum_sq / values.len() as f64).sqrt() as f32
}

fn absolute_path(path: &std::path::Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|directory| directory.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

fn write_port_csv(
    path: &std::path::Path,
    series: &copperwave_core::PortSeries,
    source_voltage: &[f32],
    warmup: u32,
    dt_s: f64,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let file = std::fs::File::create(path)?;
    let mut writer = BufWriter::new(file);
    writeln!(writer, "step,time_ps,source_voltage_v,voltage_v,current_a")?;
    for (index, (&voltage, &current)) in
        series.voltage.iter().zip(series.current.iter()).enumerate()
    {
        let time_ps = (warmup as f64 + index as f64) * dt_s * 1.0e12;
        let source = source_voltage.get(index).copied().unwrap_or(0.0);
        writeln!(
            writer,
            "{},{:.6},{:.8e},{:.8e},{:.8e}",
            warmup as usize + index,
            time_ps,
            source,
            voltage,
            current
        )?;
    }
    writer.flush()?;
    Ok(())
}

fn parse_grid(input: &str) -> Result<[u32; 3], String> {
    parse_triplet(input, "NXxNYxNZ", "grid")
}

fn parse_cell(input: &str) -> Result<[u32; 3], String> {
    parse_triplet(input, "X,Y,Z", "port cell")
}

fn parse_triplet(input: &str, shape: &str, label: &str) -> Result<[u32; 3], String> {
    let normalized = input.to_ascii_lowercase().replace(',', "x");
    let parts: Vec<&str> = normalized.split('x').map(str::trim).collect();
    if parts.len() != 3 {
        return Err(format!(
            "expected {shape} for {label} (for example 128x128x64), got '{input}'"
        ));
    }
    let mut dims = [0u32; 3];
    for (slot, part) in dims.iter_mut().zip(parts) {
        *slot = part
            .parse::<u32>()
            .map_err(|_| format!("invalid unsigned integer '{part}' in {label} '{input}'"))?;
    }
    Ok(dims)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(args).unwrap()
    }

    #[test]
    fn grid_and_cell_parsers_accept_x_and_comma_separators() {
        assert_eq!(parse_grid("128x128x64").unwrap(), [128, 128, 64]);
        assert_eq!(parse_grid("64, 32, 16").unwrap(), [64, 32, 16]);
        assert!(parse_grid("128x128").is_err());
        assert!(parse_grid("128xABCx64").is_err());
        assert_eq!(parse_cell("64,64,32").unwrap(), [64, 64, 32]);
        assert!(parse_cell("64x64").is_err());
    }

    #[test]
    fn defaults_preserve_stage1_pec_dipole_benchmark() {
        let cli = parse(&["copperwave"]);
        assert_eq!(cli.boundary, None);
        assert_eq!(cli.source, SourceArg::Dipole);
        assert_eq!(cli.grid, [128, 128, 64]);
        assert_eq!(cli.steps, 500);
        assert_eq!(cli.warmup, 16);
        assert_eq!(cli.cpml_cells, 10);
        assert_eq!(cli.port_z_ohm, 50.0);
        assert!(cli.port_cell.is_none());
        assert!(cli.port_out.is_none());
    }

    #[test]
    fn stage2_flags_parse() {
        let cli = parse(&[
            "copperwave",
            "--boundary",
            "cpml",
            "--cpml-cells",
            "8",
            "--source",
            "lumped",
            "--port-cell",
            "60,64,32",
            "--port-z-ohm",
            "75",
            "--port-out",
            "port.csv",
        ]);
        assert_eq!(cli.boundary, Some(BoundaryArg::Cpml));
        assert_eq!(cli.cpml_cells, 8);
        assert_eq!(cli.source, SourceArg::Lumped);
        assert_eq!(cli.port_cell, Some([60, 64, 32]));
        assert_eq!(cli.port_z_ohm, 75.0);
        assert_eq!(cli.port_out, Some(PathBuf::from("port.csv")));
    }

    #[test]
    fn stage3_board_flags_parse() {
        let cli = parse(&[
            "copperwave",
            "--board",
            "board.kicad_pcb",
            "--cell-mm",
            "0.25",
            "--board-margin-cells",
            "5",
            "--slice-z",
            "17",
            "--voxel-out",
            "material.ppm",
            "--inspect-only",
            "--boundary",
            "cpml",
        ]);
        assert_eq!(cli.board, Some(PathBuf::from("board.kicad_pcb")));
        assert_eq!(cli.cell_mm, 0.25);
        assert_eq!(cli.board_margin_cells, 5);
        assert_eq!(cli.slice_z, Some(17));
        assert_eq!(cli.voxel_out, Some(PathBuf::from("material.ppm")));
        assert!(cli.inspect_only);
        assert_eq!(cli.boundary, Some(BoundaryArg::Cpml));
        // Existing Stage 1/2 defaults remain untouched.
        let defaults = parse(&["copperwave"]);
        assert!(defaults.board.is_none());
        assert!(!defaults.inspect_only);
        assert_eq!(defaults.cell_mm, 0.5);
        assert_eq!(defaults.board_margin_cells, 4);
        assert!(defaults.slice_z.is_none());
        assert!(defaults.voxel_out.is_none());
    }

    #[test]
    fn stage4_sparam_and_touchstone_flags_parse() {
        let cli = parse(&[
            "copperwave",
            "--board",
            "board.kicad_pcb",
            "--port-map",
            "board.json",
            "--touchstone",
            "out.s2p",
            "--freq-start-ghz",
            "0.5",
            "--freq-stop-ghz",
            "6.0",
            "--freq-points",
            "51",
            "--ports",
            "2",
            "--excite-port",
            "1",
            "--touchstone-format",
            "db",
            "--boundary",
            "cpml",
        ]);
        assert_eq!(cli.port_map, Some(PathBuf::from("board.json")));
        assert_eq!(cli.touchstone, Some(PathBuf::from("out.s2p")));
        assert_eq!(cli.freq_start_ghz, 0.5);
        assert_eq!(cli.freq_stop_ghz, 6.0);
        assert_eq!(cli.freq_points, 51);
        assert_eq!(cli.ports, 2);
        assert_eq!(cli.excite_port, "1");
        assert_eq!(cli.touchstone_format, touchstone::TouchstoneFormat::Db);
        assert!(cli.port_cells.is_none());

        let defaults = parse(&["copperwave"]);
        assert!(defaults.touchstone.is_none());
        assert!(defaults.port_map.is_none());
        assert_eq!(defaults.freq_start_ghz, 0.1);
        assert_eq!(defaults.freq_stop_ghz, 10.0);
        assert_eq!(defaults.freq_points, 101);
        assert_eq!(defaults.ports, 2);
        assert_eq!(defaults.excite_port, "all");
        assert_eq!(defaults.touchstone_format, touchstone::TouchstoneFormat::Ri);
    }

    #[test]
    fn stage4_port_helpers_parse_and_validate() {
        assert_eq!(
            parse_port_cells("26,34,21; 81,34,21").unwrap(),
            vec![[26, 34, 21], [81, 34, 21]]
        );
        assert!(parse_port_cells("").is_err());
        assert!(parse_port_cells("26,34").is_err());
        assert_eq!(
            parse_port_axes_or_default(Some("+x, -x"), 2).unwrap(),
            vec![PortOrientation::XPos, PortOrientation::XNeg]
        );
        assert_eq!(
            parse_port_axes_or_default(None, 2).unwrap(),
            vec![PortOrientation::ZPos, PortOrientation::ZPos]
        );
        assert!(parse_port_axes_or_default(Some("+x"), 2).is_err());
        assert!(parse_port_axes_or_default(Some("+x,sideways"), 2).is_err());
        assert_eq!(parse_excitation_selection("all", 2).unwrap(), vec![0, 1]);
        assert_eq!(parse_excitation_selection("2", 2).unwrap(), vec![1]);
        assert!(parse_excitation_selection("0", 2).is_err());
        assert!(parse_excitation_selection("3", 2).is_err());
        assert!(parse_excitation_selection("first", 2).is_err());

        let map_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("benchmarks")
            .join("boards")
            .join("microstrip_50ohm")
            .join("board.json");
        let specs = load_port_map(&map_path, 50.0).unwrap();
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].name, "P1");
        assert_eq!(specs[0].layer, "dielectric 1");
        assert_eq!(specs[0].orientation, PortOrientation::ZPos);
        assert_eq!(specs[0].kicad_xy_mm, [101.125, 105.125]);
        assert_eq!(specs[0].z0_ohm, 50.0);
        assert_eq!(specs[1].name, "P2");
        assert_eq!(specs[1].kicad_xy_mm, [118.875, 105.125]);
    }

    #[test]
    fn stage5_render_flags_parse_with_defaults() {
        let cli = parse(&[
            "copperwave",
            "--render-2d",
            "frames_out",
            "--fps",
            "60",
            "--width",
            "640",
            "--height",
            "640",
            "--frames-dir",
            "frames",
            "--gif",
            "wave-loop.gif",
            "--webm",
            "wave-loop.webm",
            "--mp4",
            "wave-loop.mp4",
            "--poster",
            "wave-poster.png",
            "--scale",
            "linear",
            "--clip-seconds",
            "6.5",
            "--duration-steps",
            "480",
            "--field",
            "ey",
            "--ffmpeg",
            "ffmpeg.exe",
        ]);
        assert_eq!(cli.render_2d, Some(PathBuf::from("frames_out")));
        assert!(cli.render_3d.is_none());
        assert_eq!(cli.fps, 60);
        assert_eq!(cli.width, Some(640));
        assert_eq!(cli.height, Some(640));
        assert_eq!(cli.frames_dir, Some(PathBuf::from("frames")));
        assert_eq!(cli.gif, Some(PathBuf::from("wave-loop.gif")));
        assert_eq!(cli.webm, Some(PathBuf::from("wave-loop.webm")));
        assert_eq!(cli.mp4, Some(PathBuf::from("wave-loop.mp4")));
        assert_eq!(cli.poster, Some(PathBuf::from("wave-poster.png")));
        assert_eq!(cli.scale, ScaleArg::Linear);
        assert_eq!(cli.clip_seconds, 6.5);
        assert_eq!(cli.duration_steps, Some(480));
        assert_eq!(cli.field, FieldArg::Ey);
        assert_eq!(cli.ffmpeg, Some(PathBuf::from("ffmpeg.exe")));
        assert_eq!(cli.boundary, None, "render mode defaults to CPML in run()");
        let defaults = parse(&["copperwave"]);
        assert_eq!(defaults.scale, ScaleArg::Symlog);
        assert_eq!(defaults.field, FieldArg::Ez);
        assert_eq!(defaults.fps, 30);
        assert_eq!(defaults.clip_seconds, 8.0);
        assert!(defaults.render_2d.is_none());
        assert!(defaults.render_3d.is_none());
    }

    #[test]
    fn stage5_render_validation_rejects_invalid_combinations_before_gpu() {
        let cases: Vec<Vec<&str>> = vec![
            vec!["copperwave", "--render-2d", "a", "--render-3d", "b"],
            vec!["copperwave", "--render-2d", "a", "--touchstone", "x.s2p"],
            vec!["copperwave", "--render-2d", "a", "--fps", "0"],
            vec!["copperwave", "--render-2d", "a", "--fps", "61"],
            vec!["copperwave", "--render-2d", "a", "--width", "32"],
            vec!["copperwave", "--render-2d", "a", "--height", "5000"],
            vec!["copperwave", "--render-2d", "a", "--clip-seconds", "0"],
            vec!["copperwave", "--render-2d", "a", "--clip-seconds", "31"],
            vec!["copperwave", "--render-2d", "a", "--duration-steps", "0"],
            vec!["copperwave", "--render-2d", "a", "--inspect-only"],
            vec!["copperwave", "--gif", "x.gif"],
            vec!["copperwave", "--webm", "x.webm"],
            vec!["copperwave", "--frames-dir", "frames"],
        ];
        for args in cases {
            let err = run(parse(&args)).expect_err(&format!("expected error for {args:?}"));
            assert!(!err.to_string().is_empty());
        }
        assert_eq!(FieldArg::Ex.component(), FieldComponent::Ex);
        assert_eq!(FieldArg::Ey.label(), "EY");
    }
}
