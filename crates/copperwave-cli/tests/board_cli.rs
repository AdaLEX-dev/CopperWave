//! GPU-free CLI checks for Stage 3 KiCad board inspection.

use std::path::PathBuf;
use std::process::Command;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("copperwave-kicad")
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("copperwave-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn inspect_only_prints_report_and_writes_material_slice_without_gpu() {
    let dir = temp_dir("board-inspect");
    let voxel_out = dir.join("microstrip_voxel.ppm");
    let output = Command::new(env!("CARGO_BIN_EXE_copperwave"))
        .arg("--board")
        .arg(fixture("microstrip_fixture.kicad_pcb"))
        .args(["--boundary", "cpml", "--cpml-cells", "10"])
        .args(["--cell-mm", "0.25", "--board-margin-cells", "4"])
        .arg("--voxel-out")
        .arg(&voxel_out)
        .arg("--inspect-only")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "inspect-only failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("Stage 3 KiCad board inspection"),
        "{stdout}"
    );
    assert!(stdout.contains("Board              :"), "{stdout}");
    assert!(stdout.contains("Stackup layers     :"), "{stdout}");
    assert!(stdout.contains("Voxel counts       : vacuum="), "{stdout}");
    assert!(stdout.contains("Warnings           :"), "{stdout}");
    assert!(
        stdout.contains("Material slice     : z=21 (F.Cu)"),
        "{stdout}"
    );
    assert!(stdout.contains("108x76"), "{stdout}");
    assert!(
        !stdout.contains("Wall-clock time"),
        "inspect-only must not run the GPU solver: {stdout}"
    );

    let bytes = std::fs::read(&voxel_out).unwrap();
    let header = b"P6\n108 76\n255\n";
    assert!(bytes.starts_with(header));
    assert_eq!(bytes.len(), header.len() + 108 * 76 * 3);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn inspect_only_rejects_missing_board_and_missing_board_file_errors_cleanly() {
    let output = Command::new(env!("CARGO_BIN_EXE_copperwave"))
        .arg("--inspect-only")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--inspect-only requires --board"),
        "{stderr}"
    );

    let output = Command::new(env!("CARGO_BIN_EXE_copperwave"))
        .arg("--board")
        .arg("definitely_missing_board_file.kicad_pcb")
        .arg("--inspect-only")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("failed to read KiCad board"), "{stderr}");
}

#[test]
fn complex_fixture_inspect_only_exports_a_slice() {
    let dir = temp_dir("complex-inspect");
    let voxel_out = dir.join("complex_voxel.ppm");
    let output = Command::new(env!("CARGO_BIN_EXE_copperwave"))
        .arg("--board")
        .arg(fixture("complex_fixture.kicad_pcb"))
        .args(["--cell-mm", "0.25", "--slice-z", "7"])
        .arg("--voxel-out")
        .arg(&voxel_out)
        .arg("--inspect-only")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "complex inspect-only failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(stdout.contains("Material slice     : z=7"), "{stdout}");
    assert!(stdout.contains("Stackup layers     : F.Cu"), "{stdout}");
    assert!(stdout.contains("In1.Cu"), "{stdout}");
    assert!(voxel_out.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

fn benchmark_board(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("benchmarks")
        .join("boards")
        .join(name)
}

#[test]
fn inspect_only_resolves_benchmark_board_port_map_without_gpu() {
    let dir = temp_dir("port-map-inspect");
    let board_dir = benchmark_board("microstrip_50ohm");
    let voxel_out = dir.join("microstrip_bench.ppm");
    let output = Command::new(env!("CARGO_BIN_EXE_copperwave"))
        .arg("--board")
        .arg(board_dir.join("microstrip_50ohm.kicad_pcb"))
        .arg("--port-map")
        .arg(board_dir.join("board.json"))
        .args(["--ports", "2", "--boundary", "cpml", "--cpml-cells", "10"])
        .args(["--cell-mm", "0.25", "--board-margin-cells", "4"])
        .arg("--voxel-out")
        .arg(&voxel_out)
        .arg("--inspect-only")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "port-map inspect-only failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(stdout.contains("Voxelization"), "{stdout}");
    assert!(stdout.contains("grid=108x68x37"), "{stdout}");
    assert!(
        stdout.contains("Port map           : 2 port(s)"),
        "{stdout}"
    );
    assert!(
        stdout.contains("cell=(18, 33, 21), orient=+z, Z0=50.0 ohm, layer=dielectric 1"),
        "{stdout}"
    );
    assert!(
        stdout.contains("cell=(89, 33, 21), orient=+z, Z0=50.0 ohm, layer=dielectric 1"),
        "{stdout}"
    );
    assert!(!stdout.contains("Wall-clock time"), "{stdout}");
    let _ = std::fs::remove_dir_all(&dir);

    let meander_dir = benchmark_board("meander_2g4");
    let output = Command::new(env!("CARGO_BIN_EXE_copperwave"))
        .arg("--board")
        .arg(meander_dir.join("meander_2g4.kicad_pcb"))
        .arg("--port-map")
        .arg(meander_dir.join("board.json"))
        .args(["--ports", "1", "--boundary", "cpml", "--cpml-cells", "10"])
        .args(["--cell-mm", "0.25", "--board-margin-cells", "4"])
        .arg("--voxel-out")
        .arg(dir.join("meander_bench.ppm"))
        .arg("--inspect-only")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains("Port map           : 1 port(s)"),
        "{stdout}"
    );
    assert!(
        stdout.contains("cell=(62, 18, 21), orient=+z, Z0=50.0 ohm, layer=dielectric 1"),
        "{stdout}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sparam_cli_validation_errors_are_clear_before_gpu_initialization() {
    let output = Command::new(env!("CARGO_BIN_EXE_copperwave"))
        .args(["--touchstone", "out.s2p"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--touchstone requires --port-map"),
        "{stderr}"
    );

    let output = Command::new(env!("CARGO_BIN_EXE_copperwave"))
        .args([
            "--port-cells",
            "26,34,21;81,34,21",
            "--ports",
            "2",
            "--inspect-only",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--inspect-only requires --board"),
        "{stderr}"
    );

    let output = Command::new(env!("CARGO_BIN_EXE_copperwave"))
        .args([
            "--boundary",
            "cpml",
            "--cell-mm",
            "0.25",
            "--source",
            "dipole",
            "--port-map",
            "missing_board.json",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--port-map requires --board"), "{stderr}");

    let output = Command::new(env!("CARGO_BIN_EXE_copperwave"))
        .args(["--source", "lumped", "--source-cell", "4,4,4"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--source-cell is only valid with --source dipole"),
        "{stderr}"
    );

    let output = Command::new(env!("CARGO_BIN_EXE_copperwave"))
        .args(["--source-cell", "128,4,4"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--source-cell 128,4,4 is outside the interior grid 128x128x64"),
        "{stderr}"
    );
}
