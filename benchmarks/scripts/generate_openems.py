#!/usr/bin/env python3
"""Generate openEMS / Octave (MATLAB-compatible) models for Stage 4 boards.

Reads the KiCad ``.kicad_pcb`` benchmark board and its ``board.json``
companion, converts the axis-aligned F.Cu / In1.Cu geometry, MIM capacitor
plates, vias and port reference planes into an openEMS CSXCAD script, and
writes ``benchmarks/results/openems/<name>.m``. Pure Python standard library.

The generated script runs one openEMS simulation per excited port, computes the
full S-matrix with ``calcPort`` and writes a Touchstone v1.1 file plus a timing
report into ``benchmarks/results/openems/``.
"""

from __future__ import annotations

import argparse
import json
import math
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_RESULTS = ROOT / "benchmarks" / "results" / "openems"
BOARD_NAMES = ("microstrip_50ohm", "meander_2g4")


# ---------------------------------------------------------------------------
# Minimal S-expression reader (KiCad .kicad_pcb)
# ---------------------------------------------------------------------------


def parse_sexprs(text: str) -> list:
    """Parses a KiCad S-expression document into nested Python lists."""
    tokens: list[str] = []
    index = 0
    length = len(text)
    while index < length:
        char = text[index]
        if char.isspace():
            index += 1
            continue
        if char == ";":
            while index < length and text[index] not in "\r\n":
                index += 1
            continue
        if char in "()":
            tokens.append(char)
            index += 1
            continue
        if char == '"':
            index += 1
            value: list[str] = []
            while index < length:
                char = text[index]
                if char == "\\" and index + 1 < length:
                    nxt = text[index + 1]
                    value.append({"n": "\n", "r": "\r", "t": "\t"}.get(nxt, nxt))
                    index += 2
                    continue
                if char == '"':
                    index += 1
                    break
                value.append(char)
                index += 1
            tokens.append('"' + "".join(value))
            continue
        start = index
        while index < length and not text[index].isspace() and text[index] not in "()\"":
            index += 1
        if index == start:
            raise ValueError(f"unexpected character {text[index]!r} at offset {index}")
        tokens.append(text[start:index])
    stack: list[list] = [[]]
    for token in tokens:
        if token == "(":
            new: list = []
            stack[-1].append(new)
            stack.append(new)
        elif token == ")":
            if len(stack) == 1:
                raise ValueError("unbalanced ')' in S-expression")
            stack.pop()
        else:
            atom = token[1:] if token.startswith('"') else token
            stack[-1].append(atom)
    if len(stack) != 1:
        raise ValueError("unbalanced '(' in S-expression")
    result = stack[0]
    if len(result) != 1 or not isinstance(result[0], list):
        raise ValueError("expected one top-level S-expression")
    return result[0]


def _is_atom(value) -> bool:
    return isinstance(value, str)


def _children(node: list, tag: str) -> list[list]:
    return [item for item in node[1:] if isinstance(item, list) and item and item[0] == tag]


def _child(node: list, tag: str) -> list | None:
    for item in node[1:]:
        if isinstance(item, list) and item and item[0] == tag:
            return item
    return None


def _number(node: list, tag: str, default: float | None = None) -> float:
    child = _child(node, tag)
    if child is None or len(child) < 2:
        if default is not None:
            return default
        raise ValueError(f"missing ({tag} <number>) in {node[0]}")
    return float(child[1])


def _xy(node: list, tag: str) -> tuple[float, float]:
    child = _child(node, tag)
    if child is None or len(child) < 3:
        raise ValueError(f"missing ({tag} x y) in {node[0]}")
    return float(child[1]), float(child[2])


def _layer_of(node: list) -> str | None:
    layer = _child(node, "layer")
    if layer is None or len(layer) < 2:
        return None
    return str(layer[1])


def _points_of(node: list) -> list[tuple[float, float]]:
    pts: list[tuple[float, float]] = []
    for pts_node in _children(node, "pts"):
        for xy in _children(pts_node, "xy"):
            pts.append((float(xy[1]), float(xy[2])))
    return pts


