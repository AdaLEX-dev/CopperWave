# CopperWave

**Open-source, vendor-agnostic, GPU-accelerated 3D FDTD electromagnetic simulator for KiCad PCBs.**

CopperWave is a pure-Rust + WGSL full-wave solver built on `wgpu` 31 (Vulkan backend).
It targets the Intel Arc B580 (12 GB, 456 GB/s) and any Vulkan 1.2+ GPU — no CUDA, no
proprietary runtimes, no per-seat licence.

> **Status: Stage 8 complete — CopperWave Studio GUI, public-board live test and expanded site live on GitHub Pages.**
> Stage 1 delivered the GPU Yee-grid core and benchmark CLI; Stage 2 added face-only
> Roden-Gedney CFS-CPML and lumped ports; Stage 3 added the zero-dependency
> `copperwave-kicad` parser/voxelizer; Stage 4 added signed x/y/z ports, S-parameter
> extraction, Touchstone v1.1 export, two benchmark boards and a real openEMS 0.37.0
> comparison; Stage 5 added chunked 2D/3D rendering and GIF/WebM/MP4 assets; Stage 6
> completed the IEEEtran whitepaper; Stage 7 published the zero-JS site and fixed paper
> errata; **Stage 8 adds CopperWave Studio** (`copperwave-gui`, a local, loopback-only
> GUI that drives the real CLI with zero new Rust crates), a live test on the unmodified
> public MIT board `Blaze-Pascal/EKA-PiF-MIFA`, a 28 s recorded GUI demo, a 12-page
> whitepaper (`paper/copperwave.pdf`, 864,759 B) and three new zero-JS pages
> (`studio.html`, `benchmarks.html`, `guide.html`; home HTML+CSS 19,884 B).
> **Live:** <https://adalex-dev.github.io/CopperWave/> (repo:
> <https://github.com/AdaLEX-dev/CopperWave>). Physical VNA validation remains future
> lab work; see [`docs/GUI.md`](docs/GUI.md), [`site/DEPLOYMENT.md`](site/DEPLOYMENT.md)
> and [`docs/STAGE_PROMPTS.md`](docs/STAGE_PROMPTS.md).

---

## Measured results on Intel Arc B580

All numbers below are from the target machine — Intel Arc B580, Vulkan driver 101.9261,
Windows 11, AMD Ryzen 5 5600, 16 GB RAM — and are saved under [`benchmarks/results/`](benchmarks/results/).

### Stage 1 — PEC cavity kernel (default CLI behaviour)

| Metric | Value |
|---|---:|
| Grid / timesteps | `128 × 128 × 64` = 1,048,576 active cells; 500 steps (16 warm-up) |
| Cell-updates | 524,288,000 |
| Wall-clock time | **85.67 ms** median of 5 runs (range 83.47–85.74 ms; queue submit → device idle) |
| Throughput | **6,120.2 MCells/s** median (range 6,114.7–6,281.4) |
| Effective bandwidth | **295.3 GB/s** = **64.8 %** of 456 GB/s peak (range 295.0–303.1 GB/s) |
| Effective traffic model | 48.25 B/cell-step (six FP32 fields read + written, 2-bit material) |
| Persistent device memory | 30,046,720 B = **28.65 MiB** |
| Slice exported | Stage 1 PEC `ez_slice.ppm` (mid-plane `Ez`, 128 × 128, binary PPM) |

### Stage 2 — CPML enabled (`--boundary cpml`, 500 steps, default grid)

| Metric | Value |
|---|---:|
| Grid / timesteps | `128 × 128 × 64` = 1,048,576 active cells; 500 steps (16 warm-up) |
| CPML configuration | 10 cells/face, `m = 3`, `R0 = 1e-8`, `κ_max = 5.0`, `α_max = 0.05 S/m`; 24 face-only `psi` slabs |
| Dispatches per step | 14 (base `update_h`, 6 H face slabs, base `update_e`, 6 E face slabs) |
| Wall-clock time | **174.65 ms** median of 5 runs (range 173.99–175.70 ms) |
| Throughput | **3,001.9 MCells/s** median (range 2,984.0–3,013.4) |
| Effective bandwidth | **144.84 GB/s** = **31.76 %** of 456 GB/s peak (same 48.25 B/cell-step model) |
| Persistent device memory | 40,535,552 B = **38.66 MiB** |
| VRAM overhead vs Stage 1 | **+10,488,832 B = +10.0029 MiB (+34.91 %)** |
| 3D CPML reflection | **−73.16 dB peak**, **−83.52 dB late-window RMS** (vs 80³ PEC reference, 8 GHz pulse) |
| Lumped-port Thevenin/Ampere identity | max error **1.6 × 10⁻⁹ A** (driven port), **5.7 × 10⁻¹⁴ A** (matched port) |

**Exact CPML memory accounting**

| Buffer group | Bytes | MiB |
|---|---:|---:|
| Stage 1 (6 FP32 fields, 2-bit materials, 516-slot params) | 30,046,720 | 28.6548 |
| 24 compact face-only `psi` slabs (2,621,440 FP32) | 10,485,760 | 10.0000 |
| Electric + magnetic coefficient LUTs (6 × 32 × `vec4<f32>`) | 3,072 | 0.00293 |
| **Stage 2 CPML total** | **40,535,552** | **38.6577** |
| **Overhead vs Stage 1** | **+10,488,832** | **+10.0029 (+34.91 %)** |

The effective-bandwidth figure is an algorithmic lower-bound model, not a hardware counter:
it counts 48 bytes for reading and writing all six field arrays plus 0.25 bytes for the
2-bit packed material mask. For CPML the face dispatches move additional field and `psi`
data, so 144.8 GB/s is a conservative Stage 1-comparable throughput metric, not total DRAM
utilization. A full-grid `psi` design would need 12 × padded fields = **56.6 MiB**; the
compact face slabs cut that to **10.0 MiB** and keep the main interior passes branch-free.
The CPML wall-time factor vs Stage 1 is 2.04×: about 23 ms comes from the 12 extra
dispatches per step (measured with `N = 1`) and the remainder from boundary-slab field and
`psi` traffic.

Raw data: [`stage1_b580.json`](benchmarks/results/stage1_b580.json),
[`stage1_b580.md`](benchmarks/results/stage1_b580.md),
[`stage2_b580.json`](benchmarks/results/stage2_b580.json),
[`stage2_b580.md`](benchmarks/results/stage2_b580.md).

### Stage 3 — KiCad microstrip fixture on the B580

`crates/copperwave-kicad/tests/fixtures/microstrip_fixture.kicad_pcb` (20 × 12 mm, 2-layer
FR-4, 50 Ω-class 3.06 mm top trace, SMD launch pads, B.Cu ground zone, two stitching vias)
imported with `--boundary cpml --cpml-cells 10 --cell-mm 0.25 --board-margin-cells 4`:

| Metric | Value |
|---|---:|
| Voxel grid (`nx × ny × nz`) | **108 × 76 × 36** = 295,488 active cells (padded 128 × 78 × 38) |
| Board footprint | offset `(14, 14, 14)`, span `(80, 48, 8)` cells; 4 air + 10 CPML-margin cells on every side |
| Stackup z ranges | F.Cu `[21..22]` (1 cell) · dielectric `[15..21]` (6 cells) · B.Cu `[14..15]` (1 cell) |
| Voxel counts | vacuum 267,964 · FR-4 22,896 · PEC 4,628 (copper fill 1.57 %) |
| Timesteps | 500 (16 warm-up), 147,744,000 cell-updates |
| Wall-clock time | **29.32 ms** (queue submit → device idle) |
| Throughput | **5,039.77 MCells/s** |
| Effective bandwidth | **243.17 GB/s** = **53.33 %** of 456 GB/s peak (same 48.25 B/cell-step model) |
| Device memory | **13.41 MiB** (6 × 1.45 MiB fields + 72.1 KiB materials + 4.53 MiB CPML psi + 3.0 KiB LUT + 129 KiB params) |
| Exports | `voxel_slice.ppm` (z=21, F.Cu, 108 × 76) and `ez_slice.ppm` (mid-plane z=18, 108 × 76) |

Warnings reported for the fixture: 2 copper layers are thinner than the 0.25 mm cell; each
is conservatively snapped to one z cell. The 4-layer `complex_fixture.kicad_pcb` (rotated
90°/30° footprints, rounded `Edge.Cuts` arc corner, roundrect/oval/circle pads, through-hole
+ blind vias, arc track, In1.Cu track and two-island filled zone) voxelizes at 0.25 mm with
air margin 4 and the default PEC boundary (CPML margin 0) to 64 × 48 × 17 with 36,397
vacuum / 14,775 FR-4 / 1,052 PEC cells and emits explicit warnings
for its 0.20 mm prepreg gap, three snapped copper layers and one unresolved drill hole.

