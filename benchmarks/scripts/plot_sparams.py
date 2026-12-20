#!/usr/bin/env python3
"""Render CopperWave vs openEMS S-parameter overlay figures for the paper.

Requires matplotlib (optional plotting helper; all benchmark/compare/export
scripts remain standard-library only). Labels use ASCII plus matplotlib
mathtext (``$\\Omega$``, ``$\\Delta$``) so no glyphs render as question marks.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path

from sparam_io import TouchstoneData, db, load_touchstone

ROOT = Path(__file__).resolve().parents[2]
RESULTS = ROOT / "benchmarks" / "results"
FIGURES = ROOT / "paper" / "figures"


def _load_json(path: Path) -> dict:
    return json.loads(path.read_text(encoding="utf-8")) if path.exists() else {}


def _resonance(data: TouchstoneData) -> tuple[float, float]:
    best = min(range(len(data.frequencies_ghz)), key=lambda i: abs(data.s_at(i, 0, 0)))
    return data.frequencies_ghz[best], db(data.s_at(best, 0, 0))


def plot_microstrip(results_dir: Path, out_dir: Path) -> Path:
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt

    cw = load_touchstone(results_dir / "microstrip_50ohm_copperwave_b580.s2p")
    em = load_touchstone(results_dir / "openems" / "microstrip_50ohm_openems.s2p")
    comparison = _load_json(results_dir / "microstrip_50ohm_b580_vs_openems.json")
    deltas = comparison.get("deltas", {})
    fig, ax = plt.subplots(figsize=(6.6, 3.8), dpi=190)
    copper = "#b45309"
    cyan = "#0e7490"
    slate = "#475569"
    lw = 1.6
    ax.plot(cw.frequencies_ghz, [db(cw.s_at(i, 0, 0)) for i in range(len(cw.frequencies_ghz))], color=copper, lw=lw, label=r"CopperWave B580 $|S_{11}|$")
    ax.plot(em.frequencies_ghz, [db(em.s_at(i, 0, 0)) for i in range(len(em.frequencies_ghz))], color=copper, lw=1.35, ls="--", label=r"openEMS CPU $|S_{11}|$")
    ax.plot(cw.frequencies_ghz, [db(cw.s_at(i, 1, 0)) for i in range(len(cw.frequencies_ghz))], color=cyan, lw=lw, label=r"CopperWave B580 $|S_{21}|$")
    ax.plot(em.frequencies_ghz, [db(em.s_at(i, 1, 0)) for i in range(len(em.frequencies_ghz))], color=cyan, lw=1.35, ls="--", label=r"openEMS CPU $|S_{21}|$")
    ax.plot(cw.frequencies_ghz, [db(cw.s_at(i, 1, 1)) for i in range(len(cw.frequencies_ghz))], color=slate, lw=0.9, ls=":", label=r"CopperWave $|S_{22}|$")
    ax.axvline(2.4, color="#64748b", ls=":", lw=0.8)
    ax.set_xlim(0.1, 10.0)
    ax.set_ylim(-45, 3)
    ax.set_xlabel("Frequency (GHz)")
    ax.set_ylabel("Magnitude (dB)")
    rms_s21 = deltas.get("s21_delta", {}).get("rms_db")
    speedup = comparison.get("speedup", {}).get("speedup_openems_over_copperwave")
    title = r"CopperWave B580 vs openEMS 0.37: $50\,\Omega$ microstrip"
    if rms_s21 is not None and speedup is not None:
        title += f" (RMS $\\Delta S_{{21}}$ = {rms_s21:.2f} dB, {speedup:.1f}x)"
    ax.set_title(title, fontsize=10)
    ax.grid(True, alpha=0.3)
    ax.legend(ncol=2, loc="lower left", fontsize=7, frameon=False)
    fig.tight_layout()
    out = out_dir / "microstrip-sparams.png"
    fig.savefig(out)
    plt.close(fig)
    return out


def plot_meander(results_dir: Path, out_dir: Path) -> Path:
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt

    cw = load_touchstone(results_dir / "meander_2g4_copperwave_b580.s1p")
    em = load_touchstone(results_dir / "openems" / "meander_2g4_openems.s1p")
    comparison = _load_json(results_dir / "meander_2g4_b580_vs_openems.json")
    deltas = comparison.get("deltas", {})
    fig, ax = plt.subplots(figsize=(6.6, 3.8), dpi=190)
    copper = "#b45309"
    cyan = "#0e7490"
    ax.plot(cw.frequencies_ghz, [db(cw.s_at(i, 0, 0)) for i in range(len(cw.frequencies_ghz))], color=copper, lw=1.8, label=r"CopperWave B580 $|S_{11}|$")
    ax.plot(em.frequencies_ghz, [db(em.s_at(i, 0, 0)) for i in range(len(em.frequencies_ghz))], color=cyan, lw=1.5, ls="--", label=r"openEMS CPU $|S_{11}|$")
    ax.axhline(-10, color="#64748b", ls=":", lw=0.9)
    cw_f, cw_db = _resonance(cw)
    em_f, em_db = _resonance(em)
    ax.plot([cw_f], [cw_db], marker="o", color=copper, ms=5)
    ax.plot([em_f], [em_db], marker="s", color=cyan, ms=5)
    label_box = dict(boxstyle="round,pad=0.18", facecolor="white", edgecolor="none", alpha=0.88)
    ax.annotate(
        f"{cw_f:.3f} GHz, {cw_db:.2f} dB",
        xy=(cw_f, cw_db),
        xytext=(1.65, -20.5),
        ha="left",
        va="center",
        fontsize=7.5,
        color=copper,
        bbox=label_box,
        arrowprops=dict(arrowstyle="->", color=copper, lw=0.8, shrinkA=2, shrinkB=3),
    )
    ax.annotate(
        f"{em_f:.3f} GHz, {em_db:.2f} dB",
        xy=(em_f, em_db),
        xytext=(3.22, -16.5),
        ha="left",
        va="center",
        fontsize=7.5,
        color=cyan,
        bbox=label_box,
        arrowprops=dict(arrowstyle="->", color=cyan, lw=0.8, shrinkA=2, shrinkB=3),
    )
    ax.set_xlim(1.0, 4.0)
    ax.set_ylim(-28, 2)
    ax.set_xlabel("Frequency (GHz)")
    ax.set_ylabel(r"$|S_{11}|$ (dB)")
    rms_s11 = deltas.get("s11_delta", {}).get("rms_db")
    title = "CopperWave B580 vs openEMS: 2.4 GHz meander"
    if rms_s11 is not None:
        title += f" (RMS $\\Delta S_{{11}}$ = {rms_s11:.2f} dB)"
    ax.set_title(title, fontsize=10)
    ax.grid(True, alpha=0.3)
    ax.legend(loc="lower right", fontsize=7.5, frameon=False)
    fig.tight_layout()
    out = out_dir / "meander-s11.png"
    fig.savefig(out)
    plt.close(fig)
    return out


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--results-dir", type=Path, default=RESULTS)
    parser.add_argument("--out-dir", type=Path, default=FIGURES)
    args = parser.parse_args()
    out_dir = args.out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    for path in (plot_microstrip(args.results_dir.resolve(), out_dir), plot_meander(args.results_dir.resolve(), out_dir)):
        print(f"wrote {path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
