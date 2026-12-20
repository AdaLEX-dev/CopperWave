#!/usr/bin/env python3
"""Export combined Stage 4 JSON/CSV/Markdown summary tables for paper and site.

Reads the per-board CopperWave result JSONs, optional openEMS comparison JSONs
and ``openems_status.json``. Never fabricates missing openEMS values.
"""

from __future__ import annotations

import argparse
import csv
import datetime as dt
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RESULTS = ROOT / "benchmarks" / "results"
BOARDS = ("microstrip_50ohm", "meander_2g4")


def load(path: Path) -> dict | None:
    if not path.exists():
        return None
    return json.loads(path.read_text(encoding="utf-8"))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--results-dir", type=Path, default=RESULTS)
    args = parser.parse_args()
    results_dir = args.results_dir.resolve()
    openems_status = load(results_dir / "openems_status.json") or {"openems_status": "pending", "reason": "openems_status.json missing"}
    rows = []
    for name in BOARDS:
        cw = load(results_dir / f"{name}_copperwave_b580.json")
        cmp_record = load(results_dir / f"{name}_b580_vs_openems.json")
        if cw is None:
            continue
        first = cw["samples"][0]
        metrics = cw["s_parameters"]
        row = {
            "board": name,
            "title": cw.get("title"),
            "class": cw.get("class"),
            "grid": "x".join(str(v) for v in cw["voxel"]["grid_dims"]),
            "active_cells": cw["voxel"]["active_cells"],
            "steps": first["total_steps"],
            "excitation_runs": first["excitation_runs"],
            "wall_ms_median": round(cw["summary"]["wall_s"]["median"] * 1e3, 3),
            "mcells_per_sec_median": round(cw["summary"]["mcells_per_sec"]["median"], 2),
            "effective_gbs_median": round(cw["summary"]["effective_gbs"]["median"], 2),
            "percent_peak_median": round(cw["summary"]["percent_peak"]["median"], 2),
            "device_mib": round(first["memory"]["total_device_mib"], 3),
            "s11_dip_db": metrics["resonance"]["dip_db"],
            "s11_dip_ghz": metrics["resonance"]["frequency_ghz"],
            "s11_band_min_db": metrics["s11"]["min_db"],
            "s11_band_max_db": metrics["s11"]["max_db"],
            "s21_band_min_db": metrics.get("s21", {}).get("min_db"),
            "s21_band_max_db": metrics.get("s21", {}).get("max_db"),
            "passivity_pass": metrics["passivity"]["pass"],
            "passivity_max_column_power": metrics["passivity"]["max_column_power"],
            "reciprocity_pass": metrics["reciprocity"]["pass"] if metrics.get("reciprocity") else None,
            "reciprocity_max_abs_delta": metrics["reciprocity"]["max_abs_delta"] if metrics.get("reciprocity") else None,
            "touchstone": cw.get("touchstone_path"),
            "openems_status": openems_status.get("openems_status", "pending"),
        }
        if cmp_record and cmp_record.get("openems_status") == "completed":
            row["openems_status"] = "completed"
            row["delta_s11_rms_db"] = cmp_record["deltas"]["s11_delta"]["rms_db"]
            row["delta_s11_peak_db"] = cmp_record["deltas"]["s11_delta"]["peak_db"]
            if cmp_record["deltas"].get("s21_delta"):
                row["delta_s21_rms_db"] = cmp_record["deltas"]["s21_delta"]["rms_db"]
                row["delta_s21_peak_db"] = cmp_record["deltas"]["s21_delta"]["peak_db"]
            row["resonance_shift_ghz"] = cmp_record["deltas"]["resonance_shift_ghz"]
            if cmp_record.get("speedup"):
                row["speedup_openems_over_copperwave"] = cmp_record["speedup"]["speedup_openems_over_copperwave"]
        rows.append(row)
    summary = {
        "schema": "copperwave.stage4.summary.v1",
        "generated_utc": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
        "openems_status": openems_status.get("openems_status", "pending"),
        "openems_reason": openems_status.get("reason"),
        "exact_commands": openems_status.get("exact_commands", []),
        "boards": rows,
    }
    (results_dir / "stage4_summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    fieldnames: list[str] = []
    for row in rows:
        for key in row:
            if key not in fieldnames:
                fieldnames.append(key)
    if fieldnames:
        with (results_dir / "stage4_summary.csv").open("w", encoding="utf-8", newline="") as handle:
            writer = csv.DictWriter(handle, fieldnames=fieldnames)
            writer.writeheader()
            for row in rows:
                writer.writerow(row)
    lines = [
        "# CopperWave Stage 4 summary — B580 S-parameters, Touchstone and openEMS harness",
        "",
        f"- Generated (UTC): {summary['generated_utc']}",
        f"- openEMS status: **{summary['openems_status']}**",
    ]
    if summary["openems_status"] != "completed":
        lines.append(f"- openEMS note: {summary.get('openems_reason')}")
    lines += [
        "",
        "| Board | Grid | Active cells | Steps | Wall (ms, median) | MCells/s | GB/s | % peak | Passivity | S11 dip | Touchstone | openEMS |",
        "|---|---|---:|---:|---:|---:|---:|---:|---|---:|---|---|",
    ]
    for row in rows:
        passivity = "PASS" if row["passivity_pass"] else "FAIL"
        lines.append(
            f"| {row['board']} | {row['grid']} | {row['active_cells']:,} | {row['steps']:,} | {row['wall_ms_median']:.3f} | "
            f"{row['mcells_per_sec_median']:.2f} | {row['effective_gbs_median']:.2f} | {row['percent_peak_median']:.2f} | "
            f"{passivity} | {row['s11_dip_db']:.2f} dB @ {row['s11_dip_ghz']:.3f} GHz | `{row['touchstone']}` | {row['openems_status']} |"
        )
    if summary["openems_status"] != "completed":
        lines += [
            "",
            "## Pending openEMS measurements",
            "",
            "openEMS/Octave/MATLAB was not available on the run host. No openEMS S-parameters or deltas are present in these tables. The generated Octave/openEMS scripts are under `benchmarks/results/openems/`.",
            "",
            "```text",
            *[str(cmd) for cmd in summary.get("exact_commands", [])],
            "```",
        ]
    (results_dir / "stage4_summary.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"wrote {results_dir / 'stage4_summary.json'}")
    print(f"wrote {results_dir / 'stage4_summary.csv'}")
    print(f"wrote {results_dir / 'stage4_summary.md'}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