### Stage 4 — two-port S-parameters, Touchstone and benchmark boards

Two KiCad 10/11 benchmark boards under [`benchmarks/boards/`](benchmarks/boards/) run end to end
on the B580 with `--port-map` + `--touchstone`; both use 0.25 mm Yee cells, 10 CPML cells and
4 air cells. Median of 3 release runs each:

| Metric | `microstrip_50ohm` (2-port) | `meander_2g4` (1-port) |
|---|---:|---:|
| Board | 20 × 10 mm, 4-layer, 0.43 mm trace over In1.Cu / 0.25 mm FR-4, vertical ports | 24 × 20 mm, 4-layer, four-arm meander + integrated MIM series capacitor |
| Voxel grid (`nx × ny × nz`) | **108 × 68 × 37** = 271,728 active cells (padded 128 × 70 × 39) | **124 × 108 × 37** = 495,504 active cells (padded 144 × 110 × 39) |
| Board footprint | offset `(14, 14, 14)`, span `(80, 40, 9)` | offset `(14, 14, 14)`, span `(96, 80, 9)` |
| Voxel counts (vacuum / FR-4 / PEC) | 248,944 / 19,184 / 3,600 (1.32 % fill) | 440,901 / 50,055 / 4,548 (0.92 % fill) |
| Excitations × steps | 2 × 8,000 = 16,000 steps (4.348 × 10⁹ cell-updates) | 1 × 60,000 = 60,000 steps (2.973 × 10¹⁰ cell-updates) |
| Wall-clock time (median) | **915.53 ms** (0.916 s) | **5737.86 ms** (5.738 s) |
| Throughput (median) | **4,748.77 MCells/s** | **5,181.42 MCells/s** |
| Effective bandwidth (median) | **229.13 GB/s = 50.25 %** of 456 GB/s | **250.00 GB/s = 54.83 %** of 456 GB/s |
| Device memory | **14.37 MiB** | **36.08 MiB** |
| Touchstone export | `microstrip_50ohm_copperwave_b580.s2p` (101 points, 0.1–10 GHz, `RI`, R 50) | `meander_2g4_copperwave_b580.s1p` (151 points, 1–4 GHz, `RI`, R 50) |
| Sanity | S11 dip **−33.92 dB @ 2.575 GHz**; S11 @ 2.4 GHz −20.83 dB; S21 @ 2.4 GHz −0.05 dB, band min −3.76 dB @ 10 GHz; max column power 1.0047 (PASS); max \|S21−S12\| 0.00148 (PASS) | S11 dip **−20.44 dB @ 2.400 GHz**; max column power 0.9975 (PASS); reciprocity n/a (1-port) |

#### Head-to-head openEMS 0.37.0 comparison (Ryzen 5 5600)

The generated openEMS/Octave models were executed with the portable bundle at
`F:\CopperWaveTools1` (openEMS 0.37.0, CSXCAD 0.7.0, GNU Octave 11.3.0; the native
multithreaded engine selected 6-9 threads; MATLAB R2026b was also present). Both openEMS
solves ran to the -40 dB end criterion (microstrip 239,760 cells, 8,385-8,729 steps per
excitation; meander 437,760 cells, 110,050 steps). `openems_status.json` records
`"openems_status": "completed"`.

| Metric | `microstrip_50ohm` | `meander_2g4` |
|---|---:|---:|
| CopperWave B580 wall (median) | 0.9155 s | 5.7379 s |
| openEMS 0.37.0 CPU wall (6-9 threads) | 93.07 s | 719.46 s |
| **Speed-up (openEMS / CopperWave)** | **101.7×** | **125.4×** |
| RMS \|ΔS11\| / peak | 9.56 dB / 38.15 dB (deep null bins differ) | **2.93 dB** / 20.42 dB |
| RMS \|ΔS21\| / peak | **0.87 dB** / 2.05 dB | n/a (1-port) |
| Minimum-return-loss bin | CW 2.575 GHz vs openEMS 7.030 GHz | CW 2.400 GHz vs openEMS 3.060 GHz |
| Passivity max column power | CW 1.0047 / openEMS 0.9999 (both PASS) | CW 0.9975 / openEMS 1.0027 (both PASS) |
| Reciprocity max \|S21-S12\| | CW 0.00148 / openEMS 0.000002 | n/a |

The microstrip insertion loss agrees closely (0.87 dB RMS); return-loss null frequencies
are mesh-sensitive. The meander resonance shifts by -0.66 GHz because CopperWave's
conservative 0.25 mm voxelizer dilates the physical 0.5 mm meander trace to 1.0 mm, while
openEMS resolves the physical 0.5 mm trace and continuous MIM capacitor edges. Overlay plots
are `paper/figures/microstrip-sparams.png` and `paper/figures/meander-s11.png` (generated by
`benchmarks/scripts/plot_sparams.py`).

```powershell
python benchmarks/scripts/generate_openems.py
python benchmarks/scripts/run_openems.py --tools-dir F:/CopperWaveTools1
python benchmarks/scripts/compare_sparams.py
python benchmarks/scripts/export_results.py
python benchmarks/scripts/plot_sparams.py
```

Full Stage 4 records: [`stage4_summary.md`](benchmarks/results/stage4_summary.md),
[`stage4_summary.json`](benchmarks/results/stage4_summary.json),
[`microstrip_50ohm_b580_vs_openems.md`](benchmarks/results/microstrip_50ohm_b580_vs_openems.md),
[`meander_2g4_b580_vs_openems.md`](benchmarks/results/meander_2g4_b580_vs_openems.md).

### Stage 5 — chunked wave-propagation render exporter

The Stage 5 render mode runs the CPML solver (dipole or lumped port, including imported
KiCad boards) and captures the selected field buffer in chunks using two ping-pong GPU
staging buffers: while chunk `k` is submitted, chunk `k-1` is mapped and delivered in order,
with no per-step host synchronization. Benchmark timing (`run_range`) is untouched.

- **Views:** 2D x-y slice (default 640×640, bilinear field sampling, optional top-copper
  overlay from the imported board, compact built-in 5×7 bitmap labels/colorbar/ticks) and 3D
  orthographic 3-plane multi-slice (default 960×540, depth-dimmed alpha compositing).
- **Color scaling:** default `--scale symlog` maps signed field magnitude over -40 dB to 0 dB
  relative to the clip maximum, keeping weak outward ripples vivid instead of letting the hot
  source pixel crush the frame; `--scale linear` uses a fixed clamp (25 % of the clip maximum)
  into the same copper/cyan diverging palette. Stage 1/2 PPM export is unchanged.
- **Encoding:** pure-Rust `gif` 0.13 looping GIF writer with a fixed global 16-color
  copper/cyan palette, 5-bit RGB nearest-palette lookup and NETSCAPE2.0 infinite loop;
  `png` 0.17 poster writer; ffmpeg VP9 WebM and H.264 MP4 (`yuv420p`, `+faststart`, no audio)
  with automatic CRF retry to meet website budgets, or a ready-to-run ffmpeg command when
  ffmpeg is missing. These two crates are only in `copperwave-cli` (exporter path).
- **Website clip (128×128×64 CPML dipole):** 540 steps, stride 3, 180 frames at 30 fps
  (6.0 s), 640×640, slice `z = 16`, `--scale symlog`. B580 capture 296.8 ms (848.36 MiB
  staging copies) + CPU raster 4.04 s. Assets in `site/assets/`: `wave-loop.gif`
  **2,060,326 B** (≤2.5 MB), `wave-loop.webm` **132,858 B** (≤1.5 MB, VP9 yuv420p),
  `wave-loop.mp4` **174,582 B** (≤2.5 MB, H.264 yuv420p faststart), `wave-poster.png`
  **301,772 B** (640×640 peak-energy frame). A 960×540 3D multi-slice test (120 frames,
  360 steps) captured in 273 ms and rasterized in 2.97 s; poster still in
  `paper/figures/render-3d.png`.

