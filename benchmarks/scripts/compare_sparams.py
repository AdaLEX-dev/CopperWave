#!/usr/bin/env python3
"""Compare CopperWave and openEMS Touchstone results.

Computes RMS/peak |ΔS11| and |ΔS21| (dB), resonance shift, passivity and
runtime speed-up when both sides are available. If openEMS has not been run,
writes an explicit ``openems_status: "pending"`` record and never invents
openEMS data. Pure Python standard library.
"""

from __future__ import annotations

import argparse
import csv
import datetime as dt
import json
import math
from pathlib import Path

from sparam_io import TouchstoneData, column_powers, db, load_touchstone

ROOT = Path(__file__).resolve().parents[2]
RESULTS = ROOT / "benchmarks" / "results"
BOARDS = ("microstrip_50ohm", "meander_2g4")


def touchstone_paths(results_dir: Path, name: str) -> tuple[Path, Path, str]:
    extension = "s2p" if name == "microstrip_50ohm" else "s1p"
    cw = results_dir / f"{name}_copperwave_b580.{extension}"
    em = results_dir / "openems" / f"{name}_openems.{extension}"
    return cw, em, extension


def _interp(data: TouchstoneData, freq_ghz: float, out_port: int, in_port: int) -> complex | None:
    frequencies = data.frequencies_ghz
    if not frequencies or freq_ghz < frequencies[0] - 1e-12 or freq_ghz > frequencies[-1] + 1e-12:
        return None
    if freq_ghz <= frequencies[0]:
        return data.s_at(0, out_port, in_port)
    if freq_ghz >= frequencies[-1]:
        return data.s_at(len(frequencies) - 1, out_port, in_port)
    for index in range(len(frequencies) - 1):
        f0, f1 = frequencies[index], frequencies[index + 1]
        if f0 <= freq_ghz <= f1:
            t = 0.0 if f1 == f0 else (freq_ghz - f0) / (f1 - f0)
            return data.s_at(index, out_port, in_port) * (1.0 - t) + data.s_at(index + 1, out_port, in_port) * t
    return None


def resonance(data: TouchstoneData) -> dict:
    best_index = min(range(len(data.frequencies_ghz)), key=lambda index: abs(data.s_at(index, 0, 0)))
    return {
        "frequency_ghz": round(data.frequencies_ghz[best_index], 6),
        "dip_db": round(db(data.s_at(best_index, 0, 0)), 4),
    }


def passivity_summary(data: TouchstoneData) -> dict:
    powers = column_powers(data)
    return {
        "pass": all(power <= 1.02 for power in powers),
        "max_column_power": round(max(powers), 6),
        "max_column_power_by_port": [round(power, 6) for power in powers],
    }


def compare_data(cw: TouchstoneData, em: TouchstoneData) -> dict:
    if cw.port_count != em.port_count:
        raise ValueError(f"port count mismatch: CopperWave {cw.port_count} vs openEMS {em.port_count}")
    s11_delta_db: list[float] = []
    s21_delta_db: list[float] = []
    rows: list[tuple[float, complex, complex | None]] = []
    for freq in cw.frequencies_ghz:
        cw_s11 = _interp(cw, freq, 0, 0)
        em_s11 = _interp(em, freq, 0, 0)
        if cw_s11 is None or em_s11 is None:
            continue
        s11_delta_db.append(db(cw_s11) - db(em_s11))
        rows.append((freq, cw_s11, em_s11))
        if cw.port_count > 1:
            cw_s21 = _interp(cw, freq, 1, 0)
            em_s21 = _interp(em, freq, 1, 0)
            if cw_s21 is not None and em_s21 is not None:
                s21_delta_db.append(db(cw_s21) - db(em_s21))
    if not s11_delta_db:
        raise ValueError("no overlapping frequency points between CopperWave and openEMS files")

    def stats(values: list[float]) -> dict | None:
        if not values:
            return None
        return {
            "rms_db": round(math.sqrt(sum(v * v for v in values) / len(values)), 4),
            "peak_db": round(max(abs(v) for v in values), 4),
            "mean_signed_db": round(sum(values) / len(values), 4),
            "samples": len(values),
        }

    cw_res = resonance(cw)
    em_res = resonance(em)
    comparison = {
        "s11_delta": stats(s11_delta_db),
        "s21_delta": stats(s21_delta_db),
        "resonance_shift_ghz": round(cw_res["frequency_ghz"] - em_res["frequency_ghz"], 6),
        "copperwave_resonance": cw_res,
        "openems_resonance": em_res,
        "copperwave_passivity": passivity_summary(cw),
        "openems_passivity": passivity_summary(em),
    }
    if cw.port_count > 1:
        cw_refl = max(abs(cw.s_at(i, 1, 0) - cw.s_at(i, 0, 1)) for i in range(len(cw.frequencies_ghz)))
        em_refl = max(abs(em.s_at(i, 1, 0) - em.s_at(i, 0, 1)) for i in range(len(em.frequencies_ghz)))
        comparison["copperwave_reciprocity_max_abs_delta"] = round(cw_refl, 6)
        comparison["openems_reciprocity_max_abs_delta"] = round(em_refl, 6)
    return comparison


