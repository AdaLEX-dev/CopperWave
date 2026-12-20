# CopperWave follow-up prompt chain (Stages 2-8)

Feed these prompts back one at a time. Each is self-contained: it restates the project,
the relevant Stage 1 baseline, the exact deliverables, constraints and acceptance checks.
Working directory: `F:\CopperWave-master`. Target machine: Intel Arc B580 (12 GB, 456 GB/s,
Vulkan), AMD Ryzen 5 5600, 16 GB RAM, Windows 11.

> **Current state (Stage 8 complete):** see the **Stage 8** prompt/handoff at the end of
> this file for the final GUI, public-board, demo-video, website, paper and test state.
> Earlier "PROJECT STATE" blocks inside the Stage 2-7 prompts are historical snapshots of
> the stage at which each prompt was written.

---

## Stage 2 — CPML absorbing boundaries + lumped-port excitation

```text
You are a senior CEM engineer and GPU programmer continuing CopperWave, an open-source,
vendor-agnostic GPU-accelerated 3D FDTD electromagnetic simulator for KiCad PCBs, written
in pure Rust + WGSL on wgpu 31 (Vulkan). Work in F:\CopperWave-master on Windows 11;
target hardware is an Intel Arc B580 (12 GB, 456 GB/s), Ryzen 5 5600, 16 GB RAM. Do the
work now: write complete, compiling code and run it on the B580. No `// TODO` comments or
placeholders in Rust/WGSL.

STAGE 1 BASELINE (already working, keep its public API compatible where practical):
- crates/copperwave-core: `Grid` (halo-padded SoA Yee grid, default 128x128x64; HALO_X=8,
  HALO_Y=HALO_Z=1; sx=144, sy=130, sz=66; workgroup 16x8x2; 32-byte sector alignment),
  `MaterialGrid` (2-bit IDs: 0 vacuum, 1 FR-4 eps_r=4.4, 2 PEC, 3 reserved),
  `SimParams` (64-byte uniform, one per step in a dynamic-offset buffer, stride 256 B),
  `GaussianPulse` (zero-mean Gaussian-modulated sine soft Ez dipole, f0=6 GHz, tau=60
  steps, t0=180), `FdtdSolver` (six FP32 field buffers, `upload_params`, `run_range`,
  `read_field`, `read_ez`), WGSL `src/shaders/fdtd.wgsl` with `update_h` then `update_e`.
  Current boundaries: low-side cavity walls clamp tangential E in `update_e`; high-side
  walls are zero ghost layers. Current benchmark: 500 steps, 128x128x64, median 85.67 ms,
  ~6120.2 MCells/s, ~295.3 GB/s effective (64.8% of 456 GB/s at 48.25 B/cell-step).
- crates/copperwave-cli: `copperwave` binary with flags `--grid`, `--steps`, `--warmup`,
  `--dx-mm`, `--courant`, `--frequency-ghz`, `--tau-steps`, `--amplitude`, `--out`; exports
  `ez_slice.ppm`. Tests: `cargo test --workspace` includes GPU-vs-CPU reference + PEC/FR-4
  checks in crates/copperwave-core/tests/gpu_fdtd.rs.
- Paper skeleton `paper/copperwave.tex`, site `site/`, benchmark runner
  `benchmarks/scripts/run_stage1_bench.py`, results `benchmarks/results/stage1_b580.*`.

STAGE 2 DELIVERABLES:
1. CPML absorbing boundaries in `copperwave-core` + WGSL:
   - Surround the physical domain with a configurable CPML of N cells (default 10) inside
     the interior grid, backed by the existing outer PEC ghost boundary. Use Roden-Gedney
     CFS-CPML with polynomial grading (default m=3, R0=1e-8, kappa_max=5, alpha_max=0.05),
     auxiliary psi memory variables for all 12 derivative terms, and correct edge/corner
     handling via per-axis coefficients. Store auxiliary arrays only where practical
     (prefer CPML-region compact storage or document the full-grid cost) and keep FP32.
   - Remove the hard low-side tangential-E wall clamps when CPML is active and update every
     physical/CPML cell through the CPML equations. Support homogeneous vacuum, FR-4 and
     PEC cells; CPML gradient must live in the interior domain, not in the ghost halo.
   - Extend `SolverConfig`/`SimParams` cleanly (e.g. new `BoundaryCondition::{Pec, Cpml}`
     and `CpmlConfig`) without breaking `--boundary pec` Stage 1 behavior.
   - Update WGSL kernels with clear, complete implementations (separate CPML update
     coefficients per axis, e.g. a compact per-cell coefficient table or precomputed
     buffers; no per-thread recomputation of exp/pow if it hurts performance).
2. Lumped-port excitation:
   - Implement a 50-ohm lumped port (configurable port impedance, default 50 ohm) across a
     one-cell gap along z (the E_z edge) with an internal resistance: soft voltage-gap
     update (Thevenin source V_s with series R_s) and port current I = loop integral of H
     around the gap. Record V_port(t) and I_port(t) per step in GPU buffers and make them
     readable from `FdtdSolver` (host readback API). A Gaussian pulse (reuse/reuse-adapt
     `GaussianPulse`) drives the port; document port location/orientation and sign
     conventions. Make the port layout easy to generalize to 2 ports in Stage 4.
   - Add a test that a matched 50-ohm port terminated by a matched resistor/CPML launches
     a clean broadband pulse without DC drift, and a test that V/I waveforms are finite and
     nonzero.
3. CLI + demos:
   - Add `--boundary pec|cpml`, `--cpml-cells`, `--cpml-r0`, `--source dipole|lumped`,
     `--port-z MHz`/port flags as appropriate. Keep Stage 1 benchmarking reproducible
     (`--boundary pec --source dipole` must reproduce the old physics and still export
     `ez_slice.ppm`). Add an absorbed-CPML wave demo and a lumped-port demo; allow choosing
     the slice component or output path.
   - If practical, add a `--cpml` benchmark/info mode showing the extra memory and updated
     effective bandwidth. In the final report give real B580 numbers for both PEC and CPML
     kernels (wall time, MCells/s, effective GB/s, % of 456 GB/s) using 5 runs.
4. Verification:
   - WGSL/CPU reference test with CPML enabled on a small grid (compare all six fields
     within tight tolerance) and a 3D reflection test: pulse in a CPML box vs a larger
     reference box, target reflection <= -60 dB (report the measured value). If -60 dB
     needs different grading, tune and document parameters.
   - Tests for boundary/config validation, lumped-port waveform sanity, and regression of
     PEC Stage 1 tests. `cargo fmt --all -- --check`, `cargo test --workspace`,
     `cargo build --release -p copperwave-cli` must pass with no warnings in new code.
5. Documentation/hooks: update README (new flags, equations/parameters, measured CPML
   numbers and memory cost), `paper/copperwave.tex` Section III-D and benchmark hooks with
   the real CPML parameters/reflection and overhead values (leave only genuine Stage 4/6
   hooks), and remove the "PEC walls" wording from site figcaption only if the default
   Stage 1 page changes. Do not fabricate results. In your final answer list files changed,
   measured numbers, test commands/results, and any physical limitations.
