#!/usr/bin/env python3
"""Run the Stage 8 live test on a public third-party KiCad board.

The board is ``Blaze-Pascal/EKA-PiF-MIFA`` (MIT, commit
``044796988d56a6edeaae07ec8f89c4150ba93d83``), copied unmodified to
``examples/public_board/mifa/``.  CopperWave-authored ``board.json`` adds two
test ports across the unpopulated Pi matching network.  This script:

1. runs the two-port 1.5-3.5 GHz sweep and writes
   ``benchmarks/results/public_board_mifa.s2p`` + ``_2port.log``;
2. runs the fast 2D field preview above the board and writes the looping GIF +
   PNG poster to ``site/assets/public-mifa-field.gif`` / ``public-mifa-poster.png``
   plus ``_render.log``;
3. parses both logs and the Touchstone file into
   ``benchmarks/results/public_board_mifa.json``.

Pure Python standard library; uses the release ``copperwave`` binary.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import platform
import re
import subprocess
import sys
from pathlib import Path

from run_board_bench import parse_cli_output, s_parameter_metrics
from sparam_io import load_touchstone

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_EXE = ROOT / "target" / "release" / ("copperwave.exe" if sys.platform == "win32" else "copperwave")
BOARD_DIR = ROOT / "examples" / "public_board" / "mifa"
NUMBER = r"([0-9]+(?:\.[0-9]+)?)"


def parse_render_log(text: str) -> dict:
    def need(pattern: str, label: str, flags: int = 0) -> re.Match[str]:
        match = re.search(pattern, text, flags)
        if not match:
            raise ValueError(f"could not parse '{label}' from render log:\n{text}")
        return match

    adapter = need(r"Adapter\s*:\s*(.+)", "adapter").group(1).strip()
    grid = need(
        r"Grid\s*:\s*(\d+)\s*x\s*(\d+)\s*x\s*(\d+)\s*=\s*(\d+)\s*active cells,\s*dx\s*=\s*([0-9.]+)\s*mm,\s*dt\s*=\s*([0-9.]+)\s*ps,\s*CFL S\s*=\s*([0-9.]+)",
        "grid",
    )
    voxel = need(
        rf"Voxelization\s*:\s*cell={NUMBER}\s*mm,\s*air=(\d+)\s*cells,\s*CPML-margin=(\d+)\s*cells,"
        r"\s*board offset=\((\d+),\s*(\d+),\s*(\d+)\),\s*span=\((\d+),\s*(\d+),\s*(\d+)\),"
        r"\s*grid=(\d+)x(\d+)x(\d+),\s*padded=(\d+)x(\d+)x(\d+),\s*copper fill=([0-9.]+)%",
        "voxelization",
    )
    counts = need(r"Voxel counts\s*:\s*vacuum=(\d+)\s*FR-4=(\d+)\s*PEC=(\d+)\s*total=(\d+)", "voxel counts")
    view = need(r"View\s*:\s*2D x-y slice,\s*(\d+)x(\d+),\s*field\s+(\w+),\s*slice z\s*=\s*(\d+)", "view")
    colormap = need(
        r"Colormap\s*:\s*(.+?),\s*scale\s+SYMLOG\s*-(\d+)\.\.0 DB\s*\(global reference\s*([0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)(.*?)\)",
        "colormap",
    )
    anim = need(
        rf"Animation\s*:\s*(\d+)\s*frames at\s*{NUMBER}\s*fps\s*\({NUMBER}\s*s\),\s*frame stride\s*(\d+)\s*steps,\s*(\d+)\s*captured steps,\s*warm-up\s*(\d+)\s*steps\s*\({NUMBER}\s*ms\)",
        "animation",
    )
    capture = need(
        rf"Capture\s*:\s*{NUMBER}\s*ms chunked ping-pong GPU readback\s*\({NUMBER}\s*MiB copied to staging\),\s*CPU raster\s*{NUMBER}\s*ms",
        "capture",
    )
    gif = need(r"GIF\s*:\s*(.+?)\s*\((\d+) bytes,\s*(\d+) frames,", "gif")
    poster = need(r"Poster\s*:\s*(.+?)\s*\((\d+) bytes,\s*PNG\s*(\d+)x(\d+),\s*(.+?)\)", "poster")
    warnings_block = re.search(r"Warnings\s*:\s*(\d+)\n((?:\s+! .+\n?)*)", text)
    warnings = re.findall(r"^\s+! (.+)$", warnings_block.group(2), flags=re.MULTILINE) if warnings_block else []
    return {
        "adapter": adapter,
        "grid_dims": [int(grid.group(i)) for i in (1, 2, 3)],
        "active_cells": int(grid.group(4)),
        "dx_mm": float(grid.group(5)),
        "dt_ps": float(grid.group(6)),
        "courant": float(grid.group(7)),
        "cell_mm": float(voxel.group(1)),
        "air_margin_cells": int(voxel.group(2)),
        "cpml_margin_cells": int(voxel.group(3)),
        "board_offset_cells": [int(voxel.group(i)) for i in (4, 5, 6)],
        "board_span_cells": [int(voxel.group(i)) for i in (7, 8, 9)],
        "copper_fill_percent": float(voxel.group(16)),
        "vacuum_cells": int(counts.group(1)),
        "fr4_cells": int(counts.group(2)),
        "pec_cells": int(counts.group(3)),
        "total_voxel_cells": int(counts.group(4)),
        "view": {"width": int(view.group(1)), "height": int(view.group(2)), "field": view.group(3), "slice_z": int(view.group(4))},
        "colormap": colormap.group(1).strip(),
        "scale": "symlog",
        "scale_floor_db": -float(colormap.group(2)),
        "global_reference": float(colormap.group(3)),
        "frames": int(anim.group(1)),
        "fps": float(anim.group(2)),
        "clip_seconds": float(anim.group(3)),
        "frame_stride": int(anim.group(4)),
        "steps": int(anim.group(5)),
        "warmup_steps": int(anim.group(6)),
        "warmup_ms": float(anim.group(7)),
        "capture_ms": float(capture.group(1)),
        "staging_mib": float(capture.group(2)),
        "raster_ms": float(capture.group(3)),
        "gif_bytes_reported": int(gif.group(2)),
        "poster_bytes_reported": int(poster.group(2)),
        "poster_width": int(poster.group(3)),
        "poster_height": int(poster.group(4)),
        "warnings": warnings,
    }


def run_cli(exe: Path, args: list[str], log_path: Path) -> tuple[str, float]:
    import time

    command = [str(exe), *args]
    started = time.perf_counter()
    completed = subprocess.run(command, cwd=ROOT, capture_output=True, text=True, check=False)
    elapsed = time.perf_counter() - started
    output = completed.stdout + ("\n" + completed.stderr if completed.stderr.strip() else "")
    log_path.write_text(output, encoding="utf-8", newline="\n")
    if completed.returncode != 0:
        raise SystemExit(f"copperwave exited with {completed.returncode}; see {log_path}\n{completed.stderr}")
    return output, elapsed


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=DEFAULT_EXE)
    parser.add_argument("--results-dir", type=Path, default=ROOT / "benchmarks" / "results")
    parser.add_argument("--site-assets", type=Path, default=ROOT / "site" / "assets")
    parser.add_argument("--artifacts-dir", type=Path, default=ROOT / "artifacts" / "public_board" / "mifa" / "canonical")
    args = parser.parse_args()

    board_meta = json.loads((BOARD_DIR / "board.json").read_text(encoding="utf-8"))
    sim = board_meta["simulation"]
    sweep = board_meta["frequency_sweep"]
    field = board_meta["gui"]["field"]
    board_path = BOARD_DIR / "AntTest.kicad_pcb"
    port_map = BOARD_DIR / "board.json"
    results = args.results_dir
    assets = args.site_assets
    artifacts = args.artifacts_dir
    for directory in (results, assets, artifacts):
        directory.mkdir(parents=True, exist_ok=True)

    exe = args.exe.resolve()
    if not exe.exists():
        raise SystemExit(f"release CLI not found: {exe}; run cargo build --release -p copperwave-cli --bins")

    # --- 1. two-port as-routed continuity sweep -----------------------------
    s2p_path = results / "public_board_mifa.s2p"
    log_2port = results / "public_board_mifa_2port.log"
    args_2port = [
        "--board", str(board_path),
        "--boundary", "cpml",
        "--cpml-cells", str(sim["cpml_cells"]),
        "--cell-mm", f"{sim['cell_mm']:.3f}",
        "--board-margin-cells", str(sim["air_margin_cells"]),
        "--courant", f"{sim['courant']:.2f}",
        "--steps", str(sim["steps"]),
        "--warmup", str(sim["warmup_steps"]),
        "--frequency-ghz", f"{sim['frequency_ghz']:.1f}",
        "--tau-steps", f"{sim['tau_steps']:.1f}",
        "--amplitude", f"{sim['amplitude']:.1f}",
        "--ports", str(len(board_meta["ports"])),
        "--excite-port", "all",
        "--port-map", str(port_map),
        "--freq-start-ghz", f"{sweep['start_ghz']:.3f}",
        "--freq-stop-ghz", f"{sweep['stop_ghz']:.3f}",
        "--freq-points", str(sweep["points"]),
        "--touchstone-format", "ri",
        "--touchstone", str(s2p_path),
        "--out", str(artifacts / "ez_slice.ppm"),
        "--voxel-out", str(artifacts / "voxel_slice.ppm"),
    ]
    out_2port, elapsed_2port = run_cli(exe, args_2port, log_2port)
    parsed = parse_cli_output(out_2port)
    ts = load_touchstone(s2p_path)
    metrics = s_parameter_metrics(ts, target_freq_ghz=2.4)

    # --- 2. field preview above the public board ----------------------------
    gif_path = assets / "public-mifa-field.gif"
    poster_path = assets / "public-mifa-poster.png"
    log_render = results / "public_board_mifa_render.log"
    args_render = [
        "--board", str(board_path),
        "--boundary", "cpml",
        "--cpml-cells", str(field["cpml_cells"]),
        "--cell-mm", f"{field['cell_mm']:.3f}",
        "--board-margin-cells", str(field["board_margin_cells"]),
        "--courant", f"{sim['courant']:.2f}",
        "--render-2d", str(artifacts / "frames"),
        "--steps", str(field["steps"]),
        "--warmup", str(field["warmup"]),
        "--frequency-ghz", f"{field['frequency_ghz']:.1f}",
        "--tau-steps", f"{field['tau_steps']:.1f}",
        "--amplitude", f"{sim['amplitude']:.1f}",
        "--source", field["source"],
        "--source-cell", ",".join(str(v) for v in field["source_cell"]),
        "--slice-z", str(field["slice_z"]),
        "--fps", str(field["fps"]),
        "--clip-seconds", f"{field['clip_seconds']:.1f}",
        "--width", str(field["width"]),
        "--height", str(field["height"]),
        "--scale", "symlog",
        "--poster", str(poster_path),
        "--gif", str(gif_path),
    ]
    out_render, elapsed_render = run_cli(exe, args_render, log_render)
    render = parse_render_log(out_render)
    if gif_path.stat().st_size != render["gif_bytes_reported"]:
        raise SystemExit("GIF byte count does not match the solver log")
    if poster_path.stat().st_size != render["poster_bytes_reported"]:
        raise SystemExit("poster byte count does not match the solver log")

    record = {
        "schema": "copperwave.public_board.v1",
        "stage": "Stage 8",
        "generated_utc": dt.datetime.now(dt.timezone.utc).replace(microsecond=0).isoformat(),
        "host": {
            "system": platform.system(),
            "release": platform.release(),
            "machine": platform.machine(),
            "gpu": parsed["adapter"],
        },
        "board": {
            "name": board_meta["name"],
            "title": board_meta["title"],
            "upstream_repo": board_meta["source"]["repository"],
            "upstream_path": board_meta["source"]["path"],
            "commit": board_meta["source"]["commit"],
            "author": board_meta["source"]["author"],
            "license": board_meta["source"]["license"],
            "local_path": "examples/public_board/mifa/AntTest.kicad_pcb",
            "port_map": "examples/public_board/mifa/board.json",
            "port_map_authorship": "CopperWave-authored test metadata, not part of the upstream project",
            "outline_mm": [
                round(parsed["board_bbox_mm"]["x"][1] - parsed["board_bbox_mm"]["x"][0], 3),
                round(parsed["board_bbox_mm"]["y"][1] - parsed["board_bbox_mm"]["y"][0], 3),
            ],
            "board_bbox_mm": parsed["board_bbox_mm"],
            "stackup_source": parsed["stackup_source"],
            "stackup_layers": parsed["stackup_layers"],
        },
        "two_port": {
            "description": (
                "As-routed two-port continuity check with P1/P2 straddling the unpopulated Pi "
                "matching network: high |S11| (near 0 dB) and strongly attenuated |S21| are the "
                "expected open-circuit result, not an antenna impedance or VNA/HFSS accuracy claim."
            ),
            "command": [str(exe), *args_2port],
            "process_elapsed_s": round(elapsed_2port, 3),
            "config": {
                "boundary": "cpml",
                "cpml_cells": sim["cpml_cells"],
                "cell_mm": sim["cell_mm"],
                "air_margin_cells": sim["air_margin_cells"],
                "courant": sim["courant"],
                "steps": sim["steps"],
                "warmup_steps": sim["warmup_steps"],
                "frequency_ghz": sim["frequency_ghz"],
                "tau_steps": sim["tau_steps"],
                "amplitude": sim["amplitude"],
                "freq_start_ghz": sweep["start_ghz"],
                "freq_stop_ghz": sweep["stop_ghz"],
                "points": sweep["points"],
                "port_count": len(board_meta["ports"]),
                "excitations": parsed["excitation_runs"],
                "z0_ohm": 50.0,
            },
            "grid": {"dims": parsed["grid_dims"], "active_cells": parsed["active_cells"]},
            "padded": {
                "dims": parsed["padded_dims"],
                "cells": parsed["padded_cells"],
                "padding_pct": parsed["padding_pct"],
                "row_stride_bytes": parsed["row_stride_bytes"],
                "interior_offset_bytes": parsed["interior_offset_bytes"],
            },
            "voxel": {
                "board_offset_cells": parsed["board_offset_cells"],
                "board_span_cells": parsed["board_span_cells"],
                "copper_fill_percent": parsed["copper_fill_percent"],
                "vacuum_cells": parsed["vacuum_cells"],
                "fr4_cells": parsed["fr4_cells"],
                "pec_cells": parsed["pec_cells"],
                "total_cells": parsed["total_voxel_cells"],
                "ports": parsed["ports"],
                "warnings": parsed["warnings"],
            },
            "device_memory_mib": parsed["device_total_mib_reported"],
            "steps_total": parsed["total_steps"],
            "cell_updates": parsed["cell_updates"],
            "timing": {
                "wall_s": parsed["wall_s"],
                "mcells_per_sec": parsed["mcells_per_sec"],
                "effective_gbs": parsed["effective_gbs"],
                "percent_peak": parsed["percent_peak"],
                "traffic_gb": parsed["traffic_gb"],
                "dt_ps": parsed["dt_ps"],
            },
            "metrics": metrics,
            "passivity_cli": parsed["passivity_cli"],
            "reciprocity_cli": parsed["reciprocity_cli"],
            "return_loss_dip": parsed["return_loss_dip"],
            "touchstone": {
                "path": "benchmarks/results/public_board_mifa.s2p",
                "bytes": s2p_path.stat().st_size,
                "points": len(ts.frequencies_ghz),
                "format": "RI",
                "z0_ohm": ts.reference_ohm,
                "port_count": ts.port_count,
            },
            "log": "benchmarks/results/public_board_mifa_2port.log",
        },
        "field_preview": {
            "description": (
                "Fast 2D Ez slice above the imported public board with a soft dipole source in air; "
                "a demonstration of the GPU solver and renderer on third-party geometry."
            ),
            "command": [str(exe), *args_render],
            "process_elapsed_s": round(elapsed_render, 3),
            "config": {
                "cell_mm": field["cell_mm"],
                "air_margin_cells": field["board_margin_cells"],
                "cpml_cells": field["cpml_cells"],
                "steps": field["steps"],
                "warmup_steps": field["warmup"],
                "frequency_ghz": field["frequency_ghz"],
                "tau_steps": field["tau_steps"],
                "fps": field["fps"],
                "clip_seconds": field["clip_seconds"],
                "width": field["width"],
                "height": field["height"],
                "slice_z": field["slice_z"],
                "source": field["source"],
                "source_cell": field["source_cell"],
                "scale": "symlog",
            },
            "grid_dims": render["grid_dims"],
            "active_cells": render["active_cells"],
            "voxel": {
                "board_offset_cells": render["board_offset_cells"],
                "board_span_cells": render["board_span_cells"],
                "copper_fill_percent": render["copper_fill_percent"],
                "vacuum_cells": render["vacuum_cells"],
                "fr4_cells": render["fr4_cells"],
                "pec_cells": render["pec_cells"],
                "warnings": render["warnings"],
            },
            "frames": render["frames"],
            "frame_stride": render["frame_stride"],
            "capture_ms": render["capture_ms"],
            "staging_mib": render["staging_mib"],
            "raster_ms": render["raster_ms"],
            "warmup_ms": render["warmup_ms"],
            "scale_floor_db": render["scale_floor_db"],
            "global_reference": render["global_reference"],
            "assets": {
                "gif": {
                    "path": "site/assets/public-mifa-field.gif",
                    "bytes": gif_path.stat().st_size,
                    "frames": render["frames"],
                    "palette_colors": 16,
                    "loop": "infinite",
                },
                "poster": {
                    "path": "site/assets/public-mifa-poster.png",
                    "bytes": poster_path.stat().st_size,
                    "width": render["poster_width"],
                    "height": render["poster_height"],
                },
            },
            "log": "benchmarks/results/public_board_mifa_render.log",
        },
    }
    out_path = results / "public_board_mifa.json"
    out_path.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8", newline="\n")
    print(
        f"wrote {out_path}\n"
        f"  2-port: grid {parsed['grid_dims']}, wall {parsed['wall_s']:.3f} s, "
        f"{parsed['mcells_per_sec']:.1f} MCells/s, {parsed['effective_gbs']:.1f} GB/s, "
        f"passivity {metrics['passivity']['max_column_power']:.4f}, "
        f"reciprocity {metrics['reciprocity']['max_abs_delta']:.5f}\n"
        f"  field : grid {render['grid_dims']}, {render['frames']} frames, capture {render['capture_ms']:.2f} ms, "
        f"raster {render['raster_ms']:.2f} ms, GIF {gif_path.stat().st_size} B, poster {poster_path.stat().st_size} B"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
