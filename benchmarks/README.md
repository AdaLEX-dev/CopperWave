# CopperWave benchmarks

## Stage 1 — B580 kernel runner (available now)

`benchmarks/scripts/run_stage1_bench.py` executes the release CLI several times, parses
the wall-clock, MCells/s and effective-GB/s lines, and writes a JSON record plus a Markdown
summary. It uses only the Python standard library.

```powershell
cargo build --release -p copperwave-cli
python benchmarks/scripts/run_stage1_bench.py --runs 5
```

Outputs:

- `benchmarks/results/stage1_b580.json` — machine-readable samples, min/median/max,
  adapter string, padding/layout figures and effective-traffic model.
- `benchmarks/results/stage1_b580.md` — human-readable table for the paper and site.

The effective-bandwidth metric uses the 48.25 B/cell-step algorithmic traffic model
(`6 fields × 2 × 4 B + 4/16 B` material). It is not a hardware performance counter.

## Stage 2 — B580 CPML runner (available now)

`benchmarks/scripts/run_stage2_bench.py` runs the release CLI with
`--boundary cpml --warmup 16` (500 steps on the default 128×128×64 grid unless extra
arguments override it), parses the CPML configuration, dispatch count, memory breakdown and
timing lines, and derives exact Stage 1 vs Stage 2 device-memory bytes from the parsed
geometry (fields, packed materials, parameter schedule, 24 face-only `psi` slabs and the
6 × 32 × `vec4` coefficient LUTs).

```powershell
cargo build --release -p copperwave-cli
python benchmarks/scripts/run_stage2_bench.py --runs 5
```

Outputs:

- `benchmarks/results/stage2_b580.json` — samples, summary, CPML parameters, exact memory
  accounting and median comparison versus `stage1_b580.json`.
- `benchmarks/results/stage2_b580.md` — human-readable CPML benchmark and VRAM-overhead
  tables.

Stage 2 measured median: 174.653 ms, 3,001.88 MCells/s, 144.84 GB/s effective (31.76 % of
456 GB/s, same 48.25 B/cell-step model), 40,535,552 B (38.6577 MiB) total device memory
(+10,488,832 B / +10.0029 MiB vs Stage 1). The 3D CPML reflection test in
`crates/copperwave-core/tests/gpu_cpml.rs` measures −73.16 dB peak / −83.52 dB late-window
RMS. The effective-bandwidth denominator excludes the extra boundary-slab field/`psi`
traffic, so the CPML figure is conservative relative to total DRAM utilization.

## Stage 3 — KiCad fixtures and board run (available now)

The Stage 3 parser/voxelizer fixtures live in `crates/copperwave-kicad/tests/fixtures/`:

- `microstrip_fixture.kicad_pcb` — 20 × 12 mm two-layer FR-4 board with a 3.06 mm
  50 Ω-class top trace, SMD launch pads, B.Cu ground zone and two stitching vias.
- `complex_fixture.kicad_pcb` — 14 × 10 mm four-layer board with a rounded `Edge.Cuts` arc
  corner, rotated 90°/30° footprints, roundrect/oval/circle pads, through-hole/blind vias,
  arc track, In1.Cu track and a two-island filled In1.Cu zone.

GPU-free inspection and the recorded B580 board run:

```powershell
# Inspect + export material slice only (no Vulkan initialization)
cargo run --release -p copperwave-cli -- --board crates\copperwave-kicad\tests\fixtures\microstrip_fixture.kicad_pcb `
  --boundary cpml --cpml-cells 10 --cell-mm 0.25 --board-margin-cells 4 --voxel-out voxel_slice.ppm --inspect-only

# Full Arc B580 run (500 steps, CPML, exporter for voxel_slice.ppm and ez_slice.ppm)
cargo run --release -p copperwave-cli -- --board crates\copperwave-kicad\tests\fixtures\microstrip_fixture.kicad_pcb `
  --boundary cpml --cpml-cells 10 --cell-mm 0.25 --board-margin-cells 4 --steps 500 --warmup 16 --voxel-out voxel_slice.ppm --out ez_slice.ppm
```

Measured microstrip fixture result (Arc B580, 500 steps, CPML 10 cells, dx = 0.25 mm):
grid 108 × 76 × 36 = 295,488 cells (padded 128 × 78 × 38), board footprint offset
`(14,14,14)` / span `(80,48,8)` cells, 267,964 vacuum / 22,896 FR-4 / 4,628 PEC cells
(1.57 % copper fill), 29.316 ms, 5,039.77 MCells/s, 243.17 GB/s effective (53.33 % of
456 GB/s), 13.41 MiB device memory. The raw CLI log is in `artifacts/microstrip_b580_run.txt`
(local, git-ignored).

