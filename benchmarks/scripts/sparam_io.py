#!/usr/bin/env python3
"""Small Touchstone v1.1 reader/writer helpers shared by the Stage 4 scripts.

Pure Python standard library. Supports one-port (``.s1p``) and two-port
(``.s2p``) files with ``RI``, ``MA`` or ``DB`` formats and ``Hz``/``kHz``/
``MHz``/``GHz`` frequency units. Two-port rows use the standard Touchstone
ordering ``S11 S21 S12 S22``.
"""

from __future__ import annotations

import cmath
import math
from dataclasses import dataclass
from pathlib import Path


@dataclass
class TouchstoneData:
    port_count: int
    reference_ohm: float
    format: str
    unit: str
    frequencies_ghz: list[float]
    # s[freq_index][out_port][in_port]
    s: list[list[list[complex]]]

    def s_at(self, freq_index: int, out_port: int, in_port: int) -> complex:
        return self.s[freq_index][out_port][in_port]


def _decode(fmt: str, first: float, second: float) -> complex:
    if fmt == "RI":
        return complex(first, second)
    if fmt == "MA":
        return cmath.rect(first, math.radians(second))
    if fmt == "DB":
        return cmath.rect(10.0 ** (first / 20.0), math.radians(second))
    raise ValueError(f"unsupported Touchstone format {fmt}")


def _unit_scale_ghz(unit: str) -> float:
    return {"HZ": 1e-9, "KHZ": 1e-6, "MHZ": 1e-3, "GHZ": 1.0}[unit]


def parse_touchstone(text: str) -> TouchstoneData:
    """Parses a Touchstone v1.1 one- or two-port document."""
    unit = "GHZ"
    fmt = "RI"
    z0 = 50.0
    saw_option = False
    rows: list[list[float]] = []
    for line_number, raw in enumerate(text.splitlines(), start=1):
        line = raw.split("!", 1)[0].strip()
        if not line:
            continue
        if line.startswith("#"):
            tokens = line[1:].split()
            index = 0
            while index < len(tokens):
                token = tokens[index].upper()
                if token in {"HZ", "KHZ", "MHZ", "GHZ"}:
                    unit = token
                elif token in {"RI", "MA", "DB"}:
                    fmt = token
                elif token == "S":
                    pass
                elif token == "R":
                    index += 1
                    if index >= len(tokens):
                        raise ValueError(f"missing reference impedance on line {line_number}")
                    z0 = float(tokens[index])
                elif token == "Y":
                    raise ValueError("admittance Touchstone files are not supported")
                else:
                    raise ValueError(f"unsupported Touchstone option '{tokens[index]}' on line {line_number}")
                index += 1
            saw_option = True
            continue
        values = [float(token) for token in line.split()]
        rows.append(values)
    if not saw_option:
        raise ValueError("missing Touchstone option line starting with '#'")
    if not rows:
        raise ValueError("Touchstone file contains no data rows")
    row_len = len(rows[0])
    if row_len == 3:
        port_count = 1
    elif row_len == 9:
        port_count = 2
    else:
        raise ValueError(
            f"unsupported Touchstone row length {row_len}; expected 3 (1-port) or 9 (2-port) tokens"
        )
    expected = 1 + 2 * port_count * port_count
    if any(len(row) != expected for row in rows):
        raise ValueError("inconsistent Touchstone row lengths")
    scale = _unit_scale_ghz(unit)
    frequencies: list[float] = []
    matrices: list[list[list[complex]]] = []
    for row in rows:
        frequencies.append(row[0] * scale)
        values = [_decode(fmt, row[1 + 2 * k], row[2 + 2 * k]) for k in range(port_count * port_count)]
        if port_count == 1:
            matrices.append([[values[0]]])
        else:
            matrices.append([[values[0], values[2]], [values[1], values[3]]])
    return TouchstoneData(port_count, z0, fmt, unit, frequencies, matrices)


def load_touchstone(path: Path) -> TouchstoneData:
    return parse_touchstone(Path(path).read_text(encoding="utf-8"))


def format_touchstone_ri(
    frequencies_ghz: list[float],
    s: list[list[list[complex]]],
    reference_ohm: float,
    comments: list[str],
) -> str:
    """Writes ascending-frequency two- or one-port Touchstone RI text."""
    if not s:
        raise ValueError("no S-parameter data to write")
    port_count = len(s[0])
    lines: list[str] = []
    for comment in comments:
        lines.append(comment if comment.startswith("!") else f"! {comment}")
    lines.append(f"# GHz S RI R {reference_ohm:.6f}")
    for freq, matrix in sorted(zip(frequencies_ghz, s), key=lambda item: item[0]):
        if port_count == 1:
            z = matrix[0][0]
            lines.append(f"{freq:.9f} {z.real:.9e} {z.imag:.9e}")
        elif port_count == 2:
            ordered = [matrix[0][0], matrix[1][0], matrix[0][1], matrix[1][1]]
            fields = " ".join(f"{z.real:.9e} {z.imag:.9e}" for z in ordered)
            lines.append(f"{freq:.9f} {fields}")
        else:
            raise ValueError("only one- and two-port Touchstone output is supported")
    return "\n".join(lines) + "\n"


def db(value: complex) -> float:
    return 20.0 * math.log10(max(abs(value), 1e-15))


def column_powers(data: TouchstoneData) -> list[float]:
    """Returns max over frequency of sum_i |S_ij|^2 for each input port j."""
    worst = [0.0] * data.port_count
    for matrix in data.s:
        for j in range(data.port_count):
            power = sum(abs(matrix[i][j]) ** 2 for i in range(data.port_count))
            worst[j] = max(worst[j], power)
    return worst