# ---------------------------------------------------------------------------
# Board extraction
# ---------------------------------------------------------------------------


def extract_board(board_text: str) -> dict:
    root = parse_sexprs(board_text)
    if root[0] != "kicad_pcb":
        raise ValueError(f"unexpected top-level token {root[0]!r}")

    # Stackup (top -> bottom in KiCad order).
    stackup_layers: list[dict] = []
    setup = _child(root, "setup")
    if setup is not None:
        stackup = _child(setup, "stackup")
        if stackup is not None:
            for layer in _children(stackup, "layer"):
                if len(layer) < 2:
                    continue
                name = str(layer[1])
                type_node = _child(layer, "type")
                layer_type = str(type_node[1]).lower() if type_node and len(type_node) > 1 else ""
                thickness = _number(layer, "thickness", 0.0)
                epsilon = _number(layer, "epsilon_r", 1.0) if _child(layer, "epsilon_r") else None
                if "copper" in layer_type:
                    kind = "copper"
                elif thickness > 0.0 and any(key in layer_type for key in ("core", "prepreg", "dielectric")):
                    kind = "dielectric"
                else:
                    kind = "other"
                stackup_layers.append(
                    {"name": name, "kind": kind, "type": layer_type, "thickness_mm": thickness, "epsilon_r": epsilon}
                )
    copper_layers = [layer["name"] for layer in stackup_layers if layer["kind"] == "copper"]
    if "F.Cu" not in copper_layers or "In1.Cu" not in copper_layers:
        raise ValueError("benchmark board must contain F.Cu and In1.Cu copper layers")
    # Collected in top-to-bottom order; determine the dielectric between F.Cu and In1.Cu.
    top_index = next(i for i, layer in enumerate(stackup_layers) if layer["name"] == "F.Cu")
    ground_index = next(i for i, layer in enumerate(stackup_layers) if layer["name"] == "In1.Cu")
    if ground_index <= top_index:
        raise ValueError("In1.Cu must lie below F.Cu in the stackup")
    substrate_thickness = 0.0
    substrate_er = None
    for layer in stackup_layers[top_index + 1 : ground_index]:
        if layer["kind"] == "dielectric":
            substrate_thickness += layer["thickness_mm"]
            if substrate_er is None and layer["epsilon_r"] is not None:
                substrate_er = layer["epsilon_r"]
    if substrate_thickness <= 0.0:
        raise ValueError("could not find dielectric between F.Cu and In1.Cu")

    # Edge.Cuts graph.
    xs: list[float] = []
    ys: list[float] = []
    for primitive in root[1:]:
        if not isinstance(primitive, list) or not primitive or primitive[0] not in {"gr_line", "gr_rect", "gr_poly"}:
            continue
        if _layer_of(primitive) != "Edge.Cuts":
            continue
        if primitive[0] in {"gr_line", "gr_rect"}:
            x0, y0 = _xy(primitive, "start")
            x1, y1 = _xy(primitive, "end")
            xs += [x0, x1]
            ys += [y0, y1]
        else:
            pts = _points_of(primitive)
            xs += [p[0] for p in pts]
            ys += [p[1] for p in pts]
    if not xs or not ys:
        raise ValueError("no rectangular Edge.Cuts outline found (gr_line/gr_rect/gr_poly only)")
    bbox = {"min_x": min(xs), "max_x": max(xs), "min_y": min(ys), "max_y": max(ys)}

    def to_local(x: float, y: float) -> tuple[float, float]:
        return x - bbox["min_x"], bbox["max_y"] - y

    layer_z = {
        "F.Cu": substrate_thickness,
        "In1.Cu": 0.0,
    }
    boxes: list[dict] = []
    cylinders: list[dict] = []

    def add_box(x0: float, y0: float, x1: float, y1: float, z: float, label: str) -> None:
        boxes.append(
            {
                "x0": min(x0, x1),
                "x1": max(x0, x1),
                "y0": min(y0, y1),
                "y1": max(y0, y1),
                "z": z,
                "label": label,
            }
        )

    # Tracks / segments.
    for segment in _children(root, "segment"):
        layer = _layer_of(segment)
        if layer not in layer_z:
            raise ValueError(f"unsupported segment layer {layer!r} (expected F.Cu or In1.Cu)")
        x0, y0 = _xy(segment, "start")
        x1, y1 = _xy(segment, "end")
        width = _number(segment, "width", 0.0)
        if abs(x0 - x1) < 1e-9:
            add_box(x0 - width / 2, min(y0, y1) - width / 2, x0 + width / 2, max(y0, y1) + width / 2, layer_z[layer], f"segment_{layer}")
        elif abs(y0 - y1) < 1e-9:
            add_box(min(x0, x1) - width / 2, y0 - width / 2, max(x0, x1) + width / 2, y0 + width / 2, layer_z[layer], f"segment_{layer}")
        else:
            raise ValueError("openEMS generator supports axis-aligned track segments only")

    # Filled zone islands (ground plane strips, MIM plates).
    for zone in _children(root, "zone"):
        zone_layer = _layer_of(zone)
        for fill in _children(zone, "filled_polygon"):
            layer = _layer_of(fill) or zone_layer
            if layer not in layer_z:
                raise ValueError(f"unsupported zone layer {layer!r}")
            pts = _points_of(fill)
            if len(pts) < 4:
                raise ValueError("zone fill has fewer than four points")
            px = [p[0] for p in pts]
            py = [p[1] for p in pts]
            min_x, max_x, min_y, max_y = min(px), max(px), min(py), max(py)
            # All benchmark zone fills/void cutouts are axis-aligned rectangles.
            if not (
                max_x - min_x > 0
                and max_y - min_y > 0
                and all(abs(p[0] - min_x) < 1e-9 or abs(p[0] - max_x) < 1e-9 for p in pts)
                and all(abs(p[1] - min_y) < 1e-9 or abs(p[1] - max_y) < 1e-9 for p in pts)
            ):
                raise ValueError(f"non-rectangular zone fill on {layer} is not supported by this generator")
            add_box(min_x, min_y, max_x, max_y, layer_z[layer], f"zone_{layer}")

    # Vias (F.Cu <-> In1.Cu plated barrels and annular lands).
    for via in _children(root, "via"):
        x, y = _xy(via, "at")
        size = _number(via, "size", 0.0)
        layers_node = _child(via, "layers")
        layers = [str(item) for item in layers_node[1:]] if layers_node else []
        if "F.Cu" in layers and "In1.Cu" in layers:
            cylinders.append({"x": x, "y": y, "r": size / 2.0, "z0": 0.0, "z1": substrate_thickness, "label": "via"})
        else:
            # Corner GND vias only touch F.Cu / In1.Cu in these boards; ignore other spans.
            if layers and layers[0] in layer_z and layers[-1] in layer_z and set(layers) <= {"F.Cu", "In1.Cu"}:
                cylinders.append({"x": x, "y": y, "r": size / 2.0, "z0": 0.0, "z1": substrate_thickness, "label": "via"})

    # Footprint pads (launch pads) on F.Cu / In1.Cu; benchmark footprints have zero rotation.
    for footprint in _children(root, "footprint"):
        at = _child(footprint, "at")
        fx, fy = (float(at[1]), float(at[2])) if at and len(at) >= 3 else (0.0, 0.0)
        frot = float(at[3]) if at and len(at) >= 4 else 0.0
        if abs(frot) > 1e-9:
            raise ValueError("footprint rotation is not supported by the openEMS rectangle generator")
        for pad in _children(footprint, "pad"):
            pad_at = _child(pad, "at")
            px, py = (float(pad_at[1]), float(pad_at[2])) if pad_at and len(pad_at) >= 3 else (0.0, 0.0)
            prot = float(pad_at[3]) if pad_at and len(pad_at) >= 4 else 0.0
            if abs(prot) > 1e-9:
                raise ValueError("rotated pads are not supported by the openEMS rectangle generator")
            size = _child(pad, "size")
            if size is None or len(size) < 3:
                continue
            sx, sy = float(size[1]), float(size[2])
            layers_node = _child(pad, "layers")
            pad_layers = [str(item) for item in layers_node[1:]] if layers_node else []
            for layer in pad_layers:
                if layer in layer_z:
                    x, y = fx + px, fy + py
                    add_box(x - sx / 2, y - sy / 2, x + sx / 2, y + sy / 2, layer_z[layer], f"pad_{layer}")

    # Transform boxes/cylinders to local CopperWave/openEMS coordinates.
    width = bbox["max_x"] - bbox["min_x"]
    height = bbox["max_y"] - bbox["min_y"]
    for box in boxes:
        lx0, ly_top = to_local(box["x0"], box["y1"])
        lx1, ly_bottom = to_local(box["x1"], box["y0"])
        box["x0"], box["x1"] = min(lx0, lx1), max(lx0, lx1)
        box["y0"], box["y1"] = min(ly_top, ly_bottom), max(ly_top, ly_bottom)
        if box["label"].startswith("zone_"):
            # Ignore sub-0.1 mm zone pull-backs at the board edge to avoid tiny
            # sliver cells in the rectilinear openEMS mesh.
            if box["x0"] < 0.15:
                box["x0"] = 0.0
            if width - box["x1"] < 0.15:
                box["x1"] = width
            if box["y0"] < 0.15:
                box["y0"] = 0.0
            if height - box["y1"] < 0.15:
                box["y1"] = height
    for cylinder in cylinders:
        cylinder["x"], cylinder["y"] = to_local(cylinder["x"], cylinder["y"])

    return {
        "bbox": bbox,
        "width_mm": bbox["max_x"] - bbox["min_x"],
        "height_mm": bbox["max_y"] - bbox["min_y"],
        "stackup_layers": stackup_layers,
        "substrate_thickness_mm": substrate_thickness,
        "substrate_epsilon_r": substrate_er if substrate_er is not None else 4.4,
        "boxes": boxes,
        "cylinders": cylinders,
        "to_local": to_local,
    }


