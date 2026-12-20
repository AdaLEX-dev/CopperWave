#!/usr/bin/env python3
"""Run and summarize the CopperWave Stage 1 Arc B580 kernel benchmark.

Pure standard-library Python 3. Executes the release CLI repeatedly, parses the
wall-clock / throughput / effective-bandwidth lines, and writes JSON and Markdown
records under benchmarks/results/.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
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
    "padded_cells": re.compile(r"Padded layout\s*:.*?=\s*([0-9]+)\s*cells/field"),
    "padding_pct": re.compile(rf"Padded layout\s*:.*?\+{NUMBER}%\s*padding"),
    "total_mib": re.compile(rf"Device memory\s*:\s*{NUMBER}\s*MiB total"),
    "row_stride": re.compile(r"row stride\s*([0-9]+)\s*B"),
    "interior_offset": re.compile(r"interior offset\s*([0-9]+)\s*B"),
}
ADAPTER_RE = re.compile(r"Adapter\s*:\s*(.+)")
WARMUP_RE = re.compile(r"Warm-up\s*:\s*([0-9]+)\s*steps")


def parse_sample(stdout: str) -> dict:
    sample: dict = {}
    for key, regex in PATTERNS.items():
        match = regex.search(stdout)
        if not match:
            raise ValueError(f"could not parse '{key}' from CLI output:\n{stdout}")
        if key == "percent_peak":
            sample[key] = float(match.group(2))
        elif key == "cell_updates":
            sample["steps"] = int(match.group(1))
            sample["cell_updates"] = int(match.group(2))
        elif key == "steps":
            continue
        elif key in {"padded_cells", "row_stride", "interior_offset"}:
            sample[key] = int(match.group(1))
        else:
            sample[key] = float(match.group(1))
    adapter = ADAPTER_RE.search(stdout)
    warmup = WARMUP_RE.search(stdout)
    sample["adapter"] = adapter.group(1).strip() if adapter else "unknown"
    sample["warmup_steps"] = int(warmup.group(1)) if warmup else 0
    return sample


def summarize(values: list[float]) -> dict:
    return {
        "min": min(values),
        "median": statistics.median(values),
        "mean": statistics.fmean(values),
        "max": max(values),
        "stdev": statistics.stdev(values) if len(values) > 1 else 0.0,
    }


def markdown_report(record: dict) -> str:
    s = record["summary"]
    first = record["samples"][0]
    lines = [
        "# CopperWave Stage 1 — Arc B580 kernel benchmark",
        "",
        f"- Generated (UTC): {record['generated_utc']}",
        f"- CLI: `{' '.join(record['command'])}`",
        f"- Adapter: {first['adapter']}",
        f"- Host: {record['host']['system']} {record['host']['release']} ({record['host']['machine']}), Python {record['host']['python']}",
        f"- Runs: {len(record['samples'])} (warm-up {first['warmup_steps']} steps excluded per run)",
        f"- Grid updates: {first['steps']} steps × {first['cell_updates'] // first['steps']:,} cells = {first['cell_updates']:,}",
        f"- Traffic model: 48.25 B/cell/step = {first['traffic_gb']:.3f} GB/run (algorithmic lower bound, not a hardware counter)",
        "",
        "| Metric | Min | Median | Mean | Max | Std. dev. |",
        "|---|---:|---:|---:|---:|---:|",
    ]
    rows = [
        ("Wall-clock (s)", "wall_s", 6),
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
        "## Layout and memory",
        "",
        f"- Padded cells per field: {first['padded_cells']:,} (+{first['padding_pct']:.1f} % over active cells)",
        f"- Row stride: {first['row_stride']} B; interior row offset: {first['interior_offset']} B (32-byte sector aligned)",
        f"- Total persistent device memory: {first['total_mib']:.2f} MiB",
        "",
        "## Notes",
        "",
        "- Timing spans `queue.submit` through `device.poll(wait)`; command recording, shader compilation, upload and readback are excluded.",
        "- The effective-bandwidth denominator is an algorithmic traffic model. Cache reuse and halo padding mean hardware DRAM counters will differ.",
    ]
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=DEFAULT_EXE, help="path to the copperwave release binary")
    parser.add_argument("--runs", type=int, default=5, help="number of timed process invocations")
    parser.add_argument("--warmup", type=int, default=16, help="warm-up steps passed to the CLI")
    parser.add_argument("--json-out", type=Path, default=ROOT / "benchmarks" / "results" / "stage1_b580.json")
    parser.add_argument("--md-out", type=Path, default=ROOT / "benchmarks" / "results" / "stage1_b580.md")
    parser.add_argument("--extra-arg", action="append", default=[], help="extra argument passed through to copperwave (repeatable)")
    args = parser.parse_args()

    if not args.exe.exists():
        parser.error(f"release binary not found at {args.exe}; run `cargo build --release -p copperwave-cli` first")
    if args.runs < 1:
        parser.error("--runs must be at least 1")

    command = [str(args.exe), "--warmup", str(args.warmup), *args.extra_arg]
    samples = []
    for index in range(args.runs):
        completed = subprocess.run(command, capture_output=True, text=True, check=False)
        if completed.returncode != 0:
            sys.stderr.write(completed.stdout)
            sys.stderr.write(completed.stderr)
            raise SystemExit(f"copperwave exited with code {completed.returncode} on run {index + 1}")
        samples.append(parse_sample(completed.stdout))
        print(
            f"run {index + 1}/{args.runs}: {samples[-1]['wall_s'] * 1e3:7.3f} ms, "
            f"{samples[-1]['mcells_per_sec']:8.2f} MCells/s, "
            f"{samples[-1]['effective_gbs']:7.2f} GB/s ({samples[-1]['percent_peak']:.2f} %)"
        )

    keys = [
        "wall_s",
        "mcells_per_sec",
        "traffic_gb",
        "effective_gbs",
        "percent_peak",
    ]
    summary = {key: summarize([sample[key] for sample in samples]) for key in keys}
    record = {
        "schema": "copperwave.stage1.benchmark.v1",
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
        "samples": samples,
        "summary": summary,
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
    print(f"wrote {args.json_out}")
    print(f"wrote {args.md_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
