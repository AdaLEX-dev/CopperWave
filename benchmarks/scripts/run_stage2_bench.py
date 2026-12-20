#!/usr/bin/env python3
"""Run and summarize the CopperWave Stage 2 CPML benchmark on Arc B580.

Pure standard-library Python 3. Executes the release CLI with `--boundary cpml`
repeatedly (500 steps on 128x128x64 by default), parses wall-clock, throughput,
effective bandwidth and CPML memory lines, and writes
benchmarks/results/stage2_b580.json plus stage2_b580.md. Exact Stage 1 vs
Stage 2 device-memory bytes are derived from the parsed grid, padded layout,
parameter schedule and CPML thickness.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import math
import platform
import re
import statistics
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_EXE = ROOT / "target" / "release" / ("copperwave.exe" if sys.platform == "win32" else "copperwave")
NUMBER = r"([0-9]+(?:\.[0-9]+)?)"

PATTERNS = {
    "wall_s": re.compile(rf"Wall-clock time\s*:\s*{NUMBER}\s*s\b"),
    "mcells_per_sec": re.compile(rf"Throughput\s*:\s*{NUMBER}\s*MCells/s"),
    "effective_gbs": re.compile(rf"Effective bandwidth\s*:\s*{NUMBER}\s*GB/s\s*\({NUMBER}%"),
    "percent_peak": re.compile(rf"Effective bandwidth\s*:\s*{NUMBER}\s*GB/s\s*\({NUMBER}%"),
    "traffic_gb": re.compile(rf"Effective traffic\s*:.*?=\s*{NUMBER}\s*GB"),
    "cell_updates": re.compile(r"Benchmark\s*:\s*([0-9]+)\s*timesteps,\s*([0-9]+)\s*cell-updates"),
    "steps": re.compile(r"Benchmark\s*:\s*([0-9]+)\s*timesteps"),
    "grid": re.compile(r"Grid\s*:\s*(\d+)\s*x\s*(\d+)\s*x\s*(\d+)\s*=\s*([0-9]+)\s*active cells"),
    "padded": re.compile(
        r"Padded layout\s*:\s*(\d+)\s*x\s*(\d+)\s*x\s*(\d+)\s*=\s*([0-9]+)\s*cells/field"
        rf"\s*\(\+{NUMBER}%\s*padding\),\s*row stride\s*(\d+)\s*B,\s*interior offset\s*(\d+)\s*B"
    ),
    "device_total_mib": re.compile(rf"Device memory\s*:\s*{NUMBER}\s*MiB total"),
    "params": re.compile(r"params\s*\((\d+)\s*slots x\s*(\d+)\s*B\)"),
    "cpml": re.compile(
        rf"Boundary\s*:\s*CPML\s*(\d+)\s*cells/face\s*\(m=(\d+),\s*R0=([0-9.eE+-]+),\s*kappa_max={NUMBER},\s*alpha_max={NUMBER}\s*S/m\)"
        rf"\s*\|\s*(\d+)\s*face-only psi slabs,\s*{NUMBER}\s*MiB psi \+\s*{NUMBER}\s*KiB LUT"
    ),
    "dispatch": re.compile(r"Dispatch\s*:\s*(\d+)\s*dispatches/step"),
    "adapter": re.compile(r"Adapter\s*:\s*(.+)"),
    "warmup": re.compile(r"Warm-up\s*:\s*([0-9]+)\s*steps"),
}
SLICE_RE = re.compile(r"Mid-plane Ez slice\s*:.*?max\|Ez\|\s*=\s*([0-9.eE+-]+)")
TAU = 32  # MAX_CPML_CELLS in copperwave-core/src/cpml.rs
LUT_BYTES = 6 * TAU * 16


def parse_sample(stdout: str) -> dict:
    sample: dict = {}
    for key, regex in PATTERNS.items():
        match = regex.search(stdout)
        if not match:
            raise ValueError(f"could not parse '{key}' from CLI output:\n{stdout}")
        if key in {"steps"}:
            continue
        if key == "percent_peak":
            sample[key] = float(match.group(2))
        elif key == "cell_updates":
            sample["steps"] = int(match.group(1))
            sample["cell_updates"] = int(match.group(2))
        elif key == "grid":
            sample["grid_dims"] = [int(match.group(1)), int(match.group(2)), int(match.group(3))]
            sample["active_cells"] = int(match.group(4))
        elif key == "padded":
            sample["padded_dims"] = [int(match.group(1)), int(match.group(2)), int(match.group(3))]
            sample["padded_cells"] = int(match.group(4))
            sample["padding_pct"] = float(match.group(5))
            sample["row_stride"] = int(match.group(6))
            sample["interior_offset"] = int(match.group(7))
        elif key == "params":
            sample["param_slots"] = int(match.group(1))
            sample["param_stride"] = int(match.group(2))
        elif key == "cpml":
            sample["cpml_cells"] = int(match.group(1))
            sample["cpml_order"] = int(match.group(2))
            sample["cpml_r0"] = float(match.group(3))
            sample["cpml_kappa_max"] = float(match.group(4))
            sample["cpml_alpha_max"] = float(match.group(5))
            sample["cpml_psi_slabs"] = int(match.group(6))
            sample["cpml_psi_mib_reported"] = float(match.group(7))
            sample["cpml_lut_kib_reported"] = float(match.group(8))
        elif key == "dispatch":
            sample["dispatches_per_step"] = int(match.group(1))
        elif key == "adapter":
            sample["adapter"] = match.group(1).strip()
        elif key == "warmup":
            sample["warmup_steps"] = int(match.group(1))
        elif key in {"steps"}:
            continue
        elif key in {"param_slots", "param_stride"}:
            sample[key] = int(match.group(1))
        elif key == "device_total_mib":
            sample["device_total_mib_reported"] = float(match.group(1))
        else:
            sample[key] = float(match.group(1))
    if "warmup_steps" not in sample:
        sample["warmup_steps"] = 0
    slice_match = SLICE_RE.search(stdout)
    if slice_match:
        sample["slice_max_abs_ez"] = float(slice_match.group(1))

    # Exact byte accounting from parsed geometry (independent of MiB display
    # rounding): fields, packed 2-bit material mask, parameter schedule, compact
    # 24-slab CPML psi storage, and the 3 KiB CPML LUT uniform buffer.
    padded_cells = sample["padded_cells"]
    active_cells = sample["active_cells"]
    nx, ny, nz = sample["grid_dims"]
    n = sample["cpml_cells"]
    field_bytes = padded_cells * 4
    material_bytes = math.ceil(active_cells / 16) * 4
    params_bytes = sample["param_slots"] * sample["param_stride"]
    psi_floats = 8 * n * (ny * nz + nx * nz + nx * ny)
    psi_bytes = psi_floats * 4
    stage1_bytes = 6 * field_bytes + material_bytes + params_bytes
    stage2_bytes = stage1_bytes + psi_bytes + LUT_BYTES
    sample["memory"] = {
        "stage1_device_bytes": stage1_bytes,
        "stage2_cpml_device_bytes": stage2_bytes,
        "stage1_device_mib": stage1_bytes / (1024.0 * 1024.0),
        "stage2_cpml_device_mib": stage2_bytes / (1024.0 * 1024.0),
        "overhead_bytes": stage2_bytes - stage1_bytes,
        "overhead_mib": (stage2_bytes - stage1_bytes) / (1024.0 * 1024.0),
        "overhead_pct": (stage2_bytes - stage1_bytes) / stage1_bytes * 100.0,
        "field_buffer_bytes": field_bytes,
        "material_buffer_bytes": material_bytes,
        "params_buffer_bytes": params_bytes,
        "cpml_psi_buffer_bytes": psi_bytes,
        "cpml_psi_floats": psi_floats,
        "cpml_lut_bytes": LUT_BYTES,
    }
    reported_mib = sample["device_total_mib_reported"]
    if abs(reported_mib - stage2_bytes / (1024.0 * 1024.0)) > 0.02:
        raise ValueError(
            f"device-memory accounting mismatch: CLI reports {reported_mib} MiB, "
            f"computed {stage2_bytes / (1024.0 * 1024.0):.4f} MiB"
        )
    return sample


def summarize(values: list[float]) -> dict:
    return {
        "min": min(values),
        "median": statistics.median(values),
        "mean": statistics.fmean(values),
        "max": max(values),
        "stdev": statistics.stdev(values) if len(values) > 1 else 0.0,
    }


def load_stage1() -> dict | None:
    path = ROOT / "benchmarks" / "results" / "stage1_b580.json"
    if not path.exists():
        return None
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return None


def markdown_report(record: dict) -> str:
    s = record["summary"]
    first = record["samples"][0]
    mem = first["memory"]
    lines = [
        "# CopperWave Stage 2 — Arc B580 CPML benchmark",
        "",
        f"- Generated (UTC): {record['generated_utc']}",
        f"- CLI: `{' '.join(record['command'])}`",
        f"- Adapter: {first['adapter']}",
        f"- Host: {record['host']['system']} {record['host']['release']} ({record['host']['machine']}), Python {record['host']['python']}",
        f"- Runs: {len(record['samples'])} (warm-up {first['warmup_steps']} steps excluded per run)",
        f"- Grid: {first['grid_dims'][0]} x {first['grid_dims'][1]} x {first['grid_dims'][2]} = {first['active_cells']:,} active cells; {first['padded_cells']:,} padded cells/field (+{first['padding_pct']:.1f}%)",
        f"- Timesteps: {first['steps']} per run, {first['cell_updates']:,} cell-updates",
        f"- Boundary: CPML {first['cpml_cells']} cells/face, m={first['cpml_order']}, R0={first['cpml_r0']:.1e}, kappa_max={first['cpml_kappa_max']}, alpha_max={first['cpml_alpha_max']} S/m; {first['cpml_psi_slabs']} face-only psi slabs",
        f"- Dispatches: {first['dispatches_per_step']}/step (base H/E + 6 H face slabs + 6 E face slabs)",
        f"- Traffic model: 48.25 B/cell/step = {first['traffic_gb']:.3f} GB/run (algorithmic lower bound, not a hardware counter)",
        "",
        "## Wall-clock performance (5 release runs)",
        "",
        "| Metric | Min | Median | Mean | Max | Std. dev. |",
        "|---|---:|---:|---:|---:|---:|",
    ]
    rows = [
        ("Wall-clock (ms)", None, 3),
        ("Throughput (MCells/s)", "mcells_per_sec", 2),
        ("Effective bandwidth (GB/s)", "effective_gbs", 2),
        ("Effective bandwidth (% of 456 GB/s)", "percent_peak", 2),
    ]
    for label, key, digits in rows:
        if key is None:
            stats = {k: v * 1000.0 for k, v in s["wall_s"].items()}
        else:
            stats = s[key]
        lines.append(
            f"| {label} | {stats['min']:.{digits}f} | {stats['median']:.{digits}f} | "
            f"{stats['mean']:.{digits}f} | {stats['max']:.{digits}f} | {stats['stdev']:.{digits}f} |"
        )
    lines += [
        "",
        "## Exact device-memory overhead vs Stage 1",
        "",
        "| Buffer group | Bytes | MiB |",
        "|---|---:|---:|",
        f"| Stage 1: 6 FP32 fields + 2-bit materials + params | {mem['stage1_device_bytes']:,} | {mem['stage1_device_mib']:.4f} |",
        f"| CPML: 24 face-only psi slabs (2,621,440 FP32) | {mem['cpml_psi_buffer_bytes']:,} | {mem['cpml_psi_buffer_bytes'] / 1048576.0:.4f} |",
        f"| CPML: electric/magnetic coefficient LUTs (6 × 32 × vec4) | {mem['cpml_lut_bytes']:,} | {mem['cpml_lut_bytes'] / 1048576.0:.6f} |",
        f"| **Stage 2 CPML total** | **{mem['stage2_cpml_device_bytes']:,}** | **{mem['stage2_cpml_device_mib']:.4f}** |",
        f"| **Overhead vs Stage 1** | **+{mem['overhead_bytes']:,}** | **+{mem['overhead_mib']:.4f} (+{mem['overhead_pct']:.2f}%)** |",
        "",
        f"Field buffers are {mem['field_buffer_bytes']:,} B each, materials {mem['material_buffer_bytes']:,} B, params {mem['params_buffer_bytes']:,} B ({first['param_slots']} slots x {first['param_stride']} B).",
        "",
        "## Notes",
        "",
        "- Timing spans `queue.submit` through `device.poll(wait)`; command recording, shader compilation, upload and readback are excluded.",
        "- The effective-bandwidth denominator is the same 48.25 B/cell-step model as Stage 1. CPML face dispatches perform additional field and psi traffic, so this figure is a conservative Stage 1-comparable throughput metric rather than total DRAM utilization.",
        "- CPML auxiliaries live only in 24 compact face slabs; no full-grid psi arrays are allocated and the interior `update_h`/`update_e` kernels contain no CPML branches.",
    ]
    if record.get("vs_stage1"):
        cmp = record["vs_stage1"]
        lines += [
            "",
            "## Versus Stage 1 (median)",
            "",
            "| Metric | Stage 1 (PEC) | Stage 2 (CPML) | Ratio / delta |",
            "|---|---:|---:|---:|",
            f"| Wall-clock (ms) | {cmp['stage1_wall_ms']:.3f} | {cmp['stage2_wall_ms']:.3f} | {cmp['time_ratio']:.3f}x |",
            f"| Throughput (MCells/s) | {cmp['stage1_mcells']:.2f} | {cmp['stage2_mcells']:.2f} | {cmp['mcells_ratio']:.3f}x |",
            f"| Effective bandwidth (GB/s) | {cmp['stage1_gbs']:.2f} | {cmp['stage2_gbs']:.2f} | {cmp['gbs_ratio']:.3f}x |",
            f"| Device memory (MiB) | {cmp['stage1_mib']:.4f} | {cmp['stage2_mib']:.4f} | +{cmp['memory_overhead_mib']:.4f} MiB |",
        ]
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=DEFAULT_EXE, help="path to the copperwave release binary")
    parser.add_argument("--runs", type=int, default=5, help="number of timed process invocations")
    parser.add_argument("--warmup", type=int, default=16, help="warm-up steps passed to the CLI")
    parser.add_argument("--json-out", type=Path, default=ROOT / "benchmarks" / "results" / "stage2_b580.json")
    parser.add_argument("--md-out", type=Path, default=ROOT / "benchmarks" / "results" / "stage2_b580.md")
    parser.add_argument("--extra-arg", action="append", default=[], help="extra argument passed through to copperwave (repeatable)")
    args = parser.parse_args()

    if not args.exe.exists():
        parser.error(f"release binary not found at {args.exe}; run `cargo build --release -p copperwave-cli` first")
    if args.runs < 1:
        parser.error("--runs must be at least 1")

    command = [str(args.exe), "--boundary", "cpml", "--warmup", str(args.warmup), *args.extra_arg]
    samples = []
    for index in range(args.runs):
        completed = subprocess.run(command, capture_output=True, text=True, check=False)
        if completed.returncode != 0:
            sys.stderr.write(completed.stdout)
            sys.stderr.write(completed.stderr)
            raise SystemExit(f"copperwave exited with code {completed.returncode} on run {index + 1}")
        sample = parse_sample(completed.stdout)
        samples.append(sample)
        print(
            f"run {index + 1}/{args.runs}: {sample['wall_s'] * 1e3:7.3f} ms, "
            f"{sample['mcells_per_sec']:8.2f} MCells/s, "
            f"{sample['effective_gbs']:7.2f} GB/s ({sample['percent_peak']:.2f} %)"
        )

    keys = ["wall_s", "mcells_per_sec", "traffic_gb", "effective_gbs", "percent_peak"]
    summary = {key: summarize([sample[key] for sample in samples]) for key in keys}
    first = samples[0]
    record = {
        "schema": "copperwave.stage2.benchmark.v1",
        "generated_utc": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
        "command": command,
        "host": {
            "system": platform.system(),
            "release": platform.release(),
            "machine": platform.machine(),
            "python": platform.python_version(),
        },
        "traffic_model_bytes_per_cell_step": 48.25,
        "peak_bandwidth_gbs": 456.0,
        "config": {
            "boundary": "cpml",
            "cpml_cells": first["cpml_cells"],
            "cpml_order": first["cpml_order"],
            "cpml_r0": first["cpml_r0"],
            "cpml_kappa_max": first["cpml_kappa_max"],
            "cpml_alpha_max": first["cpml_alpha_max"],
            "dispatches_per_step": first["dispatches_per_step"],
            "grid_dims": first["grid_dims"],
            "padded_dims": first["padded_dims"],
            "param_slots": first["param_slots"],
            "param_stride": first["param_stride"],
            "warmup_steps": first["warmup_steps"],
            "steps": first["steps"],
        },
        "memory": first["memory"],
        "samples": samples,
        "summary": summary,
    }

    stage1 = load_stage1()
    if stage1 and stage1.get("summary"):
        s1 = stage1["summary"]
        stage1_wall_ms = s1["wall_s"]["median"] * 1000.0
        stage2_wall_ms = summary["wall_s"]["median"] * 1000.0
        record["vs_stage1"] = {
            "stage1_wall_ms": stage1_wall_ms,
            "stage2_wall_ms": stage2_wall_ms,
            "time_ratio": stage2_wall_ms / stage1_wall_ms,
            "stage1_mcells": s1["mcells_per_sec"]["median"],
            "stage2_mcells": summary["mcells_per_sec"]["median"],
            "mcells_ratio": summary["mcells_per_sec"]["median"] / s1["mcells_per_sec"]["median"],
            "stage1_gbs": s1["effective_gbs"]["median"],
            "stage2_gbs": summary["effective_gbs"]["median"],
            "gbs_ratio": summary["effective_gbs"]["median"] / s1["effective_gbs"]["median"],
            "stage1_mib": first["memory"]["stage1_device_mib"],
            "stage2_mib": first["memory"]["stage2_cpml_device_mib"],
            "memory_overhead_mib": first["memory"]["overhead_mib"],
        }

    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.md_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
    args.md_out.write_text(markdown_report(record), encoding="utf-8")

    median = summary["wall_s"]["median"] * 1e3
    print(
        f"median: {median:.3f} ms, {summary['mcells_per_sec']['median']:.2f} MCells/s, "
        f"{summary['effective_gbs']['median']:.2f} GB/s ({summary['percent_peak']['median']:.2f} % of 456 GB/s)"
    )
    print(
        f"device memory: {first['memory']['stage2_cpml_device_bytes']:,} B "
        f"({first['memory']['stage2_cpml_device_mib']:.4f} MiB), "
        f"overhead vs Stage 1: +{first['memory']['overhead_bytes']:,} B "
        f"(+{first['memory']['overhead_mib']:.4f} MiB, +{first['memory']['overhead_pct']:.2f}%)"
    )
    print(f"wrote {args.json_out}")
    print(f"wrote {args.md_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