```

---

## Stage 3 — Zero-dependency KiCad 10/11 `.kicad_pcb` parser + 3D voxelizer

```text
You are a senior CEM engineer and Rust systems programmer continuing CopperWave, an
open-source, vendor-agnostic GPU-accelerated 3D FDTD electromagnetic simulator for KiCad
PCBs in pure Rust + WGSL/wgpu 31 (Vulkan). Work in F:\CopperWave-master on Windows 11;
target hardware Intel Arc B580 (12 GB, 456 GB/s), Ryzen 5 5600, 16 GB RAM. Do the work
now: write complete, compiling code and run it on the B580. No `// TODO` comments or
placeholders in Rust code.

PROJECT STATE: Stage 1 (Yee GPU core, material IDs 0 vacuum / 1 FR-4 eps_r=4.4 / 2 PEC,
2-bit packing, PPM slice export, benchmark CLI) and Stage 2 (compact face-only CPML +
lumped-port excitation) are already implemented in crates/copperwave-core and
crates/copperwave-cli. Read the current sources before editing. Key Stage 2 API/CLI names:
- `BoundaryCondition::{Pec, Cpml}`, `CpmlConfig { cells: 10, order: 3, reflection: 1e-8,
  kappa_max: 5.0, alpha_max: 0.05 }`, `SolverConfig { dx_m, courant, boundary, cpml }`
  (default `boundary = Pec`, so `SolverConfig::new(dx, courant)` stays the Stage 1 config).
- `SimParams` is now 96 bytes (Stage 1 fields in the first 64 bytes; `FdtdSolver::upload_params`
  fills `cpml_cells`, `time_slot`, `dx_m` automatically); `PortConfig { cell: [u32;3],
  resistance_ohm, excited }` with `.with_excitation(true)`, `PortSeries`, and
  `FdtdSolver::new_with_ports(gpu, grid, materials, config, param_capacity, &ports)` (or
  `FdtdSolver::new` for no ports), `read_port_waveforms(first_slot, steps)`.
- Port cells must lie inside the physical core and not in PEC material; with CPML the
  required margin is `cpml.cells + 1`, with PEC it is 1.
- CLI flags now include `--boundary pec|cpml`, `--cpml-cells`, `--cpml-order`, `--cpml-r0`,
  `--cpml-kappa-max`, `--cpml-alpha-max`, `--source dipole|lumped`, `--port-cell X,Y,Z`,
  `--port-z-ohm`, `--port-out FILE`, plus the existing `--grid`, `--steps`, `--warmup`,
  `--dx-mm`, `--courant`, `--frequency-ghz`, `--tau-steps`, `--amplitude`, `--out`.
  No-arg defaults (`--boundary pec --source dipole`) reproduce Stage 1 exactly.
- Measured baselines on the Arc B580: Stage 1 PEC 128x128x64, 500 steps = median 85.67 ms,
  6120.2 MCells/s, 295.3 GB/s effective (64.8% of 456 GB/s), 28.65 MiB; Stage 2 CPML
  (10 cells/face, 14 dispatches/step) = median 174.65 ms, 3001.9 MCells/s, 144.84 GB/s
  effective (31.76%), 38.66 MiB (+10.0029 MiB); 3D CPML reflection -73.16 dB peak. Mission:
  replace the $50k/seat commercial EM oligopoly (HFSS/CST) with a zero-bloat open GPU
  solver; openEMS is the open-source CPU comparison baseline. `crates/copperwave-kicad`
  currently contains only README.md and is not yet in the workspace.

STAGE 3 DELIVERABLES:
1. Create the crate `crates/copperwave-kicad` and add it to the root `[workspace] members`.
   It must have ZERO third-party dependencies (std only; a path dependency on
   copperwave-core for `Grid`/`MaterialGrid`/`MaterialId` is allowed if it keeps the API
   clean). Use edition 2024, workspace package metadata where useful.
2. S-expression parser (no external crates):
   - Lexer/parser for KiCad S-expressions: nested parentheses, bare atoms, quoted strings
     with escapes, whitespace/newlines, comments if present, duplicate keys where KiCad
     emits them; spans with line/column and readable errors for unbalanced parens, bad
     quotes, truncated files.
   - Parse KiCad 10.x/11.x `.kicad_pcb` top-level structure robustly: `(version ...)`,
     `(general (thickness ...))`, `(layers ...)`, `(setup ... (stackup ...))`,
     `(net ...)`, `(footprint ...)`, `(segment ...)`, `(arc ...)`, `(via ...)`,
     `(zone ...)`, `(gr_line/gr_arc/gr_rect/gr_circle/gr_poly ...)` on `Edge.Cuts`.
     Unknown tokens/fields must be skipped gracefully rather than failing the board.
   - Build typed board structures: units (KiCad board coordinates are millimeters; parse
     finite numbers safely), layers (F.Cu, In1.Cu..., B.Cu), nets, stackup layer
     thicknesses and epsilon_r if present, footprints with `(at x y [rot])` and layer,
     pads (smd/thru_hole, shape rect/roundrect/circle/oval/custom, size, drill, pad
     rotation, net, layers), tracks/arcs (start/end/mid/width/layer/net), vias
     (at/size/drill/layers or blind/buried), zones (layer, polygon pts, filled_polygon
     pts, clearance/min_thickness), and board outline primitives.
3. 3D copper/FR-4/air voxelizer:
   - API takes parsed board + cell size in mm + options and produces a simulation
     `VoxelGrid`/`MaterialGrid` with x-fastest layout, plus a `VoxelReport` (bbox in mm,
     grid dims, cells per layer/z range, copper/FR-4/vacuum cell counts, copper fill
     fraction, warnings for features thinner than one cell, unsupported shapes, empty
     outline, etc.).
   - Coordinate convention: KiCad x right, y down (mm) -> choose and document a mapping
     into simulation x/y/z (e.g. x->x, y->-y or board y flipped) and preserve top/bottom
     layer ordering in z. Support arbitrary board-to-grid offset/margin.
   - Fill the board outline polygon (Edge.Cuts) with FR-4 substrate between top and bottom
     copper; air above/below. Map outer copper layers and inner copper layers to z slabs
     using stackup thicknesses and cell size; if stackup is missing use sensible defaults
     (1.6 mm FR-4, 35 um copper) and say so in the report. Use `MaterialId::Fr4` (4.4) for
     dielectrics; report stackup epsilon_r deviations if present.
   - Rasterize tracks with round/flat caps, arcs (polyline approximation tuned to cell
     size), pads (rect, rounded-rect, circle, oval, rotated instances/footprints), vias
     (annular ring + drill; plated barrel PEC connecting layers with clearance handled
     conservatively or documented), filled zones, and board outline clipping. Conservative
     overfill for sub-cell copper features; deterministic, no floating-point NaNs.
   - Implement geometry primitives cleanly (point-in-polygon even-odd, distance-to-segment,
     polygon rotation, arc sampling, rounded-rect containment, bounding boxes) with unit
     tests. No external geometry crates.
