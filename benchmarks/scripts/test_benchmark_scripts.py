#!/usr/bin/env python3
"""Standard-library unit tests for the Stage 4 benchmark scripts."""

from __future__ import annotations

import cmath
import json
import math
import tempfile
import unittest
from pathlib import Path

import generate_openems
import run_openems
import run_board_bench
import run_public_board
from compare_sparams import compare_data, process_board
from sparam_io import (
    TouchstoneData,
    column_powers,
    db,
    format_touchstone_ri,
    parse_touchstone,
)

ROOT = Path(__file__).resolve().parents[2]


def make_two_port(frequencies: list[float], s11_values: list[complex], s21_value: complex = 0.8 + 0.0j) -> TouchstoneData:
    matrices = []
    for s11 in s11_values:
        matrices.append([[s11, s21_value], [s21_value, 0.05 + 0.0j]])
    return TouchstoneData(2, 50.0, "RI", "GHZ", frequencies, matrices)


class TouchstoneTests(unittest.TestCase):
    def test_two_port_round_trip_and_standard_column_order(self) -> None:
        frequencies = [0.1, 1.0, 10.0]
        matrices = [
            [[0.1 + 0.02j, 0.8 - 0.1j], [0.7 + 0.05j, -0.05 + 0.01j]],
            [[0.2 - 0.01j, 0.9 + 0.0j], [0.9 + 0.0j, 0.0 + 0.02j]],
            [[-0.3 + 0.1j, 0.4 + 0.3j], [0.4 + 0.3j, 0.1 - 0.1j]],
        ]
        text = format_touchstone_ri(frequencies, matrices, 50.0, ["unit test"])
        parsed = parse_touchstone(text)
        self.assertEqual(parsed.port_count, 2)
        self.assertEqual(parsed.reference_ohm, 50.0)
        self.assertEqual(parsed.frequencies_ghz, frequencies)
        for freq_index in range(len(frequencies)):
            for out_port in range(2):
                for in_port in range(2):
                    self.assertAlmostEqual(
                        parsed.s_at(freq_index, out_port, in_port),
                        matrices[freq_index][out_port][in_port],
                        places=6,
                    )
        data_line = [line for line in text.splitlines() if not line.startswith(("!", "#"))][0]
        tokens = data_line.split()
        self.assertEqual(len(tokens), 9)
        # S11, S21, S12, S22 ordering.
        self.assertAlmostEqual(float(tokens[1]), 0.1, places=6)
        self.assertAlmostEqual(float(tokens[3]), 0.7, places=6)
        self.assertAlmostEqual(float(tokens[5]), 0.8, places=6)
        self.assertAlmostEqual(float(tokens[7]), -0.05, places=6)

    def test_one_port_and_db_ma_units(self) -> None:
        text = "! comment\n# MHz S RI R 50\n100 0.5 -0.25\n200 0.25 0.1\n"
        parsed = parse_touchstone(text)
        self.assertEqual(parsed.port_count, 1)
        self.assertAlmostEqual(parsed.frequencies_ghz[0], 0.1)
        self.assertAlmostEqual(parsed.frequencies_ghz[1], 0.2)
        self.assertAlmostEqual(parsed.s[0][0][0], complex(0.5, -0.25))
        text_ma = "# GHz S MA R 50\n1.0 0.5 90.0\n"
        parsed_ma = parse_touchstone(text_ma)
        self.assertAlmostEqual(parsed_ma.s[0][0][0], complex(0.0, 0.5), places=9)
        text_db = "# GHz S DB R 50\n1.0 -6.0206 0.0\n"
        parsed_db = parse_touchstone(text_db)
        self.assertAlmostEqual(abs(parsed_db.s[0][0][0]), 0.5, places=4)

    def test_column_power_and_db_helpers(self) -> None:
        data = make_two_port([1.0], [0.3 + 0.0j], 0.9 + 0.0j)
        powers = column_powers(data)
        self.assertAlmostEqual(powers[0], 0.09 + 0.81)
        self.assertAlmostEqual(powers[1], 0.81 + 0.0025)
        self.assertAlmostEqual(db(1.0), 0.0)
        self.assertAlmostEqual(db(0.1), -20.0, places=6)


