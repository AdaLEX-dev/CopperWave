#!/usr/bin/env python3
"""Generate the Stage 6 architecture and roofline figures from result JSON.

Outputs vector PDFs (used by the manuscript) and PNG previews under
``paper/figures/``.  All measured throughput numbers and speed-ups are read
from ``benchmarks/results/*.json`` rather than duplicated in the plotting code.
The script source is ASCII-only and uses mathtext for Greek symbols so it
renders identically on any Windows code page.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RESULTS = ROOT / "benchmarks" / "results"
FIGURES = ROOT / "paper" / "figures"

COPPER = "#b45309"
COPPER_LIGHT = "#fdf1df"
CYAN = "#0e7490"
CYAN_LIGHT = "#e4f5f8"
SLATE = "#334155"
SLATE_LIGHT = "#f1f5f9"
INK = "#0f172a"


def load_json(name: str) -> dict:
    return json.loads((RESULTS / name).read_text(encoding="utf-8"))


def _setup_matplotlib():
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt

    plt.rcParams.update(
        {
            "font.family": "DejaVu Sans",
            "font.size": 8.2,
            "axes.titlesize": 9.2,
            "axes.labelsize": 8.2,
            "pdf.fonttype": 42,
            "ps.fonttype": 42,
            "mathtext.fontset": "dejavusans",
        }
    )
    return plt


def _box(ax, x, y, w, h, title, body, *, face, edge, title_color=INK):
    from matplotlib.patches import FancyBboxPatch

    patch = FancyBboxPatch(
        (x, y),
        w,
        h,
        boxstyle="round,pad=0.006,rounding_size=0.016",
        linewidth=1.0,
        edgecolor=edge,
        facecolor=face,
        zorder=2,
    )
    ax.add_patch(patch)
    ax.text(x + 0.020, y + h - 0.020, title, fontsize=7.5, fontweight="bold", color=title_color, va="top", ha="left", zorder=3)
    ax.text(x + 0.020, y + h - 0.060, body, fontsize=6.2, color=INK, va="top", ha="left", linespacing=1.14, zorder=3)


def _arrow(ax, x0, y0, x1, y1, *, color=SLATE, lw=1.25):
    from matplotlib.patches import FancyArrowPatch

    patch = FancyArrowPatch(
        (x0, y0),
        (x1, y1),
        arrowstyle="-|>",
        mutation_scale=9,
        linewidth=lw,
        color=color,
        zorder=4,
        shrinkA=0,
        shrinkB=0,
    )
    ax.add_patch(patch)


def plot_architecture(out_dir: Path) -> list[Path]:
    plt = _setup_matplotlib()
    stage1 = load_json("stage1_b580.json")
    micro = load_json("microstrip_50ohm_b580_vs_openems.json")
    meander = load_json("meander_2g4_b580_vs_openems.json")
    driver = stage1["samples"][0]["adapter"].split("driver ")[-1].rstrip("]")
    speed_micro = micro["speedup"]["speedup_openems_over_copperwave"]
    speed_mean = meander["speedup"]["speedup_openems_over_copperwave"]
    s1_sample = stage1["samples"][0]
    row_elems = s1_sample["row_stride"] // 4

    fig = plt.figure(figsize=(7.15, 3.55))
    ax = fig.add_axes([0.012, 0.090, 0.976, 0.895])
    ax.set_xlim(0, 1)
    ax.set_ylim(0, 1)
    ax.axis("off")

    col_w = 0.282
    xs = [0.012, 0.359, 0.706]
    headers = [
        ("KiCad front-end", "copperwave-kicad (zero third-party deps)", COPPER),
        ("GPU solver", "copperwave-core $\\cdot$ wgpu 31 / Vulkan / WGSL", CYAN),
        ("Outputs & validation", "copperwave-cli $\\cdot$ host + ffmpeg exporter", SLATE),
    ]
    for x, (title, subtitle, color) in zip(xs, headers):
        ax.text(x + col_w / 2, 0.995, title, ha="center", va="top", fontsize=8.9, fontweight="bold", color=color)
        ax.text(x + col_w / 2, 0.948, subtitle, ha="center", va="top", fontsize=6.5, color=SLATE)

    ys = [0.735, 0.505, 0.275, 0.045]
    box_h = 0.175

    # Column 1: KiCad front-end.
    x = xs[0]
    _box(ax, x, ys[0], col_w, box_h, "KiCad 10/11 .kicad_pcb", "S-expression parser $\\rightarrow$ typed board\n(stackup, nets, pads, vias, tracks,\nzones, Edge.Cuts); span errors, no panics", face=COPPER_LIGHT, edge=COPPER, title_color=COPPER)
    _box(ax, x, ys[1], col_w, box_h, "Conservative voxelizer", "uniform Yee grid, $\\Delta = 0.25$ mm\n$0.5\\Delta\\sqrt{2}$ disk dilation for copper;\nFR-4 $\\varepsilon_r = 4.4$ $\\cdot$ PEC $\\cdot$ air margin", face=COPPER_LIGHT, edge=COPPER, title_color=COPPER)
    _box(ax, x, ys[2], col_w, box_h, "Material mask + ports", "2-bit IDs packed 16 cells / u32\nsigned $\\pm x/\\pm y/\\pm z$ gap ports ($\\leq$16)\nboard.json maps ports $\\rightarrow$ cells", face=COPPER_LIGHT, edge=COPPER, title_color=COPPER)
    _box(ax, x, ys[3], col_w, box_h, "Padded SoA field layout", f"6 FP32 arrays $\\cdot$ sx = {row_elems} cells\nrow stride {s1_sample['row_stride']} B $\\cdot$ interior offset {s1_sample['interior_offset']} B\nhalo x=8, y=z=1 $\\cdot$ +{s1_sample['padding_pct']:.1f}% cells", face=COPPER_LIGHT, edge=COPPER, title_color=COPPER)
    for upper, lower in zip(ys, ys[1:]):
        _arrow(ax, x + col_w / 2, upper, x + col_w / 2, lower + box_h, color=COPPER)

    # Column 2: GPU solver.
    x = xs[1]
    _box(ax, x, ys[0], col_w, box_h, "One command buffer", "dynamic-offset SimParams (96 B)\n256 B/slot $\\cdot$ warm-up + timed steps\nno per-step host synchronization", face=CYAN_LIGHT, edge=CYAN, title_color=CYAN)
    _box(ax, x, ys[1], col_w, box_h, "14 dispatches / step (CPML)", "update_h + update_e (16$\\times$8$\\times$2)\n+ 6 H + 6 E face-only CPML slabs\n24 compact $\\psi$ slabs = 10.0 MiB", face=CYAN_LIGHT, edge=CYAN, title_color=CYAN)
    _box(ax, x, ys[2], col_w, box_h, "Staggered Yee update", "H $\\leftarrow$ curl E; E $\\leftarrow$ curl H (leapfrog)\nPEC clamp on copper cells\nFR-4 uses local $c_e / \\varepsilon_r$", face=CYAN_LIGHT, edge=CYAN, title_color=CYAN)
    _box(ax, x, ys[3], col_w, box_h, "Lumped Thevenin ports", "$V = -p E_a \\Delta x$ $\\cdot$ $I = p D_a \\Delta x$\n$E_a$ update implicit in $R = 50\\ \\Omega$\non-GPU $(V, I)$ time series", face=CYAN_LIGHT, edge=CYAN, title_color=CYAN)
    for upper, lower in zip(ys, ys[1:]):
        _arrow(ax, x + col_w / 2, upper, x + col_w / 2, lower + box_h, color=CYAN)

    # Column 3: outputs / validation / rendering.
    x = xs[2]
    _box(ax, x, ys[0], col_w, box_h, "f64 phasor DFT $\\rightarrow$ S-matrix", "$X(f) = \\Delta t \\sum x[n] e^{-j 2\\pi f n \\Delta t}$\nexact on requested GHz grid;\npassivity + reciprocity checks", face=SLATE_LIGHT, edge=SLATE, title_color=SLATE)
    _box(ax, x, ys[1], col_w, box_h, "Touchstone v1.1", ".s1p / .s2p in RI, DB or MA\n50 $\\Omega$ reference, header metadata\nopenEMS 0.37.0 head-to-head", face=SLATE_LIGHT, edge=SLATE, title_color=SLATE)
    _box(ax, x, ys[2], col_w, box_h, "Stage 5 wave renderer", "chunked ping-pong GPU capture\n2D x-y slice / 3D 3-plane view\nsymlog $-40\\ldots 0$ dB copper/cyan", face=SLATE_LIGHT, edge=SLATE, title_color=SLATE)
    _box(ax, x, ys[3], col_w, box_h, "Deliverables", "looping GIF (fixed palette) $\\cdot$ PNG\nWebM VP9 $\\cdot$ MP4 H.264 faststart\nsite clip: 640$\\times$640, 30 fps, 6 s", face=SLATE_LIGHT, edge=SLATE, title_color=SLATE)
    for upper, lower in zip(ys, ys[1:]):
        _arrow(ax, x + col_w / 2, upper, x + col_w / 2, lower + box_h, color=SLATE)

    # Inter-column hand-offs at the mask/port and extraction boundaries.
    mid_y = ys[2] + box_h / 2
    _arrow(ax, xs[0] + col_w + 0.004, mid_y, xs[1] - 0.004, mid_y, color=COPPER, lw=1.7)
    _arrow(ax, xs[1] + col_w + 0.004, mid_y, xs[2] - 0.004, mid_y, color=CYAN, lw=1.7)

    footer = (
        "Measured on Intel Arc B580 (Vulkan driver "
        f"{driver}) + Ryzen 5 5600  $\\cdot$  {speed_micro:.1f}$\\times$ microstrip  $\\cdot$  "
        f"{speed_mean:.1f}$\\times$ meander vs openEMS 0.37.0/Octave 11.3."
    )
    fig.text(0.5, 0.008, footer, ha="center", va="bottom", fontsize=6.4, color=SLATE)

    pdf = out_dir / "architecture.pdf"
    png = out_dir / "architecture.png"
    fig.savefig(pdf)
    fig.savefig(png, dpi=240)
    plt.close(fig)
    return [pdf, png]


def plot_roofline(out_dir: Path) -> list[Path]:
    plt = _setup_matplotlib()
    from matplotlib.lines import Line2D

    stage1 = load_json("stage1_b580.json")
    stage2 = load_json("stage2_b580.json")
    stage4 = load_json("stage4_summary.json")
    peak_bw = float(stage1["peak_bandwidth_gbs"])
    traffic = float(stage1["traffic_model_bytes_per_cell_step"])
    intensity = 24.0 / traffic
    boards = {entry["board"]: entry for entry in stage4["boards"]}

    points = [
        ("Stage 1 PEC", float(stage1["summary"]["effective_gbs"]["median"]), float(stage1["summary"]["percent_peak"]["median"]), COPPER, "o"),
        ("Stage 2 CPML", float(stage2["summary"]["effective_gbs"]["median"]), float(stage2["summary"]["percent_peak"]["median"]), "#d97706", "s"),
        ("Microstrip", float(boards["microstrip_50ohm"]["effective_gbs_median"]), float(boards["microstrip_50ohm"]["percent_peak_median"]), CYAN, "D"),
        ("Meander", float(boards["meander_2g4"]["effective_gbs_median"]), float(boards["meander_2g4"]["percent_peak_median"]), "#0f766e", "^"),
    ]

    fig, (ax1, ax2) = plt.subplots(1, 2, figsize=(7.15, 2.42), gridspec_kw={"width_ratios": [1.25, 1.0]})
    fig.subplots_adjust(left=0.068, right=0.985, bottom=0.22, top=0.875, wspace=0.33)

    # (a) Bandwidth-side roofline with non-overlapping legend block.
    ax1.set_xscale("log")
    ax1.set_yscale("log")
    ax1.set_xlim(0.1, 100.0)
    ax1.set_ylim(100.0, 1000.0)
    ax1.axhline(peak_bw, color=INK, lw=1.4, ls="--", zorder=1)
    ax1.text(0.108, peak_bw * 1.08, f"B580 peak bandwidth = {peak_bw:.0f} GB/s", fontsize=7.1, color=INK, va="bottom")
    ax1.fill_between([0.1, 100.0], 100.0, peak_bw, color="#f1f5f9", zorder=0)
    ax1.axvline(intensity, color=SLATE, lw=0.9, ls=":", zorder=1)
    ax1.text(intensity * 1.10, 108.0, f"AI = {intensity:.2f} FLOP/B\n(24 FLOP / {traffic:.2f} B)", fontsize=6.5, color=SLATE, va="bottom")
    handles = []
    labels = []
    for name, gbs, pct, color, marker in points:
        ax1.plot([intensity], [gbs], marker=marker, ms=5.6, color=color, mec="white", mew=0.55, zorder=4, ls="none")
        handles.append(Line2D([0], [0], marker=marker, color="none", markerfacecolor=color, markeredgecolor="white", markersize=5.6))
        labels.append(f"{name}: {gbs:.1f} GB/s ({pct:.1f}%)")
    legend = ax1.legend(
        handles,
        labels,
        loc="center right",
        bbox_to_anchor=(0.992, 0.50),
        fontsize=6.3,
        frameon=True,
        facecolor="white",
        edgecolor="#cbd5e1",
        framealpha=0.96,
        handletextpad=0.45,
        borderpad=0.45,
        labelspacing=0.55,
    )
    legend.set_zorder(6)
    ax1.set_xlabel("Algorithmic arithmetic intensity (FLOP/B)")
    ax1.set_ylabel("Effective bandwidth (GB/s)")
    ax1.set_title("(a) Bandwidth-side roofline", loc="left", fontweight="bold")
    ax1.grid(True, which="major", alpha=0.25, lw=0.5)

    # (b) Throughput bars with labels placed inside the bars.
    names = [p[0] for p in points][::-1]
    values = [p[1] for p in points][::-1]
    percents = [p[2] for p in points][::-1]
    colors = [p[3] for p in points][::-1]
    y_pos = list(range(len(names)))
    ax2.barh(y_pos, values, color=colors, height=0.58, alpha=0.92)
    ax2.axvline(peak_bw, color=INK, lw=1.1, ls="--")
    ax2.set_yticks(y_pos, names)
    ax2.set_xlim(0, peak_bw * 1.18)
    ax2.set_xlabel("Effective bandwidth (GB/s)")
    ax2.set_title("(b) Share of 456 GB/s peak", loc="left", fontweight="bold")
    for y, value, pct in zip(y_pos, values, percents):
        if value >= 200.0:
            ax2.text(value - peak_bw * 0.022, y, f"{value:.1f} ({pct:.1f}%)", va="center", ha="right", fontsize=6.5, color="white", fontweight="bold")
        else:
            ax2.text(value + peak_bw * 0.022, y, f"{value:.1f} ({pct:.1f}%)", va="center", ha="left", fontsize=6.5, color=INK)
    ax2.grid(True, axis="x", alpha=0.25, lw=0.5)
    ax2.set_axisbelow(True)

    pdf = out_dir / "roofline.pdf"
    png = out_dir / "roofline.png"
    fig.savefig(pdf)
    fig.savefig(png, dpi=240)
    plt.close(fig)
    return [pdf, png]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", type=Path, default=FIGURES)
    args = parser.parse_args()
    out_dir = args.out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    for path in plot_architecture(out_dir) + plot_roofline(out_dir):
        print(f"wrote {path} ({path.stat().st_size} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