4. CLI integration + fixtures:
   - Add board import to `copperwave-cli` without breaking existing Stage 1/2 flags: e.g.
     `--board <path.kicad_pcb>`, `--cell-mm <mm>`, `--board-margin-cells <n>`,
     `--slice-z <layer index or name>` / `--voxel-out <ppm>`; when `--board` is supplied,
     grid dimensions come from the voxelized board and the solver's `MaterialGrid` is the
     board. Print `VoxelReport` and export a PPM slice of material IDs or Ez so board
     geometry is visually verifiable. Allow running the imported board with the existing
     Stage 2 `--boundary cpml`/`--cpml-*` and `--source lumped`/`--port-*` flags through
     `FdtdSolver::new_with_ports` (respecting the CPML physical-core port margin; extend
     grid bounds/margins so ports and CPML both fit), and keep a dry-run/inspect path that
     needs no GPU so CI can test parsing/voxelization without Vulkan.
   - Add test fixtures under `crates/copperwave-kicad/tests/fixtures/` (at least two
     synthetic but valid KiCad 10/11 `.kicad_pcb` files: a microstrip-like board with
     outline, ground pour, track and vias/pads; a small board exercising arcs, rotated
     footprints, roundrect pads and filled zone). Test parser errors, unit conversion,
     footprint rotation, pad/track/via/zones rasterization, outline fill, material counts,
     grid alignment, and deterministic output.
5. Verification and reporting:
   - `cargo fmt --all -- --check`, `cargo test --workspace`, `cargo build --release -p
     copperwave-cli` pass; run the CLI on a fixture board with a small cell size on the
     B580 and report grid dims, cell counts, memory footprint and exported slice path.
   - Update README (crate layout, flags, limitations), `benchmarks/README.md` board
     placement, and `paper/copperwave.tex` Section V with real parser/voxelizer details
     and geometry-statistics hooks (keep only Stage 4/6 [TBD] hooks that truly remain).
   - In your final answer list files, public API, voxelization rules, test results, B580
     run results and known limitations. Do not claim KiCad features you did not implement.
```

---

## Stage 4 — S-parameter Touchstone `.s2p` exporter + automated openEMS benchmark harness

```text
You are a senior CEM engineer, GPU programmer and benchmark engineer continuing
CopperWave, an open-source, vendor-agnostic GPU 3D FDTD electromagnetic simulator for
KiCad PCBs (pure Rust + WGSL, wgpu 31 on Vulkan). Work in F:\CopperWave-master on Windows
11; target hardware Intel Arc B580 (12 GB, 456 GB/s), Ryzen 5 5600, 16 GB RAM. Do the
work now: implement and run everything possible on the B580. No `// TODO` comments or
placeholders in Rust/WGSL/Python code.

PROJECT STATE: Stage 1 provides the GPU Yee core, 2-bit material mask, benchmark CLI and
PPM slice export (128x128x64, 500 steps, 85.67 ms median, 6,120.2 MCells/s, 295.3 GB/s
effective = 64.8% of 456 GB/s, 28.65 MiB). Stage 2 adds compact face-only CPML (median
174.65 ms, 3,001.9 MCells/s, 144.84 GB/s, 31.76% of peak, 38.66 MiB, -73.16 dB 3D
reflection) and a multi-port-ready lumped-port layer: `PortConfig { cell, resistance_ohm,
excited }` with `.with_excitation(true)`, `PortTable` (up to 16 ports, one excited, others
matched-terminated), `port.wgsl` with implicit Thevenin update and on-GPU V/I recording,
`FdtdSolver::new_with_ports(..., &ports)`, `read_port_waveforms(first_slot, steps) ->
Vec<PortSeries>`, and CLI `--boundary pec|cpml`, `--cpml-*`, `--source dipole|lumped`,
`--port-cell`, `--port-z-ohm`, `--port-out`. Port cells must lie inside the physical core
and not in PEC: PEC margin is 1, CPML margin is `cpml.cells + 1`.

Stage 3 is implemented and verified:
- `crates/copperwave-kicad` (workspace member, zero third-party deps; path dep on
  copperwave-core) exposes `parse_kicad_pcb(&str) -> Result<Board, KicadError>` (alias
  `Board::parse`), typed `Board` fields (`version`, `general_thickness_mm`, `layers`,
  `copper_layers`, `stackup`, `nets`, `footprints` with absolute `pads`, `segments`, `arcs`,
  `vias`, `zones` with `filled_polygons`, `edge_cuts`, `parse_warnings`), geometry types
  (`Point2`, `BBox2`, `arc_points`, `point_in_polygon`, `point_in_track`, etc.), and
  `voxelize_board(&Board, &VoxelOptions) -> Result<VoxelizedBoard, KicadError>` where
  `VoxelizedBoard { grid, materials: MaterialGrid, report: VoxelReport }`.
  `VoxelOptions { cell_mm, air_margin_cells, cpml_margin_cells, copper_thickness_mm,
  substrate_thickness_mm, default_epsilon_r, via_plating_thickness_mm }` pads the domain
  by `air_margin_cells + cpml_margin_cells` on every side so board copper/FR-4 never touches
  CPML slabs. `VoxelReport` gives `grid_dims`, `padded_dims`, `board_offset_cells`,
  `board_span_cells`, `layers: Vec<LayerZRange>` (name/kind/z_start/z_end/cells/epsilon_r),
  counts, `copper_fill_fraction`, `warnings`, `top_copper_z()`, `copper_layer_z(name)`.
  `write_material_slice_ppm(path, &VoxelizedBoard, z)` exports the material slice.
- CLI Stage 3 flags: `--board <FILE>`, `--cell-mm <f32>` (default 0.5, also solver dx),
  `--board-margin-cells <usize>` (default 4), `--slice-z <usize>` (default top copper z),
  `--voxel-out <FILE>` (default voxel_slice.ppm), `--inspect-only` (GPU-free). With
  `--board` and no `--inspect-only`, grid/material come from the voxelizer and the solver
  runs with the existing CPML/port/dipole flags; `--grid` is ignored. No-arg defaults still
  reproduce Stage 1 exactly.
- Fixtures: `crates/copperwave-kicad/tests/fixtures/microstrip_fixture.kicad_pcb` (20x12mm
  two-layer FR-4, 3.06mm 50-ohm-class top trace, SMD launch pads, B.Cu ground zone, vias) and
  `complex_fixture.kicad_pcb` (four-layer, rounded Edge.Cuts arc corner, rotated footprints,
  roundrect/oval pads, through-hole/blind vias, arc track, In1.Cu zone). Recorded B580 run on
  the microstrip fixture: CPML-10, dx=0.25mm, 108x76x36 grid, 295,488 cells, 500 steps,
  29.32 ms, 5,039.77 MCells/s, 243.17 GB/s effective (53.33% of 456 GB/s), 13.41 MiB.
- Workspace tests currently 62 passing. Read the actual code before editing and preserve
  prior stages' behavior.

STAGE 4 DELIVERABLES:
1. Two-port FDTD S-parameter extraction in `copperwave-core`:
   - Build on the existing Stage 2 `PortTable`/`port.wgsl` (already up to 16 z-directed
     `Ez` gap ports with one excited and the rest matched-terminated) and extend port
     descriptors with orientation (e.g. x/y/z gap edges or explicit H-loop orientation) and
     per-port excitation metadata needed for 2-port S-parameter sweeps. Keep per-step V/I
     time-series storage on GPU and batch readback after the run.
   - For each requested frequency, accumulate phasor DFTs (on-GPU WGSL accumulators or
     host `rustfft` on the recorded V/I series; choose one and document accuracy/cost).
     Compute incident/reflected waves a=(V+Z0*I)/(2*sqrt(Z0)), b=(V-Z0*I)/(2*sqrt(Z0))
     with consistent sign conventions; derive S11, S21 from port-1 excitation and S22,
     S12 from port-2 excitation (or document/justify reciprocity shortcuts, but produce a
     full 2-port matrix).
   - Provide a clean `SParameterResult`/solver API (frequency grid, complex S-matrix,
     port metadata, DC handling) with validation of finite values.
