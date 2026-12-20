#!/usr/bin/env python3
"""Synchronize every measured number in the CopperWave manuscript.

Reads the machine-readable result records under ``benchmarks/results/`` (plus
the website assets for the Stage 5 render record and the site size) and emits
``paper/generated_metrics.tex`` containing one LaTeX macro per reported value.
The manuscript inputs that file in its preamble, so measured numbers cannot
drift from the JSON records.  Pass ``--check`` to fail if the generated file is
stale.
"""

from __future__ import annotations

import argparse
import cmath
import json
import math
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RESULTS = ROOT / "benchmarks" / "results"
PAPER = ROOT / "paper"
OUT = PAPER / "generated_metrics.tex"
SITE = ROOT / "site"

C0 = 299_792_458.0
TRAFFIC_BYTES = 48.25
FLOPS_PER_CELL_STEP = 24.0


def load_json(name: str) -> dict:
    path = RESULTS / name
    if not path.exists():
        raise FileNotFoundError(f"required result record is missing: {path}")
    return json.loads(path.read_text(encoding="utf-8"))


def _sign(value: float) -> str:
    return "\\ensuremath{-}" if value < 0.0 else ""


def fmt(value: float, decimals: int, *, thousands: bool = False) -> str:
    """Fixed-point LaTeX number, with proper minus and optional group commas."""
    if abs(value) < 0.5 * 10.0 ** (-decimals):
        value = 0.0
    mag = abs(value)
    text = f"{mag:,.{decimals}f}" if thousands else f"{mag:.{decimals}f}"
    if thousands:
        text = text.replace(",", "{,}")
    return f"{_sign(value)}{text}"


def fmt_int(value: int) -> str:
    return f"{int(value):,}".replace(",", "{,}")


def sci(value: float, significant: int = 2) -> str:
    """Scientific notation that works in both text and math mode."""
    if value == 0.0:
        return "0"
    exponent = int(math.floor(math.log10(abs(value))))
    mantissa = value / (10.0**exponent)
    mantissa_text = f"{mantissa:.{max(0, significant - 1)}f}"
    sign = "\\ensuremath{-}" if mantissa < 0.0 else ""
    return f"\\ensuremath{{{sign}{mantissa_text.lstrip('-')}\\times10^{{{exponent}}}}}"


def parse_adapter_driver(adapter: str) -> str:
    match = re.search(r"driver\s+([0-9.]+)", adapter)
    if not match:
        raise ValueError(f"could not parse Vulkan driver from adapter: {adapter}")
    return match.group(1)


def parse_openems_log(path: Path) -> dict:
    text = path.read_text(encoding="utf-8", errors="replace")
    mesh = re.search(r"FDTD simulation size:\s*(\d+)x(\d+)x(\d+)\s*-->\s*(\d+)\s+FDTD cells", text)
    threads = [int(m) for m in re.findall(r"Best performance found using\s+(\d+)\s+threads", text)]
    steps = [int(m) for m in re.findall(r"end-criteria of -40\.00dB reached after\s+(\d+)\s+timesteps", text)]
    end_db = [float(m) for m in re.findall(r"reached after \d+ timesteps \(([-0-9.]+)dB\)", text)]
    if not mesh or not threads or not steps:
        raise ValueError(f"could not parse openEMS log {path}")
    return {
        "dims": [int(mesh.group(1)), int(mesh.group(2)), int(mesh.group(3))],
        "cells": int(mesh.group(4)),
        "threads": threads,
        "steps": steps,
        "end_db": end_db,
    }


def radix2_fft(values: list[complex]) -> list[complex]:
    n = len(values)
    if n & (n - 1):
        raise ValueError("FFT length must be a power of two")
    data = list(values)
    j = 0
    for i in range(1, n):
        bit = n >> 1
        while j & bit:
            j ^= bit
            bit >>= 1
        j ^= bit
        if i < j:
            data[i], data[j] = data[j], data[i]
    length = 2
    while length <= n:
        angle = -2.0 * math.pi / length
        wlen = complex(math.cos(angle), math.sin(angle))
        for start in range(0, n, length):
            w = 1.0 + 0.0j
            half = length // 2
            for k in range(half):
                u = data[start + k]
                v = data[start + k + half] * w
                data[start + k] = u + v
                data[start + k + half] = u - v
                w *= wlen
        length <<= 1
    return data


def pulse_spectrum_metrics() -> dict:
    """Reproduce the Rust GaussianPulse::spectrum diagnostic for Stage 1."""
    dt = 0.95e-3 / (C0 * math.sqrt(3.0))  # dx = 1 mm
    f0 = 6.0e9
    tau = 60.0
    steps = 500
    samples = [
        math.exp(-(((n - 3.0 * tau) / tau) ** 2)) * math.sin(2.0 * math.pi * f0 * (n - 3.0 * tau) * dt)
        for n in range(steps)
    ]
    fft_len = max(1024, 1 << (steps * 2 - 1).bit_length())
    buf = [complex(v, 0.0) for v in samples] + [0.0j] * (fft_len - steps)
    transformed = radix2_fft(buf)
    half = fft_len // 2
    magnitudes = [abs(c) for c in transformed[: half + 1]]
    peak_bin = max(range(1, half + 1), key=lambda i: magnitudes[i])
    left, center, right = magnitudes[peak_bin - 1], magnitudes[peak_bin], magnitudes[peak_bin + 1]
    denom = left - 2.0 * center + right
    offset = max(-0.5, min(0.5, 0.5 * (left - right) / denom)) if abs(denom) > 1.0e-30 else 0.0
    bin_hz = 1.0 / (fft_len * dt)
    peak_hz = (peak_bin + offset) * bin_hz
    threshold = center / math.sqrt(2.0)
    low = peak_bin
    while low > 1 and magnitudes[low - 1] >= threshold:
        low -= 1
    high = peak_bin
    while high < half and magnitudes[high + 1] >= threshold:
        high += 1
    dc_db = 20.0 * math.log10(max(magnitudes[0] / center, 1.0e-30))
    return {
        "fft_len": fft_len,
        "peak_hz": peak_hz,
        "low_hz": low * bin_hz,
        "high_hz": high * bin_hz,
        "dc_peak_db": dc_db,
    }