def _rel_to_root(path: Path) -> str:
    try:
        return str(path.resolve().relative_to(ROOT)).replace("\\", "/")
    except ValueError:
        return str(path.resolve()).replace("\\", "/")


def _load_json(path: Path) -> dict | None:
    if not path.exists():
        return None
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return None


def _wall_from_timing(path: Path) -> float | None:
    if not path.exists():
        return None
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith("wall_s="):
            try:
                return float(line.split("=", 1)[1])
            except ValueError:
                return None
    return None


def process_board(results_dir: Path, name: str, openems_status_record: dict | None) -> dict:
    cw_ts_path, em_ts_path, extension = touchstone_paths(results_dir, name)
    cw_json_path = results_dir / f"{name}_copperwave_b580.json"
    cw_record = _load_json(cw_json_path)
    cw_data = load_touchstone(cw_ts_path) if cw_ts_path.exists() else None
    em_data = load_touchstone(em_ts_path) if em_ts_path.exists() else None
    status = (openems_status_record or {}).get("openems_status", "pending")
    reason = (openems_status_record or {}).get("reason")
    record: dict = {
        "schema": "copperwave.stage4.comparison.v1",
        "generated_utc": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
        "board_name": name,
        "copperwave_touchstone": _rel_to_root(cw_ts_path) if cw_ts_path.exists() else None,
        "openems_touchstone": _rel_to_root(em_ts_path) if em_ts_path.exists() else None,
        "copperwave_metrics": cw_record.get("s_parameters") if cw_record else None,
        "copperwave_summary": cw_record.get("summary") if cw_record else None,
        "openems": None,
        "deltas": None,
        "speedup": None,
    }
    if cw_data is None:
        record.update({"openems_status": "pending", "reason": "CopperWave Touchstone output is missing; run run_board_bench.py --all first"})
        return record
    if status == "completed" and em_data is not None:
        comparison = compare_data(cw_data, em_data)
        cw_wall = None
        if cw_record and cw_record.get("summary"):
            cw_wall = cw_record["summary"]["wall_s"]["median"]
        em_wall = _wall_from_timing(results_dir / "openems" / f"{name}_openems_timing.txt")
        speedup = None
        if cw_wall and em_wall:
            speedup = {
                "copperwave_wall_s": cw_wall,
                "openems_wall_s": em_wall,
                "speedup_openems_over_copperwave": round(em_wall / cw_wall, 3),
                "note": "CopperWave timed GPU queue-to-idle solve; openEMS script wall clock includes RunOpenEMS + calcPort for all excitations. Not a like-for-like CPU/GPU power measurement.",
            }
        record.update(
            {
                "openems_status": "completed",
                "openems_metrics": {
                    "resonance": resonance(em_data),
                    "passivity": passivity_summary(em_data),
                    "points": len(em_data.frequencies_ghz),
                },
                "deltas": comparison,
                "speedup": speedup,
            }
        )
    else:
        record.update(
            {
                "openems_status": "pending",
                "reason": reason or "openEMS reference results not available on this machine",
                "exact_commands": (openems_status_record or {}).get("exact_commands", []),
            }
        )
    return record