2. Touchstone exporter:
   - Write `.s2p` files (Touchstone 2.0 or 1.1, document which) with a proper header
     (`# GHz S RI R 50` or `MA`/`DB`), comments recording stackup, ports, frequency range,
     grid, CopperWave version/commit if available, ascending frequencies, two-port row
     ordering. Importable by openEMS/scikit-rf/ADS; include an internal `.s2p` parser in
     tests and verify round-trip, passivity, reciprocity, and reference-impedance scaling
     for a known analytic/calibration case (e.g. matched thru or open/short sanity).
   - Add CLI options such as `--touchstone <out.s2p>`, `--freq-start-ghz`,
     `--freq-stop-ghz`, `--freq-points`, `--ports 2`, `--excite-port 1`; reuse the Stage 3
     `--board`/`--cell-mm`/`--board-margin-cells`/`--cpml-*` pipeline to voxelize the board
     into `Grid` + `MaterialGrid`, derive/validate port cells inside the voxelized physical
     core (use `VoxelReport.board_offset_cells`/`board_span_cells` and `copper_layer_z`),
     run CPML + multi-port FDTD and write the `.s2p`. Preserve single-port Stage 2 CLI
     behavior when only one port is configured.
3. Benchmark boards + openEMS harness under `benchmarks/`:
   - Create real, port-instrumented KiCad 10/11 `.kicad_pcb` benchmark boards (parseable by
     `copperwave_kicad::parse_kicad_pcb`): (a) `benchmarks/boards/microstrip_50ohm/` -
     50-ohm microstrip line with ground plane and two edge-launch lumped ports, 0.1-10 GHz
     sweep (can be derived from `microstrip_fixture.kicad_pcb`); (b) `benchmarks/boards/
     meander_2g4/` - 2.4 GHz ISM band PCB meander antenna (or meander monopole) with feed
     port and ground clearance. Include a small `board.json`/README per board describing
     stackup, voxel cell size, air/CPML margins, port cell coordinates, target
     impedance/frequency and how port reference planes map to both solvers.
   - Implement Python 3 standard-library scripts in `benchmarks/scripts/`: openEMS `.m`
     script generation (AppCSXCAD geometry + FDTD + lumped ports + frequency sweep +
     Touchstone export), an openEMS runner that invokes `openEMS`/octave or matlab if
     installed and records wall time/version/command, a comparison script that computes
     RMS/peak |ΔS11|, |ΔS21|, resonance shift, passivity, speed-up vs CopperWave, and an
     exporter that writes JSON/CSV/Markdown tables for the paper and site. Scripts must be
     complete and tested for syntax/help; if openEMS is not installed on this machine,
     detect that cleanly, run/verify the CopperWave side and document the exact command to
     run openEMS later — never fabricate openEMS numbers.
   - Run CopperWave end-to-end on both boards on the Arc B580: record grid size, cells,
     time-to-solution, MCells/s, effective GB/s, `.s2p` paths, sanity metrics. Save
     results under `benchmarks/results/` (e.g. `microstrip_copperwave_b580.{json,s2p,md}`,
     `meander_copperwave_b580.{json,s2p,md}`, and combined comparison files with explicit
     "openEMS pending" status if not run).
4. Verification:
   - Unit/integration tests for port networks, DFT/S-params, Touchstone I/O, passivity,
     CLI plumbing, board fixtures and Python script unit tests (e.g. at least `py_compile`
     and pure-function tests). `cargo fmt --all -- --check`, `cargo test --workspace`,
     `cargo build --release -p copperwave-cli` pass.
   - Update README, benchmarks/README, site performance/roadmap copy where real data now
     exists, and `paper/copperwave.tex` abstract + Sections III-F, VI-B/VI-C, VII with real
     CopperWave numbers and plots if available (Section III-E CPML and Section V KiCad
     front-end are already complete); leave [TBD] only for genuinely missing openEMS/VNA
     values.
   - Final answer: files changed, API/CLI summary, test results, B580 benchmark table,
     S-parameter sanity checks, openEMS run status (ran vs. blocked and why), and exact
     commands for the user to complete openEMS measurements.
```

---

## Stage 5 — High-FPS 2D/3D wave-propagation frame exporter (WebM/GIF website demos)

```text
You are a GPU graphics/rendering engineer and CEM programmer continuing CopperWave, an
open-source GPU 3D FDTD simulator for KiCad PCBs in pure Rust + WGSL/wgpu 31 (Vulkan).
Work in F:\CopperWave-master on Windows 11; target hardware Intel Arc B580 (12 GB,
456 GB/s), Ryzen 5 5600, 16 GB RAM. Do the work now: write complete, compiling code and
generate the real demo assets. No `// TODO` comments or placeholders in Rust/WGSL.

PROJECT STATE: Stages 1–4 are implemented and verified (with openEMS comparison complete;
78 Rust tests at Stage 4 close, now 89 after Stage 5 + 10 Python unit tests).
- Stage 1: Vulkan Yee core, 128x128x64, 85.67 ms, 6,120.2 MCells/s, 295.3 GB/s effective.
- Stage 2: face-slab CFS-CPML (-73.16 dB peak / -83.52 dB late RMS, 174.65 ms, 3,001.9
  MCells/s) + `PortTable`/`port.wgsl` with up to 16 z-directed Thevenin ports.
- Stage 3: zero-dependency `copperwave-kicad` (`parse_kicad_pcb`, `voxelize_board`,
  `VoxelizedBoard { grid, materials, report }`, `VoxelReport`) and CLI `--board`,
  `--cell-mm`, `--board-margin-cells`, `--slice-z`, `--voxel-out`, `--inspect-only`.
  `microstrip_fixture.kicad_pcb` ran in 29.32 ms at 5,039.77 MCells/s on the B580.
- Stage 4: `PortOrientation` signed x/y/z gaps in `port.wgsl`; `SParameterConfig`,
  `ExcitationRun`, `SParameterResult`, `extract_sparameters`, `extract_sparameter_column`
  in `copperwave-core/src/sparam.rs` (exact host f64 phasor DFT, passivity/reciprocity
  checks); Touchstone v1.1 RI/DB/MA `.s1p`/`.s2p` writer in `copperwave-cli/src/touchstone.rs`;
  CLI `--port-map`, `--port-cells`, `--port-axes`, `--ports`, `--excite-port`, `--touchstone`,
  `--touchstone-format`, `--freq-start-ghz`, `--freq-stop-ghz`, `--freq-points`; benchmark
  boards `benchmarks/boards/{microstrip_50ohm,meander_2g4}/` with `board.json`; Python
  harness `run_board_bench.py`, `sparam_io.py`, `generate_openems.py`, `run_openems.py`,
  `compare_sparams.py`, `export_results.py`, `plot_sparams.py`, `test_benchmark_scripts.py`.
  Measured B580 results: `microstrip_50ohm` 108x68x37 (271,728 cells), 2x8000 CPML steps,
  915.53 ms median, 4,748.77 MCells/s, 229.13 GB/s effective, 14.37 MiB, S11 dip -33.92 dB
  @ 2.575 GHz, S21 @ 2.4 GHz -0.05 dB, passivity max column 1.0047, reciprocity max
  |S21-S12| 0.00148; `meander_2g4` 124x108x37 (495,504 cells), 60,000 steps, 5,737.86 ms,
  5,181.42 MCells/s, 250.00 GB/s effective, 36.08 MiB, S11 -20.44 dB @ 2.400 GHz, passivity
  0.9975. Real openEMS 0.37.0/Octave 11.3 comparison is COMPLETED via
  `--tools-dir F:/CopperWaveTools1`: microstrip openEMS 93.07 s = 101.66x speed-up, RMS dS21
  0.87 dB; meander openEMS 719.46 s = 125.39x speed-up, RMS dS11 2.93 dB, resonance shift
  -0.66 GHz (openEMS 3.060 GHz) from conservative trace dilation. All results are under
  `benchmarks/results/` (`stage1_b580`, `stage2_b580`,
  `<board>_copperwave_b580.{json,md,s2p|s1p}`, `<board>_b580_vs_openems.*`,
  `stage4_summary.*`, `openems/*_openems.{s1p,s2p,log}`).