def yee_phase_error_pct(frequency_hz: float, dx_m: float, eps_r: float, courant: float, direction: str) -> float:
    """Exact 3D Yee numerical phase-velocity error (percent) for a plane wave."""
    r = courant / math.sqrt(3.0)
    n_refr = math.sqrt(eps_r)
    dt = r * dx_m / C0
    k_phys = 2.0 * math.pi * frequency_hz * n_refr / C0
    if direction == "axis":
        dirs = (1.0, 0.0, 0.0)
    elif direction == "face":
        dirs = (1.0 / math.sqrt(2.0), 1.0 / math.sqrt(2.0), 0.0)
    else:
        dirs = (1.0 / math.sqrt(3.0),) * 3
    rhs = (r / n_refr) * math.sqrt(sum(math.sin(k_phys * dx_m * d / 2.0) ** 2 for d in dirs))
    omega = 2.0 * math.asin(rhs) / dt
    v_phase = omega / k_phys
    v_physical = C0 / n_refr
    return (v_phase - v_physical) / v_physical * 100.0


def grid_memory_bytes(nx: int, ny: int, nz: int, cpml_cells: int = 10, param_slots: int = 1016) -> int:
    """Stage 2 device-memory model matching the solver's allocation layout."""
    sx = ((nx + 16 + 7) // 8) * 8
    sy, sz = ny + 2, nz + 2
    fields = 6 * 4 * sx * sy * sz
    materials = ((nx * ny * nz + 15) // 16) * 4
    params = 256 * param_slots
    psi = 4 * 8 * cpml_cells * (nx * ny + nx * nz + ny * nz)
    lut = 3072
    return fields + materials + params + psi + lut


def memory_envelope() -> dict:
    """Largest cubic grid and board-refinement envelope inside 11 GiB usable VRAM."""
    budget = 11 * 1024**3
    best = 0
    for n in range(64, 2048):
        if grid_memory_bytes(n, n, n, 10, 1016) <= budget:
            best = n
        else:
            break
    cubic_bytes = grid_memory_bytes(best, best, best, 10, 1016)

    def board_grid(dx_mm: float) -> tuple[int, int, int, int, int]:
        # Microstrip benchmark grid 108x68x37 at 0.25 mm: 9-cell stackup plus a
        # fixed 28-cell margin (10 CPML + 4 air cells on both sides).
        factor = 0.25 / dx_mm
        nx = int(round((108 - 28) * factor)) + 28
        ny = int(round((68 - 28) * factor)) + 28
        nz = int(round((37 - 28) * factor)) + 28
        return nx, ny, nz, nx * ny * nz, grid_memory_bytes(nx, ny, nz, 10, 8016)

    eighth = board_grid(0.125)
    fine = board_grid(0.015625)
    ten_um = board_grid(0.010)
    return {
        "budget_bytes": budget,
        "budget_gib": budget / 1024**3,
        "cubic_n": best,
        "cubic_active": best**3,
        "cubic_bytes": cubic_bytes,
        "cubic_gib": cubic_bytes / 1024**3,
        "cubic_side_mm": best * 0.25,
        "eighth_grid": eighth[:3],
        "eighth_active": eighth[3],
        "eighth_mib": eighth[4] / 1024**2,
        "fine_um": 15.625,
        "fine_grid": fine[:3],
        "fine_active": fine[3],
        "fine_gib": fine[4] / 1024**3,
        "ten_um_grid": ten_um[:3],
        "ten_um_active": ten_um[3],
        "ten_um_gib": ten_um[4] / 1024**3,
    }


def build_macros() -> tuple[dict[str, str], dict[str, object]]:
    macros: dict[str, str] = {}

    def add(name: str, value: str) -> None:
        if name in macros:
            raise KeyError(f"duplicate LaTeX macro: {name}")
        if not re.fullmatch(r"[A-Za-z]+", name):
            raise ValueError(f"LaTeX macro names must be letters only: {name}")
        macros[name] = value

    # --- Hardware / traffic model -------------------------------------------
    stage1 = load_json("stage1_b580.json")
    stage2 = load_json("stage2_b580.json")
    stage4 = load_json("stage4_summary.json")
    micro_cw = load_json("microstrip_50ohm_copperwave_b580.json")
    meander_cw = load_json("meander_2g4_copperwave_b580.json")
    micro_cmp = load_json("microstrip_50ohm_b580_vs_openems.json")
    meander_cmp = load_json("meander_2g4_b580_vs_openems.json")
    openems_status = load_json("openems_status.json")
    cpml_reflection = load_json("cpml_reflection.json")
    port_validation = load_json("gpu_port_validation.json")
    convergence = load_json("meander_convergence.json")
    stage5 = load_json("stage5_render.json")
    public_mifa = load_json("public_board_mifa.json")
    gui_demo = load_json("gui_demo.json")

    add("PeakBandwidthGBs", fmt(stage1["peak_bandwidth_gbs"], 0))
    add("TrafficBytesPerCellStep", f"{stage1['traffic_model_bytes_per_cell_step']:.2f}")
    driver = parse_adapter_driver(stage1["samples"][0]["adapter"])
    add("GraphicsDriver", driver)

    # --- Stage 1 ------------------------------------------------------------
    s1 = stage1["summary"]
    s1_sample = stage1["samples"][0]
    add("StageOneMs", fmt(s1["wall_s"]["median"] * 1e3, 2))
    add("StageOneWallS", f"{s1['wall_s']['median']:.6f}")
    add("StageOneMCells", fmt(s1["mcells_per_sec"]["median"], 1))
    add("StageOneGBs", fmt(s1["effective_gbs"]["median"], 1))
    add("StageOnePct", fmt(s1["percent_peak"]["median"], 1))
    add("StageOneGB", fmt(s1["traffic_gb"]["median"], 3))
    add("StageOneFootprintMiB", fmt(s1_sample["total_mib"], 2))
    add("StageOneSteps", fmt_int(s1_sample["steps"]))
    add("StageOneWarmup", fmt_int(s1_sample["warmup_steps"]))
    add("StageOneCellUpdates", fmt_int(s1_sample["cell_updates"]))
    active_per_step = s1_sample["cell_updates"] // s1_sample["steps"]
    add("StageOneGridCells", fmt_int(active_per_step))
    add("StageOnePaddedCells", fmt_int(s1_sample["padded_cells"]))
    add("StageOnePaddingPct", fmt(s1_sample["padding_pct"], 1))
    add("StageOneRowStrideB", fmt_int(s1_sample["row_stride"]))
    add("StageOneInteriorOffsetB", fmt_int(s1_sample["interior_offset"]))
    add("StageOneWallMinMs", fmt(s1["wall_s"]["min"] * 1e3, 2))
    add("StageOneWallMaxMs", fmt(s1["wall_s"]["max"] * 1e3, 2))
    add("StageOneWallStdevMs", fmt(s1["wall_s"]["stdev"] * 1e3, 2))

    # Structural grid verification and padded dimensions.
    nx, ny, nz = 128, 128, 64
    if nx * ny * nz != active_per_step:
        raise ValueError("Stage 1 cell_updates no longer equals 128x128x64")
    sx = ((nx + 16 + 7) // 8) * 8
    sy, sz = ny + 2, nz + 2
    if sx * sy * sz != s1_sample["padded_cells"]:
        raise ValueError("Stage 1 padded_cells no longer matches the halo layout")
    add("StageOneGridNx", str(nx))
    add("StageOneGridNy", str(ny))
    add("StageOneGridNz", str(nz))
    add("StageOneSx", str(sx))
    add("StageOneSy", str(sy))
    add("StageOneSz", str(sz))
    add("StageOneHaloX", "8")
    add("StageOneHaloY", "1")
    add("StageOneHaloZ", "1")
    add("StageOneIntensity", fmt(FLOPS_PER_CELL_STEP / TRAFFIC_BYTES, 2))
    add("StageOneDtPs", fmt(0.95e-3 / (C0 * math.sqrt(3.0)) * 1e12, 4))

    pulse = pulse_spectrum_metrics()
    add("PulsePeakGHz", fmt(pulse["peak_hz"] / 1e9, 3))
    add("PulseBandLowGHz", fmt(pulse["low_hz"] / 1e9, 3))
    add("PulseBandHighGHz", fmt(pulse["high_hz"] / 1e9, 3))
    add("PulseDcPeakSignedDb", fmt(pulse["dc_peak_db"], 0))

    # --- Stage 2 ------------------------------------------------------------
    s2 = stage2["summary"]
    vs1 = stage2["vs_stage1"]
    mem = stage2["memory"]
    cfg2 = stage2["config"]
    add("StageTwoMs", fmt(s2["wall_s"]["median"] * 1e3, 2))
    add("StageTwoMCells", fmt(s2["mcells_per_sec"]["median"], 1))
    add("StageTwoGBs", fmt(s2["effective_gbs"]["median"], 2))
    add("StageTwoPct", fmt(s2["percent_peak"]["median"], 2))
    add("StageTwoFootprintMiB", fmt(mem["stage2_cpml_device_mib"], 2))
    add("StageOneFootprintExactMiB", fmt(mem["stage1_device_mib"], 2))
    add("StageTwoOverheadBytes", fmt_int(mem["overhead_bytes"]))
    add("StageTwoOverheadMiB", fmt(mem["overhead_mib"], 4))
    add("StageTwoOverheadKiB", fmt(mem["overhead_bytes"] / 1024.0, 1, thousands=True))
    add("StageTwoOverheadPct", fmt(mem["overhead_pct"], 2))
    add("StageTwoTimeRatio", fmt(vs1["time_ratio"], 2))
    add("StageTwoPsiFloats", fmt_int(mem["cpml_psi_floats"]))
    add("StageTwoPsiBytes", fmt_int(mem["cpml_psi_buffer_bytes"]))
    add("StageTwoPsiMiB", fmt(mem["cpml_psi_buffer_bytes"] / 1024.0**2, 1))
    add("StageTwoLutBytes", fmt_int(mem["cpml_lut_bytes"]))
    add("StageTwoLutKiB", fmt(mem["cpml_lut_bytes"] / 1024.0, 1))
    add("StageTwoDispatches", fmt_int(cfg2["dispatches_per_step"]))
    add("StageTwoCpmlCells", fmt_int(cfg2["cpml_cells"]))
    add("StageTwoCpmlOrder", fmt_int(cfg2["cpml_order"]))
    add("StageTwoKappaMax", fmt(cfg2["cpml_kappa_max"], 1))
    add("StageTwoAlphaMax", fmt(cfg2["cpml_alpha_max"], 2))
    add("StageTwoParamSlots", fmt_int(cfg2["param_slots"]))
    add("StageTwoParamStride", fmt_int(cfg2["param_stride"]))
    add("StageTwoParamBytes", fmt_int(mem["params_buffer_bytes"]))
    add("StageTwoFieldBytes", fmt_int(mem["field_buffer_bytes"]))
    add("StageTwoMaterialBytes", fmt_int(mem["material_buffer_bytes"]))
    add("CpmlReflectionPeakDb", fmt(abs(cpml_reflection["peak_reflection_db"]), 2))
    add("CpmlReflectionRmsDb", fmt(abs(cpml_reflection["late_rms_reflection_db"]), 2))
    add("CpmlTestSmallGrid", fmt_int(cpml_reflection["small_grid"][0]))
    add("CpmlTestRefGrid", fmt_int(cpml_reflection["reference_grid"][0]))
    add("CpmlTestSteps", fmt_int(cpml_reflection["steps"]))
    add("CpmlTestFreqGHz", fmt(cpml_reflection["frequency_ghz"], 0))
    add("CpmlTestTau", fmt(cpml_reflection["tau_steps"], 0))
    add("CpmlTestLateStart", fmt_int(cpml_reflection["late_window_start_step"]))
    add("PortIdentityDrivenA", sci(port_validation["two_port_cpml"]["driven_max_identity_error_a"], 2))
    add("PortIdentityMatchedA", sci(port_validation["two_port_cpml"]["matched_max_identity_error_a"], 2))
    add("PortLateDecayMatchedDb", fmt(abs(port_validation["two_port_cpml"]["matched_rms_i_decay_db"]), 1))

    # --- Stage 4 boards (CopperWave) ---------------------------------------
    boards = {entry["board"]: entry for entry in stage4["boards"]}
    micro = boards["microstrip_50ohm"]
    meander = boards["meander_2g4"]

    def grid_tex(grid: str) -> str:
        return r"\times".join(grid.split("x"))

    add("StageFourMicroMs", fmt(micro["wall_ms_median"], 2))
    add("StageFourMicroWallS", fmt(micro["wall_ms_median"] / 1e3, 3))
    add("MicroMedianS", f"{micro_cmp['speedup']['copperwave_wall_s']:.4f}")
    add("StageFourMicroMCells", fmt(micro["mcells_per_sec_median"], 1))
    add("StageFourMicroGBs", fmt(micro["effective_gbs_median"], 2))
    add("StageFourMicroPct", fmt(micro["percent_peak_median"], 2))
    add("StageFourMicroMiB", fmt(micro["device_mib"], 2))
    add("StageFourMicroCells", fmt_int(micro["active_cells"]))
    add("MicroPaddedCells", fmt_int(micro_cw["voxel"]["padded_cells"]))
    add("MicroVacuumCells", fmt_int(micro_cw["voxel"]["vacuum_cells"]))
    add("MicroFrFourCells", fmt_int(micro_cw["voxel"]["fr4_cells"]))
    add("MicroPecCells", fmt_int(micro_cw["voxel"]["pec_cells"]))
    add("MicroCopperFillPct", fmt(micro_cw["voxel"]["copper_fill_percent"], 2))
    add("MicroGrid", grid_tex(micro["grid"]))
    add("MicroSteps", fmt_int(micro_cw["config"]["simulation"]["steps"]))
    add("MicroExcitations", fmt_int(micro["excitation_runs"]))
    add("MicroTotalSteps", fmt_int(micro["steps"]))
    add("MicroPoints", fmt_int(micro_cw["touchstone_metadata"]["points"]))
    add("MicroFreqStartGHz", fmt(micro_cw["touchstone_metadata"]["frequency_start_ghz"], 1))
    add("MicroFreqStopGHz", fmt(micro_cw["touchstone_metadata"]["frequency_stop_ghz"], 1))
    add("MicroCellMm", fmt(micro_cw["config"]["simulation"]["cell_mm"], 2))
    add("MicroDtPs", fmt(micro_cw["samples"][0]["dt_ps"], 4))

    add("StageFourMeanMs", fmt(meander["wall_ms_median"], 2))
    add("StageFourMeanWallS", fmt(meander["wall_ms_median"] / 1e3, 3))
    add("MeanderMedianS", f"{meander_cmp['speedup']['copperwave_wall_s']:.4f}")
    add("StageFourMeanMCells", fmt(meander["mcells_per_sec_median"], 1))
    add("StageFourMeanGBs", fmt(meander["effective_gbs_median"], 2))
    add("StageFourMeanPct", fmt(meander["percent_peak_median"], 2))
    add("StageFourMeanMiB", fmt(meander["device_mib"], 2))
    add("StageFourMeanCells", fmt_int(meander["active_cells"]))
    add("MeanderPaddedCells", fmt_int(meander_cw["voxel"]["padded_cells"]))
    add("MeanderVacuumCells", fmt_int(meander_cw["voxel"]["vacuum_cells"]))
    add("MeanderFrFourCells", fmt_int(meander_cw["voxel"]["fr4_cells"]))
    add("MeanderPecCells", fmt_int(meander_cw["voxel"]["pec_cells"]))
    add("MeanderCopperFillPct", fmt(meander_cw["voxel"]["copper_fill_percent"], 2))
    add("MeanderGrid", grid_tex(meander["grid"]))
    add("MeanderSteps", fmt_int(meander_cw["config"]["simulation"]["steps"]))
    add("MeanderExcitations", fmt_int(meander["excitation_runs"]))
    add("MeanderPoints", fmt_int(meander_cw["touchstone_metadata"]["points"]))
    add("MeanderFreqStartGHz", fmt(meander_cw["touchstone_metadata"]["frequency_start_ghz"], 1))
    add("MeanderFreqStopGHz", fmt(meander_cw["touchstone_metadata"]["frequency_stop_ghz"], 1))
    add("MeanderDtPs", fmt(meander_cw["samples"][0]["dt_ps"], 4))

    # --- Stage 4 S-parameter metrics ---------------------------------------
    ms = micro_cmp["copperwave_metrics"]
    add("MicroSOneOneDipDb", fmt(ms["s11"]["min_db"], 2))
    add("MicroSOneOneDipGHz", fmt(ms["s11"]["min_frequency_ghz"], 3))
    add("MicroSOneOneAtTwoPointFourDb", fmt(ms["s11_at_2.4ghz_db"], 2))
    add("MicroSTwoOneMinDb", fmt(ms["s21"]["min_db"], 2))
    add("MicroSTwoOneMinGHz", fmt(ms["s21"]["min_frequency_ghz"], 0))
    add("MicroSTwoOneAtTwoPointFourDb", fmt(ms["s21_at_2.4ghz_db"], 2))
    add("MicroSTwoOnePeakDb", fmt(ms["s21"]["max_db"], 3))
    add("MicroSTwoOnePeakGHz", fmt(ms["s21"]["max_frequency_ghz"], 3))
    add("MicroSTwoTwoMinDb", fmt(ms["s22"]["min_db"], 2))
    add("MicroPassivity", fmt(ms["passivity"]["max_column_power"], 4))
    add("MicroPassivityPrecise", fmt(ms["passivity"]["max_column_power"], 6))
    add("MicroPassivityFreqGHz", fmt(ms["passivity"]["by_port"][0]["frequency_ghz"], 2))
    add("MicroPassivityWorstPort", fmt_int(ms["passivity"]["by_port"][0]["port"]))
    add("MicroReciprocity", fmt(ms["reciprocity"]["max_abs_delta"], 5))
    add("MicroReciprocityRms", fmt(ms["reciprocity"]["rms_abs_delta"], 6))
    add("MicroReciprocityFreqGHz", fmt(ms["reciprocity"]["worst_frequency_ghz"], 3))
    add("PassivityTolerance", fmt(micro_cw["samples"][0]["passivity_cli"]["tolerance"], 2))
    add("ReciprocityTolerance", fmt(micro_cw["samples"][0]["reciprocity_cli"]["tolerance"], 2))
    add("PortMinIncidentDb", fmt(micro_cw["samples"][0].get("min_incident_db", -80.0), 0))

    mes = meander_cmp["copperwave_metrics"]
    add("MeanderSOneOneDipDb", fmt(mes["s11"]["min_db"], 2))
    add("MeanderSOneOneDipGHz", fmt(mes["s11"]["min_frequency_ghz"], 3))
    add("MeanderPassivity", fmt(mes["passivity"]["max_column_power"], 4))
    add("MeanderPassivityPrecise", fmt(mes["passivity"]["max_column_power"], 6))
    add("MeanderPassivityFreqGHz", fmt(mes["passivity"]["by_port"][0]["frequency_ghz"], 0))

    conv_runs = {run["steps"]: run for run in convergence["runs"]}
    add("MeanderConvThirtyDb", fmt(conv_runs[30000]["s11_at_2p4ghz_db"], 2))
    add("MeanderConvSixtyDb", fmt(conv_runs[60000]["s11_at_2p4ghz_db"], 2))
    add("MeanderConvNinetyDb", fmt(conv_runs[90000]["s11_at_2p4ghz_db"], 2))
    add("MeanderConvFreqGHz", fmt(conv_runs[30000]["dip_frequency_ghz"], 3))

    # --- openEMS 0.37.0 reference comparison --------------------------------
    openems_micro_log = parse_openems_log(RESULTS / "openems" / "microstrip_50ohm_openems.log")
    openems_mean_log = parse_openems_log(RESULTS / "openems" / "meander_2g4_openems.log")
    add("OpenemsVersion", "0.37.0")
    add("CsxcadVersion", "0.7.0")
    add("OctaveVersion", "11.3.0")
    add("OpenemsMicroS", fmt(micro_cmp["speedup"]["openems_wall_s"], 2))
    add("OpenemsMicroExactS", fmt(micro_cmp["speedup"]["openems_wall_s"], 3))
    add("OpenemsMeanS", fmt(meander_cmp["speedup"]["openems_wall_s"], 2))
    add("OpenemsMeanExactS", fmt(meander_cmp["speedup"]["openems_wall_s"], 3))
    add("SpeedupMicro", fmt(micro_cmp["speedup"]["speedup_openems_over_copperwave"], 1))
    add("SpeedupMicroExact", fmt(micro_cmp["speedup"]["speedup_openems_over_copperwave"], 2))
    add("SpeedupMean", fmt(meander_cmp["speedup"]["speedup_openems_over_copperwave"], 1))
    add("SpeedupMeanExact", fmt(meander_cmp["speedup"]["speedup_openems_over_copperwave"], 2))
    add("OpenemsMicroMeshCells", fmt_int(openems_micro_log["cells"]))
    add("OpenemsMeanMeshCells", fmt_int(openems_mean_log["cells"]))
    add("OpenemsMicroStepsLow", fmt_int(min(openems_micro_log["steps"])))
    add("OpenemsMicroStepsHigh", fmt_int(max(openems_micro_log["steps"])))
    add("OpenemsMeanSteps", fmt_int(openems_mean_log["steps"][0]))
    add("OpenemsMeanEndDb", fmt(abs(openems_mean_log["end_db"][0]), 2))
    add("OpenemsThreadsLow", fmt_int(min(openems_micro_log["threads"] + openems_mean_log["threads"])))
    add("OpenemsThreadsHigh", fmt_int(max(openems_micro_log["threads"] + openems_mean_log["threads"])))

    md = micro_cmp["deltas"]
    add("DeltaSTwoOneMicroRms", fmt(md["s21_delta"]["rms_db"], 2))
    add("DeltaSTwoOneMicroPeak", fmt(md["s21_delta"]["peak_db"], 2))
    add("DeltaSOneOneMicroRms", fmt(md["s11_delta"]["rms_db"], 2))
    add("DeltaSOneOneMicroPeak", fmt(md["s11_delta"]["peak_db"], 2))
    add("OpenemsMicroResGHz", fmt(md["openems_resonance"]["frequency_ghz"], 3))
    add("OpenemsMicroResDb", fmt(md["openems_resonance"]["dip_db"], 2))
    add("MicroResShiftGHz", fmt(md["resonance_shift_ghz"], 3))
    add("OpenemsMicroPassivity", fmt(md["openems_passivity"]["max_column_power"], 4))
    add("OpenemsMicroReciprocity", sci(md["openems_reciprocity_max_abs_delta"], 1))

    md2 = meander_cmp["deltas"]
    add("DeltaSOneOneMeanRms", fmt(md2["s11_delta"]["rms_db"], 2))
    add("DeltaSOneOneMeanPeak", fmt(md2["s11_delta"]["peak_db"], 2))
    add("OpenemsMeanResGHz", fmt(md2["openems_resonance"]["frequency_ghz"], 3))
    add("OpenemsMeanResDb", fmt(md2["openems_resonance"]["dip_db"], 2))
    add("MeanderShiftGHz", fmt(md2["resonance_shift_ghz"], 2))
    add("OpenemsMeanPassivity", fmt(md2["openems_passivity"]["max_column_power"], 4))
    add("OpenemsMicroPoints", fmt_int(micro_cmp["openems_metrics"]["points"]))
    add("OpenemsMeanPoints", fmt_int(meander_cmp["openems_metrics"]["points"]))

    if openems_status.get("openems_status") != "completed":
        raise ValueError("openems_status.json is not completed")
    add("OpenemsStatus", str(openems_status["openems_status"]))

    # --- Stage 5 render + website assets -----------------------------------
    r2 = stage5["render_2d"]
    r3 = stage5["render_3d"]

    def asset_bytes(record: dict) -> int:
        path = ROOT / record["path"]
        if not path.exists():
            raise FileNotFoundError(f"Stage 5 asset is missing: {path}")
        actual = path.stat().st_size
        if actual != int(record["bytes"]):
            raise ValueError(f"{record['path']} is {actual} bytes but stage5_render.json records {record['bytes']}")
        return actual

    gif, webm, mp4, poster = (asset_bytes(r2["assets"][k]) for k in ("gif", "webm", "mp4", "poster"))
    poster3d = asset_bytes(r3["poster"])
    add("RenderFrames", fmt_int(r2["frames"]))
    add("RenderFps", fmt_int(r2["fps"]))
    add("RenderClipS", fmt(r2["clip_seconds"], 1))
    add("RenderWidth", fmt_int(r2["width"]))
    add("RenderHeight", fmt_int(r2["height"]))
    add("RenderSliceZ", fmt_int(r2["slice_z"]))
    add("RenderStride", fmt_int(r2["frame_stride"]))
    add("RenderSteps", fmt_int(r2["steps"]))
    add("RenderWarmup", fmt_int(r2["warmup_steps"]))
    add("RenderWarmupMs", fmt(r2["warmup_ms"], 2))
    add("RenderCaptureMs", fmt(r2["capture_ms"], 1))
    add("RenderCaptureS", fmt(r2["capture_ms"] / 1e3, 2))
    add("RenderStagingMiB", fmt(r2["staging_mib"], 2))
    add("RenderRasterMs", fmt(r2["raster_ms"], 1, thousands=True))
    add("RenderRasterS", fmt(r2["raster_ms"] / 1e3, 2))
    add("RenderScaleFloorDb", fmt(abs(r2["scale_floor_db"]), 0))
    add("RenderGridCells", fmt_int(r2["grid"][0] * r2["grid"][1] * r2["grid"][2]))
    add("RenderGlobalReference", sci(r2["global_reference"], 2))
    add("GifBytes", fmt_int(gif))
    add("WebmBytes", fmt_int(webm))
    add("MpFourBytes", fmt_int(mp4))
    add("PosterBytes", fmt_int(poster))
    add("GifFrames", fmt_int(r2["assets"]["gif"]["frames"]))
    add("GifPaletteColors", fmt_int(r2["assets"]["gif"]["palette_colors"]))
    add("GifDelayCs", fmt_int(r2["assets"]["gif"]["frame_delay_cs"]))
    add("GifDurationS", fmt(r2["assets"]["gif"]["duration_s"], 1))
    add("WebmCrf", fmt_int(r2["assets"]["webm"]["crf"]))
    add("MpFourCrf", fmt_int(r2["assets"]["mp4"]["crf"]))
    add("RenderThreeDFrames", fmt_int(r3["frames"]))
    add("RenderThreeDSteps", fmt_int(r3["steps"]))
    add("RenderThreeDClipS", fmt(r3["clip_seconds"], 1))
    add("RenderThreeDWidth", fmt_int(r3["width"]))
    add("RenderThreeDHeight", fmt_int(r3["height"]))
    add("RenderThreeDStride", fmt_int(r3["frame_stride"]))
    add("RenderThreeDPlaneLow", fmt_int(r3["planes_z"][0]))
    add("RenderThreeDPlaneMid", fmt_int(r3["planes_z"][1]))
    add("RenderThreeDPlaneHigh", fmt_int(r3["planes_z"][2]))
    add("RenderThreeDCaptureMs", fmt(r3["capture_ms"], 1))
    add("RenderThreeDCaptureS", fmt(r3["capture_ms"] / 1e3, 2))
    add("RenderThreeDStagingMiB", fmt(r3["staging_mib"], 2))
    add("RenderThreeDRasterMs", fmt(r3["raster_ms"], 1, thousands=True))
    add("RenderThreeDRasterS", fmt(r3["raster_ms"] / 1e3, 2))
    add("RenderThreeDPosterBytes", fmt_int(poster3d))

    site_bytes = (SITE / "index.html").stat().st_size + (SITE / "style.css").stat().st_size
    add("SiteBytes", fmt_int(site_bytes))

    # --- Stage 8 public board, Studio demo and secondary site pages --------
    def checked_size(record: dict) -> int:
        path = ROOT / record["path"]
        if not path.exists():
            raise FileNotFoundError(f"Stage 8 asset is missing: {path}")
        actual = path.stat().st_size
        if actual != int(record["bytes"]):
            raise ValueError(f"{record['path']} is {actual} bytes but the JSON record says {record['bytes']}")
        return actual

    pm2 = public_mifa["two_port"]
    pm2t = pm2["timing"]
    pm2m = pm2["metrics"]
    pmf = public_mifa["field_preview"]
    add("PublicMifaOutlineW", fmt(public_mifa["board"]["outline_mm"][0], 1))
    add("PublicMifaOutlineH", fmt(public_mifa["board"]["outline_mm"][1], 1))
    add("PublicMifaCellMm", fmt(pm2["config"]["cell_mm"], 3))
    add("PublicMifaGrid", r"\times".join(str(v) for v in pm2["grid"]["dims"]))
    add("PublicMifaActiveCells", fmt_int(pm2["grid"]["active_cells"]))
    add("PublicMifaMemoryMiB", fmt(pm2["device_memory_mib"], 2))
    add("PublicMifaSteps", fmt_int(pm2["config"]["steps"]))
    add("PublicMifaExcitations", fmt_int(pm2["config"]["excitations"]))
    add("PublicMifaTotalSteps", fmt_int(pm2["steps_total"]))
    add("PublicMifaPoints", fmt_int(pm2["config"]["points"]))
    add("PublicMifaFreqStartGHz", fmt(pm2["config"]["freq_start_ghz"], 1))
    add("PublicMifaFreqStopGHz", fmt(pm2["config"]["freq_stop_ghz"], 1))
    add("PublicMifaWallS", f"{pm2t['wall_s']:.3f}")
    add("PublicMifaWallMs", fmt(pm2t["wall_s"] * 1e3, 1, thousands=True))
    add("PublicMifaMCells", fmt(pm2t["mcells_per_sec"], 1))
    add("PublicMifaGBs", fmt(pm2t["effective_gbs"], 1))
    add("PublicMifaPct", fmt(pm2t["percent_peak"], 2))
    add("PublicMifaPassivity", fmt(pm2m["passivity"]["max_column_power"], 4))
    add("PublicMifaReciprocity", fmt(pm2m["reciprocity"]["max_abs_delta"], 5))
    add("PublicMifaSOneOneMinDb", fmt(pm2m["s11"]["min_db"], 2))
    add("PublicMifaSOneOneMaxDb", fmt(pm2m["s11"]["max_db"], 2))
    add("PublicMifaSTwoOneMaxDb", fmt(pm2m["s21"]["max_db"], 2))
    add("PublicMifaSTwoOneMinDb", fmt(pm2m["s21"]["min_db"], 2))
    add("PublicMifaSTwoOneMaxGHz", fmt(pm2m["s21"]["max_frequency_ghz"], 2))
    add("PublicMifaSTwoOneMinGHz", fmt(pm2m["s21"]["min_frequency_ghz"], 2))
    add("PublicMifaSTwoOneAtTwoPointFourDb", fmt(pm2m["s21_at_2.4ghz_db"], 2))
    add(
        "PublicMifaTouchstoneBytes",
        fmt_int(checked_size({"path": pm2["touchstone"]["path"], "bytes": pm2["touchstone"]["bytes"]})),
    )
    add("PublicMifaFieldCellMm", fmt(pmf["config"]["cell_mm"], 1))
    add("PublicMifaFieldMargin", fmt_int(pmf["config"]["air_margin_cells"]))
    add("PublicMifaFieldGrid", r"\times".join(str(v) for v in pmf["grid_dims"]))
    add("PublicMifaFieldCells", fmt_int(pmf["active_cells"]))
    add("PublicMifaFieldSteps", fmt_int(pmf["config"]["steps"]))
    add("PublicMifaFieldFrames", fmt_int(pmf["frames"]))
    add("PublicMifaFieldFps", fmt_int(pmf["config"]["fps"]))
    add("PublicMifaFieldClipS", fmt(pmf["config"]["clip_seconds"], 1))
    add("PublicMifaFieldWidth", fmt_int(pmf["config"]["width"]))
    add("PublicMifaFieldHeight", fmt_int(pmf["config"]["height"]))
    add("PublicMifaFieldSliceZ", fmt_int(pmf["config"]["slice_z"]))
    add("PublicMifaFieldCaptureMs", fmt(pmf["capture_ms"], 1))
    add("PublicMifaFieldRasterMs", fmt(pmf["raster_ms"], 1))
    add("PublicMifaFieldStagingMiB", fmt(pmf["staging_mib"], 2))
    add("PublicMifaFieldGifBytes", fmt_int(checked_size(pmf["assets"]["gif"])))
    add("PublicMifaFieldPosterBytes", fmt_int(checked_size(pmf["assets"]["poster"])))

    gd = gui_demo["video"]
    add("GuiDemoSeconds", fmt(gd["webm"]["duration_s"], 1))
    add("GuiDemoWidth", fmt_int(gd["webm"]["width"]))
    add("GuiDemoHeight", fmt_int(gd["webm"]["height"]))
    add("GuiDemoWebmBytes", fmt_int(checked_size(gd["webm"])))
    add("GuiDemoMpFourBytes", fmt_int(checked_size(gd["mp4"])))
    add("GuiDemoPosterBytes", fmt_int(checked_size(gd["poster"])))
    add("GuiDemoSparamShotBytes", fmt_int(checked_size(gui_demo["screenshots"]["gui-sparam"])))
    add("GuiDemoFieldShotBytes", fmt_int(checked_size(gui_demo["screenshots"]["gui-field"])))

    page_files = ("studio.html", "benchmarks.html", "guide.html", "pages.css")
    pages_bytes = 0
    for name in page_files:
        path = SITE / name
        if not path.exists():
            raise FileNotFoundError(f"secondary site page is missing: {path}")
        pages_bytes += path.stat().st_size
    add("PagesBytes", fmt_int(pages_bytes))
    add("SiteTotalBytes", fmt_int(site_bytes + pages_bytes))

    # --- Analytic dispersion + memory envelope -----------------------------
    disp_configs = {
        "StageOne": (6.0e9, 1.0e-3, 1.0, 0.95),
        "MicroTen": (10.0e9, 0.25e-3, 4.4, 0.95),
        "MicroTwo": (2.4e9, 0.25e-3, 4.4, 0.95),
    }
    for prefix, (freq, dx_m, eps_r, courant) in disp_configs.items():
        for suffix, direction in (("Axis", "axis"), ("Face", "face"), ("Body", "body")):
            add(f"Disp{prefix}{suffix}", fmt(yee_phase_error_pct(freq, dx_m, eps_r, courant, direction), 4))

    env = memory_envelope()
    add("MaxCubicN", fmt_int(env["cubic_n"]))
    add("MaxCubicActive", fmt_int(env["cubic_active"]))
    add("MaxCubicGiB", fmt(env["cubic_gib"], 2))
    add("MaxCubicSideMm", fmt(env["cubic_side_mm"], 2))
    add("BoardEighthGrid", r"\times".join(str(v) for v in env["eighth_grid"]))
    add("BoardEighthActive", fmt_int(env["eighth_active"]))
    add("BoardEighthMiB", fmt(env["eighth_mib"], 1))
    add("BoardFineUm", fmt(env["fine_um"], 3))
    add("BoardFineGrid", r"\times".join(str(v) for v in env["fine_grid"]))
    add("BoardFineActive", fmt_int(env["fine_active"]))
    add("BoardFineGiB", fmt(env["fine_gib"], 2))
    add("BoardTenUmGrid", r"\times".join(str(v) for v in env["ten_um_grid"]))
    add("BoardTenUmActive", fmt_int(env["ten_um_active"]))
    add("BoardTenUmGiB", fmt(env["ten_um_gib"], 2))
    add("VramBudgetGiB", fmt(env["budget_gib"], 1))

    info = {
        "macros": len(macros),
        "site_bytes": site_bytes,
        "pages_bytes": pages_bytes,
        "gif": gif,
        "webm": webm,
        "mp4": mp4,
        "poster": poster,
    }
    return macros, info


def render(macros: dict[str, str]) -> str:
    lines = [
        "% =============================================================================",
        "% AUTO-GENERATED by paper/scripts/sync_metrics.py -- do not edit by hand.",
        "% Sources: benchmarks/results/*.json (and checked site asset sizes).",
        "% Regenerate with: python paper/scripts/sync_metrics.py",
        "% =============================================================================",
    ]
    section = None
    for name, value in macros.items():
        # Keep the file readable with blank lines between logical blocks.
        key = re.match(r"[A-Z]+", name)
        prefix = key.group(0) if key else name
        if section is not None and prefix != section:
            lines.append("")
        section = prefix
        lines.append(f"\\newcommand{{\\{name}}}{{{value}}}")
    lines.append("")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="verify generated_metrics.tex is up to date")
    parser.add_argument("--output", type=Path, default=OUT)
    args = parser.parse_args()

    macros, info = build_macros()
    content = render(macros)
    output = args.output.resolve()
    if args.check:
        if not output.exists():
            print(f"FAIL: {output} does not exist; run sync_metrics.py", file=sys.stderr)
            return 1
        current = output.read_text(encoding="utf-8")
        if current != content:
            print(f"FAIL: {output} is stale; run python paper/scripts/sync_metrics.py", file=sys.stderr)
            return 1
        print(f"OK: {output} is synchronized ({info['macros']} macros)")
        return 0
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(content, encoding="utf-8", newline="\n")
    print(
        f"wrote {output} ({info['macros']} macros); site index HTML+CSS = {info['site_bytes']} bytes, "
        f"secondary pages = {info['pages_bytes']} bytes; "
        f"assets GIF={info['gif']} B WebM={info['webm']} B MP4={info['mp4']} B poster={info['poster']} B"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
