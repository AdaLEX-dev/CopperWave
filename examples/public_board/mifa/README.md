# Public third-party board: 2.4 GHz MIFA antenna

This directory contains an unmodified public KiCad board used for the
CopperWave Studio GUI demo and public-board live test. It is **not** a
CopperWave-designed benchmark board.

- **Upstream repository:** <https://github.com/Blaze-Pascal/EKA-PiF-MIFA>
- **Upstream file:** `KiCad/AntTest.kicad_pcb`
- **Pinned commit:** `044796988d56a6edeaae07ec8f89c4150ba93d83`
  (2026-04-19, "generated gerber files")
- **Author:** Blazej Chodorowski
- **License:** MIT (see `LICENSE`, copied verbatim from upstream at the pinned
  commit)

The board is a 49.7 x 49.3 mm two-layer 1.6 mm FR-4 design with two 2.4 GHz
meandered inverted-F antenna variants, U.FL footprints, grounded coplanar
feeds and unpopulated Pi matching-network pads. CopperWave's parser/voxelizer
uses the default 1.6 mm FR-4 stackup (the upstream file has no explicit
`setup (stackup ...)` block).

## CopperWave test map

`board.json` is CopperWave-authored test metadata, not part of the upstream
project. It places two vertical 50-ohm lumped test ports at 0.125 mm cells:

- `P1` on the J102-IN feed trace at `(107.2, 82.0)` mm (`dielectric 1`, `+z`)
- `P2` on the AE102-A antenna-side trace at `(107.2, 76.0)` mm (`dielectric 1`, `+z`)

Because the Pi network footprints are unpopulated in the routed board, the
live sweep measures an **open-circuit continuity check**: high `|S11|`,
very low `|S21|`, passivity PASS and reciprocity PASS. The Studio demo also
runs a fast 2D field preview (130 x 130 x 84 grid at 1 mm cells, soft dipole at
cell `(65,65,46)`, slice `z = 30`) to show the GPU solver and renderer operating on
the imported third-party board. This is a live tool demonstration, not a VNA or
HFSS accuracy claim. The upstream project README also documents that its
manufactured prototype accidentally left the feed open; CopperWave's check
reflects the routed CAD geometry only.

Measured on the Intel Arc B580 (Vulkan 101.9261; saved in
`benchmarks/results/public_board_mifa.json`): two-port sweep in 3.2505 s
(3,814.1 MCells/s, 184.0 GB/s, 264.30 MiB, passivity PASS 0.9998, reciprocity
PASS 0.00000, `|S11| = 0.00 dB`, `|S21| = -70.38 dB @ 1.50 GHz` to
`-76.22 dB @ 3.50 GHz`), 3,775-byte Touchstone `.s2p`; field preview 16 frames
at 10 fps (93.55 ms GPU capture, 198.46 ms CPU raster, 200,999-byte GIF,
217,338-byte PNG poster).

## CopperWave Studio

The board is a built-in card in the local GUI when
`copperwave-gui(.exe)` is started from the repository root:

```powershell
cargo build --release -p copperwave-cli --bins
.\target\release\copperwave-gui.exe
```

`board.json` supplies the two ports, sweep defaults and the `gui.field` preview
defaults; `docs/GUI.md` documents the workbench, endpoints and the Playwright
demo recording (`benchmarks/scripts/record_gui_demo.py`).

## Reproduce

```powershell
# Both canonical jobs + benchmarks/results/public_board_mifa.{json,s2p,log}
# + site/assets/public-mifa-{field.gif,poster.png}
python benchmarks/scripts/run_public_board.py

# Two-port as-routed continuity check (manual CLI)
copperwave --board examples/public_board/mifa/AntTest.kicad_pcb `
  --port-map examples/public_board/mifa/board.json --ports 2 --excite-port all `
  --boundary cpml --cpml-cells 10 --cell-mm 0.125 --board-margin-cells 4 `
  --steps 800 --warmup 16 --frequency-ghz 2.4 --tau-steps 80 `
  --freq-start-ghz 1.5 --freq-stop-ghz 3.5 --freq-points 21 `
  --touchstone-format ri --touchstone artifacts/mifa_public.s2p

# Fast 2D field preview above the public board
copperwave --board examples/public_board/mifa/AntTest.kicad_pcb `
  --render-2d artifacts/mifa_public_frames --boundary cpml --cpml-cells 10 `
  --cell-mm 1.0 --board-margin-cells 30 --source dipole --source-cell 65,65,46 `
  --steps 200 --warmup 16 --frequency-ghz 4.0 --tau-steps 20 `
  --slice-z 30 --fps 10 --clip-seconds 1.6 --width 480 --height 480 `
  --scale symlog --poster artifacts/mifa_public_poster.png --gif artifacts/mifa_public.gif
```