Stage 4 built dedicated, port-instrumented benchmark boards under `benchmarks/boards/`
(the `copperwave-kicad` fixtures remain parser/voxelizer regression fixtures). The Stage 4
pipeline reuses `copperwave_kicad::{parse_kicad_pcb, voxelize_board, VoxelOptions,
VoxelReport}` and the board-mode CLI flags.

## Stage 4 - S-parameters, Touchstone and openEMS harness (openEMS completed)

Boards (each has a KiCad 10/11 `.kicad_pcb` and companion `board.json`):

- `benchmarks/boards/microstrip_50ohm/` — 20 × 10 mm four-layer board with a 0.43 mm
  microstrip over an In1.Cu ground across 0.25 mm FR-4, two vertical 50 Ω edge-launch series
  ports (`+z`), 0.1–10 GHz 2-port sweep. At 0.25 mm cells the conservative voxelizer snaps
  the trace to two cells (0.50 mm) and the stackup to 9 z cells (0.25 mm prepreg + 1.25 mm
  effective core). The two ports sit at KiCad `(101.125, 105.125)` and
  `(118.875, 105.125)` mm on `dielectric 1`.
- `benchmarks/boards/meander_2g4/` — 24 × 20 mm four-layer board with a solid In1.Cu ground
  in the lower half, 10 mm ground clearance, a four-arm F.Cu meander monopole, and an
  integrated F.Cu/In1.Cu MIM series capacitor + via for 50 Ω matching at 2.4 GHz. Single
  vertical port at `(212.125, 218.875)` mm on `dielectric 1`; 1–4 GHz sweep.

Scripts (all Python 3 standard library):

- `run_board_bench.py` — runs the release CLI with `--board`, `--port-map`, `--ports`,
  `--excite-port all`, `--touchstone`, `--freq-start-ghz/--freq-stop-ghz/--freq-points`,
  `--steps`, `--frequency-ghz`, `--tau-steps`, saves Touchstone + Ez/material PPMs, parses
  the report, and writes JSON/CSV/Markdown.
- `sparam_io.py` — Touchstone v1.1 1/2-port parser/writer helpers (`RI/MA/DB`, `Hz`–`GHz`).
- `generate_openems.py` — parses the `.kicad_pcb` + `board.json` and generates complete
  openEMS/Octave/MATLAB `.m` models (CSXCAD boxes/cylinders, MIM capacitor plates, isolation
  void, rectilinear mesh, `AddLumpedPort`, `InitFDTD`/`SetBoundaryCond` PML, `RunOpenEMS`,
  `calcPort`, Touchstone export + timing file) under `benchmarks/results/openems/`.
- `run_openems.py` - detects `openEMS` + Octave/MATLAB on PATH, common locations and the
  portable bundle (`--tools-dir F:/CopperWaveTools1` or auto-detected), automatically adds
  `<openEMS>/matlab` to Octave/MATLAB, runs the `.m` models with `--only` / `--force`, captures
  logs/timing, and writes `benchmarks/results/openems_status.json` (`completed` here;
  `pending` with exact commands if tools are missing). Never fabricates openEMS numbers.
- `compare_sparams.py` - RMS/peak |ΔS11| and |ΔS21| in dB, minimum-return-loss shift,
  passivity, reciprocity and wall speed-up; writes `<board>_b580_vs_openems.{json,csv,md}`.
- `export_results.py` - combined `stage4_summary.{json,csv,md}`.
- `plot_sparams.py` - optional matplotlib overlay plots (ASCII + mathtext labels, no broken
  Unicode glyphs) to `paper/figures/{microstrip-sparams,meander-s11}.png`.
- `test_benchmark_scripts.py` - 13 unit tests (Touchstone I/O, analytic deltas, pending
  status, openEMS generator, Stage 8 public-board render-log parser, record/asset
  consistency and zero-JS/byte-budget site invariants).

Run the CopperWave side on the B580:

```powershell
cargo build --release -p copperwave-cli
python benchmarks/scripts/run_board_bench.py --all --runs 3
python benchmarks/scripts/generate_openems.py
python benchmarks/scripts/run_openems.py --tools-dir F:/CopperWaveTools1
python benchmarks/scripts/compare_sparams.py
python benchmarks/scripts/export_results.py
python benchmarks/scripts/plot_sparams.py
python benchmarks/scripts/test_benchmark_scripts.py
python -m py_compile benchmarks\scripts\sparam_io.py benchmarks\scripts\run_board_bench.py benchmarks\scripts\generate_openems.py benchmarks\scripts\run_openems.py benchmarks\scripts\compare_sparams.py benchmarks\scripts\export_results.py benchmarks\scripts\plot_sparams.py benchmarks\scripts\test_benchmark_scripts.py
```

