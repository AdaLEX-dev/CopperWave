# CopperWave Studio — local GUI guide

CopperWave Studio (`copperwave-gui`) is a local, loopback-only graphical workbench
for the `copperwave` FDTD solver. It turns KiCad boards into live GPU
S-parameter sweeps, 2D field previews and downloadable artifacts from a browser
page, without adding a web framework, a bundled runtime or any external network
request.

- **Binary:** `target/release/copperwave-gui(.exe)` (built by
  `cargo build --release -p copperwave-cli --bins` next to `copperwave`).
- **Live demo:** [site/assets/gui-demo.webm](../site/assets/gui-demo.webm) /
  [gui-demo.mp4](../site/assets/gui-demo.mp4) — 28 s, 1366 × 900, 25 fps, no audio.
- **Public site page:** [site/studio.html](../site/studio.html).
- **Result records:** `benchmarks/results/gui_demo.json` and
  `benchmarks/results/public_board_mifa.json`.

## 1. Build and run

Requirements: Rust 1.87+ and a Vulkan 1.2+ GPU for live solves (board previews
and parsing work without Vulkan).

```powershell
cargo build --release -p copperwave-cli --bins
.\target\release\copperwave-gui.exe
```

Studio binds `127.0.0.1:7373`, prints the URL/workspace/CLI paths, and opens the
system browser. All processing stays on loopback.

