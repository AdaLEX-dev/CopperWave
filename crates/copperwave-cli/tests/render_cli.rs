//! Stage 5 GPU render-mode integration checks (skipped cleanly without Vulkan).

use std::path::PathBuf;
use std::process::Command;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "copperwave-render-cli-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn render_2d_writes_frames_gif_and_poster_deterministically() {
    let dir = temp_dir("2d");
    let frames_a = dir.join("frames_a");
    let frames_b = dir.join("frames_b");
    let gif_a = dir.join("loop_a.gif");
    let gif_b = dir.join("loop_b.gif");
    let poster_a = dir.join("poster_a.png");
    let poster_b = dir.join("poster_b.png");
    let common = [
        "--grid",
        "24x24x12",
        "--steps",
        "8",
        "--warmup",
        "0",
        "--boundary",
        "cpml",
        "--cpml-cells",
        "2",
        "--frequency-ghz",
        "6.0",
        "--tau-steps",
        "2.0",
        "--fps",
        "4",
        "--width",
        "160",
        "--height",
        "160",
        "--scale",
        "symlog",
    ];
    let run_once = |frames: &PathBuf, gif: &PathBuf, poster: &PathBuf| {
        Command::new(env!("CARGO_BIN_EXE_copperwave"))
            .args(["--render-2d"])
            .arg(frames)
            .args(common)
            .arg("--gif")
            .arg(gif)
            .arg("--poster")
            .arg(poster)
            .output()
            .unwrap()
    };
    let output_a = run_once(&frames_a, &gif_a, &poster_a);
    let stdout = String::from_utf8_lossy(&output_a.stdout);
    let stderr = String::from_utf8_lossy(&output_a.stderr);
    if !output_a.status.success() {
        if stderr.contains("Vulkan") || stderr.contains("adapter") {
            eprintln!("skipping GPU render test: {stderr}");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        panic!("render-2d failed:\nstdout:\n{stdout}\nstderr:\n{stderr}");
    }
    assert!(stdout.contains("Stage 5 wave render"), "{stdout}");
    assert!(
        stdout.contains("View               : 2D x-y slice, 160x160"),
        "{stdout}"
    );
    assert!(
        stdout.contains("Colormap           : copper/cyan diverging, scale SYMLOG -40..0 DB"),
        "{stdout}"
    );
    assert!(
        stdout.contains("Animation          : 8 frames at 4 fps"),
        "{stdout}"
    );
    assert!(stdout.contains("Capture            :"), "{stdout}");
    assert!(stdout.contains("GIF                :"), "{stdout}");
    assert!(stdout.contains("Poster             :"), "{stdout}");

    let mut frame_files: Vec<PathBuf> = std::fs::read_dir(&frames_a)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "ppm"))
        .collect();
    frame_files.sort();
    assert_eq!(frame_files.len(), 8);
    let ppm = std::fs::read(&frame_files[0]).unwrap();
    assert!(ppm.starts_with(b"P6\n160 160\n255\n"));
    assert_eq!(ppm.len(), b"P6\n160 160\n255\n".len() + 160 * 160 * 3);
    let gif_bytes = std::fs::read(&gif_a).unwrap();
    assert!(gif_bytes.starts_with(b"GIF89a"));
    // Loop count 0 => infinite.
    let netscape = gif_bytes
        .windows(11)
        .position(|w| w == b"NETSCAPE2.0")
        .unwrap();
    assert_eq!(gif_bytes[netscape + 13], 0);
    let png_bytes = std::fs::read(&poster_a).unwrap();
    assert_eq!(&png_bytes[..8], b"\x89PNG\r\n\x1a\n");

    let output_b = run_once(&frames_b, &gif_b, &poster_b);
    assert!(
        output_b.status.success(),
        "{}",
        String::from_utf8_lossy(&output_b.stderr)
    );
    assert_eq!(
        std::fs::read(&gif_a).unwrap(),
        std::fs::read(&gif_b).unwrap(),
        "GIF output must be deterministic"
    );
    assert_eq!(
        std::fs::read(&poster_a).unwrap(),
        std::fs::read(&poster_b).unwrap(),
        "poster output must be deterministic"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn render_3d_writes_multislice_frames() {
    let dir = temp_dir("3d");
    let frames = dir.join("frames_3d");
    let output = Command::new(env!("CARGO_BIN_EXE_copperwave"))
        .args(["--render-3d"])
        .arg(&frames)
        .args([
            "--grid",
            "24x24x12",
            "--steps",
            "6",
            "--warmup",
            "0",
            "--boundary",
            "cpml",
            "--cpml-cells",
            "2",
            "--frequency-ghz",
            "6.0",
            "--tau-steps",
            "2.0",
            "--fps",
            "4",
            "--width",
            "240",
            "--height",
            "160",
            "--scale",
            "linear",
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        if stderr.contains("Vulkan") || stderr.contains("adapter") {
            eprintln!("skipping GPU render test: {stderr}");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        panic!("render-3d failed:\nstdout:\n{stdout}\nstderr:\n{stderr}");
    }
    assert!(
        stdout.contains("View               : 3D orthographic multi-slice, 240x160"),
        "{stdout}"
    );
    assert!(stdout.contains("scale LINEAR FIXED CLAMP"), "{stdout}");
    let frames_count = std::fs::read_dir(&frames)
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .is_ok_and(|e| e.path().extension().is_some_and(|ext| ext == "ppm"))
        })
        .count();
    assert_eq!(frames_count, 6);
    let first = frames.join("frame_00000.ppm");
    let ppm = std::fs::read(first).unwrap();
    assert!(ppm.starts_with(b"P6\n240 160\n255\n"));
    let _ = std::fs::remove_dir_all(&dir);
}