Recorded CopperWave results (median of 3 release runs; Arc B580, Vulkan driver 101.9261):

| Metric | `microstrip_50ohm` | `meander_2g4` |
|---|---:|---:|
| Grid / active cells | 108 × 68 × 37 / 271,728 | 124 × 108 × 37 / 495,504 |
| Padded cells / device memory | 349,440 / 14.37 MiB | 617,760 / 36.08 MiB |
| Excitations × steps | 2 × 8,000 = 16,000 | 1 × 60,000 |
| Wall-clock median | 915.532 ms | 5,737.856 ms |
| Throughput / effective BW | 4,748.77 MCells/s / 229.13 GB/s (50.25 %) | 5,181.42 MCells/s / 250.00 GB/s (54.83 %) |
| S-parameter sanity | S11 dip −33.92 dB @ 2.575 GHz; S11 @ 2.4 GHz −20.83 dB; S21 @ 2.4 GHz −0.05 dB, min −3.76 dB @ 10 GHz; passivity max column 1.0047 PASS; reciprocity max \\|S21−S12\\| 0.00148 PASS | S11 dip −20.44 dB @ 2.400 GHz; passivity max column 0.9975 PASS; reciprocity n/a (1-port) |
| Touchstone | `benchmarks/results/microstrip_50ohm_copperwave_b580.s2p` (101 pts, RI, R 50) | `benchmarks/results/meander_2g4_copperwave_b580.s1p` (151 pts, RI, R 50) |

Artifacts under `benchmarks/results/`:

```text
microstrip_50ohm_copperwave_b580.{json,md,s2p,log,sparams.csv,ez.ppm,voxel.ppm}
meander_2g4_copperwave_b580.{json,md,s1p,log,sparams.csv,ez.ppm,voxel.ppm}
microstrip_50ohm_b580_vs_openems.{json,csv,md}
meander_2g4_b580_vs_openems.{json,csv,md}
openems_status.json, stage4_summary.{json,csv,md}
openems/microstrip_50ohm.m, openems/meander_2g4.m
openems/{microstrip_50ohm_openems.s2p,meander_2g4_openems.s1p}
openems/{microstrip_50ohm_openems.log,meander_2g4_openems.log}
openems/{microstrip_50ohm_openems_timing.txt,meander_2g4_openems_timing.txt}
```

## Stage 5 - wave render assets (B580)

The Stage 5 renderer is built into `copperwave-cli` (`--render-2d/--render-3d`, symlog dB
scaling, fixed-palette pure-Rust GIF, PNG poster, ffmpeg WebM/MP4). The website clip command
and measured capture/raster timings, asset sizes (GIF 2,060,326 B, WebM 132,858 B, MP4
174,582 B, poster 301,772 B) are documented in the repository `README.md`; a 3D multi-slice
still is saved as `paper/figures/render-3d.png`.

**openEMS status: `completed` with real measurements.** The portable bundle at
`F:\CopperWaveTools1` contained openEMS 0.37.0 (CSXCAD 0.7.0), GNU Octave 11.3.0 and MATLAB
R2026b; the Octave runs used the native multithreaded openEMS engine (6-9 threads selected by
openEMS). Both solves reached the -40 dB end criterion: microstrip 239,760 FDTD cells,
8,385-8,729 timesteps per excitation (93.07 s total for 2 excitations); meander 437,760 cells,
110,050 timesteps (719.46 s).

| Metric | `microstrip_50ohm` | `meander_2g4` |
|---|---:|---:|
| openEMS 0.37.0 wall (RunOpenEMS, MT) | 93.074 s | 719.461 s |
| CopperWave B580 median wall | 0.9155 s | 5.7379 s |
| **Speed-up (openEMS / CopperWave)** | **101.66×** | **125.39×** |
| RMS / peak \|ΔS11\| (dB) | 9.56 / 38.15 (null bins) | 2.93 / 20.42 |
| RMS / peak \|ΔS21\| (dB) | 0.87 / 2.05 | n/a |
| Min-\|S11\| bin (CopperWave / openEMS) | 2.575 / 7.030 GHz | 2.400 / 3.060 GHz |
| Passivity max column power | 1.00466 CW / 0.99991 EM (PASS) | 0.99754 CW / 1.00275 EM (PASS) |
| Reciprocity max \|S21-S12\| | 0.00148 CW / 0.000002 EM | n/a |

