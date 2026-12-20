#!/usr/bin/env python3
"""Run a Stage 4 benchmark board on CopperWave and record S-parameters.

Reads ``benchmarks/boards/<name>/board.json``, launches the release CLI with the
Stage 3/4 board import + multi-port S-parameter flags, saves the Touchstone
file plus material/Ez PPM slices, and writes JSON/CSV/Markdown records under
``benchmarks/results/``. Pure Python standard library.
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

from sparam_io import TouchstoneData, column_powers, db, load_touchstone

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_EXE = ROOT / "target" / "release" / ("copperwave.exe" if sys.platform == "win32" else "copperwave")
NUMBER = r"([0-9]+(?:\.[0-9]+)?)"

PATTERNS = {
    "adapter": re.compile(r"Adapter\s*:\s*(.+)"),
    "grid": re.compile(r"Grid\s*:\s*(\d+)\s*x\s*(\d+)\s*x\s*(\d+)\s*=\s*([0-9]+)\s*active cells"),
    "padded": re.compile(
        r"Padded layout\s*:\s*(\d+)\s*x\s*(\d+)\s*x\s*(\d+)\s*=\s*([0-9]+)\s*cells/field"
        rf"\s*\(\+{NUMBER}%\s*padding\),\s*row stride\s*(\d+)\s*B,\s*interior offset\s*(\d+)\s*B"
    ),
    "voxel_line": re.compile(
        rf"Voxelization\s*:\s*cell={NUMBER}\s*mm,\s*air=(\d+)\s*cells,\s*CPML-margin=(\d+)\s*cells,"
        r"\s*board offset=\((\d+),\s*(\d+),\s*(\d+)\),\s*span=\((\d+),\s*(\d+),\s*(\d+)\),"
        r"\s*grid=(\d+)x(\d+)x(\d+),\s*padded=(\d+)x(\d+)x(\d+),\s*copper fill=([0-9.]+)%"
    ),
    "outline": re.compile(
        rf"Board outline\s*:\s*KiCad mm x=\[{NUMBER},\s*{NUMBER}\],\s*y=\[{NUMBER},\s*{NUMBER}\],\s*(\d+)\s*loop\(s\)(.*?), stackup=(\w+)"
    ),
    "stackup": re.compile(r"Stackup layers\s*:\s*(.+)"),
    "voxel_counts": re.compile(r"Voxel counts\s*:\s*vacuum=(\d+)\s*FR-4=(\d+)\s*PEC=(\d+)\s*total=(\d+)"),
    "port_map": re.compile(r"Port map\s*:\s*(\d+)\s*port\(s\),\s*(\d+)\s*gap cell"),
    "device_mib": re.compile(rf"Device memory\s*:\s*{NUMBER}\s*MiB total"),
    "params": re.compile(r"params\s*\((\d+)\s*slots x\s*(\d+)\s*B\)"),
    "cpml": re.compile(
        rf"Boundary\s*:\s*CPML\s*(\d+)\s*cells/face\s*\(m=(\d+),\s*R0=([0-9.eE+-]+),\s*kappa_max={NUMBER},\s*alpha_max={NUMBER}\s*S/m\)"
        rf"\s*\|\s*(\d+)\s*face-only psi slabs,\s*{NUMBER}\s*MiB psi \+\s*{NUMBER}\s*KiB LUT"
    ),
    "discretization": re.compile(
        rf"Discretization\s*:\s*dx\s*=\s*{NUMBER}\s*mm,\s*dt\s*=\s*{NUMBER}\s*ps,\s*CFL S\s*=\s*{NUMBER},\s*ce_base\s*=\s*{NUMBER},\s*ch\s*=\s*{NUMBER}"
    ),
    "excitation": re.compile(
        rf"Excitation\s*:\s*Gaussian-modulated Thevenin pulse, f0\s*=\s*{NUMBER}\s*GHz,\s*tau\s*=\s*{NUMBER}\s*steps,\s*t0\s*=\s*{NUMBER}\s*steps,\s*Vs amplitude\s*=\s*{NUMBER}\s*V"
    ),
    "excitation_fft": re.compile(
        rf"Excitation FFT\s*:\s*(\d+)-point FFT,\s*peak\s*=\s*{NUMBER}\s*GHz,\s*-3 dB band\s*=\s*\[{NUMBER},\s*{NUMBER}\]\s*GHz,\s*DC/peak\s*=\s*([0-9.eE+-]+)\s*dB"
    ),
    "excitations": re.compile(r"Excitations\s*:\s*(\d+)\s*run\(s\)\s*over\s*(\d+)\s*port\(s\),\s*(\d+)\s*timed steps each"),
    "benchmark": re.compile(r"Benchmark\s*:\s*(\d+)\s*excitation\(s\)\s*x\s*(\d+)\s*timesteps\s*=\s*(\d+)\s*steps,\s*(\d+)\s*cell-updates"),
    "wall_s": re.compile(rf"Wall-clock time\s*:\s*{NUMBER}\s*s\b"),
    "mcells": re.compile(rf"Throughput\s*:\s*{NUMBER}\s*MCells/s"),
    "effective": re.compile(rf"Effective bandwidth\s*:\s*{NUMBER}\s*GB/s\s*\({NUMBER}%"),
    "traffic_gb": re.compile(rf"Effective traffic\s*:.*?=\s*{NUMBER}\s*GB"),
    "separ": re.compile(r"S-parameters\s*:\s*(\d+)-port,\s*(\d+)\s*points,\s*([0-9.]+)-([0-9.]+)\s*GHz,\s*Z0\s*=\s*([0-9.]+)\s*ohm,\s*valid columns\s*(\d+)/(\d+),\s*low-energy columns\s*(\d+)"),
    "passivity": re.compile(
        rf"Passivity\s*:\s*(PASS|FAIL)\s*\(max column power\s*=\s*{NUMBER}\s*at\s*{NUMBER}\s*GHz on port\s*(\d+); tolerance\s*{NUMBER}\)"
    ),
    "reciprocity": re.compile(
        rf"Reciprocity\s*:\s*(PASS|FAIL)\s*\(max \|S21-S12\|\s*=\s*{NUMBER}\s*at\s*{NUMBER}\s*GHz,\s*RMS\s*=\s*{NUMBER},\s*samples\s*(\d+); tolerance\s*{NUMBER}\)"
    ),
    "return_dip": re.compile(rf"Return-loss dip\s*:\s*S11\s*=\s*([0-9.eE+-]+)\s*dB at\s*{NUMBER}\s*GHz"),
    "touchstone": re.compile(r"Touchstone\s*:\s*(.+?)\s*\((RI|DB|MA) Touchstone v1\.1 (?:\d+-port\s+)?(s1p|s2p)"),
}
PORT_LINE = re.compile(
    r"^\s{2}(\S+)\s*:\s*cell=\((\d+),\s*(\d+),\s*(\d+)\),\s*orient=([+-][xyz]),\s*Z0=([0-9.]+)\s*ohm(?:,\s*layer=([^,]+))?",
    re.MULTILINE,
)


def parse_cli_output(stdout: str) -> dict:
    parsed: dict = {}
    for key, regex in PATTERNS.items():
        match = regex.search(stdout)
        if not match:
            if key == "reciprocity":
                parsed["reciprocity_cli"] = None
                continue
            raise ValueError(f"could not parse '{key}' from CLI output:\n{stdout}")
        if key == "adapter":
            parsed[key] = match.group(1).strip()
        elif key == "grid":
            parsed["grid_dims"] = [int(match.group(i)) for i in (1, 2, 3)]
            parsed["active_cells"] = int(match.group(4))
        elif key == "padded":
            parsed["padded_dims"] = [int(match.group(i)) for i in (1, 2, 3)]
            parsed["padded_cells"] = int(match.group(4))
            parsed["padding_pct"] = float(match.group(5))
            parsed["row_stride_bytes"] = int(match.group(6))
            parsed["interior_offset_bytes"] = int(match.group(7))
        elif key == "voxel_line":
            parsed["cell_mm"] = float(match.group(1))
            parsed["air_margin_cells"] = int(match.group(2))
            parsed["cpml_margin_cells"] = int(match.group(3))
            parsed["board_offset_cells"] = [int(match.group(i)) for i in (4, 5, 6)]
            parsed["board_span_cells"] = [int(match.group(i)) for i in (7, 8, 9)]
            parsed["voxel_grid_dims"] = [int(match.group(i)) for i in (10, 11, 12)]
            parsed["voxel_padded_dims"] = [int(match.group(i)) for i in (13, 14, 15)]
            parsed["copper_fill_percent"] = float(match.group(16))
        elif key == "outline":
            parsed["board_bbox_mm"] = {
                "x": [float(match.group(1)), float(match.group(2))],
                "y": [float(match.group(3)), float(match.group(4))],
            }
            parsed["outline_loop_count"] = int(match.group(5))
            parsed["outline_fallback_bbox"] = "bbox fallback" in match.group(6)
            parsed["stackup_source"] = match.group(7)
        elif key == "stackup":
            parsed["stackup_layers"] = match.group(1).strip()
        elif key == "voxel_counts":
            parsed["vacuum_cells"] = int(match.group(1))
            parsed["fr4_cells"] = int(match.group(2))
            parsed["pec_cells"] = int(match.group(3))
            parsed["total_voxel_cells"] = int(match.group(4))
        elif key == "port_map":
            parsed["port_count"] = int(match.group(1))
            parsed["port_gap_cells_cleared"] = int(match.group(2))
        elif key == "device_mib":
            parsed["device_total_mib_reported"] = float(match.group(1))
        elif key == "params":
            parsed["param_slots"] = int(match.group(1))
            parsed["param_stride_bytes"] = int(match.group(2))
        elif key == "cpml":
            parsed["cpml_cells"] = int(match.group(1))
            parsed["cpml_order"] = int(match.group(2))
            parsed["cpml_r0"] = float(match.group(3))
            parsed["cpml_kappa_max"] = float(match.group(4))
            parsed["cpml_alpha_max"] = float(match.group(5))
            parsed["cpml_psi_slabs"] = int(match.group(6))
        elif key == "discretization":
            parsed["dx_mm"] = float(match.group(1))
            parsed["dt_ps"] = float(match.group(2))
            parsed["courant"] = float(match.group(3))
            parsed["ce_base"] = float(match.group(4))
            parsed["ch"] = float(match.group(5))
        elif key == "excitation":
            parsed["pulse_f0_ghz"] = float(match.group(1))
            parsed["pulse_tau_steps"] = float(match.group(2))
            parsed["pulse_t0_steps"] = float(match.group(3))
            parsed["pulse_amplitude_v"] = float(match.group(4))
        elif key == "excitation_fft":
            parsed["excitation_fft"] = {
                "fft_len": int(match.group(1)),
                "peak_ghz": float(match.group(2)),
                "minus3db_band_ghz": [float(match.group(3)), float(match.group(4))],
                "dc_peak_db": float(match.group(5)),
            }
        elif key == "excitations":
            parsed["excitation_runs"] = int(match.group(1))
            parsed["sparam_ports"] = int(match.group(2))
            parsed["timed_steps"] = int(match.group(3))
        elif key == "benchmark":
            parsed["excitation_count"] = int(match.group(1))
            parsed["timesteps"] = int(match.group(2))
            parsed["total_steps"] = int(match.group(3))
            parsed["cell_updates"] = int(match.group(4))
        elif key == "wall_s":
            parsed["wall_s"] = float(match.group(1))
        elif key == "mcells":
            parsed["mcells_per_sec"] = float(match.group(1))
        elif key == "effective":
            parsed["effective_gbs"] = float(match.group(1))
            parsed["percent_peak"] = float(match.group(2))
        elif key == "traffic_gb":
            parsed["traffic_gb"] = float(match.group(1))
        elif key == "separ":
            parsed["sparam_summary"] = {
                "port_count": int(match.group(1)),
                "points": int(match.group(2)),
                "start_ghz": float(match.group(3)),
                "stop_ghz": float(match.group(4)),
                "z0_ohm": float(match.group(5)),
                "valid_columns": int(match.group(6)),
                "total_columns": int(match.group(7)),
                "low_energy_columns": int(match.group(8)),
            }
        elif key == "passivity":
            parsed["passivity_cli"] = {
                "pass": match.group(1) == "PASS",
                "max_column_power": float(match.group(2)),
                "worst_frequency_ghz": float(match.group(3)),
                "worst_port": int(match.group(4)),
                "tolerance": float(match.group(5)),
            }
        elif key == "reciprocity":
            parsed["reciprocity_cli"] = {
                "pass": match.group(1) == "PASS",
                "max_abs_delta": float(match.group(2)),
                "worst_frequency_ghz": float(match.group(3)),
                "rms_abs_delta": float(match.group(4)),
                "samples": int(match.group(5)),
                "tolerance": float(match.group(6)),
            }
        elif key == "return_dip":
            parsed["return_loss_dip"] = {
                "s11_db": float(match.group(1)),
                "frequency_ghz": float(match.group(2)),
            }
        elif key == "touchstone":
            parsed["touchstone_path_reported"] = match.group(1).strip()
            parsed["touchstone_format"] = match.group(2)
            parsed["touchstone_kind"] = match.group(3)
            parsed.pop("touchstone", None)
        elif key in {"voxel_line", "outline", "stackup", "voxel_counts", "port_map", "params", "cpml", "discretization", "excitation", "excitation_fft", "excitations", "benchmark", "traffic_gb", "separ", "passivity", "reciprocity", "return_dip"}:
            parsed.pop(key, None)
    parsed["ports"] = [
        {
            "name": match.group(1),
            "cell": [int(match.group(i)) for i in (2, 3, 4)],
            "orientation": match.group(5),
            "z0_ohm": float(match.group(6)),
            "layer": match.group(7).strip() if match.group(7) else None,
        }
        for match in PORT_LINE.finditer(stdout)
    ]
    parsed["warnings"] = []
    in_warnings = False
    for line in stdout.splitlines():
        if line.startswith("Warnings           :"):
            in_warnings = True
            continue
        if in_warnings:
            if line.startswith("  ! "):
                parsed["warnings"].append(line[4:].strip())
            else:
                in_warnings = False
    return parsed


def exact_memory_bytes(parsed: dict) -> dict:
    nx, ny, nz = parsed["grid_dims"]
    padded_cells = parsed["padded_cells"]
    active_cells = parsed["active_cells"]
    field_bytes = padded_cells * 4
    material_bytes = math.ceil(active_cells / 16) * 4
    params_bytes = parsed["param_slots"] * parsed["param_stride_bytes"]
    psi_floats = 8 * parsed["cpml_cells"] * (ny * nz + nx * nz + nx * ny)
    psi_bytes = psi_floats * 4
    lut_bytes = 6 * 32 * 16
    port_count = parsed["sparam_ports"]
    port_vi_bytes = parsed["param_slots"] * port_count * 2 * 4
    port_table_bytes = 528
    total = 6 * field_bytes + material_bytes + params_bytes + psi_bytes + lut_bytes + port_vi_bytes + port_table_bytes
    return {
        "field_bytes_each": field_bytes,
        "fields_bytes_total": 6 * field_bytes,
        "material_bytes": material_bytes,
        "params_bytes": params_bytes,
        "cpml_psi_bytes": psi_bytes,
        "cpml_lut_bytes": lut_bytes,
        "port_vi_bytes": port_vi_bytes,
        "port_table_bytes": port_table_bytes,
        "total_device_bytes": total,
        "total_device_mib": total / (1024.0 * 1024.0),
    }


def interpolate_complex(data: TouchstoneData, freq_ghz: float, out_port: int, in_port: int) -> complex | None:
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


def band_stats(data: TouchstoneData, out_port: int, in_port: int) -> dict:
    values = [(freq, db(data.s_at(i, out_port, in_port))) for i, freq in enumerate(data.frequencies_ghz)]
    min_pair = min(values, key=lambda item: item[1])
    max_pair = max(values, key=lambda item: item[1])
    return {
        "min_db": round(min_pair[1], 4),
        "min_frequency_ghz": round(min_pair[0], 6),
        "max_db": round(max_pair[1], 4),
        "max_frequency_ghz": round(max_pair[0], 6),
    }


def s_parameter_metrics(data: TouchstoneData, target_freq_ghz: float = 2.4) -> dict:
    dip_frequency, dip_db = min(
        ((freq, db(data.s_at(index, 0, 0))) for index, freq in enumerate(data.frequencies_ghz)),
        key=lambda item: item[1],
    )
    metrics: dict = {
        "s11": band_stats(data, 0, 0),
        "resonance": {
            "frequency_ghz": round(dip_frequency, 6),
            "dip_db": round(dip_db, 4),
        },
    }
    powers = column_powers(data)
    worst_by_port = []
    for port in range(data.port_count):
        best_freq = 0.0
        best_power = -1.0
        for index, freq in enumerate(data.frequencies_ghz):
            column_power = sum(abs(data.s_at(index, out, port)) ** 2 for out in range(data.port_count))
            if column_power > best_power:
                best_power = column_power
                best_freq = freq
        worst_by_port.append({"port": port + 1, "frequency_ghz": round(best_freq, 6), "max_column_power": round(best_power, 6)})
    metrics["passivity"] = {
        "pass": all(power <= 1.0 + 0.02 for power in powers),
        "max_column_power": round(max(powers), 6),
        "by_port": worst_by_port,
    }
    if data.port_count > 1:
        metrics["s21"] = band_stats(data, 1, 0)
        metrics["s12"] = band_stats(data, 0, 1)
        metrics["s22"] = band_stats(data, 1, 1)
        deltas = [
            abs(data.s_at(i, 1, 0) - data.s_at(i, 0, 1))
            for i in range(len(data.frequencies_ghz))
        ]
        worst_index = max(range(len(deltas)), key=lambda i: deltas[i])
        metrics["reciprocity"] = {
            "pass": max(deltas) <= 0.05,
            "max_abs_delta": round(max(deltas), 6),
            "worst_frequency_ghz": round(data.frequencies_ghz[worst_index], 6),
            "rms_abs_delta": round(math.sqrt(sum(d * d for d in deltas) / len(deltas)), 6),
        }
    else:
        metrics["reciprocity"] = None
    s11_target = interpolate_complex(data, target_freq_ghz, 0, 0)
    if s11_target is not None:
        metrics[f"s11_at_{target_freq_ghz:g}ghz_db"] = round(db(s11_target), 4)
        if data.port_count > 1:
            s21_target = interpolate_complex(data, target_freq_ghz, 1, 0)
            if s21_target is not None:
                metrics[f"s21_at_{target_freq_ghz:g}ghz_db"] = round(db(s21_target), 4)
    return metrics


def write_sparam_csv(path: Path, data: TouchstoneData) -> None:
    header = ["freq_ghz"]
    for out_port, in_port in [(0, 0), (1, 0), (0, 1), (1, 1)][: data.port_count * data.port_count]:
        label = f"S{out_port + 1}{in_port + 1}"
        header += [f"{label}_re", f"{label}_im", f"{label}_db"]
    lines = [",".join(header)]
    for index, freq in enumerate(data.frequencies_ghz):
        row = [f"{freq:.9f}"]
        for out_port, in_port in [(0, 0), (1, 0), (0, 1), (1, 1)][: data.port_count * data.port_count]:
            value = data.s_at(index, out_port, in_port)
            row += [f"{value.real:.9e}", f"{value.imag:.9e}", f"{db(value):.6f}"]
        lines.append(",".join(row))
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def summarize(samples: list[dict]) -> dict:
    keys = ["wall_s", "mcells_per_sec", "effective_gbs", "percent_peak"]
    summary = {}
    for key in keys:
        values = [sample[key] for sample in samples]
        summary[key] = {
            "min": min(values),
            "median": statistics.median(values),
            "mean": statistics.fmean(values),
            "max": max(values),
            "stdev": statistics.stdev(values) if len(values) > 1 else 0.0,
        }
    return summary


def build_command(exe: Path, board_dir: Path, board_meta: dict, results_dir: Path, name: str) -> list[str]:
    sim = board_meta["simulation"]
    sweep = board_meta["frequency_sweep"]
    ports = board_meta["ports"]
    extension = "s1p" if len(ports) == 1 else "s2p"
    touchstone = results_dir / f"{name}_copperwave_b580.{extension}"
    if touchstone.exists():
        touchstone.unlink()
    command = [
        str(exe),
        "--board",
        str(board_dir / board_meta["board"]),
        "--port-map",
        str(board_dir / "board.json"),
        "--ports",
        str(len(ports)),
        "--excite-port",
        "all",
        "--boundary",
        sim.get("boundary", "cpml"),
        "--cpml-cells",
        str(sim.get("cpml_cells", 10)),
        "--cell-mm",
        str(sim["cell_mm"]),
        "--board-margin-cells",
        str(sim.get("air_margin_cells", 4)),
        "--courant",
        str(sim.get("courant", 0.95)),
        "--steps",
        str(sim["steps"]),
        "--warmup",
        str(sim.get("warmup_steps", 16)),
        "--frequency-ghz",
        str(sim["frequency_ghz"]),
        "--tau-steps",
        str(sim["tau_steps"]),
        "--amplitude",
        str(sim.get("amplitude", 1.0)),
        "--freq-start-ghz",
        str(sweep["start_ghz"]),
        "--freq-stop-ghz",
        str(sweep["stop_ghz"]),
        "--freq-points",
        str(sweep["points"]),
        "--touchstone-format",
        "ri",
        "--touchstone",
        str(touchstone),
        "--out",
        str(results_dir / f"{name}_copperwave_b580_ez.ppm"),
        "--voxel-out",
        str(results_dir / f"{name}_copperwave_b580_voxel.ppm"),
    ]
    return command


def touchstone_name(board_meta: dict, name: str) -> str:
    extension = "s1p" if len(board_meta["ports"]) == 1 else "s2p"
    return f"{name}_copperwave_b580.{extension}"


def run_board(args: argparse.Namespace) -> dict:
    board_dir = args.board_dir.resolve()
    board_meta = json.loads((board_dir / "board.json").read_text(encoding="utf-8"))
    name = args.name or board_meta.get("name", board_dir.name)
    results_dir = args.results_dir.resolve()
    results_dir.mkdir(parents=True, exist_ok=True)
    exe = args.exe.resolve()
    if not exe.exists():
        raise FileNotFoundError(f"release binary not found at {exe}; run cargo build --release -p copperwave-cli")
    command = build_command(exe, board_dir, board_meta, results_dir, name)
    samples: list[dict] = []
    log_lines: list[str] = []
    for run_index in range(args.runs):
        completed = subprocess.run(command, capture_output=True, text=True, check=False)
        log_lines.append(f"===== run {run_index + 1}/{args.runs} =====\n$ {' '.join(command)}\n{completed.stdout}\n{completed.stderr}")
        if completed.returncode != 0:
            sys.stderr.write(completed.stdout)
            sys.stderr.write(completed.stderr)
            raise SystemExit(f"copperwave exited with code {completed.returncode} on run {run_index + 1}")
        parsed = parse_cli_output(completed.stdout)
        parsed["memory"] = exact_memory_bytes(parsed)
        samples.append(parsed)
        print(
            f"{name} run {run_index + 1}/{args.runs}: {parsed['wall_s'] * 1e3:.3f} ms, "
            f"{parsed['mcells_per_sec']:.2f} MCells/s, {parsed['effective_gbs']:.2f} GB/s, "
            f"S11 dip {parsed['return_loss_dip']['s11_db']:.2f} dB @ {parsed['return_loss_dip']['frequency_ghz']:.3f} GHz"
        )
    log_path = results_dir / f"{name}_copperwave_b580.log"
    log_path.write_text("\n".join(log_lines) + "\n", encoding="utf-8")

    ts_rel = touchstone_name(board_meta, name)
    ts_path = results_dir / ts_rel
    data = load_touchstone(ts_path)
    metrics = s_parameter_metrics(data, board_meta.get("analysis", {}).get("target_frequency_ghz", 2.4))
    csv_path = results_dir / f"{name}_copperwave_b580_sparams.csv"
    write_sparam_csv(csv_path, data)
    first = samples[0]
    summary = summarize(samples)
    record = {
        "schema": "copperwave.stage4.board.v1",
        "generated_utc": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
        "board_name": name,
        "title": board_meta.get("title"),
        "class": board_meta.get("class"),
        "board_path": str((board_dir / board_meta["board"]).relative_to(ROOT)).replace("\\", "/")
        if (board_dir / board_meta["board"]).resolve().is_relative_to(ROOT)
        else str(board_dir / board_meta["board"]),
        "touchstone_path": str(ts_path.relative_to(ROOT)).replace("\\", "/") if ts_path.resolve().is_relative_to(ROOT) else str(ts_path),
        "touchstone_metadata": {
            "port_count": data.port_count,
            "points": len(data.frequencies_ghz),
            "frequency_start_ghz": data.frequencies_ghz[0],
            "frequency_stop_ghz": data.frequencies_ghz[-1],
            "format": "RI",
            "reference_ohm": data.reference_ohm,
        },
        "command": command,
        "host": {
            "system": platform.system(),
            "release": platform.release(),
            "machine": platform.machine(),
            "python": platform.python_version(),
        },
        "config": {
            "simulation": board_meta["simulation"],
            "frequency_sweep": board_meta["frequency_sweep"],
            "ports": first["ports"],
            "stackup": board_meta.get("stackup"),
        },
        "voxel": {
            "board_bbox_mm": first["board_bbox_mm"],
            "grid_dims": first["grid_dims"],
            "padded_dims": first["padded_dims"],
            "active_cells": first["active_cells"],
            "padded_cells": first["padded_cells"],
            "board_offset_cells": first["board_offset_cells"],
            "board_span_cells": first["board_span_cells"],
            "cell_mm": first["cell_mm"],
            "air_margin_cells": first["air_margin_cells"],
            "cpml_margin_cells": first["cpml_margin_cells"],
            "stackup_layers": first["stackup_layers"],
            "vacuum_cells": first["vacuum_cells"],
            "fr4_cells": first["fr4_cells"],
            "pec_cells": first["pec_cells"],
            "total_cells": first["total_voxel_cells"],
            "copper_fill_percent": first["copper_fill_percent"],
            "warnings": first["warnings"],
        },
        "samples": samples,
        "summary": summary,
        "s_parameters": metrics,
    }
    json_path = results_dir / f"{name}_copperwave_b580.json"
    md_path = results_dir / f"{name}_copperwave_b580.md"
    json_path.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
    md_path.write_text(markdown_report(record, samples), encoding="utf-8")
    print(f"wrote {json_path}")
    print(f"wrote {md_path}")
    print(f"wrote {ts_path}")
    return record


def markdown_report(record: dict, samples: list[dict]) -> str:
    first = samples[0]
    summary = record["summary"]
    metrics = record["s_parameters"]
    voxel = record["voxel"]
    lines = [
        f"# CopperWave Stage 4 — {record['title']}",
        "",
        f"- Generated (UTC): {record['generated_utc']}",
        f"- Board: `{record['board_path']}`",
        f"- Touchstone: `{record['touchstone_path']}` ({record['touchstone_metadata']['port_count']}-port, "
        f"{record['touchstone_metadata']['points']} points, {record['touchstone_metadata']['frequency_start_ghz']:.3f}–"
        f"{record['touchstone_metadata']['frequency_stop_ghz']:.3f} GHz, {record['touchstone_metadata']['format']}, "
        f"R {record['touchstone_metadata']['reference_ohm']:.1f} Ω)",
        f"- Adapter: {first['adapter']}",
        f"- Runs: {len(samples)}",
        f"- Grid: {first['grid_dims'][0]} × {first['grid_dims'][1]} × {first['grid_dims'][2]} = {first['active_cells']:,} active cells; "
        f"{first['padded_cells']:,} padded cells/field",
        f"- Voxelization: cell {voxel['cell_mm']:.3f} mm, board offset {voxel['board_offset_cells']}, span {voxel['board_span_cells']}; "
        f"vacuum {voxel['vacuum_cells']:,}, FR-4 {voxel['fr4_cells']:,}, PEC {voxel['pec_cells']:,} ({voxel['copper_fill_percent']:.2f} % fill)",
        f"- Stackup: {voxel['stackup_layers']}",
        f"- Excitations: {first['excitation_runs']} × {first['timed_steps']} steps ({first['total_steps']:,} total steps, {first['cell_updates']:,} cell-updates)",
        "",
        "## Timing",
        "",
        "| Metric | Value |",
        "|---|---:|",
        f"| Median wall-clock (ms) | {summary['wall_s']['median'] * 1e3:.3f} |",
        f"| Median throughput (MCells/s) | {summary['mcells_per_sec']['median']:.2f} |",
        f"| Median effective bandwidth (GB/s) | {summary['effective_gbs']['median']:.2f} ({summary['percent_peak']['median']:.2f} % of 456 GB/s) |",
        f"| Device memory (MiB) | {first['memory']['total_device_mib']:.3f} |",
        "",
        "## S-parameter sanity",
        "",
        "| Quantity | Value |",
        "|---|---:|",
        f"| S11 band min (dB) | {metrics['s11']['min_db']:.2f} @ {metrics['s11']['min_frequency_ghz']:.3f} GHz |",
        f"| S11 band max (dB) | {metrics['s11']['max_db']:.2f} @ {metrics['s11']['max_frequency_ghz']:.3f} GHz |",
        f"| Return-loss dip | {metrics['resonance']['dip_db']:.2f} dB @ {metrics['resonance']['frequency_ghz']:.3f} GHz |",
    ]
    if "s21" in metrics:
        lines += [
            f"| S21 band min (dB) | {metrics['s21']['min_db']:.2f} @ {metrics['s21']['min_frequency_ghz']:.3f} GHz |",
            f"| S21 band max (dB) | {metrics['s21']['max_db']:.2f} @ {metrics['s21']['max_frequency_ghz']:.3f} GHz |",
            f"| S12 band min / max (dB) | {metrics['s12']['min_db']:.2f} / {metrics['s12']['max_db']:.2f} |",
            f"| S22 band min (dB) | {metrics['s22']['min_db']:.2f} @ {metrics['s22']['min_frequency_ghz']:.3f} GHz |",
        ]
    lines += [
        f"| Passivity | {'PASS' if metrics['passivity']['pass'] else 'FAIL'} (max column power {metrics['passivity']['max_column_power']:.4f}) |",
    ]
    if metrics.get("reciprocity"):
        lines.append(
            f"| Reciprocity | {'PASS' if metrics['reciprocity']['pass'] else 'FAIL'} "
            f"(max |S21−S12| {metrics['reciprocity']['max_abs_delta']:.5f}, RMS {metrics['reciprocity']['rms_abs_delta']:.5f}) |"
        )
    for key, value in metrics.items():
        if key.endswith("ghz_db"):
            label = key.replace("_at_", " @ ").replace("ghz_db", " GHz (dB)").replace("s11", "S11").replace("s21", "S21")
            lines.append(f"| {label} | {value:.2f} |")
    lines += [
        "",
        "## Voxelizer warnings",
        "",
    ]
    lines += [f"- {warning}" for warning in voxel["warnings"]] or ["- none"]
    lines += [
        "",
        "## Notes",
        "",
        "- S-parameters are extracted from GPU-recorded port V(t)/I(t) series at exact requested frequencies using `a=(V+Z0 I)/(2√Z0)`, `b=(V−Z0 I)/(2√Z0)` and `Sij=b_i/a_j` with all other ports Thevenin-terminated in Z0.",
        "- The no-arg Stage 1 and Stage 2/3 CLI behaviors are unchanged; this run uses the Stage 3 `--board` import with Stage 4 `--port-map`/`--touchstone` flags.",
    ]
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=DEFAULT_EXE, help="path to the copperwave release binary")
    parser.add_argument("--board-dir", type=Path, help="board directory containing board.json and .kicad_pcb")
    parser.add_argument("--all", action="store_true", help="run both microstrip_50ohm and meander_2g4")
    parser.add_argument("--name", help="output name override")
    parser.add_argument("--runs", type=int, default=1, help="number of repeated process invocations")
    parser.add_argument("--results-dir", type=Path, default=ROOT / "benchmarks" / "results")
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be at least 1")
    if args.all:
        if args.board_dir is not None:
            parser.error("--all and --board-dir are mutually exclusive")
        for name in ("microstrip_50ohm", "meander_2g4"):
            child = argparse.Namespace(**vars(args))
            child.board_dir = ROOT / "benchmarks" / "boards" / name
            child.name = None
            run_board(child)
        return 0
    if args.board_dir is None:
        parser.error("provide --board-dir or --all")
    run_board(args)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