def write_outputs(results_dir: Path, record: dict) -> None:
    name = record["board_name"]
    json_path = results_dir / f"{name}_b580_vs_openems.json"
    md_path = results_dir / f"{name}_b580_vs_openems.md"
    csv_path = results_dir / f"{name}_b580_vs_openems.csv"
    json_path.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
    lines = [
        f"# CopperWave vs openEMS — {name}",
        "",
        f"- Generated (UTC): {record['generated_utc']}",
        f"- openEMS status: **{record['openems_status']}**",
        f"- CopperWave Touchstone: `{record['copperwave_touchstone']}`",
        f"- openEMS Touchstone: `{record['openems_touchstone']}`",
    ]
    if record["openems_status"] != "completed":
        lines += [
            f"- Reason: {record.get('reason')}",
            "",
            "## Pending openEMS comparison",
            "",
            "No openEMS numbers were generated or estimated on this machine. Run the following commands once openEMS and Octave/MATLAB are installed:",
            "",
            "```text",
            *[str(cmd) for cmd in record.get("exact_commands", [])],
            "```",
        ]
    else:
        deltas = record["deltas"]
        lines += [
            "",
            "## Deltas (CopperWave vs openEMS)",
            "",
            "| Metric | Value |",
            "|---|---:|",
            f"| |ΔS11| RMS (dB) | {deltas['s11_delta']['rms_db']:.3f} |",
            f"| |ΔS11| peak (dB) | {deltas['s11_delta']['peak_db']:.3f} |",
        ]
        if deltas.get("s21_delta"):
            lines += [
                f"| |ΔS21| RMS (dB) | {deltas['s21_delta']['rms_db']:.3f} |",
                f"| |ΔS21| peak (dB) | {deltas['s21_delta']['peak_db']:.3f} |",
            ]
        lines += [
            f"| Resonance shift (GHz) | {deltas['resonance_shift_ghz']:+.4f} |",
            f"| CopperWave passivity | {deltas['copperwave_passivity']['pass']} (max {deltas['copperwave_passivity']['max_column_power']:.4f}) |",
            f"| openEMS passivity | {deltas['openems_passivity']['pass']} (max {deltas['openems_passivity']['max_column_power']:.4f}) |",
        ]
        if record.get("speedup"):
            lines.append(f"| Wall speed-up (openEMS/CopperWave) | {record['speedup']['speedup_openems_over_copperwave']:.2f}× |")
    md_path.write_text("\n".join(lines) + "\n", encoding="utf-8")

    # CSV: always include CopperWave values; openEMS/delta columns are blank while pending.
    cw_path = Path(record["copperwave_touchstone"]) if record["copperwave_touchstone"] else None
    cw_data = load_touchstone(cw_path) if cw_path and cw_path.exists() else None
    em_path = Path(record["openems_touchstone"]) if record["openems_touchstone"] else None
    em_data = load_touchstone(em_path) if em_path and em_path.exists() and record["openems_status"] == "completed" else None
    fieldnames = ["freq_ghz", "openems_status", "copperwave_s11_db", "openems_s11_db", "delta_s11_db", "copperwave_s21_db", "openems_s21_db", "delta_s21_db"]
    with csv_path.open("w", encoding="utf-8", newline="") as handle:
        writer = csv.DictWriter(handle, fieldnames=fieldnames)
        writer.writeheader()
        if cw_data is not None:
            for index, freq in enumerate(cw_data.frequencies_ghz):
                row = {
                    "freq_ghz": f"{freq:.9f}",
                    "openems_status": record["openems_status"],
                    "copperwave_s11_db": f"{db(cw_data.s_at(index, 0, 0)):.4f}",
                    "openems_s11_db": "",
                    "delta_s11_db": "",
                    "copperwave_s21_db": "",
                    "openems_s21_db": "",
                    "delta_s21_db": "",
                }
                if cw_data.port_count > 1:
                    cw_s21 = cw_data.s_at(index, 1, 0)
                    row["copperwave_s21_db"] = f"{db(cw_s21):.4f}"
                    if em_data is not None:
                        em_s11 = _interp(em_data, freq, 0, 0)
                        em_s21 = _interp(em_data, freq, 1, 0)
                        if em_s11 is not None:
                            row["openems_s11_db"] = f"{db(em_s11):.4f}"
                            row["delta_s11_db"] = f"{db(cw_data.s_at(index, 0, 0)) - db(em_s11):.4f}"
                        if em_s21 is not None:
                            row["openems_s21_db"] = f"{db(em_s21):.4f}"
                            row["delta_s21_db"] = f"{db(cw_s21) - db(em_s21):.4f}"
                elif em_data is not None:
                    em_s11 = _interp(em_data, freq, 0, 0)
                    if em_s11 is not None:
                        row["openems_s11_db"] = f"{db(em_s11):.4f}"
                        row["delta_s11_db"] = f"{db(cw_data.s_at(index, 0, 0)) - db(em_s11):.4f}"
                writer.writerow(row)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--results-dir", type=Path, default=RESULTS)
    args = parser.parse_args()
    results_dir = args.results_dir.resolve()
    status_record = _load_json(results_dir / "openems_status.json")
    for name in BOARDS:
        record = process_board(results_dir, name, status_record)
        write_outputs(results_dir, record)
        print(f"{name}: openEMS status = {record['openems_status']} ({results_dir / (name + '_b580_vs_openems.json')})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