class ComparisonTests(unittest.TestCase):
    def test_identical_files_have_zero_deltas(self) -> None:
        frequencies = [1.0, 2.0, 3.0]
        data = make_two_port(frequencies, [0.1 + 0.0j, 0.2 + 0.0j, 0.3 + 0.0j], 0.9)
        comparison = compare_data(data, data)
        self.assertAlmostEqual(comparison["s11_delta"]["rms_db"], 0.0, places=6)
        self.assertAlmostEqual(comparison["s11_delta"]["peak_db"], 0.0, places=6)
        self.assertAlmostEqual(comparison["s21_delta"]["rms_db"], 0.0, places=6)
        self.assertAlmostEqual(comparison["resonance_shift_ghz"], 0.0, places=6)
        self.assertTrue(comparison["copperwave_passivity"]["pass"])

    def test_known_delta_and_resonance_shift(self) -> None:
        frequencies = [1.0, 2.0, 3.0]
        cw = make_two_port(frequencies, [0.5 + 0.0j, 0.1 + 0.0j, 0.5 + 0.0j], 0.8)
        em = make_two_port(frequencies, [0.4 + 0.0j, 0.2 + 0.0j, 0.4 + 0.0j], 0.6)
        comparison = compare_data(cw, em)
        self.assertAlmostEqual(comparison["copperwave_resonance"]["frequency_ghz"], 2.0)
        self.assertAlmostEqual(comparison["openems_resonance"]["frequency_ghz"], 2.0)
        self.assertAlmostEqual(comparison["resonance_shift_ghz"], 0.0)
        self.assertGreater(comparison["s11_delta"]["peak_db"], 0.0)
        self.assertAlmostEqual(comparison["s11_delta"]["peak_db"], abs(20 * math.log10(0.1 / 0.2)), places=3)
        self.assertAlmostEqual(comparison["s21_delta"]["peak_db"], abs(20 * math.log10(0.8 / 0.6)), places=3)

    def test_pending_openems_writes_no_fabricated_deltas(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            results = Path(tmp)
            name = "microstrip_50ohm"
            data = make_two_port([1.0, 2.0], [0.1 + 0.0j, 0.2 + 0.0j])
            (results / f"{name}_copperwave_b580.s2p").write_text(
                format_touchstone_ri(data.frequencies_ghz, data.s, 50.0, ["test"]), encoding="utf-8"
            )
            (results / f"{name}_copperwave_b580.json").write_text(
                json.dumps({"s_parameters": {"dummy": True}, "summary": {"wall_s": {"median": 1.0}}}), encoding="utf-8"
            )
            record = process_board(results, name, {"openems_status": "pending", "reason": "unit test pending"})
            self.assertEqual(record["openems_status"], "pending")
            self.assertIsNone(record["deltas"])
            self.assertIsNone(record["openems"])
            self.assertEqual(record["reason"], "unit test pending")


class OpenEmsGeneratorTests(unittest.TestCase):
    def test_octave_vector_is_row_vector(self) -> None:
        text = generate_openems.octave_vector([0.0, 0.25, 0.5, 0.75, 1.0, 1.25, 1.5], per_line=3)
        self.assertTrue(text.startswith("["))
        self.assertTrue(text.endswith("]"))
        self.assertNotIn(";", text)
        self.assertIn("...", text)

    def test_parse_sexprs_and_generate_actual_boards(self) -> None:
        parsed = generate_openems.parse_sexprs('(kicad_pcb (version 1) (net 0 ""))')
        self.assertEqual(parsed[0], "kicad_pcb")
        for name in ("microstrip_50ohm", "meander_2g4"):
            board_dir = ROOT / "benchmarks" / "boards" / name
            if not board_dir.exists():
                self.skipTest("benchmark boards not present")
            board_text = (board_dir / "board.json").read_text(encoding="utf-8")
            meta = json.loads(board_text)
            extracted = generate_openems.extract_board((board_dir / meta["board"]).read_text(encoding="utf-8"))
            self.assertAlmostEqual(extracted["substrate_thickness_mm"], 0.25, places=6)
            self.assertGreater(len(extracted["boxes"]), 2)
            self.assertGreaterEqual(len(extracted["cylinders"]), 1)
            script = generate_openems.build_openems_script(meta, extracted)
            self.assertIn("InitFDTD", script)
            self.assertIn("AddLumpedPort", script)
            self.assertIn("RunOpenEMS", script)
            self.assertIn("calcPort", script)
            self.assertIn("# GHz S RI R 50.000000", script)
            self.assertIn("_openems.", script)
            port_count = len(meta["ports"])
            self.assertEqual(script.count("AddLumpedPort"), port_count)
            expected_ext = "s1p" if port_count == 1 else "s2p"

    def test_run_openems_commands_are_complete(self) -> None:
        commands = run_openems.exact_commands()
        self.assertTrue(any("generate_openems.py" in cmd for cmd in commands))
        self.assertTrue(any("compare_sparams.py" in cmd for cmd in commands))
        tools = run_openems.detect_tools()
        self.assertEqual(set(tools), {"openEMS", "octave", "matlab"})


class CliParserTests(unittest.TestCase):
    def test_exact_memory_accounting(self) -> None:
        parsed = {
            "grid_dims": [4, 4, 4],
            "padded_dims": [16, 6, 6],
            "padded_cells": 576,
            "active_cells": 64,
            "param_slots": 10,
            "param_stride_bytes": 256,
            "cpml_cells": 1,
            "sparam_ports": 2,
        }
        memory = run_board_bench.exact_memory_bytes(parsed)
        self.assertEqual(memory["field_bytes_each"], 576 * 4)
        self.assertEqual(memory["material_bytes"], 16)
        self.assertEqual(memory["cpml_psi_bytes"], 8 * 1 * (16 + 16 + 16) * 4)
        self.assertEqual(memory["port_table_bytes"], 528)
        self.assertGreater(memory["total_device_bytes"], 0)


class Stage8PublicBoardTests(unittest.TestCase):
    def test_render_log_parser(self) -> None:
        log = (ROOT / "benchmarks" / "results" / "public_board_mifa_render.log").read_text(encoding="utf-8")
        parsed = run_public_board.parse_render_log(log)
        self.assertEqual(parsed["grid_dims"], [130, 130, 84])
        self.assertEqual(parsed["active_cells"], 1_419_600)
        self.assertEqual(parsed["frames"], 16)
        self.assertEqual(parsed["fps"], 10.0)
        self.assertAlmostEqual(parsed["clip_seconds"], 1.6, places=6)
        self.assertEqual(parsed["view"]["slice_z"], 30)
        self.assertEqual(parsed["gif_bytes_reported"], 200_999)
        self.assertEqual(parsed["poster_bytes_reported"], 217_338)
        self.assertEqual(parsed["poster_width"], 480)
        self.assertAlmostEqual(parsed["global_reference"], 2.3166e-4, places=9)
        self.assertEqual(len(parsed["warnings"]), 5)

    def test_public_board_record_is_consistent_and_honest(self) -> None:
        record = json.loads((ROOT / "benchmarks" / "results" / "public_board_mifa.json").read_text(encoding="utf-8"))
        board = record["board"]
        self.assertEqual(board["license"], "MIT")
        self.assertEqual(board["upstream_repo"], "https://github.com/Blaze-Pascal/EKA-PiF-MIFA")
        self.assertEqual(board["commit"], "044796988d56a6edeaae07ec8f89c4150ba93d83")
        self.assertEqual(record["two_port"]["grid"]["dims"], [426, 423, 43])
        self.assertEqual(record["two_port"]["grid"]["active_cells"], 7_748_514)
        # Thick-substrate z-port fix: both vertical ports resolve to the top-adjacent
        # dielectric cell directly beneath F.Cu[28..29] (z = 27), not down at B.Cu.
        self.assertEqual(
            [p["cell"] for p in record["two_port"]["voxel"]["ports"]],
            [[254, 268, 27], [254, 316, 27]],
        )
        self.assertEqual(record["two_port"]["config"]["cell_mm"], 0.125)
        self.assertEqual(record["two_port"]["config"]["excitations"], 2)
        metrics = record["two_port"]["metrics"]
        self.assertTrue(metrics["passivity"]["pass"])
        self.assertTrue(metrics["reciprocity"]["pass"])
        self.assertAlmostEqual(metrics["passivity"]["max_column_power"], 0.999846, places=5)
        self.assertLess(abs(metrics["s11"]["min_db"]), 0.05)
        self.assertLess(metrics["s21"]["max_db"], -60.0)
        self.assertLess(metrics["s21"]["min_db"], metrics["s21"]["max_db"])
        # saved artifacts exist with the recorded sizes
        s2p = ROOT / record["two_port"]["touchstone"]["path"]
        self.assertEqual(s2p.stat().st_size, record["two_port"]["touchstone"]["bytes"])
        for key in ("gif", "poster"):
            asset = record["field_preview"]["assets"][key]
            self.assertEqual((ROOT / asset["path"]).stat().st_size, asset["bytes"])
        self.assertIn("open-circuit", record["two_port"]["description"].lower())
        self.assertEqual(record["field_preview"]["grid_dims"], [130, 130, 84])
        self.assertEqual(record["field_preview"]["frames"], 16)

    def test_gui_demo_and_site_invariants(self) -> None:
        record = json.loads((ROOT / "benchmarks" / "results" / "gui_demo.json").read_text(encoding="utf-8"))
        assets = [record["video"]["webm"], record["video"]["mp4"], record["video"]["poster"], *record["screenshots"].values()]
        for asset in assets:
            path = ROOT / asset["path"]
            self.assertTrue(path.exists(), asset["path"])
            self.assertEqual(path.stat().st_size, asset["bytes"], asset["path"])
        self.assertFalse(record["video"]["webm"]["audio"])
        self.assertFalse(record["video"]["mp4"]["audio"])
        self.assertGreaterEqual(record["video"]["mp4"]["duration_s"], 20.0)
        site = ROOT / "site"
        index_bytes = (site / "index.html").stat().st_size + (site / "style.css").stat().st_size
        self.assertLess(index_bytes, 20_000)
        for name in ("index.html", "studio.html", "benchmarks.html", "guide.html"):
            text = (site / name).read_text(encoding="utf-8")
            self.assertNotIn("<script", text.lower(), name)
            self.assertIn("assets/copperwave.pdf", text, name)
        for name in ("studio.html", "benchmarks.html", "guide.html"):
            self.assertIn(name, (site / "sitemap.xml").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main(verbosity=2)