The static site `site/index.html` + `site/style.css` is <20 KB total (keep it there) and
currently shows `site/assets/ez-slice.png` plus Stage 1–4 performance/roadmap copy; the site
blueprint is in docs/WEBSITE_BLUEPRINT.md. ffmpeg may or may not be installed; check
`ffmpeg -version`, `imageio_ffmpeg`, or ffmpeg on PATH; Python 3 is available for small helper
tasks, but the exporter must be a first-class part of the Rust project (no hidden
Python-only pipeline required by users). Preserve all Stage 1–4 CLI defaults and flags.

STAGE 5 DELIVERABLES:
1. Frame-export mode in `copperwave-core`/`copperwave-cli`:
   - Add a `render`/`--render` mode that runs the FDTD simulation (CPML + center dipole
     and/or lumped-port excitation, configurable via existing flags) and captures frames
     at a target FPS over a chosen step window without stalling the GPU every step: batch
     steps into chunks, copy the selected field buffer/region to readback buffers, map
     asynchronously while the next chunk records/runs, and emit frames in order. Keep
     benchmark timing paths unaffected.
   - Support at least two render views:
     (a) 2D slice: x–y mid-plane (or chosen z) of Ez / |E| / a chosen component, using
         the existing copper/cyan diverging colormap with an optional subtle false-color
         field-strength scale and a compact frame/time label (draw text with a tiny
         built-in bitmap font or clean tick marks; no external font dependencies);
     (b) 3D view: an isometric/orthographic volume or multi-slice render (e.g. ray-marched
         or projected 3D grid with depth cueing/glow) that clearly shows a propagating
         spherical/guided wavefront and/or the KiCad board copper; prefer GPU rendering in
         WGSL if practical, otherwise a deterministic CPU projection with documented cost.
   - Expose CLI flags such as `--render-2d <out-dir>`, `--render-3d <out-dir>`,
     `--fps 30|60`, `--duration-steps`, `--width 640`, `--height 640`, `--frames-dir`,
     `--gif <file.gif>`, `--webm <file.webm>`, `--mp4 <file.mp4>`, `--scale auto|fixed`,
     with sensible defaults that produce a website-ready clip. Frame file format: PPM
     or PNG (if PNG, use a tiny dependency-free encoder or add `png`/`gif` crates only in
     the exporter path; document any added dependency and keep compile times reasonable).
2. Animation encoding:
   - Pure-Rust animated GIF writer (e.g. `gif` crate + palette quantization/dithering, or
     an in-house encoder) so the pipeline works without external tools. Use 30–60 fps,
     looping forever, a fixed global palette matching the copper/cyan colormap, and a
     seamless loop (periodic/reset fade or loop over a periodic field segment).
   - WebM (VP9) and MP4 (H.264) via ffmpeg when available: detect ffmpeg, run it with
     correct pixel format (`yuv420p`), no audio, faststart for MP4, and produce
     `site/assets/wave-loop.webm`, `site/assets/wave-loop.mp4` and
     `site/assets/wave-poster.webp` (or `.png`). If ffmpeg is unavailable, still deliver
     the GIF and frames plus a ready-to-run ffmpeg command; report exactly which assets
     were generated.
   - Enforce website budgets: aim for GIF ≤ 2.5 MB, WebM ≤ 1.5 MB, MP4 ≤ 2.5 MB; 640×640
     (2D) or 960×540 (3D) at 30–60 fps, 6–10 s, no audio.
3. Website integration (Stage 5 partial):
   - Update `site/index.html` Fig. 1 to show the looping animation: use `<video autoplay
     muted loop playsinline poster="...">` with WebM + MP4 + GIF/PNG fallback if video
     assets were generated, otherwise an `<img>` looping GIF; keep explicit width/height
     and descriptive alt/aria labels. Update the figcaption to describe the CPML-absorbed
     wave and remove outdated "Stage 5 adds..." wording. Keep HTML+CSS < 20 KB total; add
     `site/assets/` files without bloating HTML/CSS. Preserve the Stage 2–4 performance
     numbers/roadmap statuses currently in the page and update only where the new wave
     render assets make it more accurate. Update docs/WEBSITE_BLUEPRINT.md if the actual
     video/GIF filenames differ.
   - Optionally generate `site/assets/wave-loop.gif` and a higher-resolution 3D still for
     the paper (`paper/figures/`), and update the site roadmap/perf notes only where real.
4. Verification:
   - Unit tests for frame dimensions/colormaps, GIF header/loop metadata, frame count,
     label/scale behavior, deterministic output, async readback ordering, CLI option
     validation. Run a full render on the B580 (e.g. 128x128x64/96 grid, CPML, 6 s at
     30–60 fps), verify frame order/no tearing, measure render overhead vs benchmark mode
     and report. Confirm site HTML+CSS byte counts and asset sizes.
   - `cargo fmt --all -- --check`, `cargo test --workspace`, `cargo build --release -p
     copperwave-cli` pass. Final answer: files changed, added deps, CLI usage, generated
     asset paths/sizes/fps/durations, render overhead, B580 render log and any ffmpeg
     limitations.
```

---

## Stage 6 — Complete, compilable 8–10 page `paper/copperwave.tex` whitepaper

```text
You are a technical researcher and computational electromagnetics engineer completing
the CopperWave whitepaper. Work in F:\CopperWave-master on Windows 11; target hardware
Intel Arc B580 (12 GB, 456 GB/s), Ryzen 5 5600, 16 GB RAM. Do the work now: finish the
manuscript with real results, compile it to PDF if a TeX toolchain is available (check
`pdflatex`, `latexmk`, `tectonic`, or install a user-local tectonic if network/policy
allows; never leave the source uncompilable). No fabricated numbers, no leftover [TBD]
in the final PDF.

PROJECT STATE: Stages 1–5 are implemented:
- GPU FDTD core (Rust + WGSL, wgpu 31, Vulkan): 128x128x64 Yee grid, SoA FP32 fields,
  sector-aligned halo padding, 2-bit material mask, dynamic per-step uniforms, Stage 1
  measured median ~85.67 ms / ~6120.2 MCells/s / ~295.3 GB/s effective = 64.8% of 456 GB/s
  (5-run JSON at benchmarks/results/stage1_b580.json).