# ---------------------------------------------------------------------------
# openEMS mesh and script generation
# ---------------------------------------------------------------------------


def merge_mesh_lines(minimum: float, maximum: float, step: float, critical: list[float], min_spacing: float = 0.1) -> list[float]:
    """Builds a strictly increasing mesh containing critical coordinates.

    Uniform grid lines within ``min_spacing`` of a critical coordinate are
    dropped, avoiding tiny sliver cells while keeping the requested resolution
    over the rest of the domain.
    """
    critical_sorted = sorted({round(value, 6) for value in critical if minimum - 1e-9 <= value <= maximum + 1e-9})
    # Ensure endpoints.
    critical_sorted = sorted(set(critical_sorted + [round(minimum, 6), round(maximum, 6)]))
    lines = list(critical_sorted)
    first = math.ceil((minimum + 1e-9) / step) * step
    count = int(math.floor((maximum - first) / step + 1e-9)) + 1
    for index in range(max(count, 0)):
        candidate = first + index * step
        if candidate > maximum + 1e-9:
            break
        if all(abs(candidate - existing) >= min_spacing - 1e-9 for existing in lines):
            lines.append(candidate)
    lines = sorted(round(value, 6) for value in lines)
    # Remove accidental duplicates very close together.
    cleaned = [lines[0]]
    for value in lines[1:]:
        if value - cleaned[-1] > 1e-6:
            cleaned.append(value)
    if len(cleaned) < 2:
        raise ValueError("mesh has fewer than two lines along an axis")
    return cleaned


