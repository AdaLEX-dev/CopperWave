#!/usr/bin/env python3
"""Detect and optionally run the openEMS reference models on the CPU host.

This script never fabricates openEMS numbers. If openEMS and Octave/MATLAB are
not installed, it records ``openems_status: "pending"`` together with the
exact commands needed to generate and run the comparison later. Pure Python
standard library.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import platform
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RESULTS = ROOT / "benchmarks" / "results"
OPENEMS_DIR = RESULTS / "openems"
BOARDS = ("microstrip_50ohm", "meander_2g4")
DEFAULT_TOOLS_DIRS = (
    Path("F:/CopperWaveTools1"),
    Path("F:/CopperWeaveTools1"),
)


def _tools_bundle_paths(tools_dir: Path | None) -> tuple[list[str], list[str], list[str]]:
    """Returns executable hints inside a portable CopperWave tool bundle."""
    if tools_dir is None:
        for candidate in DEFAULT_TOOLS_DIRS:
            if candidate.exists():
                tools_dir = candidate
                break
    if tools_dir is None or not tools_dir.exists():
        return [], [], []
    openems_extra: list[str] = []
    for path in [
        tools_dir / "openEMS" / "openEMS.exe",
        tools_dir / "openEMS" / "bin" / "openEMS.exe",
        tools_dir / "openEMS.exe",
    ]:
        openems_extra.append(str(path))
    if not any(Path(p).exists() for p in openems_extra):
        for found in tools_dir.glob("**/openEMS.exe"):
            openems_extra.append(str(found))
            break
    octave_extra: list[str] = []
    for pattern in (
        "Octave-*/mingw64/bin/octave-cli.exe",
        "Octave-*/bin/octave-cli.exe",
        "octave*/bin/octave-cli",
        "**/octave-cli.exe",
        "**/octave-cli",
    ):
        matches = list(tools_dir.glob(pattern))
        if matches:
            octave_extra.append(str(matches[0]))
            break
    matlab_extra: list[str] = []
    for pattern in (
        "MATLAB and Mathworks/bin/matlab.exe",
        "MATLAB*/bin/matlab.exe",
        "**/matlab.exe",
    ):
        matches = list(tools_dir.glob(pattern))
        if matches:
            matlab_extra.append(str(matches[0]))
            break
    return openems_extra, octave_extra, matlab_extra


def _candidate_paths(executable: str, extra: list[str], include_path: bool = True) -> list[str]:
    names = [executable]
    if sys.platform == "win32" and not executable.lower().endswith(".exe"):
        names.append(executable + ".exe")
    candidates: list[str] = []
    if include_path:
        for name in names:
            found = shutil.which(name)
            if found:
                candidates.append(found)
    for path in extra:
        if Path(path).exists():
            candidates.append(path)
    return candidates


def detect_tools(tools_dir: Path | None = None) -> dict:
    bundle_openems, bundle_octave, bundle_matlab = _tools_bundle_paths(tools_dir)
    openems_extra = bundle_openems + [
        "C:/openEMS/openEMS.exe",
        "C:/openEMS/bin/openEMS.exe",
        "C:/Program Files/openEMS/openEMS.exe",
        "/usr/bin/openEMS",
        "/usr/local/bin/openEMS",
        "/opt/openEMS/bin/openEMS",
    ]
    octave_extra = bundle_octave + [
        "C:/Program Files/GNU Octave/octave-cli.exe",
        "C:/Program Files/GNU Octave/Octave-9.2.0/octave-cli.exe",
        "C:/Program Files/GNU Octave/Octave-8.4.0/octave-cli.exe",
        "/usr/bin/octave-cli",
        "/usr/bin/octave",
        "/usr/local/bin/octave-cli",
        "/opt/homebrew/bin/octave",
        "/Applications/Octave.app/Contents/Resources/bin/octave-cli",
    ]
    matlab_extra = bundle_matlab + [
        "C:/Program Files/MATLAB/R2024b/bin/matlab.exe",
        "C:/Program Files/MATLAB/R2023b/bin/matlab.exe",
        "/usr/local/MATLAB/R2024b/bin/matlab",
    ]
    # Prefer a discovered portable bundle over PATH when both exist, so the
    # head-to-head benchmark records exactly which openEMS build was used.
    openems = _candidate_paths("openEMS", bundle_openems, include_path=False) + _candidate_paths(
        "openEMS", openems_extra
    )
    if not openems:
        openems = _candidate_paths("openems", [])
    octave = _candidate_paths("octave-cli", bundle_octave, include_path=False) + _candidate_paths(
        "octave-cli", [], include_path=True
    ) + _candidate_paths("octave", octave_extra)
    if sys.platform == "win32" and not octave:
        octave = _candidate_paths("octave-cli", octave_extra) + _candidate_paths("octave", [])
    matlab = _candidate_paths("matlab", bundle_matlab, include_path=False) + _candidate_paths(
        "matlab", matlab_extra
    )
    return {
        "openEMS": openems[0] if openems else None,
        "octave": octave[0] if octave else None,
        "matlab": matlab[0] if matlab else None,
    }


def openems_matlab_dir(openems_executable: str | None) -> Path | None:
    """Locates the openEMS/CSXCAD Matlab/Octave interface folder."""
    if not openems_executable:
        return None
    exe = Path(openems_executable).resolve()
    candidates = [
        exe.parent / "matlab",
        exe.parent.parent / "matlab",
        exe.parent.parent.parent / "matlab",
    ]
    for candidate in candidates:
        if (candidate / "InitCSX.m").exists() or (candidate / "InitFDTD.m").exists():
            return candidate
    return None


def version_string(executable: str, args: list[str]) -> str | None:
    try:
        completed = subprocess.run([executable, *args], capture_output=True, text=True, timeout=20, check=False)
        text = (completed.stdout + "\n" + completed.stderr).strip()
        if not text:
            return None
        lines = [line.strip() for line in text.splitlines() if line.strip()]
        for line in lines:
            lowered = line.lower()
            if "version" in lowered and not set(line) <= {"-", " "}:
                return line
        return lines[0]
    except (OSError, subprocess.SubprocessError):
        return None


def exact_commands(tools_dir: Path | None = None) -> list[str]:
    prefix = f" --tools-dir {tools_dir.as_posix()}" if tools_dir else ""
    return [
        "python benchmarks/scripts/generate_openems.py",
        f"python benchmarks/scripts/run_openems.py{prefix}",
        "python benchmarks/scripts/compare_sparams.py",
        "python benchmarks/scripts/export_results.py",
    ]


def write_status(record: dict) -> Path:
    RESULTS.mkdir(parents=True, exist_ok=True)
    status_path = RESULTS / "openems_status.json"
    status_path.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
    return status_path


def expected_outputs() -> dict:
    return {
        "microstrip_50ohm": str((OPENEMS_DIR / "microstrip_50ohm_openems.s2p").relative_to(ROOT)).replace("\\", "/"),
        "meander_2g4": str((OPENEMS_DIR / "meander_2g4_openems.s1p").relative_to(ROOT)).replace("\\", "/"),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--force", action="store_true", help="re-run even if output Touchstone files exist")
    parser.add_argument("--timeout-s", type=float, default=7200.0, help="timeout per openEMS script")
    parser.add_argument(
        "--tools-dir",
        type=Path,
        default=None,
        help="portable tool bundle containing openEMS, Octave-* and/or MATLAB (default: auto-detect F:/CopperWaveTools1)",
    )
    parser.add_argument(
        "--only",
        action="append",
        choices=BOARDS,
        help="run only the selected board (repeatable; default both)",
    )
    args = parser.parse_args()

    tools_dir = args.tools_dir.resolve() if args.tools_dir else None
    if tools_dir is None:
        for candidate in DEFAULT_TOOLS_DIRS:
            if candidate.exists():
                tools_dir = candidate.resolve()
                break
    tools = detect_tools(tools_dir)
    openems_matlab = openems_matlab_dir(tools["openEMS"])
    scripts = {name: OPENEMS_DIR / f"{name}.m" for name in BOARDS}
    expected = expected_outputs()
    previous_record: dict = {}
    previous_status_path = RESULTS / "openems_status.json"
    if previous_status_path.exists():
        try:
            previous_record = json.loads(previous_status_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            previous_record = {}
    base_record = {
        "schema": "copperwave.stage4.openems_status.v1",
        "generated_utc": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
        "host": {
            "system": platform.system(),
            "release": platform.release(),
            "machine": platform.machine(),
            "python": platform.python_version(),
        },
        "tools_dir": str(tools_dir).replace("\\", "/") if tools_dir else None,
        "openems_matlab_dir": str(openems_matlab).replace("\\", "/") if openems_matlab else None,
        "detected": tools,
        "scripts": {name: str(path.relative_to(ROOT)).replace("\\", "/") for name, path in scripts.items()},
        "expected_outputs": expected,
        "exact_commands": exact_commands(tools_dir),
    }

    missing_scripts = [name for name, path in scripts.items() if not path.exists()]
    if missing_scripts:
        base_record.update(
            {
                "openems_status": "pending",
                "reason": "generated openEMS scripts are missing; run `python benchmarks/scripts/generate_openems.py` first",
                "missing_scripts": missing_scripts,
            }
        )
        status_path = write_status(base_record)
        print(f"openEMS status: pending ({base_record['reason']})")
        print(f"wrote {status_path}")
        return 0

    runner = tools["octave"] or tools["matlab"]
    if not tools["openEMS"] or not runner:
        missing = []
        if not tools["openEMS"]:
            missing.append("openEMS")
        if not runner:
            missing.append("Octave/MATLAB")
        reason = (
            f"{' and '.join(missing)} not found on PATH or in common install locations; "
            "no openEMS numbers were generated or estimated"
        )
        base_record.update(
            {
                "openems_status": "pending",
                "reason": reason,
                "openems_version": None,
                "octave_version": None,
                "matlab_version": None,
                "results": {},
                "exact_command_windows": [
                    "octave --no-gui --eval \"run('benchmarks/results/openems/microstrip_50ohm.m')\"",
                    "octave --no-gui --eval \"run('benchmarks/results/openems/meander_2g4.m')\"",
                    "python benchmarks/scripts/compare_sparams.py",
                    "python benchmarks/scripts/export_results.py",
                ],
                "exact_command_linux": [
                    "octave-cli benchmarks/results/openems/microstrip_50ohm.m",
                    "octave-cli benchmarks/results/openems/meander_2g4.m",
                    "python3 benchmarks/scripts/compare_sparams.py",
                    "python3 benchmarks/scripts/export_results.py",
                ],
            }
        )
        status_path = write_status(base_record)
        print(f"openEMS status: pending ({reason})")
        print(f"wrote {status_path}")
        return 0

    base_record["openems_version"] = version_string(tools["openEMS"], ["--version"])
    base_record["octave_version"] = version_string(tools["octave"], ["--version"]) if tools["octave"] else None
    base_record["matlab_version"] = version_string(tools["matlab"], ["-batch", "version"]) if tools["matlab"] else None
    results: dict = {}
    all_ok = True
    selected_boards = tuple(args.only) if args.only else BOARDS
    previous_results = previous_record.get("results", {}) if isinstance(previous_record, dict) else {}
    for name in BOARDS:
        if name not in selected_boards and name in previous_results and (ROOT / expected[name]).exists():
            results[name] = previous_results[name]
    for name in selected_boards:
        output_path = ROOT / expected[name]
        if output_path.exists() and not args.force:
            results[name] = {
                "status": "existing",
                "touchstone": expected[name],
                "wall_s": None,
                "note": "existing openEMS output kept; pass --force to rerun",
            }
            continue
        script = scripts[name].as_posix()
        if not openems_matlab:
            all_ok = False
            results[name] = {
                "status": "failed",
                "reason": "openEMS Matlab/Octave interface folder (InitCSX.m) not found next to openEMS.exe",
                "command": [],
            }
            continue
        if tools["octave"]:
            matlab_addpath = f"addpath('{openems_matlab.as_posix()}'); "
            command = [tools["octave"], "--no-gui", "--eval", f"{matlab_addpath}run('{script}')"]
        else:
            matlab_addpath = f"addpath('{openems_matlab.as_posix()}'); "
            command = [tools["matlab"], "-batch", f"{matlab_addpath}run('{script}')"]
        start = time.perf_counter()
        try:
            completed = subprocess.run(
                command,
                cwd=ROOT,
                capture_output=True,
                text=True,
                timeout=args.timeout_s,
                check=False,
            )
            elapsed = time.perf_counter() - start
            log_path = OPENEMS_DIR / f"{name}_openems.log"
            log_path.write_text(completed.stdout + "\n" + completed.stderr, encoding="utf-8")
            ok = completed.returncode == 0 and output_path.exists()
            all_ok = all_ok and ok
            timing_file = OPENEMS_DIR / f"{name}_openems_timing.txt"
            timing = {}
            if timing_file.exists():
                for line in timing_file.read_text(encoding="utf-8").splitlines():
                    if "=" in line:
                        key, value = line.split("=", 1)
                        timing[key.strip()] = value.strip()
            results[name] = {
                "status": "completed" if ok else "failed",
                "returncode": completed.returncode,
                "wall_s_process": elapsed,
                "timing_file": timing,
                "log": str(log_path.relative_to(ROOT)).replace("\\", "/"),
                "touchstone": expected[name] if output_path.exists() else None,
                "command": command,
            }
        except subprocess.TimeoutExpired:
            all_ok = False
            results[name] = {"status": "timeout", "wall_s_process": args.timeout_s, "command": command}
    complete = all(
        name in results and results[name].get("status") in {"completed", "existing"}
        for name in BOARDS
    )
    base_record.update(
        {
            "openems_status": "completed" if (all_ok and complete) else ("failed" if not all_ok else "pending"),
            "reason": "openEMS reference simulations completed for both benchmark boards"
            if (all_ok and complete)
            else "one or more openEMS scripts failed or are still pending; inspect logs",
            "results": results,
        }
    )
    status_path = write_status(base_record)
    print(f"openEMS status: {base_record['openems_status']}")
    print(f"wrote {status_path}")
    return 0 if (all_ok and complete) else 1


if __name__ == "__main__":
    raise SystemExit(main())