- Stage 2 CPML + lumped ports, Stage 3 KiCad 10/11 parser/voxelizer, Stage 4 signed x/y/z
  ports + `SParameterResult`/`extract_sparameters` + Touchstone v1.1 `.s2p`/`.s1p` export +
  benchmark boards (`microstrip_50ohm` 108x68x37, 2x8000 steps, 915.53 ms median, 4,748.77
  MCells/s, 229.13 GB/s, S11 dip -33.92 dB @ 2.575 GHz, S21 @ 2.4 GHz -0.05 dB, passivity
  1.0047, reciprocity 0.00148; `meander_2g4` 124x108x37, 60,000 steps, 5,737.86 ms,
  5,181.42 MCells/s, 250.00 GB/s, S11 -20.44 dB @ 2.400 GHz, passivity 0.9975).
- Stage 4 openEMS comparison is COMPLETE with real measurements from the portable bundle
  `F:\CopperWaveTools1` (openEMS 0.37.0, CSXCAD 0.7.0, GNU Octave 11.3.0, native
  multithreaded engine 6-9 threads on Ryzen 5 5600; MATLAB R2026b also present).
  `openems_status.json` is `"completed"`; results in
  `benchmarks/results/openems/{microstrip_50ohm_openems.s2p,meander_2g4_openems.s1p}`,
  `benchmarks/results/openems_status.json`, `<board>_b580_vs_openems.{json,csv,md}`, and
  `stage4_summary.{json,csv,md}`. Microstrip: openEMS 93.074 s vs CopperWave 0.9155 s
  = **101.66x speed-up**; RMS |dS21| 0.87 dB (peak 2.05), RMS |dS11| 9.56 dB (peak 38.15,
  deep null bins), passivity CW 1.0047 / EM 0.9999, reciprocity CW 0.00148 / EM 2e-6.
  Meander: openEMS 719.461 s vs CopperWave 5.7379 s = **125.39x speed-up**; RMS |dS11|
  2.93 dB (peak 20.42), resonance CW 2.400 GHz (-20.44 dB) vs openEMS 3.060 GHz (-15.91 dB),
  shift -0.66 GHz explained by conservative 0.25 mm voxel dilation of the physical 0.5 mm
  trace to 1.0 mm; passivity CW 0.9975 / EM 1.0027. Use
  `run_openems.py --tools-dir F:/CopperWaveTools1` to reproduce. Overlay figures:
  `paper/figures/microstrip-sparams.png`, `paper/figures/meander-s11.png` (ASCII +
  mathtext labels; no `?` glyph bugs).
- Stage 5 frame exporter is COMPLETE: `FdtdSolver::run_with_field_capture` (ping-pong
  chunked GPU readback), `wave_render.rs` 2D/3D renderers with symlog/linear scaling,
  pure-Rust `gif` looping writer and `png` poster, ffmpeg VP9/H.264 encoding. Website assets:
  `site/assets/wave-loop.webm` 132,858 B (VP9 yuv420p, 640x640, 30 fps, 6.0 s, 180 frames),
  `site/assets/wave-loop.mp4` 174,582 B (H.264 yuv420p faststart), `site/assets/wave-loop.gif`
  2,060,326 B (180 frames, 16-color fixed palette, infinite loop), `site/assets/wave-poster.png`
  301,772 B; paper 3D still `paper/figures/render-3d.png` (960x540, 120-frame 3D run).
  Website `site/index.html` + `site/style.css` = 19,154 B (<20,000) with `<video>` Fig. 1 and
  zero JS. Rust tests: 89 passing; Python tests: 10 passing.
- Paper skeleton `paper/copperwave.tex` (IEEEtran, 8-10 page target) already has Stages
  1-5 Sections III, V, VI with real numbers, openEMS overlays and 3D render figure; remaining
  `\tbd{...}` hooks are only genuinely missing VNA/future-work items and author metadata.