```powershell
# GPU-free/CPML 2D website clip with GIF + WebM + MP4 + PNG poster
.\target\release\copperwave.exe --render-2d artifacts\wave_frames `
  --grid 128x128x64 --steps 540 --warmup 16 --boundary cpml --cpml-cells 10 `
  --fps 30 --clip-seconds 6.0 --width 640 --height 640 --scale symlog `
  --gif site\assets\wave-loop.gif --webm site\assets\wave-loop.webm `
  --mp4 site\assets\wave-loop.mp4 --poster site\assets\wave-poster.png

# 3D multi-slice view
.\target\release\copperwave.exe --render-3d artifacts\wave_frames_3d `
  --grid 128x128x64 --steps 360 --fps 30 --clip-seconds 4.0 `
  --width 960 --height 540 --scale symlog --poster artifacts\poster3d.png
```

Render-related CLI flags: `--render-2d DIR`, `--render-3d DIR`, `--fps`, `--width`,
`--height`, `--frames-dir`, `--gif`, `--webm`, `--mp4`, `--poster`, `--scale linear|symlog`,
`--clip-seconds`, `--duration-steps`, `--field ex|ey|ez`, `--ffmpeg`. Render mode defaults
to CPML when `--boundary` is omitted; non-render mode still defaults to PEC.

### Stage 8 — CopperWave Studio GUI, public third-party board and demo

**CopperWave Studio** (`crates/copperwave-cli/src/bin/copperwave-gui.rs` plus embedded
`src/gui/{index.html,style.css,app.js}`) is a local, loopback-only (`127.0.0.1:7373`)
HTTP workbench that launches the sibling `copperwave` executable for every run. It
embeds its single-page UI with `include_str!`, adds no crates beyond the CLI's existing
`serde_json` + `png`, streams solver stdout/stderr into a live log, parses summary lines
and RI Touchstone data into metric cards and an inline SVG |S11|/|S21| chart, converts P6
PPM slices to PNG, and exposes Touchstone, PNG, GIF, poster, port-map and log artifacts.
Flags: `--port`, `--no-open`, `--workspace`, `--cli`. See [`docs/GUI.md`](docs/GUI.md).