def octave_vector(values: list[float], per_line: int = 6) -> str:
    chunks = []
    for start in range(0, len(values), per_line):
        chunks.append(" ".join(f"{value:.6f}" for value in values[start : start + per_line]))
    return "[" + " ...\n    ".join(chunks) + "]"


def _quote(text: str) -> str:
    return "'" + str(text).replace("'", "''") + "'"


def build_openems_script(board_meta: dict, extracted: dict, board_name: str | None = None) -> str:
    name = board_name or board_meta.get("name", "board")
    sim = board_meta["simulation"]
    sweep = board_meta["frequency_sweep"]
    openems_cfg = board_meta.get("openems", {})
    dx = float(openems_cfg.get("mesh_cell_mm", sim["cell_mm"]))
    pad_mm = float(openems_cfg.get("domain_padding_mm", (sim.get("cpml_cells", 10) + sim.get("air_margin_cells", 4)) * float(sim["cell_mm"])))
    h = extracted["substrate_thickness_mm"]
    er = extracted["substrate_epsilon_r"]
    width = extracted["width_mm"]
    height = extracted["height_mm"]

    ports = []
    for port in board_meta["ports"]:
        if port.get("orientation", "+z") not in {"+z", "-z"}:
            raise ValueError("openEMS generator supports vertical z-directed ports only")
        x, y = extracted["to_local"](float(port["kicad_xy_mm"][0]), float(port["kicad_xy_mm"][1]))
        ports.append(
            {
                "name": port.get("name", f"P{len(ports) + 1}"),
                "x": x,
                "y": y,
                "z0": float(port.get("z0_ohm", 50.0)),
                "orientation": port.get("orientation", "+z"),
            }
        )
    n_ports = len(ports)
    if n_ports not in (1, 2):
        raise ValueError("openEMS benchmark generator supports one- or two-port boards")

    critical_x = [-pad_mm, width + pad_mm, 0.0, width]
    critical_y = [-pad_mm, height + pad_mm, 0.0, height]
    for box in extracted["boxes"]:
        critical_x += [box["x0"], box["x1"]]
        critical_y += [box["y0"], box["y1"]]
    for port in ports:
        critical_x.append(port["x"])
        critical_y.append(port["y"])
    x_min, x_max = -pad_mm, width + pad_mm
    y_min, y_max = -pad_mm, height + pad_mm
    z_min, z_max = -pad_mm, h + pad_mm
    mesh_x = merge_mesh_lines(x_min, x_max, dx, critical_x)
    mesh_y = merge_mesh_lines(y_min, y_max, dx, critical_y)
    mesh_z = merge_mesh_lines(z_min, z_max, dx, [z_min, 0.0, h, z_max])

    results_dir = DEFAULT_RESULTS
    touchstone_path = (results_dir / f"{name}_openems.{'s1p' if n_ports == 1 else 's2p'}").as_posix()
    timing_path = (results_dir / f"{name}_openems_timing.txt").as_posix()
    sim_path = (results_dir / f"tmp_{name}").as_posix()
    f_start = float(sweep["start_ghz"]) * 1e9
    f_stop = float(sweep["stop_ghz"]) * 1e9
    f0 = 0.5 * (f_start + f_stop)
    fc = max(0.5 * (f_stop - f_start), 0.25 * (f_stop - f_start)) * 1.25

    def fmt(value: float) -> str:
        return f"{value:.6f}"

    lines: list[str] = []
    lines += [
        f"% CopperWave Stage 4 openEMS model: {name}",
        f"% Generated by benchmarks/scripts/generate_openems.py from {board_meta.get('board')} and board.json.",
        "% Requires openEMS >= 0.0.35 and CSXCAD with Octave or MATLAB.",
        "% Add openEMS/CSXCAD to the path if they are not installed system-wide, e.g.:",
        "%   addpath('/usr/share/openEMS/matlab'); addpath('/usr/share/CSXCAD/matlab');",
        "%   (Windows example: addpath('C:/openEMS/matlab'); addpath('C:/CSXCAD/matlab');)",
        "",
        "close all;",
        "clear;",
        "clc;",
        "physical_constants;",
        "unit = 1e-3; % geometry in millimeters",
        f"board_name = {_quote(name)};",
        f"f_start = {f_start:.6e};",
        f"f_stop = {f_stop:.6e};",
        f"nfreq = {int(sweep['points'])};",
        "f = linspace(f_start, f_stop, nfreq);",
        f"n_ports = {n_ports};",
        "S = zeros(n_ports, n_ports, nfreq);",
        "total_wall_s = 0.0;",
        "",
        "for exc = 1:n_ports",
        "  FDTD = InitFDTD('NrTs', 1000000, 'EndCriteria', 1e-4);",
        f"  FDTD = SetGaussExcite(FDTD, {f0:.6e}, {fc:.6e});",
        "  BC = {'PML_8', 'PML_8', 'PML_8', 'PML_8', 'PML_8', 'PML_8'};",
        "  FDTD = SetBoundaryCond(FDTD, BC);",
        "  CSX = InitCSX();",
        "  CSX = AddMaterial(CSX, 'FR4');",
        f"  CSX = SetMaterialProperty(CSX, 'FR4', 'Epsilon', {er:.6f});",
        f"  CSX = AddBox(CSX, 'FR4', 0, [0, 0, 0], [{fmt(width)}, {fmt(height)}, {fmt(h)}]);",
        "  CSX = AddMetal(CSX, 'PEC');",
    ]
    lines.append("  % F.Cu traces, pads and MIM capacitor top plate (z = prepreg thickness).")
    for box in extracted["boxes"]:
        if abs(box["z"] - h) < 1e-9:
            lines.append(
                f"  CSX = AddBox(CSX, 'PEC', 1, [{fmt(box['x0'])}, {fmt(box['y0'])}, {fmt(h)}], "
                f"[{fmt(box['x1'])}, {fmt(box['y1'])}, {fmt(h)}]); % {box['label']}"
            )
    lines.append("  % In1.Cu ground plane strips and isolated MIM capacitor bottom plate (z = 0).")
    for box in extracted["boxes"]:
        if abs(box["z"]) < 1e-9:
            lines.append(
                f"  CSX = AddBox(CSX, 'PEC', 1, [{fmt(box['x0'])}, {fmt(box['y0'])}, 0.0], "
                f"[{fmt(box['x1'])}, {fmt(box['y1'])}, 0.0]); % {box['label']}"
            )
    if extracted["cylinders"]:
        lines.append("  % Plated vias (F.Cu <-> In1.Cu).")
    for cylinder in extracted["cylinders"]:
        lines.append(
            f"  CSX = AddCylinder(CSX, 'PEC', 2, [{fmt(cylinder['x'])}, {fmt(cylinder['y'])}, 0.0], "
            f"[{fmt(cylinder['x'])}, {fmt(cylinder['y'])}, {fmt(h)}], {fmt(cylinder['r'])}); % {cylinder['label']}"
        )
    lines += [
        "  % Rectilinear mesh: 0.25 mm nominal step plus conductor/port edge lines.",
        f"  mesh.x = {octave_vector(mesh_x)};",
        f"  mesh.y = {octave_vector(mesh_y)};",
        f"  mesh.z = {octave_vector(mesh_z)};",
        "  CSX = DefineRectGrid(CSX, unit, mesh);",
        "  ports = {};",
    ]
    for index, port in enumerate(ports, start=1):
        z_start, z_stop, direction = (0.0, h, "[0 0 1]") if port["orientation"] == "+z" else (h, 0.0, "[0 0 -1]")
        lines.append(
            f"  [CSX, ports{{{index}}}] = AddLumpedPort(CSX, 10, {index}, {port['z0']:.6f}, "
            f"[{fmt(port['x'])}, {fmt(port['y'])}, {fmt(z_start)}], "
            f"[{fmt(port['x'])}, {fmt(port['y'])}, {fmt(z_stop)}], {direction}, exc == {index}); % {port['name']}"
        )
    lines += [
        f"  Sim_Path = {_quote(sim_path)};",
        "  if exist(Sim_Path, 'dir')",
        "    rmdir(Sim_Path, 's');",
        "  end",
        "  mkdir(Sim_Path);",
        "  Sim_CSX = [board_name '.xml'];",
        "  WriteOpenEMS(fullfile(Sim_Path, Sim_CSX), FDTD, CSX);",
        "  t_start = tic;",
        "  RunOpenEMS(Sim_Path, Sim_CSX);",
        "  elapsed = toc(t_start);",
        "  total_wall_s = total_wall_s + elapsed;",
        "  fprintf('openEMS %s excitation %d/%d finished in %.3f s\\n', board_name, exc, n_ports, elapsed);",
        "  ports = calcPort(ports, Sim_Path, f, 'RefImpedance', 50);",
        "  for out_idx = 1:n_ports",
        "    ratio = ports{out_idx}.uf.ref ./ ports{exc}.uf.inc;",
        "    S(out_idx, exc, :) = reshape(ratio, 1, 1, nfreq);",
        "  end",
        "end",
        "",
        "% Touchstone v1.1 export in RI format with ascending frequencies.",
        f"fid = fopen({_quote(touchstone_path)}, 'w');",
        "if fid < 0, error('cannot open Touchstone output file'); end",
        f"fprintf(fid, '! CopperWave Stage 4 openEMS reference simulation\\n');",
        f"fprintf(fid, '! board={name} port_count=%d points=%d\\n', n_ports, nfreq);",
        "fprintf(fid, '! generator=benchmarks/scripts/generate_openems.py openEMS/Octave\\n');",
        "fprintf(fid, '# GHz S RI R 50.000000\\n');",
        "for k = 1:nfreq",
    ]
    if n_ports == 1:
        lines.append(
            "  fprintf(fid, '%.9f %.9e %.9e\\n', f(k)/1e9, real(S(1,1,k)), imag(S(1,1,k)));"
        )
    else:
        lines.append(
            "  fprintf(fid, '%.9f %.9e %.9e %.9e %.9e %.9e %.9e %.9e %.9e\\n', f(k)/1e9, "
            "real(S(1,1,k)), imag(S(1,1,k)), real(S(2,1,k)), imag(S(2,1,k)), "
            "real(S(1,2,k)), imag(S(1,2,k)), real(S(2,2,k)), imag(S(2,2,k)));"
        )
    lines += [
        "end",
        "fclose(fid);",
        f"ft = fopen({_quote(timing_path)}, 'w');",
        "if ft >= 0",
        "  fprintf(ft, 'wall_s=%.6f\\n', total_wall_s);",
        "  fprintf(ft, 'excitations=%d\\n', n_ports);",
        "  fprintf(ft, 'mesh_cells=%d\\n', (numel(mesh.x)-1) * (numel(mesh.y)-1) * (numel(mesh.z)-1));",
        "  fclose(ft);",
        "end",
        f"fprintf('openEMS total wall time: %.3f s\\n', total_wall_s);",
        "",
    ]
    return "\n".join(lines)


def generate_board(board_dir: Path, output_dir: Path) -> Path:
    board_meta = json.loads((board_dir / "board.json").read_text(encoding="utf-8"))
    board_path = board_dir / board_meta["board"]
    extracted = extract_board(board_path.read_text(encoding="utf-8"))
    output_dir.mkdir(parents=True, exist_ok=True)
    script = build_openems_script(board_meta, extracted)
    out_path = output_dir / f"{board_meta.get('name', board_dir.name)}.m"
    out_path.write_text(script, encoding="utf-8", newline="\n")
    return out_path


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--board-dir", type=Path, action="append", help="board directory (repeatable); default both benchmark boards")
    parser.add_argument("--out-dir", type=Path, default=DEFAULT_RESULTS)
    args = parser.parse_args()
    board_dirs = args.board_dir or [ROOT / "benchmarks" / "boards" / name for name in BOARD_NAMES]
    for board_dir in board_dirs:
        out_path = generate_board(board_dir.resolve(), args.out_dir.resolve())
        print(f"wrote {out_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