STAGE 6 DELIVERABLES:
1. Complete `paper/copperwave.tex` into a rigorous 8–10 page IEEEtran two-column paper:
   - Fill every \tbd{...} hook with real measured values and prose pulled from
     benchmarks/results/*.json/csv/md and source code. openEMS measurements ARE available
     (see PROJECT STATE; use 101.66x / 125.39x speed-ups and the measured dS values above).
     Only physical VNA measurements are still missing: keep the VNA section explicitly as a
     roadmap/future-work statement and do not invent VNA numbers. All Stage 1/2/3/4/5 metrics
     that exist must be concrete.
   - Sections: Abstract; I Introduction; II Background/Related Work; III Mathematical
     Formulation (Maxwell, Yee discrete H/E updates, material/PEC handling, stability CFL,
     CPML equations with exact parameters, lumped ports/DFT S-parameters); IV GPU
     Architecture & Memory-Bandwidth Analysis (wgpu/Vulkan execution model, memory layout
     with exact padded dims/alignment/2-bit mask/dynamic uniforms, roofline/traffic model
     formula, copy-kernel or measured ceiling, benchmark methodology and exclusions);
     V KiCad Front-End & Voxelization (parser scope, rasterization rules, validation
     statistics); VI Results (Stage 1 B580 kernel table/plots, CPML overhead/reflection,
     full B580 vs openEMS microstrip & 2.4 GHz meander tables with speed-up and ΔS,
     convergence/passivity); VII Physical VNA Validation Roadmap (fabrication, SOLT/TRL,
     de-embedding, uncertainty, metrics table); VIII Discussion & Limitations; IX
     Conclusion; Reproducibility/Data availability; References.
   - Create real figures (not fbox placeholders): architecture/data-flow diagram (TikZ or
     generated PDF/PNG via script), Stage 1 field slice and/or wave-loop still, scaling /
     roofline plot from real data, S11/S21 overlay and meander plots generated from actual
     result files (scripts under benchmarks/scripts or paper/scripts), and a VNA roadmap
     diagram/table if useful. Use vector formats (PDF/TikZ) where possible, 300 dpi PNG
     otherwise; keep figure files under paper/figures/ and reference them correctly.
   - Verify all equations are mathematically consistent with the implementation
     (coefficients, CFL definition, signs, CPML c/b formulas, S-param a/b definitions,
     effective-traffic model) and all citations are real, complete and consistently
     formatted in the bibliography. Add the verified GPU-FDTD/WebGPU references noted as a
     Stage 1 hook.
   - IEEEtran formatting: no overfull hboxes, no undefined references/citations, balanced
     columns, tables/figures placed sensibly, 8–10 pages (excluding references only if
     needed; target total PDF 8–10 pages).
2. Numbers and reproducibility:
   - Add/execute scripts to regenerate LaTeX tables/macros from `benchmarks/results/`
     JSON so paper numbers cannot drift from measured data. Record git commit (or file
     hashes if no git repo), driver versions, openEMS/octave version and exact commands.
   - Update macros like \StageOneMs etc. to final values; replace preliminary notes.
3. Build + publish:
   - Compile `paper/copperwave.tex` to `paper/copperwave.pdf` (pdflatex/bibtex or
     tectonic); check warnings/log for undefined refs/citations, overfull boxes and page
     count. Copy the PDF to `site/assets/copperwave.pdf`, update site hero/footer links
     from "whitepaper source" to the PDF, and update README with paper link and build
     instructions (including a `paper/Makefile` or `paper/build.ps1`).
   - If no TeX engine can be installed, deliver the exact missing-tool report, ensure the
     source passes a careful syntax/reference audit, and still provide the build script;
     do not pretend a PDF exists.
4. Final answer: page count, compile command/log summary, files changed, list of real
   benchmark/VNA-openEMS numbers used and their sources, remaining limitations and a
   checklist confirming no \tbd{} / [TBD] remains in the compiled paper.
```

---

## Stage 7 - Complete public site (`site/index.html`, `site/style.css`) + deployment checklist

```text
You are a front-end engineer and research communicator completing the CopperWave public
website. Work in F:\CopperWave-master on Windows 11. Do the work now: finalize the static
site with the real Stage 1-6 outputs, validate it locally, and prepare/execute deployment as
far as available credentials allow. The site must stay a stark, zero-framework,
zero-JavaScript research-lab page: no npm, no frameworks, no web fonts, no external
requests, no analytics, and `site/index.html` + `site/style.css` must remain under 20,000
bytes uncompressed.

PROJECT STATE: Stages 1-7 are complete as a validated staging build (89 Rust tests + 10
Python tests). Paper errata are fixed in `paper/copperwave.tex`: the Courant factor is
`S = c_0 dt sqrt(3) / dx`, Fig. 6 planes read z = 8, 16, 24, and double-hyphen CLI flags use
`verbatim`/`-{}-`. The paper is compiled: `paper/copperwave.pdf` is 10 pages / 588,010 bytes
(IEEEtran, generated by `paper/build.ps1` with Tectonic 0.17.0 at
`C:\Users\Alex\AppData\Local\Programs\tectonic\tectonic.exe`),
`site/assets/copperwave.pdf` is the copied PDF, and the hero and footer already link to
`assets/copperwave.pdf`. All measured paper numbers are generated by
`paper/scripts/sync_metrics.py` into `paper/generated_metrics.tex` from
`benchmarks/results/*.json`; `paper/copperwave.tex` has zero `\tbd{}` / `[TBD]` markers
and the compile log has zero undefined references/citations and zero overfull boxes. Key
numbers: Stage 1 85.67 ms / 6,120.2 MCells/s / 295.3 GB/s / 64.8% of 456 GB/s on Intel Arc
B580 (Vulkan driver 101.9261); Stage 2 CPML 174.65 ms / 3,001.9 MCells/s / -73.16 dB peak
reflection / +10.0029 MiB; microstrip 0.9155 s vs openEMS 0.37.0 93.07 s = 101.66x, RMS
dS21 0.87 dB; meander 5.7379 s vs 719.46 s = 125.39x, RMS dS11 2.93 dB, -0.66 GHz shift;
physical VNA measurements remain future work (roadmap only).

Current site state (19,705 bytes total: `index.html` 11,111 B + `style.css` 8,594 B; only
295 B of headroom before the 20,000-byte cap):
- Masthead, hero, stats band, #simulation (looping `<video autoplay muted loop playsinline
  poster="assets/wave-poster.png">` with WebM/MP4/GIF/poster + GIF fallback link),
  #performance table (real Stage 1/2/4/openEMS numbers plus honest -0.66 GHz voxel note),
  #architecture cards, #roadmap (Stages 1-6 "Shipped", Stage 7 "Live"), #reproduce
  (including paper build/sync commands), footer with GitHub/source/PDF links. Zero JS.
- Assets in `site/assets/`: `ez-slice.png` (16,450 B, kept as fallback), `wave-loop.webm`
  (132,858 B, VP9 yuv420p, 640x640, 30 fps, 180 frames, 6.0 s), `wave-loop.mp4` (174,582 B,
  H.264 yuv420p +faststart, 30 fps, 180 frames, 6.0 s), `wave-loop.gif` (2,060,326 B, 180
  frames, 16-color fixed palette, 3 cs delay / 5.4 s playback, infinite loop),
  `wave-poster.png` (301,772 B, 640x640), `copperwave.pdf` (588,010 B, 10 pages).
- `site/index.html` has no blank lines and no leading indentation outside `<pre>`; preserve
  that compact style. Favicon is root `site/favicon.svg` (265 B) with OpenGraph/Twitter meta
  tags pointing to the live `assets/wave-poster.png` URL. Deployment files now exist: `site/.nojekyll`,
  `site/_headers`, `site/robots.txt`, `site/sitemap.xml`, `.github/workflows/pages.yml`,
  `site/DEPLOYMENT.md`. `docs/WEBSITE_BLUEPRINT.md` is the deployment reference. The repo is initialized and pushed to `https://github.com/AdaLEX-dev/CopperWave`
  (`main`, commit cba662da); GitHub Pages is live at
  `https://adalex-dev.github.io/CopperWave/` via the Actions workflow. `gh`, Node.js
  26.15.1 and Wrangler 4.176.0 are installed locally; Cloudflare Wrangler is not
  authenticated (GitHub Pages is the live deployment).

STAGE 7 DELIVERABLES:
1. Final site content and design:
   - Update `site/index.html` and `site/style.css` to showcase the finished project:
     preserve the working looping `<video>` in #simulation (exact WebM/MP4/GIF/poster
     assets above, explicit dimensions and accessible labels), real final benchmark tables
     (Stage 1 B580 + Stage 2 CPML + openEMS comparison with speed-up and dS metrics; only
     real numbers from `benchmarks/results/*.json`), accurate architecture cards/status,
     roadmap marked complete (Stages 1-6 shipped; Stage 7 / VNA validation clearly framed
     as future work), reproducibility commands, and direct links to
     `assets/copperwave.pdf` and the GitHub repository. Remove any remaining
     "Drafting"/"Planned" language that is no longer true.
   - Preserve/refine the design system (paper #f3f0e8, ink #12120f, copper #ad4f16, cyan
     #00637a; serif display, system sans body, monospace metadata; sharp 1px rules;
     numbered sections; copper/cyan diverging field colormap). Verify hero typography,
     table responsiveness, figure/video sizing, focus states, color contrast and no layout
     overflow at 1280, 768 and 390 px.
   - Add a small inline/SVG favicon (`site/favicon.svg`) and lightweight social meta
     tags (`og:title`, `og:description`, `og:image` pointing to an existing asset,
     `twitter:card`) WITHOUT external trackers, web fonts or JS. CRITICAL: only 295 bytes of
     headroom remain; trim existing HTML/CSS if any further addition is needed so
     `index.html` + `style.css` stays strictly < 20,000 bytes uncompressed. Measure exact
     bytes.
2. Static deployment files + workflow:
   - Add `site/.nojekyll` (GitHub Pages branch mode), `site/_headers` (Cloudflare Pages
     cache/security headers: long cache for static assets, short/revalidate HTML/CSS,
     `X-Content-Type-Options: nosniff`, `Referrer-Policy`), `site/robots.txt` and
     `site/sitemap.xml` using the assumed project URL
     `https://github.com/AdaLEX-dev/CopperWave` or the site URL in the repo/readme (note if
     no custom domain is known).
   - Add a GitHub Actions Pages workflow `.github/workflows/pages.yml` (configure-pages,
     upload-pages-artifact with path `site`, deploy-pages) and refresh Cloudflare Pages
     settings/copy step for `site/assets/copperwave.pdf` in `docs/WEBSITE_BLUEPRINT.md`.
   - Write/refresh `site/DEPLOYMENT.md` (or a Deployment section in
     `docs/WEBSITE_BLUEPRINT.md`) with exact commands for Cloudflare Pages (Git integration
     and `wrangler pages deploy site`) and GitHub Pages (Actions and branch alternative),
     custom domain/HTTPS steps, cache purge and post-deploy verification URLs/checks.
3. Local validation (run it):
   - Serve `site/` locally (`python -m http.server 8787 -d site`) and check every internal
     link/asset resolves (200, correct content type), no broken anchors, no external
     requests, HTML tag balance/heading order, images/video have alt/aria and width/height,
     `index.html` + `style.css` < 20,000 bytes, and media sizes within budgets.
   - If a browser/headless tool is available, capture desktop (1280) and mobile (390)
     screenshots and inspect them; fix layout issues. Run Lighthouse if available and record
     scores; otherwise document manual accessibility/performance checks.
   - Run `python -m py_compile` on all benchmark and paper scripts, `cargo test --workspace`,
     `python paper/scripts/sync_metrics.py --check`, `paper/build.ps1` if the paper changes,
     and verify README/paper/site numbers match `benchmarks/results/*.json`.
4. Deployment attempt:
   - Check for a configured git remote and deployment credentials (`gh auth status`,
     `wrangler whoami`, env tokens). If credentials and remote exist and it is safe, deploy;
     otherwise stop at a fully validated staging build and give the user the exact 1-2
     commands to publish once credentials are supplied. Never invent a live URL.
5. Final answer: files changed, final HTML/CSS byte counts, asset inventory with sizes,
   validation evidence (link checks, byte checks, test results, optional screenshots/
   Lighthouse), deployment status (deployed URL vs. blocked on credentials), and remaining
   manual checklist. Do not leave any placeholder links or fake metrics.
```

---

## Stage 8 - CopperWave Studio GUI, public-board live test, demo video, docs and site refresh

```text
You are a senior Rust + graphics/UI engineer and technical writer continuing CopperWave,
the open-source, vendor-agnostic GPU 3D FDTD simulator for KiCad PCBs in pure Rust + WGSL
on wgpu 31 (Vulkan), working in F:\CopperWave-master on Windows 11 (Intel Arc B580 12 GB,
Vulkan 101.9261, Ryzen 5 5600, 16 GB RAM). Stage 7 is complete and live on GitHub Pages
(https://adalex-dev.github.io/CopperWave/, repo https://github.com/AdaLEX-dev/CopperWave,
branch main). Do the work now and finish with verified local data, pushed commits and a
successful live deployment.

USER REQUEST: "We should make the website prettier, and longer. Demo video of us using a
tool on a public, not by us board and live testing it. We should have a GUI, not just a
CLI tool. Document, push, update the paper if necessary, the site, everything."

DELIVERABLES
1. Local GUI: add `copperwave-gui` binary (bin target in copperwave-cli) that embeds a
   vanilla HTML/CSS/JS single-page workbench (`src/gui/`), serves it on 127.0.0.1:7373
   with std::net::TcpListener, and spawns the real release `copperwave` executable for
   S-parameter sweeps and 2D field previews. Zero new Rust crates (reuse serde_json + png),
   loopback only, live log streaming, Touchstone RI parsing, inline SVG |S11|/|S21| chart,
   P6 PPM -> PNG conversion, GIF/poster playback, artifact downloads under
   artifacts/gui/jobs/. Flags: --port, --no-open, --workspace, --cli. Built-in library:
   both benchmark boards + a public third-party board. Unit tests for parsers/board loading.
2. CLI fixes for the public board: place thick-substrate vertical ports on the top-adjacent
   cell beneath F.Cu (layer.z_end.saturating_sub(1)); add `--source-cell X,Y,Z` for soft
   dipoles in board-mode renders (validated: dipole only, interior grid).
3. Public board (must be third-party, properly licensed, documented): use
   Blaze-Pascal/EKA-PiF-MIFA (MIT, author Blazej Chodorowski, file KiCad/AntTest.kicad_pcb,
   pinned commit 044796988d56a6edeaae07ec8f89c4150ba93d83). Copy board + upstream LICENSE
   and README unmodified into examples/public_board/mifa/; add CopperWave-authored
   board.json with ports P1 (107.2, 82.0) mm and P2 (107.2, 76.0) mm on dielectric 1,
   +z, 50 ohm, sweep 1.5-3.5 GHz / 21 pts, cell 0.125 mm, 800 steps x 2, and GUI field
   defaults (1 mm cell, 30 air cells, 10 CPML, 200 steps, 4 GHz, tau 20, dipole at
   65,65,46, slice z=30, 480x480, 10 fps, 1.6 s). Be explicit that the unpopulated Pi
   matching network makes the as-routed 2-port sweep an open-circuit continuity check,
   not an antenna impedance or VNA/HFSS accuracy claim.
4. Scripts + records: benchmarks/scripts/run_public_board.py runs both canonical jobs on
   the release binary and writes benchmarks/results/public_board_mifa.{json,s2p}, logs
   and site/assets/public-mifa-{field.gif,poster.png}; benchmarks/scripts/record_gui_demo.py
   records a real 28 s Playwright/Edge screen capture of the live GUI (pointer highlight +
   captions are visual aids only; launch the browser with --disable-gpu so compositing
   does not slow the Vulkan solver), transcodes WebM/MP4 + poster with ffmpeg, saves
   full-page screenshots and writes benchmarks/results/gui_demo.json. Extend
   test_benchmark_scripts.py with render-log/record/site invariants (13 tests total).
5. Paper: extend sync_metrics.py with Stage 8/Site macros (letters-only names; 301 macros
   total) and add a Stage 8 section + two-panel Studio figure + abstract/contributions/
   discussion/conclusion/reproducibility/acknowledgment updates to paper/copperwave.tex.
   Rebuild via paper/build.ps1 (Tectonic) and copy to site/assets/copperwave.pdf. Keep
   zero undefined references, zero overfull boxes, zero TBD; current result is 12 pages,
   864,759 B, 301 macros.
6. Website (prettier, longer, still zero JS): redesign home `site/index.html` +
   `site/style.css` under 20,000 bytes total (current 19,884 B: 11,647 + 8,237) with the
   embedded 28 s Studio demo video, wave clip, five-row performance table, component cards
   and reproduce block. Add `site/studio.html`, `site/benchmarks.html`, `site/guide.html`
   sharing `site/pages.css` (71,076 B total), embed screenshots/public field GIF/figures,
   update `sitemap.xml` and `_headers`, verify 1280/768/390 px zero overflow, zero console
   errors, all local links/assets 200, one h1 per page, zero <script> tags.
7. Docs: docs/GUI.md, updated README.md, benchmarks/README.md, docs/WEBSITE_BLUEPRINT.md,
   site/DEPLOYMENT.md, examples/public_board/mifa/README.md and this Stage 8 section.
8. Verification, commit, push, deploy: run cargo fmt --all -- --check, cargo clippy
   --workspace --all-targets -- -D warnings, cargo test --workspace (94 pass),
   python benchmarks/scripts/test_benchmark_scripts.py (13 pass), py_compile on all
   scripts, sync_metrics.py --check, paper/build.ps1, local HTTP/Playwright checks; commit
   and push to main; wait for the GitHub Pages workflow to succeed; verify every live page
   and asset returns HTTP 200 and is byte-identical to local. Do not invent URLs, metrics
   or licenses. Wrangler/Cloudflare remains unauthenticated; GitHub Pages is the live host.

FINAL ANSWER: files changed, GUI/public-board metrics, demo asset sizes, paper page/byte
count, site byte totals, test counts, commit hash, live URLs and verification evidence.
```