| Flag | Default | Meaning |
|---|---|---|
| `--port N` | `7373` | Port on `127.0.0.1` (fails clearly if already in use). |
| `--no-open` | off | Do not launch the system browser (used for tests and demo recording). |
| `--workspace PATH` | current directory | Repository root containing `benchmarks/` and `examples/`; canonicalized and stripped of the Windows `\\?\` verbatim prefix for readable logs. |
| `--cli PATH` | sibling `copperwave` → `target/release` → `target/debug` | Explicit `copperwave` executable to spawn for jobs. |

The UI assets (`crates/copperwave-cli/src/gui/{index.html,style.css,app.js}`)
are embedded at compile time with `include_str!`. The binary adds no crates
beyond the CLI's existing `serde_json` and `png`.

## 2. Workbench tour

1. **Board library** (sidebar): built-in microstrip 50 Ω, 2.4 GHz meander and
   the public MIT MIFA board. Each entry shows the voxelized F.Cu material
   preview, board outline, grid, active cells, copper layer count, PEC fill and
   warning count. Any local `.kicad_pcb` path can be loaded from the sidebar.
2. **Board header:** attribution/license line, title, source description,
   facts and an editable **Test ports** table (name, KiCad x/y mm, layer,
   signed orientation, Z0, delete) with `+ Add port`.
3. **Live test setup:** switch between **S-parameters** and **Field preview**.
   - *S-parameters:* cell size, steps, CPML cells, air margin, carrier GHz,
     pulse τ, sweep start/stop GHz and points. Ports come from the table above.
   - *Field preview:* cell size, air margin, CPML cells, steps, width/height,
     slice z, source (`Dipole` or `Lumped port`), source cell x/y/z, carrier,
     pulse τ, FPS and clip seconds.
   - **Reset defaults** restores values from the selected board's `board.json`
     (or the generic defaults for a custom board).
4. **Result panel:** live status badge (Idle / Running / PASS · RECIPROCAL /
   CHECK · FAIL / RENDER COMPLETE / ERROR), metric cards, an inline SVG
   |S11|/|S21| chart, mini previews and artifact download links; in field mode
   it plays the looping GIF and shows grid/frames/capture/raster cards.
5. **Live solver log:** streams `copperwave` stdout/stderr while the job runs
   and colour-codes results, passes, failures and informational lines.

Only one job runs at a time per UI; buttons are disabled while a job is active.
Errors (missing ports, bad numbers, failed solver exits, missing files) appear
as a dismissible toast and in the result badge/log.

## 3. Jobs, endpoints and artifacts

Every run creates `artifacts/gui/jobs/jobNNNN/`:

- S-parameter job: `board.json` (generated port map), `result.s1p`/`result.s2p`,
  `ez.ppm` + `ez.png`, `voxel.ppm` + `voxel.png`, `job.log`.
- Field job: `frames/*.ppm`, `field.gif`, `field.png`, `job.log`.

| Route | Method | Purpose |
|---|---|---|
| `/` , `/app.css`, `/app.js` | GET | Embedded single-page UI. |
| `/favicon.ico` | GET | `204 No Content` (avoids noisy browser 404s). |
| `/api/health` | GET | `{status, workspace, cli}`. |
| `/api/boards` | GET | Board metadata, preview URL, ports, defaults, voxel facts. |
| `/api/boards/open` | POST | `{path}`: voxelize a local `.kicad_pcb` and add it to the library. |
| `/api/boards/<id>/preview.png` | GET | Cached F.Cu material-slice PNG. |
| `/api/jobs` | POST | Start a `sparam` or `field` job from the JSON spec. |
| `/api/jobs/<id>` | GET | Job status, elapsed time, streamed log, parsed summary, S-params/field URLs, files. |
| `/api/jobs/<id>/file/<name>` | GET | Download an artifact listed in the job's `files`. |

Implementation notes:

- `spawn_job` maps the UI spec onto explicit CLI arguments (no shell). For
  S-parameters it writes a fresh `board.json`, runs `--ports N --excite-port all
  --touchstone-format ri --touchstone result.s{1,2}p`, and converts the solver's
  P6 PPM slices to PNG with the `png` crate. For field preview it runs the CLI
  renderer with `--render-2d frames --gif field.gif --poster field.png`, using
  `--source-cell` for soft dipoles and `--port-cell` for lumped sources.
- Job threads capture stdout/stderr line-by-line into the job log; on exit the
  server parses summary lines (`Wall-clock time`, `Throughput`, `Passivity`,
  `Reciprocity`, `Capture`, `GIF`, `Poster`, …), RI Touchstone rows and file
  sizes. Unknown/failed jobs return JSON errors with HTTP 500 for the UI toast.
- `strip_verbatim_prefix` removes Windows `\\?\F:\...` canonicalization noise
  so logs, JSON and command lines stay readable.
- Built-in board defaults and attribution come from each board's `board.json`
  (`source`, `simulation`, `frequency_sweep`, `gui`); the MIFA board is loaded
  from `examples/public_board/mifa/`.

## 4. Public third-party board in Studio

The third built-in board is [Blaze-Pascal/EKA-PiF-MIFA](https://github.com/Blaze-Pascal/EKA-PiF-MIFA)
(MIT, author Blazej Chodorowski), copied unmodified at commit
`044796988d56a6edeaae07ec8f89c4150ba93d83` into `examples/public_board/mifa/`
with its upstream `LICENSE` and `README.md`. Only `board.json` (ports and GUI
defaults) is CopperWave-authored. See
[`examples/public_board/mifa/README.md`](../examples/public_board/mifa/README.md)
and `benchmarks/results/public_board_mifa.json` for the full report and
caveats: P1/P2 straddle the unpopulated Pi matching network, so the two-port
sweep is an as-routed open-circuit continuity check, not a VNA/HFSS accuracy
claim or an antenna impedance measurement.

Measured live on the Intel Arc B580 (canonical record, Vulkan 101.9261):

| Quantity | Two-port sweep | Field preview |
|---|---|---|
| Grid / cells | 426 × 423 × 43 · 7,748,514 | 130 × 130 × 84 · 1,419,600 |
| Cell / steps / excitations | 0.125 mm · 800 · 2 | 1.0 mm · 200 · 1 dipole |
| GPU timing | 3.2505 s wall · 3,814.1 MCells/s | 93.55 ms capture · 198.46 ms raster |
| Effective bandwidth / memory | 184.0 GB/s (40.36 %) · 264.30 MiB | 105.32 MiB staged |
| Key outputs | \|S11\| 0.00 dB; \|S21\| −70.38 dB @ 1.50 GHz to −76.22 dB @ 3.50 GHz; `.s2p` 3,775 B | 16 frames · 200,999 B GIF · 217,338 B PNG |
| Checks | passivity PASS 0.9998 · reciprocity PASS 0.00000 | — |

## 5. Demo recording

`benchmarks/scripts/record_gui_demo.py` records the real GUI with Playwright
(Python, Edge/Chromium channel) and ffmpeg:

```powershell
# terminal 1
.\target\release\copperwave-gui.exe --port 7373 --no-open
# terminal 2 (needs Python Playwright + `python -m playwright install ffmpeg`)
python benchmarks\scripts\record_gui_demo.py
```

The script starts Studio with `--disable-gpu` in headless Edge (otherwise the
browser's GPU compositing contends with the Vulkan solver and slows a 3.25 s
run to ~27 s), drives real mouse movements/clicks to load the public MIFA board,
runs the live sweep, scrolls the log, switches to Field preview and runs the
field render. A pointer highlight, click ripple and caption bar are injected as
visual aids only; every number shown is produced live by `copperwave.exe`
during recording. Outputs:

- `site/assets/gui-demo.webm` — VP9, yuv420p, 1366 × 900, 25 fps, 28.0 s, no audio (1,062,731 B)
- `site/assets/gui-demo.mp4` — H.264, yuv420p, faststart, no audio (1,038,668 B)
- `site/assets/gui-demo-poster.png` — 1366 × 900 PNG (302,690 B)
- `site/assets/gui-{library,sparam,field}.png` — full-page UI screenshots
- `benchmarks/results/gui_demo.json` — asset metadata and flow

Paper figure crops `paper/figures/studio-{sparam,field}.png` come from the
`gui-sparam.png`/`gui-field.png` captures.

## 6. Tests and checks

- `cargo test --workspace` — 94 Rust tests including 5 `copperwave-gui` unit
  tests (1-/2-port Touchstone parsing, summary-line parsing, board-JSON/GUI
  port shapes, Windows verbatim prefix handling, built-in library loading and
  MIFA defaults).
- `python benchmarks/scripts/test_benchmark_scripts.py` — 13 Python tests,
  including the public-board render-log parser, record/asset consistency and
  zero-JavaScript/byte-budget site invariants.
- `cargo fmt --all -- --check` and
  `cargo clippy --workspace --all-targets -- -D warnings`.

## 7. Limits

- Single-user, local-only, no authentication/TLS; do not expose the port
  publicly.
- The browser opens local files only when a path is provided; there is no
  upload endpoint.
- Live CUDA-free solving still requires a Vulkan 1.2+ GPU; board previews and
  parsing work without one.
- Job history is per server process; artifacts remain on disk under
  `artifacts/gui/jobs/` until deleted manually.