**Public board (not CopperWave-designed):** [`Blaze-Pascal/EKA-PiF-MIFA`](https://github.com/Blaze-Pascal/EKA-PiF-MIFA),
MIT license, author Blazej Chodorowski, upstream `KiCad/AntTest.kicad_pcb` at pinned
commit `044796988d56a6edeaae07ec8f89c4150ba93d83`, copied unmodified with its
upstream `LICENSE`/`README.md` into [`examples/public_board/mifa/`](examples/public_board/mifa/).
Only the test map `board.json` (ports P1/P2 and GUI defaults) is CopperWave-authored.
The board is 49.7 × 49.3 mm, two-layer, 1.6 mm FR-4 (default stackup; no explicit stackup
block upstream). Ports P1 `(107.2, 82.0)` mm and P2 `(107.2, 76.0)` mm straddle the
unpopulated Pi matching network, making the as-routed sweep an **open-circuit continuity
check** — not an antenna impedance or VNA/HFSS accuracy claim.

| Metric (Intel Arc B580, Vulkan 101.9261) | Two-port sweep | Field preview |
|---|---:|---:|
| Grid / active cells | 426 × 423 × 43 / 7,748,514 | 130 × 130 × 84 / 1,419,600 |
| Cell / steps / excitations | 0.125 mm / 800 / 2 | 1.0 mm / 200 / 1 soft dipole at (65,65,46) |
| Wall time / throughput | 3.2505 s / 3,814.1 MCells/s | 93.55 ms GPU capture + 198.46 ms CPU raster |
| Effective bandwidth / memory | 184.0 GB/s (40.36 % of 456 GB/s) / 264.30 MiB | 105.32 MiB staged readback |
| Key outputs | 21-pt RI `.s2p` 3,775 B; \|S11\| 0.00 dB; \|S21\| −70.38 dB @ 1.50 GHz to −76.22 dB @ 3.50 GHz | 16 frames @ 10 fps, 480 × 480; GIF 200,999 B; poster 217,338 B |
| Checks | passivity PASS 0.9998; reciprocity PASS 0.00000 | 200-step 2D Ez slice, z = 30 |

Source changes: board-port resolution now places vertical ports on the top-adjacent cell
beneath F.Cu for thick substrates (`layer.z_end.saturating_sub(1)`), and the CLI gained
`--source-cell X,Y,Z` for soft dipoles in board-mode renders. Records and assets:
[`benchmarks/results/public_board_mifa.json`](benchmarks/results/public_board_mifa.json),
`public_board_mifa.s2p`, `public_board_mifa_2port.log`, `public_board_mifa_render.log`,
`site/assets/public-mifa-field.gif` (200,999 B), `site/assets/public-mifa-poster.png`
(217,338 B), and `benchmarks/results/gui_demo.json`. The 28 s live GUI demo (Playwright
real clicks with pointer/caption overlay only; every displayed number produced live)
is published as `site/assets/gui-demo.webm` (1,062,731 B, VP9), `gui-demo.mp4`
(1,038,668 B, H.264), `gui-demo-poster.png` (302,690 B) plus full-page screenshots
`gui-{library,sparam,field}.png`.

Website: zero-JS four-page static site — `site/index.html` 11,647 B + `site/style.css`
8,237 B = **19,884 B** (< 20,000 B, 116 B headroom) with the demo video and public-board
results, plus `studio.html` (17,671 B), `benchmarks.html` (22,095 B), `guide.html`
(25,434 B) and shared `pages.css` (5,876 B) = 71,076 B (90,960 B across all HTML/CSS).
The paper now has a Stage 8 section and two-panel Studio figure: **12 pages, 864,759 B**,
301 synchronized macros, zero undefined/overfull/TBD. Tests: **94 Rust** (18 CLI unit, 5
GUI unit, 5 GPU-free CLI board, 2 render integration, 35 core unit, 2 Stage 1 GPU, 2 CPML,
3 port, 22 KiCad) and **13 Python** tests pass.

```powershell
# build CLI + Studio GUI, run the local workbench (auto-opens browser; --no-open for tests)
cargo build --release -p copperwave-cli --bins
.\target\release\copperwave-gui.exe

# live public-board jobs -> JSON + Touchstone + logs + site field GIF/poster
python benchmarks/scripts/run_public_board.py

# regenerate the 28 s GUI demo video + screenshots (GUI running with --no-open;
# needs Python Playwright + Edge/Chromium + ffmpeg)
python benchmarks/scripts/record_gui_demo.py
```

---

## Quick start

Requirements: Rust 1.87+ (edition 2024), a Vulkan 1.2+ GPU with current drivers.

```powershell
# Build CLI + local Studio GUI (add --bins)
cargo build --release -p copperwave-cli --bins

# Launch CopperWave Studio on 127.0.0.1:7373 (opens the browser)
.\target\release\copperwave-gui.exe

# Stage 1 default: PEC + center dipole, 500 steps, exports ez_slice.ppm
.\target\release\copperwave.exe

# Stage 2 CPML benchmark (same grid/steps/source, rigid walls replaced by CPML)
.\target\release\copperwave.exe --boundary cpml --out cpml_slice.ppm

# Fresh CPML propagation demo: short broadband pulse, clean outward ring at step 160
.\target\release\copperwave.exe --boundary cpml --steps 160 `
  --frequency-ghz 8.0 --tau-steps 20.0 --out ez_slice.ppm

# Lumped 50-ohm port demo: CPML + Thevenin Ez gap, V/I CSV readback
.\target\release\copperwave.exe --boundary cpml --source lumped `
  --steps 500 --port-out port_waveform.csv --out lumped_slice.ppm

# Stage 3 GPU-free board inspection: parse, voxelize, print VoxelReport, write material PPM
.\target\release\copperwave.exe `
  --board crates\copperwave-kicad\tests\fixtures\microstrip_fixture.kicad_pcb `
  --boundary cpml --cpml-cells 10 --cell-mm 0.25 --board-margin-cells 4 `
  --voxel-out voxel_slice.ppm --inspect-only

# Stage 3 board simulation on the B580 (grid derived from voxelization)
.\target\release\copperwave.exe `
  --board crates\copperwave-kicad\tests\fixtures\microstrip_fixture.kicad_pcb `
  --boundary cpml --cpml-cells 10 --cell-mm 0.25 --board-margin-cells 4 `
  --steps 500 --warmup 16 --voxel-out voxel_slice.ppm --out ez_slice.ppm

# Stage 4 GPU-free port-map inspection (resolves P1/P2 cells, no Vulkan)
.\target\release\copperwave.exe `
  --board benchmarks\boards\microstrip_50ohm\microstrip_50ohm.kicad_pcb `
  --port-map benchmarks\boards\microstrip_50ohm\board.json --ports 2 `
  --boundary cpml --cpml-cells 10 --cell-mm 0.25 --board-margin-cells 4 `
  --voxel-out bench_voxel.ppm --inspect-only

# Stage 4 benchmark boards end to end: Touchstone .s2p/.s1p + JSON/CSV/MD results
python benchmarks/scripts/run_board_bench.py --all --runs 3

# openEMS head-to-head run using the portable bundle
python benchmarks/scripts/generate_openems.py
python benchmarks/scripts/run_openems.py --tools-dir F:/CopperWaveTools1
python benchmarks/scripts/compare_sparams.py
python benchmarks/scripts/export_results.py
python benchmarks/scripts/plot_sparams.py

# Tests (unit + GPU reference + CPML + ports + KiCad + S-params/Touchstone)
cargo test --workspace

# Five-run benchmarks -> JSON + Markdown summaries
python benchmarks/scripts/run_stage1_bench.py --runs 5
python benchmarks/scripts/run_stage2_bench.py --runs 5
```

The CLI prints adapter, boundary, padded layout, device-memory breakdown, discretization,
FFT diagnostic of the source pulse, dispatch count, wall-clock time, MCells/s, effective
GB/s (% of 456 GB/s), port summary (when active), slice statistics and the output path.
`ez_slice.ppm` is a binary P6 image; any image viewer or Python/ImageMagick can convert it
to PNG. The repository root currently holds the Stage 3 microstrip B580 outputs:
`voxel_slice.ppm` (F.Cu material slice at z=21) and `ez_slice.ppm` (mid-plane Ez at z=18).
The Stage 1 PEC cavity slice and Stage 2 CPML ring snapshot are kept locally under
`artifacts/` (`ez_slice_stage1_pec.ppm`, `ez_slice_stage2_cpml_ring.ppm`,
`ez_slice_cpml_preview.png`).

### CLI flags

| Flag | Default | Meaning |
|---|---|---|
| `--grid NXxNYxNZ` | `128x128x64` | Interior Yee grid dimensions |
| `--steps N` / `--warmup N` | `500` / `16` | Timed steps / zero-source warm-up steps |
| `--dx-mm`, `--courant` | `1.0`, `0.95` | Uniform cell size and `S = c0·dt/dx` |
| `--boundary pec\|cpml` | `pec` | Rigid Stage 1 cavity or Stage 2 CPML |
| `--cpml-cells`, `--cpml-order`, `--cpml-r0`, `--cpml-kappa-max`, `--cpml-alpha-max` | `10`, `3`, `1e-8`, `5.0`, `0.05` | CPML thickness and grading parameters |
| `--source dipole\|lumped` | `dipole` | Center soft `Ez` dipole or lumped `Ez` gap port |
| `--port-cell X,Y,Z` | grid center | Lumped-port gap cell (must be inside the physical core) |
| `--source-cell X,Y,Z` | interior center | Soft-dipole cell for board-mode render runs (only with `--source dipole`; must be an interior grid cell) |
| `--port-z-ohm` | `50.0` | Lumped-port series / reference impedance |
| `--port-out FILE` | none | Optional CSV export of `step,time_ps,source_voltage_v,voltage_v,current_a` |
| `--frequency-ghz`, `--tau-steps`, `--amplitude` | `6.0`, `60.0`, `1.0` | Gaussian-modulated source (`V/m` dipole, `V` Thevenin port) |
| `--out FILE` | `ez_slice.ppm` | Mid-plane `Ez` PPM slice output |
| `--board FILE.kicad_pcb` | none | Stage 3 KiCad board import; grid dimensions derive from voxelization (`--grid` is ignored) |
| `--cell-mm F` | `0.5` | Voxel cell size in mm; also the solver `dx` in board mode |
| `--board-margin-cells N` | `4` | Air cells between board bbox and the reserved CPML core margin (≥ 1) |
| `--slice-z N` | top copper layer | Material-slice z index (interior grid); invalid values are rejected |
| `--voxel-out FILE` | `voxel_slice.ppm` | Material-slice P6 export path in board mode |
| `--inspect-only` | off | Board dry run: print `VoxelReport`, write material slice, exit without initializing Vulkan |
| `--port-map FILE.json` | none | Stage 4 companion port map (KiCad xy, stackup layer, signed orientation, Z0, transverse `gap_cells`) |
| `--port-cells "X,Y,Z;X,Y,Z"` | none | Explicit interior port cells for S-parameter mode (alternative to `--port-map`; requires `--board`) |
| `--port-axes "+x,-x"` | all `+z` | Signed orientations matching `--port-cells` |
| `--ports N` | `2` | Number of ports in S-parameter mode (1–16; `.s2p` for 2, `.s1p` for 1) |
| `--excite-port all\|K` | `all` | Run every port excitation for a full S-matrix, or one 1-based port for a single column (`--touchstone` requires `all`) |
| `--touchstone FILE` | none | Write Touchstone v1.1 `.s2p`/`.s1p` (requires `--port-map` or `--port-cells`) |
| `--touchstone-format ri\|db\|ma` | `ri` | Touchstone data format; rows are ascending `GHz`, two-port order `S11 S21 S12 S22` |
| `--freq-start-ghz`, `--freq-stop-ghz`, `--freq-points` | `0.1`, `10.0`, `101` | Linear S-parameter frequency grid |
| `--board-margin-cells` / `gap_cells` | `4` / `1` | Air margin; `gap_cells` in `board.json` clears a full transverse port strip when needed |

For vertical ports the `layer` field names the dielectric gap layer (`dielectric 1`);
thick-substrate boards place the port on the top-adjacent cell beneath F.Cu
(`layer.z_end - 1`), so a 1.6 mm FR-4 board resolves P1/P2 inside `dielectric 1` rather
than down at B.Cu. `--source-cell` is validated against the interior grid and rejected
for non-dipole sources. Binary targets: `copperwave` (solver CLI) and `copperwave-gui`
(Studio workbench).

Defaults (`--boundary pec --source dipole`, no `--board`) reproduce the exact Stage 1 PEC
benchmark physics and device-memory footprint. `FdtdSolver::upload_params` fills the
schedule-owned fields (`cpml_cells`, `time_slot`, `dx_m`) automatically. In board mode the
voxelizer reserves `cpml_cells` (when `--boundary cpml`) plus `--board-margin-cells` on
every side, so board copper/FR-4 never touches the CPML slabs; `--board` without
`--inspect-only` exports both the material slice and `ez_slice.ppm`.

---

## Repository layout

```text
CopperWave/
├── Cargo.toml                     # workspace, shared profiles, CLI deps
├── Cargo.lock
├── README.md
├── LICENSE-MIT / LICENSE-APACHE
├── ez_slice.ppm                   # Stage 3 microstrip B580 Ez slice (git-ignored)
├── voxel_slice.ppm                # Stage 3 microstrip F.Cu material slice (git-ignored)
├── crates/
│   ├── copperwave-core/           # GPU Yee solver, WGSL kernels, CPML, lumped ports
│   │   ├── Cargo.toml
│   │   ├── src/
│   │   │   ├── lib.rs             # public API re-exports
│   │   │   ├── constants.rs       # c0, eps0, mu0, B580 peak BW, traffic model, halos
│   │   │   ├── error.rs           # CoreError
│   │   │   ├── grid.rs            # padded/aligned Yee grid geometry
│   │   │   ├── material.rs        # vacuum / FR-4 / PEC, 16×2-bit packing
│   │   │   ├── params.rs          # 96-byte uniform block, dynamic-offset schedule
│   │   │   ├── cpml.rs            # BoundaryCondition, CpmlConfig, LUTs, psi layout
│   │   │   ├── port.rs            # PortConfig, PortOrientation, PortTable, PortSeries
│   │   │   ├── sparam.rs          # ExcitationRun, phasor DFT, SParameterResult
│   │   │   ├── signal.rs          # Gaussian-modulated dipole + rustfft diagnostic
│   │   │   ├── render.rs          # mid-plane extraction + PPM writer
│   │   │   ├── gpu.rs             # Vulkan wgpu 31 context
│   │   │   ├── fdtd.rs            # buffers, pipelines, CPML/port stepping, timing, readback
│   │   │   └── shaders/
│   │   │       ├── fdtd.wgsl      # clean update_h/update_e + 12 CPML face kernels
│   │   │       └── port.wgsl      # lumped-port Thevenin update + V/I recording
│   │   └── tests/
│   │       ├── gpu_fdtd.rs        # Stage 1 GPU-vs-CPU reference + PEC/FR-4/wall checks
│   │       ├── gpu_cpml.rs        # Stage 2 CPML GPU-vs-CPU reference + 3D reflection test
│   │       └── gpu_port.rs        # z + oriented x/y/z ports, Thevenin/Ampere identity, decay
│   ├── copperwave-kicad/          # Stage 3: zero-dependency .kicad_pcb parser + voxelizer
│   │   ├── Cargo.toml             # only path dep: copperwave-core
│   │   ├── README.md
│   │   ├── src/
│   │   │   ├── lib.rs             # public API + coordinate mapping docs
│   │   │   ├── error.rs           # KicadError
│   │   │   ├── sexpr.rs           # span/line/column S-expression parser
│   │   │   ├── board.rs           # typed KiCad 10/11 board model + parser
│   │   │   ├── geometry.rs        # rotation, polygons, arcs, pads, track caps
│   │   │   └── voxel.rs           # conservative 3D voxelizer + material PPM
│   │   └── tests/fixtures/
│   │       ├── microstrip_fixture.kicad_pcb
│   │       └── complex_fixture.kicad_pcb
│   └── copperwave-cli/
│       ├── Cargo.toml             # adds gif 0.13 + png 0.17 in exporter path only
│       ├── src/main.rs            # `copperwave` binary (Stages 1–5, 8: board import, S-params, render, --source-cell)
│       ├── src/bin/copperwave-gui.rs # Stage 8 Studio server (loopback HTTP, jobs, parsers, unit tests)
│       ├── src/gui/               # embedded Studio UI: index.html, style.css, app.js
│       ├── src/touchstone.rs      # Touchstone v1.1 RI/DB/MA writer + round-trip tests
│       ├── src/wave_render.rs     # 2D/3D renderers, symlog colormap, GIF/PNG/ffmpeg, tests
│       └── tests/
│           ├── board_cli.rs       # GPU-free inspect-only/port-map/CLI validation tests
│           └── render_cli.rs      # Stage 5 GPU 2D/3D render integration tests
├── benchmarks/
│   ├── README.md
│   ├── boards/
│   │   ├── microstrip_50ohm/      # .kicad_pcb + board.json (2-port, 0.1–10 GHz)
│   │   └── meander_2g4/            # .kicad_pcb + board.json (1-port, 1–4 GHz)
│   ├── scripts/
│   │   ├── run_stage1_bench.py    # Stage 1 5-run benchmark
│   │   ├── run_stage2_bench.py    # Stage 2 CPML 5-run benchmark + exact memory diff
│   │   ├── run_board_bench.py     # Stage 4 CopperWave board runs -> .s2p/.s1p + JSON/CSV/MD
│   │   ├── run_public_board.py    # Stage 8 public MIFA board jobs -> JSON/Touchstone/logs/GIF/poster
│   │   ├── record_gui_demo.py     # Stage 8 Playwright GUI recording -> WebM/MP4/poster/screenshots + JSON
│   │   ├── sparam_io.py           # Touchstone parser/writer helpers
│   │   ├── generate_openems.py    # KiCad board -> openEMS/Octave .m scripts
│   │   ├── run_openems.py         # detect/run openEMS (+ --tools-dir, auto matlab path, merge results)
│   │   ├── compare_sparams.py     # ΔS11/ΔS21, resonance shift, passivity, speed-up
│   │   ├── export_results.py      # combined Stage 4 JSON/CSV/Markdown summary
│   │   ├── plot_sparams.py        # CopperWave vs openEMS overlay figures (ASCII + mathtext)
│   │   └── test_benchmark_scripts.py
│   └── results/
│       ├── stage1_b580.{json,md}, stage2_b580.{json,md}
│       ├── cpml_reflection.json, gpu_port_validation.json, stage5_render.json
│       ├── microstrip_50ohm_copperwave_b580.{json,md,s2p,log}
│       ├── meander_2g4_copperwave_b580.{json,md,s1p,log}, meander_convergence.json
│       ├── microstrip_50ohm_b580_vs_openems.{json,csv,md}
│       ├── meander_2g4_b580_vs_openems.{json,csv,md}
│       ├── openems_status.json, stage4_summary.{json,csv,md}
│       ├── public_board_mifa.json, public_board_mifa.s2p, public_board_mifa_{2port,render}.log
│       ├── gui_demo.json          # Stage 8 demo video/screenshot metadata
│       └── openems/{*.m, *_openems.{s1p,s2p,log}, *_openems_timing.txt}
├── examples/public_board/mifa/    # unmodified public MIT board Blaze-Pascal/EKA-PiF-MIFA + LICENSE, upstream README, CopperWave board.json
├── paper/
│   ├── copperwave.tex             # 12-page IEEEtran whitepaper (Stage 8)
│   ├── copperwave.pdf             # compiled 12-page PDF, 864,759 B (Tectonic 0.17.0)
│   ├── build.ps1                  # sync metrics + compile PDF + copy to site/assets
│   ├── generated_metrics.tex      # auto-generated from benchmarks/results/*.json
│   ├── scripts/
│   │   ├── sync_metrics.py        # JSON -> LaTeX macros (--check for drift)
│   │   └── plot_paper_figures.py  # architecture.pdf + roofline.pdf from JSON
│   └── figures/
│       ├── architecture.{pdf,png} # Stage 6 end-to-end data-flow diagram
│       ├── roofline.{pdf,png}     # Stage 6 bandwidth roofline + peak share
│       ├── cpml-ring.png          # Stage 2 CPML outward-wave slice
│       ├── voxel-slice.png        # Stage 3 complex-fixture In1.Cu material slice
│       ├── microstrip-sparams.png # Stage 4 B580 vs openEMS microstrip overlay
│       ├── meander-s11.png        # Stage 4 B580 vs openEMS meander overlay
│       ├── render-3d.png          # Stage 5 960x540 3D multi-slice still
│       └── studio-{sparam,field}.png # Stage 8 paper figure crops from live GUI screenshots
├── site/
│   ├── index.html                 # Stage 8 home: Studio demo, field solve, performance, architecture, reproduce (zero JS)
│   ├── style.css                  # shared tokens + home styles (19,884 B with index.html)
│   ├── pages.css                  # shared secondary-page components
│   ├── studio.html, benchmarks.html, guide.html # Stage 8 secondary pages (zero JS)
│   ├── favicon.svg                # Stage 7 copper/cyan square icon
│   ├── .nojekyll, _headers, robots.txt, sitemap.xml
│   ├── DEPLOYMENT.md              # Cloudflare Pages / GitHub Pages runbook
│   └── assets/
│       ├── ez-slice.png           # Stage 1 PEC slice (kept as fallback)
│       ├── wave-loop.{gif,webm,mp4}, wave-poster.png # Stage 5 looping CPML wave clip
│       ├── gui-demo.{webm,mp4}, gui-demo-poster.png  # Stage 8 live GUI demo (28 s)
│       ├── gui-{library,sparam,field}.png            # Stage 8 GUI screenshots
│       ├── public-mifa-{field.gif,poster.png}        # Stage 8 public board field preview
│       ├── microstrip-sparams.png, meander-s11.png, render-3d.png # benchmark/render figures
│       └── copperwave.pdf         # compiled 12-page whitepaper (864,759 B)
├── .github/workflows/pages.yml    # GitHub Pages configure/upload/deploy workflow
├── docs/
│   ├── GUI.md                     # CopperWave Studio architecture, endpoints, demo recording, limits
│   ├── STAGE_PROMPTS.md           # self-contained prompts/handoff through Stage 8
│   └── WEBSITE_BLUEPRINT.md       # Stage 8 four-page site structure, budgets and deployment blueprint
└── artifacts/                     # local benchmark logs/previews (git-ignored)
```

`copperwave-kicad` is a workspace member with no third-party dependencies (only a path
dependency on `copperwave-core`). Stage 4 adds dedicated, port-instrumented benchmark boards
under `benchmarks/boards/`; Stage 3's parser/voxelizer fixtures remain regression fixtures.
`copperwave-cli` adds `serde_json` for `board.json` port maps and `gif`/`png` only for the
Stage 5 exporter path; the Stage 8 `copperwave-gui` binary reuses those existing
dependencies and adds none. `copperwave-core` remains unchanged in dependency set.

---

## Solver design notes

### Yee grid and Stage 1 interior passes

Fields live on the staggered Yee lattice. With uniform cell size `Δx = Δy = Δz = Δ` and
normalized units of cells, the clean interior kernels implement

```text
Hx ← Hx − ch · [(Ez(i,j+1,k) − Ez(i,j,k)) − (Ey(i,j,k+1) − Ey(i,j,k))]
Hy ← Hy − ch · [(Ex(i,j,k+1) − Ex(i,j,k)) − (Ez(i+1,j,k) − Ez(i,j,k))]
Hz ← Hz − ch · [(Ey(i+1,j,k) − Ey(i,j,k)) − (Ex(i,j+1,k) − Ex(i,j,k))]

Ex ← Ex + ce/εr · [(Hz(i,j,k) − Hz(i,j−1,k)) − (Hy(i,j,k) − Hy(i,j,k−1))]
Ey ← Ey + ce/εr · [(Hx(i,j,k) − Hx(i,j,k−1)) − (Hz(i,j,k) − Hz(i−1,j,k))]
Ez ← Ez + ce/εr · [(Hy(i,j,k) − Hy(i−1,j,k)) − (Hx(i,j,k) − Hx(i,j−1,k))]
```

with `ch = Δt/(μ0 Δx)`, `ce = Δt/(ε0 Δx)` and
`Δt = S · Δx / (c0 √3)`, `S ∈ (0, 1]` (default `S = 0.95`). All update coefficients are
computed in `f64` and narrowed once to `f32`. `update_h` and `update_e` contain **no CPML
branches and no `psi` accesses**; this Stage 1 pair is still the PEC/default fast path.

### Memory layout for the Arc B580

- **Structure of arrays (SoA):** six independent `array<f32>` storage buffers plus one
  `array<u32>` material buffer, all read/written through coalesced 16-lane x-row accesses.
- **Sector-aligned padding:** `HALO_X = 8` floats (32 B) and `sx = align_up(nx + 16, 8)`.
  Every row starts on a 32-byte sector and each 16-lane row access covers two full sectors.
  `HALO_Y = HALO_Z = 1` keeps the footprint small: `sx × sy × sz = 144 × 130 × 66 =
  1,235,520` cells per field (+17.8 % over the active 1,048,576 cells).
- **Workgroup shape (interior):** `16 × 8 × 2 = 256` invocations; dispatch
  `8 × 16 × 32 = 4,096` workgroups for the default grid.
- **Compact materials:** two bits per cell, 16 cells per `u32`. `0 = vacuum`, `1 = FR-4
  (εr = 4.4)`, `2 = PEC/copper`, `3 = reserved`. A 128×128×64 grid needs 256 KiB rather
  than 4 MiB for a `u32`-per-cell mask.
- **Per-step dynamic uniforms:** a 96-byte `SimParams` block per timestep (the first 64
  bytes are the Stage 1 fields; Stage 2 adds `cpml_cells`, `time_slot`, `dx_m`,
  `port_source_voltage` and reserved padding) is stored with a 256-byte dynamic-offset
  stride. All 500 steps, including source samples, are recorded into one command buffer
  with no per-step host synchronization.

### CPML architecture (Stage 2)

- **Face-only `psi` storage.** Twenty-four compact slabs are used: for each axis (x, y, z)
  and each side (low, high), four terms (two H-correction terms and two E-correction terms),
  each of size `N × cross-section`. Default `N = 10` gives
  `8 × (10·128·64 + 10·128·64 + 10·128·128) = 2,621,440` FP32 elements = **10.0 MiB**.
  No full-grid `psi` arrays exist.
- **Dedicated boundary-slab dispatches.** After the clean base H pass, six H-face entry
  points (`update_h_face_{x,y,z}_{lo,hi}`) apply per-axis corrections; after the base E pass,
  six E-face entry points do the same. Each face writes only the two field components whose
  curl contains a derivative normal to that face, so edge and corner cells receive exact
  additive corrections from every active CPML axis without double-updating a field. Face
  kernels use a flattened 1D `@workgroup_size(256)` mapping (320 groups per x/y face, 640 per
  z face on the default grid).
- **Roden–Gedney CFS-CPML update.** A raw derivative `D` is replaced by
  `D_cpml = D/κ + ψ`, with `ψ_new = b ψ_old + c D`,
  `b = exp[-(σ/κ + α) Δt/ε0]`, `c = σ/(σ κ + κ² α)(b − 1)`,
  `σ = σ_max ρ^m`, `κ = 1 + (κ_max − 1) ρ^m`, `α = α_max (1 − ρ)` and
  `σ_max = −(m+1) ln(R0)/(2 η0 N Δx)`. Only the first `N` entries of each 32-entry LUT are
  populated; the six LUTs (`e_x/e_y/e_z`, `h_x/h_y/h_z`) occupy 3,072 B in a uniform buffer.
- **Staggered electric/magnetic profiles.** For CPML depth index `t = 0..N−1` measured from
  the outer wall, H updates use `ρ_h = (N − t)/N` and E updates use
  `ρ_e = (N − t − 0.5)/N`. H face slabs cover coordinates `0..N−1` (low) and
  `nx−N..nx−1` (high); E face slabs cover `1..N` (low; coordinate 0 is the clamped PEC
  backing plane) and `nx−N..nx−1` (high). This half-cell stagger is essential: without it the
  discrete CPML reflection stagnates around −20 dB; with it the measured 3D reflection is
  **−73.16 dB peak / −83.52 dB late RMS**.
- **Materials and boundaries.** Vacuum and FR-4 cells use their local `ce = ce_base/εr` inside
  the CPML slabs; PEC cells are skipped by E-face corrections so copper voxels stay clamped
  to zero. E-face corrections also honour the low-side PEC wall clamps (`x = 0`, `y = 0`,
  `z = 0`) for tangential components. The outer boundary remains the zero-ghost PEC backing.
- **Cost.** CPML adds **+10,488,832 B = 10,243.0 KiB = 10.0029 MiB** and 12 dispatches per
  step. On the default 500-step benchmark, median wall time rises from 85.67 ms to
  174.65 ms (2.04×).

### Lumped-port kernel (Stages 2 and 4, signed x/y/z orientations)

A port is a one-cell `Ex`/`Ey`/`Ez` gap at cell `(x, y, z)` inside the physical core (outside
CPML and PEC walls, not inside PEC material) with series/reference resistance `R` (default
50 Ω) and a signed `PortOrientation` (`+x,-x,+y,-y,+z,-z`). `PortConfig::new` preserves the
Stage 2 `+z` default; `PortConfig::oriented` / `with_orientation` add planar series gaps and
inverted ports. The GPU port table holds up to 16 `PortGpu` descriptors; any number from 1 to
16 may be active, and at most one is marked excited per solver pass. The other ports are
matched-terminated (`Vs = 0`). The dedicated `port.wgsl` kernel uses a compact bind group
(params, all six E/H fields, port table, port V/I buffer) and one invocation per port:

```text
p      = +1 (positive tag) or −1 (inverted tag); axis a in {x, y, z}
V      = −p · E_a · Δx                             (top/+terminal minus bottom/−terminal)
I_loop =  p · (curl H)_a · Δx                      (discrete Ampere loop on that Yee edge)
E_new  = (E_base − p · (ce_local/R) · (Vs/Δx)) / (1 + ce_local/R)   (implicit, stable any R > 0)
```

For `+z` this reduces exactly to the Stage 2 equations (`V = −Ez Δx`,
`I_loop = [Hy(i,j)−Hy(i−1,j)−Hx(i,j)+Hx(i,j−1)] Δx`). The kernel records `V` and `I_loop` into
a compact GPU buffer at `(time_slot · port_count + port) · 2`, so there is **zero per-step
host synchronization**; `FdtdSolver::read_port_waveforms(first_slot, steps)` performs one
readback after the run. The recorded quantities satisfy the discrete identity

```text
I_loop[n] = (Vs[n] − V[n]) / R − (V[n] − V[n−1]) / ce_local
```

which the GPU tests verify to 1.6 × 10⁻⁹ A on the driven port and 5.7 × 10⁻¹⁴ A on a
matched neighbouring port, plus the same identity for `+x`, `−y` and `−z` oriented ports. A
two-port test (one driven, one matched) also confirms induced waveforms and > 68 dB late-time
decay with CPML; an FR-4-filled gap test checks the local permittivity scaling and
partial-window readback. The port is a Thevenin source/gap; `V/I_loop` is not equal to `R`
in the reactive near field, so Stage 4 S-parameters are computed from power waves rather than
assuming `V = R I`.

### S-parameter extraction and Touchstone (Stage 4)

- **Sequential multi-port sweeps:** with `--port-map`/`--port-cells`, each port `j` is excited
  with the Gaussian Thevenin pulse while all other ports are matched-terminated at their
  `Z0`; each run records all ports' `V(t)` and `I(t)` on the GPU and reads them back once.
  Core APIs: `ExcitationRun`, `SParameterConfig`, `SParameterResult`,
  `extract_sparameters(config, dt_s, &runs)` and `extract_sparameter_column` for
  `--excite-port K`.
- **Wave definitions and DFT:** for each frequency on a uniform linear GHz grid,
  `a_k = (V_k + Z0 I_k)/(2√Z0)`, `b_k = (V_k − Z0 I_k)/(2√Z0)` and `S_ij = b_i/a_j` for the
  run exciting port `j`. The host evaluates exact `f64` phasor sums
  `X(f) = Δt Σ x[n] exp(−j2π f n Δt)` at the requested frequencies (no FFT-bin interpolation,
  so high-Q dips are not blurred; a few hundred thousand multiply-adds per sweep). Low-energy
  or DC bins below `min_incident_db` (default −80 dB relative to that port's peak) are marked
  invalid and written as `0+0j`; they are excluded from passivity/reciprocity statistics.
- **Checks:** `SParameterResult` reports `PassivitySummary` (max column power
  `Σ_i |S_ij|²` vs `1 + tolerance`, default 2 %) and `ReciprocitySummary`
  (max/RMS `|S_ij − S_ji|`, default 5 % tolerance; n/a for 1-port). The CLI prints band
  minima/maxima, return-loss dip, passivity/reciprocity and export metadata.
- **Touchstone v1.1 exporter:** `crates/copperwave-cli/src/touchstone.rs` writes ascending
  frequency rows in `RI`, `DB` or `MA`, option line `# GHz S <fmt> R <Z0>`, and `!` comment
  headers (board, stackup, grid, port cells/orientations, pulse, checks). One-port boards
  write `.s1p`; two-port boards use the standard `S11 S21 S12 S22` ordering in `.s2p`.
  Unit tests round-trip all three formats, verify column order, reject reference-impedance
  mismatch/non-finite data/3-port output, and exercise synthetic S-parameter math.
- **Board benchmark design:** `microstrip_50ohm` uses vertical z-directed edge-launch ports
  between the F.Cu trace and an In1.Cu ground plane across a 0.25 mm prepreg (the
  conservative voxelizer snaps the 0.43 mm trace to two cells = 0.50 mm, giving a ~50 Ω
  line). `meander_2g4` uses a four-arm F.Cu meander in the ground clearance plus an
  integrated F.Cu/In1.Cu MIM series capacitor and via (top plate merged with the feed trace,
  isolated In1.Cu bottom plate inside a ground-plane void) to match the short meander to
  50 Ω at 2.4 GHz. `--port-map` resolves KiCad coordinates to interior cells via
  `VoxelReport` and refuses ports outside the physical core; for vertical ports the `layer`
  field names the dielectric gap layer (`dielectric 1`).

### KiCad front-end and voxelizer (Stage 3)

- **Crate:** `crates/copperwave-kicad` has zero third-party dependencies (std + path
  dependency on `copperwave-core`). `sexpr.rs` implements a bounded-depth, panic-free
  S-expression parser with byte/line/column spans, quoted-string escapes, `;` comments and
  UTF-8 BOM handling. `board.rs` parses `version`, `general.thickness`, `layers`,
  `setup.stackup` (thickness, `epsilon_r`, material), nets, footprints/pads (smd, thru_hole,
  npth, connect; rect, roundrect, circle, oval, custom; size, drill, rotation, net, layers),
  segments, track arcs, vias (through/blind/buried), zones (`polygon` + `filled_polygon`
  islands) and `Edge.Cuts` `gr_line`/`gr_arc`/`gr_rect`/`gr_circle`/`gr_poly`. Unknown tokens
  and newer KiCad children are skipped; malformed recognized items are skipped with a parse
  warning rather than aborting.
- **Coordinate mapping:** FDTD `+x` = KiCad `+x` (right), FDTD `+y` = KiCad `−y` (top view
  with y up), FDTD `+z` = bottom-to-top stackup (B.Cu lowest, F.Cu highest). Cell centers map
  to `kicad_x = bbox.min_x + (gx − offset_x + 0.5)·cell_mm` and
  `kicad_y = bbox.max_y − (gy − offset_y + 0.5)·cell_mm`, with
  `offset = cpml_margin_cells + air_margin_cells`. Pad positions rotate local offsets by
  footprint rotation (CCW on screen); pad angles are treated as absolute orientation.
- **Outline and stackup:** closed `Edge.Cuts` loops are assembled with 0.01 mm endpoint
  tolerance (arcs/circles sampled to a `cell_mm/4` sagitta bound) and tested with even-odd
  parity, supporting cutouts and multiple loops; an empty/open outline falls back to the
  geometry bounding box with a warning. Parsed copper + dielectric stackup layers are snapped
  to `max(1, round(thickness/cell_mm))` z cells bottom-to-top; missing stackups default to
  1.6 mm total FR-4 split across the copper gaps and 35 µm copper. Warnings are emitted for
  cells coarser than dielectric/copper layers, narrow tracks, undersized vias and unresolved
  drill holes. Core `MaterialId::Fr4` is fixed at εr = 4.4; differing stackup εr values are
  reported.
- **Copper rasterization:** FR-4 fills the outline in dielectric layers and embedded inner
  copper layers; outer copper layers are air where no copper is present. Copper is stamped
  on tracks (round caps default, optional flat caps), sagitta-sampled arcs, rotated
  rect/roundrect/circle/oval pads, custom pads (conservative rotated bounding rectangle with
  warning), via annular rings + plated barrels, plated through-hole pads + barrels, and zone
  fill islands. Everything is clipped to the board outline. A half-cell-diagonal dilation
  (`0.5·cell_mm·√2`) makes rasterization conservative: thin traces, arcs, rings and barrels
  never disappear. Via/TH barrels are a copper annulus from drill radius to drill radius +
  25 µm plating across the z span of connected copper layers; the drill center stays
  non-copper when the grid resolves the hole and is conservatively filled otherwise.
- **Fixtures and results:** `microstrip_fixture.kicad_pcb` (20 × 12 mm, 2-layer FR-4, 3.06 mm
  ≈ 50 Ω top trace, launch pads, B.Cu ground zone, stitching vias) voxelizes at 0.25 mm with
  10 CPML margin + 4 air cells to 108 × 76 × 36 = 295,488 cells (offset `(14,14,14)`, span
  `(80,48,8)`, 22,896 FR-4, 4,628 PEC = 1.57 % fill). `complex_fixture.kicad_pcb` (4-layer,
  rounded Edge.Cuts arc corner, rotated 90°/30° footprints, roundrect/oval/circle pads,
  through-hole/blind vias, arc track, In1.Cu track, two-island In1.Cu zone) exercises the
  remaining features; its In1.Cu material slice preview is `paper/figures/voxel-slice.png`.
- **Limitations:** outer copper layers are snapped to ≥1 z cell and empty outer cells are
  vacuum; custom pads use a bounding-rectangle fallback; `npth` holes and solder-mask
  openings are not modeled; zones require `filled_polygon` data and use cell-center sampling;
  outline arcs require `start/mid/end` syntax. Details in
  [`crates/copperwave-kicad/README.md`](crates/copperwave-kicad/README.md).

### PEC handling in Stage 1/default mode

- Material cells with ID 2 clamp `Ex = Ey = Ez = 0` inside `update_e`.
- The six low-side cavity walls (`x = 0`, `y = 0`, `z = 0`) clamp their tangential E
  components explicitly. The high-side walls are enforced by the zero-initialized ghost
  layers, which no invocation writes.
- `tests/gpu_fdtd.rs` compares all six GPU field buffers against a scalar CPU reference
  that includes a PEC block, an FR-4 block and the same boundary conditions. It also checks
  explicitly that every E component inside a copper voxel remains identically zero and that
  vacuum probes are non-zero.

### Verification summary

- `cargo test --workspace`: **94 tests pass** across CLI unit tests (18, including Stage 4/5
  flag/helper, Touchstone RI/DB/MA round-trip, bitmap-font, symlog/linear, 2D/3D render, GIF
  loop/header and PNG/PPM tests), Stage 8 `copperwave-gui` unit tests (5: 1-/2-port
  Touchstone parsing, summary parsing, port shapes, Windows verbatim-prefix stripping and
  built-in board library loading), GPU-free CLI board/port-map tests (5), GPU render
  integration tests (2), core unit tests (35, including Stage 5 colormap tests), Stage 1 GPU
  reference/PEC tests (2), Stage 2 CPML GPU-vs-CPU + reflection tests (2), Stage 2/4 port
  tests (3, including oriented x/y/z Thevenin–Ampère identity checks), and `copperwave-kicad`
  unit tests (22).
- Python script tests: 13 `unittest` cases pass and all benchmark/paper scripts pass
  `python -m py_compile`; tests cover Touchstone round-trip, analytic ΔS/resonance metrics,
  pending-openEMS records without fabricated numbers, openEMS `.m` generation, Octave
  vector formatting, the Stage 8 public-board render-log parser, record/asset consistency
  and zero-JS/byte-budget site invariants. `plot_sparams.py` regenerates the ASCII/mathtext
  overlay figures, `paper/scripts/sync_metrics.py --check` verifies **301 LaTeX macros**
  against the JSON records (including Stage 8 public-board, GUI-demo and site-page bytes),
  and `paper/scripts/plot_paper_figures.py` regenerates architecture/roofline figures.
- KiCad parser/voxelizer tests cover S-expression error spans, truncated-input panic safety,
  unknown-token skipping, coordinate/rotation transforms, pad/track/via/zone rasterization,
  outline fill and arc-corner closure, conservative sub-cell overfill, hole preservation,
  material packing, determinism and both fixtures.
- Stage 3 B580 board run: `microstrip_fixture.kicad_pcb`, 108 × 76 × 36, 500 CPML steps,
  29.32 ms, 5,039.77 MCells/s, 243.17 GB/s effective, 13.41 MiB device memory.
- Stage 4 B580 board runs: `microstrip_50ohm` 108 × 68 × 37, 2 × 8,000 CPML steps,
  915.53 ms median, 4,748.77 MCells/s, 229.13 GB/s effective, 14.37 MiB;
  `meander_2g4` 124 × 108 × 37, 60,000 CPML steps, 5,737.86 ms, 5,181.42 MCells/s,
  250.00 GB/s effective, 36.08 MiB. Both pass passivity; microstrip reciprocity max
  |S21−S12| = 0.00148. Head-to-head openEMS 0.37.0 (6–9 threads on Ryzen 5 5600):
  **101.7×** microstrip (93.07 s vs 0.916 s; RMS ΔS21 0.87 dB) and **125.4×** meander
  (719.46 s vs 5.738 s; RMS ΔS11 2.93 dB, openEMS resonance 3.060 GHz vs 2.400 GHz from
  conservative trace dilation).
- Stage 5 B580 render: 180 frames at 30 fps (6.0 s, 640×640) in 0.297 s GPU capture +
  4.04 s CPU raster; assets `wave-loop.gif` 2,060,326 B, `wave-loop.webm` 132,858 B,
  `wave-loop.mp4` 174,582 B, `wave-poster.png` 301,772 B; 3D 960×540 multi-slice test
  120 frames in 2.97 s raster.
- Stage 8 GUI + public board: `copperwave-gui` serves the embedded Studio workbench on
  `127.0.0.1:7373`, launching real `copperwave` child jobs (zero additional crates). Live
  public MIFA test (`benchmarks/results/public_board_mifa.json`): 2-port sweep grid
  426 × 423 × 43 = 7,748,514 cells, 264.30 MiB, 800 steps × 2 excitations, 3.2505 s,
  3,814.1 MCells/s, 184.0 GB/s (40.36 %), passivity PASS 0.9998, reciprocity PASS 0.00000,
  |S11| = 0.00 dB, |S21| −70.38 dB @ 1.50 GHz to −76.22 dB @ 3.50 GHz, `.s2p` 3,775 B;
  field preview 130 × 130 × 84 = 1,419,600 cells, 200 steps, 16 frames at 10 fps, 480 × 480,
  93.55 ms GPU capture, 198.46 ms CPU raster, 105.32 MiB staging, GIF 200,999 B, PNG poster
  217,338 B. The 28.0 s Playwright demo (1366 × 900, 25 fps, no audio) is published as
  WebM 1,062,731 B, MP4 1,038,668 B, poster 302,690 B plus three full-page screenshots.
- Stage 6–8 whitepaper and site: `paper/build.ps1` compiles the **12-page, 864,759 B**
  IEEEtran PDF with Tectonic 0.17.0 (`paper/copperwave.log`: 0 undefined
  references/citations, 0 overfull boxes, 0 `\tbd{}`/`[TBD]` markers; only benign Times
  font-shape/underfull warnings); `paper/generated_metrics.tex` has **301 macros**
  synchronized from JSON; PDF copied to `site/assets/copperwave.pdf`. Final
  `index.html` + `style.css` = **19,884 B** (<20,000, 116 B headroom), zero JavaScript on
  all four pages; secondary pages `studio.html` (17,671 B), `benchmarks.html` (22,095 B),
  `guide.html` (25,434 B) and shared `pages.css` (5,876 B) add 71,076 B (90,960 B total
  HTML/CSS). Playwright Chromium checks at 1280/768/390 px on all four pages found zero
  horizontal overflow, zero console errors, zero failed assets, zero missing `alt` text and
  zero `<script>` tags; contrast ratios meet WCAG AA (≥4.5:1 text) and focus outlines are
  2 px copper. Deployment files (`site/.nojekyll`, `_headers`, 4-page `sitemap.xml`,
  `DEPLOYMENT.md`, `.github/workflows/pages.yml`) are committed, and GitHub Pages is live
  at `https://adalex-dev.github.io/CopperWave/` from `main`. `gh` 2.108.0, Node.js 26.15.1
  and Wrangler 4.176.0 are installed; Wrangler/Cloudflare is not authenticated (GitHub
  Pages is the live target).
- CPML GPU-vs-CPU reference: all six fields match a direct full-grid scalar CPML reference
  on an 18×16×12 grid with FR-4 and PEC blocks crossing/inside CPML, tolerance 3 × 10⁻⁵.
- 3D CPML reflection test: 40³ CPML box (10-cell layer) vs 80³ PEC reference, 8 GHz pulse,
  140 steps; peak error −73.16 dB and late-window RMS −83.52 dB relative to peak reference.
- `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets -- -D warnings`
  are clean.

---

## Documentation

- [`paper/copperwave.tex`](paper/copperwave.tex) / [`paper/copperwave.pdf`](paper/copperwave.pdf) —
  12-page IEEEtran whitepaper (864,759 B; Stages 1–8, real openEMS overlays, failure/voxel
  analysis, Studio GUI + public-board section and figure, VNA roadmap, architecture and
  roofline figures, reproducibility); every measured number comes from
  `paper/generated_metrics.tex` via `paper/scripts/sync_metrics.py`, and `paper/build.ps1`
  rebuilds the PDF with Tectonic (or pdflatex/latexmk) and syncs the site copy.
- [`site/index.html`](site/index.html) + [`site/style.css`](site/style.css) —
  zero-JS research-lab home page (19,884 B < 20 KB) with the 28 s Studio demo `<video>`,
  the looping `<video>` wave clip, five-row performance table, component cards and quick
  reproduce block; secondary pages [`site/studio.html`](site/studio.html) (GUI tour, public
  board report, screenshots), [`site/benchmarks.html`](site/benchmarks.html) (all measured
  tables, figures, raw records) and [`site/guide.html`](site/guide.html) (build, GUI, CLI
  cookbook, port maps, flags, troubleshooting) share [`site/pages.css`](site/pages.css).
- [`docs/GUI.md`](docs/GUI.md) — CopperWave Studio architecture, endpoints, job artifacts,
  public-board details, demo recording workflow, tests and limits.
- [`site/DEPLOYMENT.md`](site/DEPLOYMENT.md) — exact local validation, GitHub Pages,
  Cloudflare Pages (`wrangler pages deploy site`), custom-domain, cache-purge and
  post-deploy checks.
- [`docs/WEBSITE_BLUEPRINT.md`](docs/WEBSITE_BLUEPRINT.md) — Stage 8 four-page file
  structure, byte budgets, page layouts, visual language and deployment checklist.
- [`docs/STAGE_PROMPTS.md`](docs/STAGE_PROMPTS.md) — copy-paste prompts/handoff for
  Stages 2–8 (final Stage 8 state: 94 Rust + 13 Python tests, 301 macros, 12-page paper,
  GUI demo assets and 19,884-byte home + 71,076-byte secondary pages).
- [`benchmarks/README.md`](benchmarks/README.md) — Stage 1/2 runners, Stage 3 fixtures, Stage 4
  board/openEMS results, tool-bundle discovery, Stage 5 render asset notes and Stage 8
  public-board/GUI demo scripts and records.
- [`crates/copperwave-kicad/README.md`](crates/copperwave-kicad/README.md) — parser/voxelizer
  API, coordinate mapping, rasterization rules, fixture statistics and limitations.

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.