Interpretation: microstrip insertion loss agrees to 0.87 dB RMS while deep return-loss nulls
differ because their frequencies are mesh-sensitive; the microstrip "resonance shift" metric
is simply the difference of min-|S11| bins for a broadband line. The meander resonance shift
of -0.66 GHz is mainly geometric: CopperWave's conservative 0.25 mm voxelizer dilates the
physical 0.5 mm trace to 1.0 mm, whereas openEMS resolves the physical 0.5 mm trace and
continuous MIM capacitor edges. `run_openems.py` records versions, commands, logs and timing
in `benchmarks/results/openems_status.json` and `openems/<board>_openems.log`; `compare_sparams.py`
writes the real deltas/speed-ups; `plot_sparams.py` regenerates the overlay figures.

Comparison protocol implemented by the scripts:

1. Both solvers use the same physical board geometry and stackup above In1.Cu; CopperWave
   uses its conservative 0.25 mm voxel grid and openEMS uses the physical 0.43/0.50 mm
   trace widths on a 0.25 mm nominal rectilinear mesh with 8-cell PML (differences are
   documented in each `board.json` `openems.port_mapping`).
2. Both solvers use z-directed 50 Ω lumped ports at the same reference planes.
3. CopperWave timing is GPU queue-submit-to-idle for all excitations; openEMS timing wraps
   `RunOpenEMS` for all excitations in the generated `.m` script (the native multithreaded
   engine was used). The comparison JSON records both and notes that this is not a
   like-for-like CPU/GPU power measurement.
4. Accuracy metrics: RMS and peak |ΔS11|/|ΔS21| in dB over the sweep, resonance-frequency
   shift, passivity and reciprocity.
5. Every result records host OS/Python, CLI command, GPU adapter/driver string, board
   metadata, openEMS detection status and output paths.

## Stage 8 - Studio GUI, public-board live test and demo video

Scripts (Python 3 standard library; `record_gui_demo.py` also needs Playwright + ffmpeg):

- `run_public_board.py` - runs the two canonical live jobs on the unmodified public MIT
  board `examples/public_board/mifa/AntTest.kicad_pcb` (Blaze-Pascal/EKA-PiF-MIFA,
  commit `04479698`): the 2-port 1.5-3.5 GHz continuity sweep and the 2D field preview.
  Writes `benchmarks/results/public_board_mifa.{json,s2p}`, `_2port.log`, `_render.log`
  and `site/assets/public-mifa-{field.gif,poster.png}`. The JSON is the source for the
  Stage 8 LaTeX macros.
- `record_gui_demo.py` - starts from a running `copperwave-gui --port 7373 --no-open`
  server, drives real clicks in headless Edge/Chromium with Playwright video capture
  (pointer highlight + caption overlay are visual aids only), transcodes with ffmpeg
  and writes `site/assets/gui-demo.{webm,mp4}`, `gui-demo-poster.png`,
  `gui-{library,sparam,field}.png` plus `benchmarks/results/gui_demo.json`.
- `test_benchmark_scripts.py` - includes Stage 8 log-parser, record/asset and
  zero-JavaScript site invariants (13 tests total).

Measured public-board result on the Intel Arc B580 (Vulkan 101.9261; canonical record
`benchmarks/results/public_board_mifa.json`):

| Metric | Two-port sweep | Field preview |
|---|---:|---:|
| Grid / active cells | 426 x 423 x 43 / 7,748,514 | 130 x 130 x 84 / 1,419,600 |
| Cell / steps / excitations | 0.125 mm / 800 / 2 | 1.0 mm / 200 / 1 dipole |
| Wall time / throughput | 3.2505 s / 3,814.1 MCells/s / 184.0 GB/s (40.36 %) | 93.55 ms GPU capture + 198.46 ms CPU raster |
| Device memory | 264.30 MiB | 105.32 MiB staged readback |
| Outputs | `.s2p` 3,775 B (21 pts, RI, R 50) | 16 frames, GIF 200,999 B, PNG 217,338 B |
| Checks | passivity PASS 0.9998; reciprocity PASS 0.00000 | - |
| Key S-parameters | \|S11\| 0.00 dB; \|S21\| -70.38 dB @ 1.50 GHz to -76.22 dB @ 3.50 GHz | - |

Honest interpretation: the routed MIFA board leaves the Pi matching network
unpopulated, so ports P1/P2 form an open circuit and the near-total reflection /
very high isolation are the expected continuity-check result, not an antenna
impedance or VNA/HFSS accuracy claim. Upstream attribution and license (MIT) are in
`examples/public_board/mifa/README.md` and `LICENSE`; only the test map `board.json`
is CopperWave-authored. GUI demo metadata is in `benchmarks/results/gui_demo.json`
(28.0 s, 1366 x 900, WebM 1,062,731 B, MP4 1,038,668 B, poster 302,690 B).

```powershell
python benchmarks/scripts/run_public_board.py
.\target\release\copperwave-gui.exe --port 7373 --no-open   # separate terminal
python benchmarks/scripts/record_gui_demo.py
cargo test --workspace
```
