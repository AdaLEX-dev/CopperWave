//! CopperWave Studio: a local, zero-framework graphical workbench for the
//! `copperwave` FDTD solver.
//!
//! This binary serves an embedded single-page UI on `127.0.0.1` and drives the
//! sibling `copperwave` CLI as child processes for real KiCad import, live
//! S-parameter sweeps and 2D field previews. It adds no external crates beyond
//! the CLI's existing `serde_json` and `png` dependencies, never contacts the
//! network, and keeps all generated artifacts under `artifacts/gui/`.

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use clap::Parser;
use copperwave_kicad::{
    StackupKind, VoxelOptions, parse_kicad_pcb, voxelize_board, write_material_slice_ppm,
};
use serde_json::{Value, json};

const INDEX_HTML: &str = include_str!("../gui/index.html");
const STYLE_CSS: &str = include_str!("../gui/style.css");
const APP_JS: &str = include_str!("../gui/app.js");

#[derive(Parser, Debug)]
#[command(
    name = "copperwave-gui",
    version,
    about = "CopperWave Studio local GUI: KiCad board import, live GPU S-parameters and 2D field preview"
)]
struct Args {
    /// Local HTTP port on 127.0.0.1.
    #[arg(long, default_value_t = 7373)]
    port: u16,
    /// Do not launch the system browser automatically.
    #[arg(long)]
    no_open: bool,
    /// Repository/workspace root containing benchmarks/ and examples/.
    #[arg(long)]
    workspace: Option<PathBuf>,
    /// Path to the copperwave CLI executable (defaults to a sibling binary).
    #[arg(long)]
    cli: Option<PathBuf>,
}

#[derive(Clone, Debug)]
struct PortDef {
    name: String,
    x: f64,
    y: f64,
    layer: String,
    orientation: String,
    z0_ohm: f64,
    gap_cells: u32,
}

impl PortDef {
    fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "x": self.x,
            "y": self.y,
            "layer": self.layer,
            "orientation": self.orientation,
            "z0_ohm": self.z0_ohm,
            "gap_cells": self.gap_cells
        })
    }

    fn from_json(value: &Value, index: usize) -> Result<Self> {
        let name = value
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("P{}", index + 1));
        let xy = value
            .get("kicad_xy_mm")
            .and_then(Value::as_array)
            .filter(|xy| xy.len() == 2);
        let (x, y) = if let Some(xy) = xy {
            (
                xy[0].as_f64().unwrap_or(f64::NAN),
                xy[1].as_f64().unwrap_or(f64::NAN),
            )
        } else {
            (
                value.get("x").and_then(Value::as_f64).unwrap_or(f64::NAN),
                value.get("y").and_then(Value::as_f64).unwrap_or(f64::NAN),
            )
        };
        if !x.is_finite() || !y.is_finite() {
            bail!("port {name} needs finite x and y coordinates");
        }
        Ok(Self {
            name,
            x,
            y,
            layer: value
                .get("layer")
                .and_then(Value::as_str)
                .unwrap_or("dielectric 1")
                .to_owned(),
            orientation: value
                .get("orientation")
                .and_then(Value::as_str)
                .unwrap_or("+z")
                .to_owned(),
            z0_ohm: value.get("z0_ohm").and_then(Value::as_f64).unwrap_or(50.0),
            gap_cells: value.get("gap_cells").and_then(Value::as_u64).unwrap_or(1) as u32,
        })
    }
}

#[derive(Clone, Debug)]
struct BoardDef {
    id: String,
    name: String,
    subtitle: String,
    tag: String,
    description: String,
    board_path: PathBuf,
    ports: Vec<PortDef>,
    defaults: Value,
    source_url: Option<String>,
    source_commit: Option<String>,
    license: Option<String>,
    author: Option<String>,
    preview_cell_mm: f32,
}

#[derive(Clone)]
struct BoardDetail {
    meta: Value,
    preview_png: Vec<u8>,
}

struct Job {
    id: String,
    mode: String,
    board_id: String,
    status: String,
    exit_code: Option<i32>,
    started: Instant,
    finished: Option<Instant>,
    command: Vec<String>,
    log: Vec<String>,
    error: Option<String>,
    summary: Value,
    sparam: Option<Value>,
    field: Option<Value>,
    files: Vec<Value>,
    dir: PathBuf,
}

impl Job {
    fn elapsed_s(&self) -> f64 {
        self.finished
            .unwrap_or_else(Instant::now)
            .duration_since(self.started)
            .as_secs_f64()
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "mode": self.mode,
            "board_id": self.board_id,
            "status": self.status,
            "exit_code": self.exit_code,
            "elapsed_s": self.elapsed_s(),
            "command": self.command,
            "log": self.log,
            "error": self.error,
            "summary": self.summary,
            "sparam": self.sparam,
            "field": self.field,
            "files": self.files
        })
    }
}

struct AppState {
    workspace: PathBuf,
    cli: PathBuf,
    work_dir: PathBuf,
    boards: Mutex<Vec<BoardDef>>,
    details: Mutex<HashMap<String, BoardDetail>>,
    jobs: Mutex<HashMap<String, Arc<Mutex<Job>>>>,
    sequence: Mutex<u64>,
}

impl AppState {
    fn new(workspace: PathBuf, cli: PathBuf) -> Result<Self> {
        let canonical = workspace
            .canonicalize()
            .with_context(|| format!("invalid workspace {}", workspace.display()))?;
        let workspace = strip_verbatim_prefix(canonical);
        let work_dir = workspace.join("artifacts").join("gui");
        fs::create_dir_all(&work_dir)?;
        let cli = resolve_cli(&cli, &workspace)?;
        let boards = load_builtin_boards(&workspace)?;
        Ok(Self {
            workspace,
            cli,
            work_dir,
            boards: Mutex::new(boards),
            details: Mutex::new(HashMap::new()),
            jobs: Mutex::new(HashMap::new()),
            sequence: Mutex::new(0),
        })
    }

    fn next_id(&self, prefix: &str) -> String {
        let mut seq = self.sequence.lock().expect("sequence lock");
        *seq += 1;
        format!("{prefix}{:04}", *seq)
    }

    fn board(&self, id: &str) -> Result<BoardDef> {
        self.boards
            .lock()
            .expect("boards lock")
            .iter()
            .find(|b| b.id == id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown board id '{id}'"))
    }

    fn detail(&self, board: &BoardDef) -> Result<BoardDetail> {
        if let Some(found) = self
            .details
            .lock()
            .expect("details lock")
            .get(&board.id)
            .cloned()
        {
            return Ok(found);
        }
        let detail = inspect_board(board, &self.work_dir)?;
        self.details
            .lock()
            .expect("details lock")
            .insert(board.id.clone(), detail.clone());
        Ok(detail)
    }
}

/// Windows `canonicalize()` returns extended-length `\\?\F:\...` paths. Strip
/// that prefix for ordinary drive paths so logs, JSON payloads and streamed
/// solver output stay human-readable.
fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/')
        {
            return PathBuf::from(rest);
        }
    }
    path
}

fn resolve_cli(explicit: &Path, workspace: &Path) -> Result<PathBuf> {
    if explicit.exists() {
        return Ok(explicit.to_path_buf());
    }
    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name(if cfg!(windows) {
            "copperwave.exe"
        } else {
            "copperwave"
        });
        if sibling.exists() {
            return Ok(sibling);
        }
    }
    for candidate in [
        workspace.join("target/release/copperwave.exe"),
        workspace.join("target/release/copperwave"),
        workspace.join("target/debug/copperwave.exe"),
        workspace.join("target/debug/copperwave"),
    ] {
        if candidate.exists() {
            return Ok(candidate);
        }
    }
    bail!(
        "could not locate the copperwave CLI next to the GUI or under target/release; pass --cli <path>"
    )
}

fn read_port_map(path: &Path) -> Result<Vec<PortDef>> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("failed to read port map {}", path.display()))?;
    let root: Value = serde_json::from_str(&text)?;
    let entries = root
        .get("ports")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut ports = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        ports.push(PortDef::from_json(entry, index)?);
    }
    Ok(ports)
}

fn load_builtin_boards(workspace: &Path) -> Result<Vec<BoardDef>> {
    let mut boards = Vec::new();

    let micro_board =
        workspace.join("benchmarks/boards/microstrip_50ohm/microstrip_50ohm.kicad_pcb");
    let micro_json = workspace.join("benchmarks/boards/microstrip_50ohm/board.json");
    if micro_board.exists() && micro_json.exists() {
        boards.push(load_board_from_json(
            "microstrip",
            "50 Ω microstrip line",
            "Benchmark interconnect · 20 × 10 mm · 2 ports",
            "BENCHMARK · 2-PORT",
            &micro_board,
            &micro_json,
            0.25,
            None,
            Some(json!({
                "cell_mm": 0.25, "board_margin_cells": 12, "cpml_cells": 10,
                "steps": 200, "warmup": 16, "frequency_ghz": 4.0, "tau_steps": 20.0,
                "width": 480, "height": 480, "slice_z": 17,
                "source": "dipole", "source_cell": [62, 42, 33], "fps": 10, "clip_seconds": 1.6
            })),
        )?);
    }

    let meander_board = workspace.join("benchmarks/boards/meander_2g4/meander_2g4.kicad_pcb");
    let meander_json = workspace.join("benchmarks/boards/meander_2g4/board.json");
    if meander_board.exists() && meander_json.exists() {
        boards.push(load_board_from_json(
            "meander",
            "2.4 GHz meander antenna",
            "Benchmark radiator · 24 × 20 mm · 1 port",
            "BENCHMARK · 1-PORT",
            &meander_board,
            &meander_json,
            0.25,
            None,
            Some(json!({
                "cell_mm": 0.25, "board_margin_cells": 12, "cpml_cells": 10,
                "steps": 200, "warmup": 16, "frequency_ghz": 4.0, "tau_steps": 20.0,
                "width": 480, "height": 480, "slice_z": 17,
                "source": "dipole", "source_cell": [70, 62, 33], "fps": 10, "clip_seconds": 1.6
            })),
        )?);
    }

    let public_board = workspace.join("examples/public_board/mifa/AntTest.kicad_pcb");
    let public_json = workspace.join("examples/public_board/mifa/board.json");
    if public_board.exists() && public_json.exists() {
        boards.push(load_board_from_json(
            "mifa-public",
            "2.4 GHz MIFA antenna",
            "Public board · Blaze-Pascal/EKA-PiF-MIFA · MIT",
            "PUBLIC · MIT",
            &public_board,
            &public_json,
            0.125,
            None,
            None,
        )?);
    }

    if boards.is_empty() {
        bail!(
            "no built-in CopperWave boards found under {}; run from the repository root or pass --workspace",
            workspace.display()
        );
    }
    Ok(boards)
}

#[allow(clippy::too_many_arguments)]
fn load_board_from_json(
    id: &str,
    name: &str,
    subtitle: &str,
    tag: &str,
    board_path: &Path,
    json_path: &Path,
    preview_cell_mm: f32,
    source_override: Option<Value>,
    field_override: Option<Value>,
) -> Result<BoardDef> {
    let text = fs::read_to_string(json_path)
        .with_context(|| format!("failed to read board JSON {}", json_path.display()))?;
    let root: Value = serde_json::from_str(&text)?;
    let ports = read_port_map(json_path)?;
    let sim = root.get("simulation").cloned().unwrap_or_else(|| json!({}));
    let sweep = root
        .get("frequency_sweep")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let defaults = json!({
        "cell_mm": sim.get("cell_mm").and_then(Value::as_f64).unwrap_or(0.25),
        "steps": sim.get("steps").and_then(Value::as_u64).unwrap_or(500),
        "warmup_steps": sim.get("warmup_steps").and_then(Value::as_u64).unwrap_or(16),
        "cpml_cells": sim.get("cpml_cells").and_then(Value::as_u64).unwrap_or(10),
        "board_margin_cells": sim.get("air_margin_cells").and_then(Value::as_u64).unwrap_or(4),
        "courant": sim.get("courant").and_then(Value::as_f64).unwrap_or(0.95),
        "frequency_ghz": sim.get("frequency_ghz").and_then(Value::as_f64).unwrap_or(2.4),
        "tau_steps": sim.get("tau_steps").and_then(Value::as_f64).unwrap_or(80.0),
        "amplitude": sim.get("amplitude").and_then(Value::as_f64).unwrap_or(1.0),
        "sweep": {
            "start_ghz": sweep.get("start_ghz").and_then(Value::as_f64).unwrap_or(0.1),
            "stop_ghz": sweep.get("stop_ghz").and_then(Value::as_f64).unwrap_or(4.0),
            "points": sweep.get("points").and_then(Value::as_u64).unwrap_or(41)
        }
    });
    let gui = root.get("gui").cloned().unwrap_or_else(|| json!({}));
    let source = root.get("source").cloned().unwrap_or_else(|| json!({}));
    let field_defaults = field_override
        .or_else(|| gui.get("field").cloned())
        .unwrap_or_else(|| {
            json!({
                "cell_mm": 0.25, "board_margin_cells": 12, "cpml_cells": 10,
                "steps": 200, "warmup": 16, "frequency_ghz": 4.0, "tau_steps": 20.0,
                "width": 480, "height": 480, "slice_z": 17,
                "source": "dipole", "source_cell": [62, 42, 33], "fps": 10, "clip_seconds": 1.6
            })
        });
    let description = root
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("KiCad board imported by CopperWave.")
        .to_owned();
    let effective_subtitle = gui
        .get("subtitle")
        .and_then(Value::as_str)
        .unwrap_or(subtitle)
        .to_owned();
    let effective_tag = gui
        .get("badge")
        .and_then(Value::as_str)
        .unwrap_or(tag)
        .to_owned();
    let source_url = source_override
        .as_ref()
        .and_then(|v| v.get("repository"))
        .and_then(Value::as_str)
        .or_else(|| source.get("repository").and_then(Value::as_str))
        .map(str::to_owned);
    let source_commit = source
        .get("commit")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let license = source
        .get("license")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let author = source
        .get("author")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let preview_cell_mm = gui
        .get("preview_cell_mm")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(preview_cell_mm);
    let mut defaults = defaults;
    if let Some(obj) = defaults.as_object_mut() {
        obj.insert("field".to_owned(), field_defaults);
    }
    Ok(BoardDef {
        id: id.to_owned(),
        name: name.to_owned(),
        subtitle: effective_subtitle,
        tag: effective_tag,
        description,
        board_path: board_path.to_path_buf(),
        ports,
        defaults,
        source_url,
        source_commit,
        license,
        author,
        preview_cell_mm,
    })
}

fn inspect_board(board: &BoardDef, work_dir: &Path) -> Result<BoardDetail> {
    let text = fs::read_to_string(&board.board_path)
        .with_context(|| format!("failed to read board {}", board.board_path.display()))?;
    let parsed = parse_kicad_pcb(&text)
        .with_context(|| format!("failed to parse {}", board.board_path.display()))?;
    let options = VoxelOptions {
        cell_mm: board.preview_cell_mm,
        air_margin_cells: 4,
        cpml_margin_cells: 10,
        ..VoxelOptions::default()
    };
    let voxelized = voxelize_board(&parsed, &options)
        .with_context(|| format!("failed to voxelize {}", board.board_path.display()))?;
    let report = &voxelized.report;
    let slice_z = report.default_slice_z();
    let preview_dir = work_dir.join("previews");
    fs::create_dir_all(&preview_dir)?;
    let ppm_path = preview_dir.join(format!("{}.ppm", board.id));
    write_material_slice_ppm(&ppm_path, &voxelized, slice_z)
        .context("failed to write board preview slice")?;
    let preview_png = ppm_to_png_bytes(&ppm_path)?;
    let _ = fs::remove_file(&ppm_path);
    let width_mm = report.board_bbox_mm.max_x - report.board_bbox_mm.min_x;
    let height_mm = report.board_bbox_mm.max_y - report.board_bbox_mm.min_y;
    let copper_layers = report
        .layers
        .iter()
        .filter(|layer| layer.kind == StackupKind::Copper)
        .count();
    let layer_names: Vec<&str> = report
        .layers
        .iter()
        .map(|layer| layer.name.as_str())
        .collect();
    let meta = json!({
        "id": board.id,
        "name": board.name,
        "subtitle": board.subtitle,
        "tag": board.tag,
        "description": board.description,
        "board_path": board.board_path.display().to_string(),
        "source_url": board.source_url,
        "source_commit": board.source_commit,
        "license": board.license,
        "author": board.author,
        "ports": board.ports.iter().map(PortDef::to_json).collect::<Vec<_>>(),
        "defaults": board.defaults,
        "preview_url": format!("/api/boards/{}/preview.png", board.id),
        "preview_cell_mm": board.preview_cell_mm,
        "info": {
            "width_mm": width_mm,
            "height_mm": height_mm,
            "grid": report.grid_dims,
            "active_cells": report.total_cells(),
            "copper_fill_pct": report.copper_fill_fraction * 100.0,
            "copper_layers": copper_layers,
            "layer_names": layer_names,
            "stackup_source": report.stackup_source.as_str(),
            "center_xy_mm": [
                (report.board_bbox_mm.min_x + report.board_bbox_mm.max_x) * 0.5,
                (report.board_bbox_mm.min_y + report.board_bbox_mm.max_y) * 0.5
            ],
            "warnings": report.warnings.len(),
            "warning_lines": report.warnings.iter().take(8).collect::<Vec<_>>(),
            "slice_z": slice_z
        }
    });
    Ok(BoardDetail { meta, preview_png })
}

fn ppm_to_png_bytes(path: &Path) -> Result<Vec<u8>> {
    let data = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    let mut tokens = Vec::with_capacity(4);
    let mut index = 0usize;
    while tokens.len() < 4 {
        while index < data.len() && data[index].is_ascii_whitespace() {
            index += 1;
        }
        let start = index;
        while index < data.len() && !data[index].is_ascii_whitespace() {
            index += 1;
        }
        if start == index {
            bail!("truncated PPM header in {}", path.display());
        }
        tokens.push(String::from_utf8_lossy(&data[start..index]).into_owned());
    }
    if tokens[0] != "P6" {
        bail!("unsupported PPM magic '{}'", tokens[0]);
    }
    let width: u32 = tokens[1].parse().context("bad PPM width")?;
    let height: u32 = tokens[2].parse().context("bad PPM height")?;
    let maxval: u32 = tokens[3].parse().context("bad PPM maxval")?;
    if maxval != 255 {
        bail!("unsupported PPM maxval {maxval}");
    }
    // A single whitespace byte separates the header from binary RGB data.
    if index >= data.len() {
        bail!("missing PPM payload in {}", path.display());
    }
    index += 1;
    let expected = width as usize * height as usize * 3;
    let pixels = &data[index..];
    if pixels.len() < expected {
        bail!(
            "PPM payload has {} bytes, expected {expected} for {width}x{height}",
            pixels.len()
        );
    }
    encode_png(width, height, &pixels[..expected])
}

fn encode_png(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut output, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .context("failed to write PNG header")?;
        writer
            .write_image_data(rgb)
            .context("failed to write PNG pixels")?;
    }
    Ok(output)
}

fn parse_f64_prefix(text: &str) -> Option<f64> {
    text.split_whitespace()
        .next()?
        .trim_end_matches(',')
        .parse()
        .ok()
}

fn parse_touchstone(path: &Path) -> Result<Value> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("failed to read Touchstone {}", path.display()))?;
    let mut freq = Vec::new();
    let mut s11 = Vec::new();
    let mut s21 = Vec::new();
    let mut s12 = Vec::new();
    let mut s22 = Vec::new();
    let mut port_count = 0usize;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('!') || trimmed.starts_with('#') {
            continue;
        }
        let numbers: Vec<f64> = trimmed
            .split_whitespace()
            .filter_map(|token| token.parse::<f64>().ok())
            .collect();
        if numbers.len() >= 9 {
            port_count = 2;
            freq.push(numbers[0]);
            s11.push(hypot_db(numbers[1], numbers[2]));
            s21.push(hypot_db(numbers[3], numbers[4]));
            s12.push(hypot_db(numbers[5], numbers[6]));
            s22.push(hypot_db(numbers[7], numbers[8]));
        } else if numbers.len() >= 3 {
            port_count = port_count.max(1);
            freq.push(numbers[0]);
            s11.push(hypot_db(numbers[1], numbers[2]));
        }
    }
    if freq.is_empty() {
        bail!("Touchstone file {} has no data rows", path.display());
    }
    let include_2port = port_count >= 2;
    Ok(json!({
        "port_count": port_count,
        "freq_ghz": freq,
        "s11_db": s11,
        "s21_db": if include_2port { Some(s21) } else { None },
        "s12_db": if include_2port { Some(s12) } else { None },
        "s22_db": if include_2port { Some(s22) } else { None }
    }))
}

fn hypot_db(re: f64, im: f64) -> f64 {
    let magnitude = (re * re + im * im).sqrt();
    if magnitude <= 1.0e-12 {
        -120.0
    } else {
        20.0 * magnitude.log10()
    }
}

fn parse_summary(log: &[String]) -> Value {
    let mut adapter = Value::Null;
    let mut grid = Value::Null;
    let mut grid_cells: Option<u64> = None;
    let mut wall_s: Option<f64> = None;
    let mut mcells_per_sec: Option<f64> = None;
    let mut effective_gbs: Option<f64> = None;
    let mut device_mib: Option<f64> = None;
    let mut passivity = Value::Null;
    let mut reciprocity = Value::Null;
    let mut return_loss_dip = Value::Null;
    let mut s11_summary = Value::Null;
    let mut s21_summary = Value::Null;
    let mut view = Value::Null;
    let mut colormap = Value::Null;
    let mut frames: Option<u64> = None;
    let mut capture_ms: Option<f64> = None;
    let mut staging_mib: Option<f64> = None;
    let mut raster_ms: Option<f64> = None;
    let mut gif_bytes: Option<u64> = None;
    let mut poster_info = Value::Null;
    for line in log {
        let line = line.trim();
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "Adapter" => adapter = Value::String(value.to_owned()),
            "Grid" => {
                grid = Value::String(value.to_owned());
                let parts: Vec<&str> = value.split_whitespace().collect();
                if parts.len() >= 7 {
                    grid_cells = parts[6].parse().ok();
                }
            }
            "Device memory" => device_mib = parse_f64_prefix(value),
            "Wall-clock time" => wall_s = parse_f64_prefix(value),
            "Throughput" => mcells_per_sec = parse_f64_prefix(value),
            "Effective bandwidth" => effective_gbs = parse_f64_prefix(value),
            "Passivity" => passivity = Value::String(value.to_owned()),
            "Reciprocity" => reciprocity = Value::String(value.to_owned()),
            "Return-loss dip" => return_loss_dip = Value::String(value.to_owned()),
            "S11 |dB|" => s11_summary = Value::String(value.to_owned()),
            "S21 |dB|" => s21_summary = Value::String(value.to_owned()),
            "View" => view = Value::String(value.to_owned()),
            "Colormap" => colormap = Value::String(value.to_owned()),
            "Animation" => {
                let tokens: Vec<&str> = value.split_whitespace().collect();
                if let Some(first) = tokens.first() {
                    frames = first.parse().ok();
                }
            }
            "Capture" => {
                let tokens: Vec<&str> = value.split_whitespace().collect();
                if let Some(first) = tokens.first() {
                    capture_ms = first.parse().ok();
                }
                if let Some(pos) = value.find("MiB copied") {
                    let before = &value[..pos];
                    staging_mib = before.split_whitespace().last().and_then(|t| {
                        t.trim_matches(|c: char| !c.is_ascii_digit() && c != '.')
                            .parse()
                            .ok()
                    });
                }
                if let Some(pos) = value.find("CPU raster ") {
                    let after = &value[pos + "CPU raster ".len()..];
                    raster_ms = parse_f64_prefix(after);
                }
            }
            "GIF" => {
                if let Some(open) = value.find('(') {
                    let inside = &value[open + 1..];
                    gif_bytes = parse_f64_prefix(inside).map(|v| v as u64);
                }
            }
            "Poster" => poster_info = Value::String(value.to_owned()),
            _ => {}
        }
    }
    json!({
        "adapter": adapter,
        "grid": grid,
        "grid_cells": grid_cells,
        "wall_s": wall_s,
        "mcells_per_sec": mcells_per_sec,
        "effective_gbs": effective_gbs,
        "device_mib": device_mib,
        "passivity": passivity,
        "reciprocity": reciprocity,
        "return_loss_dip": return_loss_dip,
        "s11_summary": s11_summary,
        "s21_summary": s21_summary,
        "view": view,
        "colormap": colormap,
        "frames": frames,
        "capture_ms": capture_ms,
        "staging_mib": staging_mib,
        "raster_ms": raster_ms,
        "gif_bytes": gif_bytes,
        "poster": poster_info
    })
}

fn job_spec_ports(spec: &Value, board: &BoardDef) -> Result<Vec<PortDef>> {
    if let Some(ports) = spec.get("ports").and_then(Value::as_array) {
        let mut parsed = Vec::new();
        for (index, entry) in ports.iter().enumerate() {
            parsed.push(PortDef::from_json(entry, index)?);
        }
        if !parsed.is_empty() {
            return Ok(parsed);
        }
    }
    if board.ports.is_empty() {
        bail!("this board has no ports configured; add at least one port before sweeping");
    }
    Ok(board.ports.clone())
}

fn spawn_job(state: Arc<AppState>, board_id: String, spec: Value) -> Result<Value> {
    let board = state.board(&board_id)?;
    let mode = spec
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("sparam")
        .to_owned();
    if mode != "sparam" && mode != "field" {
        bail!("mode must be 'sparam' or 'field'");
    }
    let job_id = state.next_id("job");
    let dir = state.work_dir.join("jobs").join(&job_id);
    fs::create_dir_all(&dir)?;

    let get_f64 =
        |key: &str, default: f64| spec.get(key).and_then(Value::as_f64).unwrap_or(default);
    let get_u32 = |key: &str, default: u32| {
        spec.get(key)
            .and_then(Value::as_u64)
            .map(|v| v as u32)
            .unwrap_or(default)
    };
    let mut args: Vec<String> = vec![
        "--board".into(),
        board.board_path.display().to_string(),
        "--boundary".into(),
        "cpml".into(),
        "--cpml-cells".into(),
        get_u32("cpml_cells", 10).to_string(),
        "--cell-mm".into(),
        format!("{:.6}", get_f64("cell_mm", 0.25)),
        "--board-margin-cells".into(),
        get_u32("board_margin_cells", 4).to_string(),
        "--courant".into(),
        format!("{:.4}", get_f64("courant", 0.95)),
        "--steps".into(),
        get_u32("steps", 500).to_string(),
        "--warmup".into(),
        get_u32("warmup", 16).to_string(),
        "--frequency-ghz".into(),
        format!("{:.4}", get_f64("frequency_ghz", 2.4)),
        "--tau-steps".into(),
        format!("{:.2}", get_f64("tau_steps", 80.0)),
        "--amplitude".into(),
        format!("{:.4}", get_f64("amplitude", 1.0)),
    ];

    if mode == "sparam" {
        let ports = job_spec_ports(&spec, &board)?;
        let port_count = ports.len();
        let port_map = json!({
            "schema": "copperwave.board.v1",
            "name": board.id,
            "ports": ports.iter().map(|port| json!({
                "name": port.name,
                "kicad_xy_mm": [port.x, port.y],
                "layer": port.layer,
                "orientation": port.orientation,
                "z0_ohm": port.z0_ohm,
                "gap_cells": port.gap_cells
            })).collect::<Vec<_>>()
        });
        fs::write(
            dir.join("board.json"),
            serde_json::to_string_pretty(&port_map)?,
        )?;
        let sweep = spec.get("sweep").cloned().unwrap_or_else(|| json!({}));
        let start = sweep
            .get("start_ghz")
            .and_then(Value::as_f64)
            .unwrap_or(1.5);
        let stop = sweep.get("stop_ghz").and_then(Value::as_f64).unwrap_or(3.5);
        let points = sweep.get("points").and_then(Value::as_u64).unwrap_or(21);
        let touchstone_name = if port_count == 1 {
            "result.s1p"
        } else {
            "result.s2p"
        };
        args.extend([
            "--ports".into(),
            port_count.to_string(),
            "--excite-port".into(),
            "all".into(),
            "--port-map".into(),
            dir.join("board.json").display().to_string(),
            "--freq-start-ghz".into(),
            format!("{start:.6}"),
            "--freq-stop-ghz".into(),
            format!("{stop:.6}"),
            "--freq-points".into(),
            points.to_string(),
            "--touchstone-format".into(),
            "ri".into(),
            "--touchstone".into(),
            dir.join(touchstone_name).display().to_string(),
            "--out".into(),
            dir.join("ez.ppm").display().to_string(),
            "--voxel-out".into(),
            dir.join("voxel.ppm").display().to_string(),
        ]);
    } else {
        let width = get_u32("width", 480);
        let height = get_u32("height", 480);
        let fps = get_u32("fps", 10);
        let clip_seconds = get_f64("clip_seconds", 1.6);
        let slice_z = get_u32("slice_z", 30);
        let source = spec
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or("dipole");
        let cell_xyz = if source == "lumped" {
            spec.get("port_cell")
                .or_else(|| spec.get("source_cell"))
                .and_then(Value::as_array)
                .and_then(|arr| {
                    if arr.len() == 3 {
                        Some(format!(
                            "{},{},{}",
                            arr[0].as_u64()?,
                            arr[1].as_u64()?,
                            arr[2].as_u64()?
                        ))
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| "0,0,0".into())
        } else {
            spec.get("source_cell")
                .and_then(Value::as_array)
                .and_then(|arr| {
                    if arr.len() == 3 {
                        Some(format!(
                            "{},{},{}",
                            arr[0].as_u64()?,
                            arr[1].as_u64()?,
                            arr[2].as_u64()?
                        ))
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| "0,0,0".into())
        };
        args.extend([
            "--render-2d".into(),
            dir.join("frames").display().to_string(),
            "--duration-steps".into(),
            get_u32("steps", 200).to_string(),
            "--fps".into(),
            fps.to_string(),
            "--clip-seconds".into(),
            format!("{clip_seconds:.3}"),
            "--width".into(),
            width.to_string(),
            "--height".into(),
            height.to_string(),
            "--slice-z".into(),
            slice_z.to_string(),
            "--scale".into(),
            "symlog".into(),
            "--source".into(),
            source.to_owned(),
        ]);
        if source == "lumped" {
            args.extend(["--port-cell".into(), cell_xyz]);
        } else {
            args.extend(["--source-cell".into(), cell_xyz]);
        }
        args.extend([
            "--poster".into(),
            dir.join("field.png").display().to_string(),
            "--gif".into(),
            dir.join("field.gif").display().to_string(),
        ]);
    }

    let mut command_line = vec![state.cli.display().to_string()];
    command_line.extend(args.iter().cloned());
    let job = Arc::new(Mutex::new(Job {
        id: job_id.clone(),
        mode: mode.clone(),
        board_id: board_id.clone(),
        status: "running".into(),
        exit_code: None,
        started: Instant::now(),
        finished: None,
        command: command_line.clone(),
        log: Vec::new(),
        error: None,
        summary: json!({}),
        sparam: None,
        field: None,
        files: Vec::new(),
        dir: dir.clone(),
    }));
    state
        .jobs
        .lock()
        .expect("jobs lock")
        .insert(job_id.clone(), job.clone());

    let cli = state.cli.clone();
    let job_thread = job.clone();
    thread::spawn(move || {
        let mut command = Command::new(&cli);
        command
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let mut guard = job_thread.lock().expect("job lock");
                guard.status = "error".into();
                guard.error = Some(format!("failed to launch copperwave CLI: {error}"));
                guard.finished = Some(Instant::now());
                return;
            }
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let out_thread = stdout.map(|stream| {
            let sink = job_thread.clone();
            thread::spawn(move || {
                let reader = std::io::BufReader::new(stream);
                for line in std::io::BufRead::lines(reader).map_while(std::result::Result::ok) {
                    if let Ok(mut guard) = sink.lock() {
                        guard.log.push(line);
                    }
                }
            })
        });
        let err_thread = stderr.map(|stream| {
            let sink = job_thread.clone();
            thread::spawn(move || {
                let reader = std::io::BufReader::new(stream);
                for line in std::io::BufRead::lines(reader).map_while(std::result::Result::ok) {
                    if let Ok(mut guard) = sink.lock() {
                        guard.log.push(format!("stderr: {line}"));
                    }
                }
            })
        });
        let status = child.wait();
        if let Some(handle) = out_thread {
            let _ = handle.join();
        }
        if let Some(handle) = err_thread {
            let _ = handle.join();
        }
        let mut guard = job_thread.lock().expect("job lock");
        guard.finished = Some(Instant::now());
        match status {
            Err(error) => {
                guard.status = "error".into();
                guard.error = Some(format!("solver process failed: {error}"));
                return;
            }
            Ok(exit) if !exit.success() => {
                guard.exit_code = exit.code();
                guard.status = "error".into();
                guard.error = Some(format!(
                    "copperwave exited with code {}",
                    exit.code().unwrap_or(-1)
                ));
                return;
            }
            Ok(exit) => {
                guard.exit_code = exit.code();
            }
        }
        guard.summary = parse_summary(&guard.log);
        let mut files = Vec::new();
        if mode == "sparam" {
            let touchstone_name = if guard.log.iter().any(|l| l.contains("1-port,")) {
                "result.s1p"
            } else {
                "result.s2p"
            };
            let touchstone = dir.join(touchstone_name);
            match parse_touchstone(&touchstone) {
                Ok(parsed) => guard.sparam = Some(parsed),
                Err(error) => {
                    guard.status = "error".into();
                    guard.error = Some(format!("failed to parse Touchstone output: {error}"));
                    return;
                }
            }
            let ez_ppm = dir.join("ez.ppm");
            if ez_ppm.exists() {
                if let Ok(png_bytes) = ppm_to_png_bytes(&ez_ppm) {
                    let _ = fs::write(dir.join("ez.png"), png_bytes);
                }
            }
            let voxel_ppm = dir.join("voxel.ppm");
            if voxel_ppm.exists() {
                if let Ok(png_bytes) = ppm_to_png_bytes(&voxel_ppm) {
                    let _ = fs::write(dir.join("voxel.png"), png_bytes);
                }
            }
            let log_text = guard.log.join("\n");
            let _ = fs::write(dir.join("job.log"), &log_text);
            let mut push_file = |name: &str, label: &str, kind: &str| {
                let path = dir.join(name);
                if let Ok(meta) = fs::metadata(&path) {
                    files.push(json!({
                        "name": name,
                        "label": label,
                        "kind": kind,
                        "bytes": meta.len(),
                        "url": format!("/api/jobs/{}/file/{}", guard.id, name)
                    }));
                }
            };
            push_file(touchstone_name, "Touchstone", "touchstone");
            push_file("ez.png", "Ez slice", "image");
            push_file("voxel.png", "Voxel slice", "image");
            push_file("board.json", "Port map", "json");
            push_file("job.log", "Full log", "log");
            guard.field = None;
        } else {
            let gif = dir.join("field.gif");
            let poster = dir.join("field.png");
            let gif_ok = gif.exists();
            let poster_ok = poster.exists();
            if gif_ok {
                let size = fs::metadata(&gif).map(|m| m.len()).unwrap_or(0);
                files.push(json!({
                    "name": "field.gif",
                    "label": "Looping GIF",
                    "kind": "gif",
                    "bytes": size,
                    "url": format!("/api/jobs/{}/file/field.gif", guard.id)
                }));
            }
            if poster_ok {
                let size = fs::metadata(&poster).map(|m| m.len()).unwrap_or(0);
                files.push(json!({
                    "name": "field.png",
                    "label": "PNG poster",
                    "kind": "image",
                    "bytes": size,
                    "url": format!("/api/jobs/{}/file/field.png", guard.id)
                }));
            }
            let _ = fs::write(dir.join("job.log"), guard.log.join("\n"));
            files.push(json!({
                "name": "job.log",
                "label": "Full log",
                "kind": "log",
                "bytes": fs::metadata(dir.join("job.log")).map(|m| m.len()).unwrap_or(0),
                "url": format!("/api/jobs/{}/file/job.log", guard.id)
            }));
            if !poster_ok {
                guard.status = "error".into();
                guard.error = Some("render completed without producing field.png".into());
                guard.files = files;
                return;
            }
            guard.field = Some(json!({
                "gif_url": if gif_ok { Some(format!("/api/jobs/{}/file/field.gif", guard.id)) } else { None },
                "poster_url": format!("/api/jobs/{}/file/field.png", guard.id)
            }));
        }
        guard.files = files;
        guard.status = "done".into();
    });

    let guard = job.lock().expect("job lock");
    Ok(guard.to_json())
}

fn json_response(body: Value) -> Vec<u8> {
    serde_json::to_vec(&body).unwrap_or_else(|_| b"{\"error\":\"serialization\"}".to_vec())
}

fn http_response(status: &str, content_type: &str, body: &[u8]) -> Vec<u8> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let mut out = header.into_bytes();
    out.extend_from_slice(body);
    out
}

fn handle_connection(mut stream: TcpStream, state: Arc<AppState>) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if buffer.len() > 128 * 1024 {
            bail!("request headers too large");
        }
    }
    let header_text = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = header_text.lines();
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let target = parts.next().unwrap_or_default().to_owned();
    let path = target.split('?').next().unwrap_or("/").to_owned();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            if key.trim().eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = buffer[header_end..].to_vec();
    while body.len() < content_length {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(content_length);

    let response = route(&method, &path, &body, &state).unwrap_or_else(|error| {
        (
            "500 Internal Server Error",
            "application/json",
            json_response(json!({"error": error.to_string()})),
        )
    });
    let bytes = http_response(response.0, response.1, &response.2);
    stream.write_all(&bytes)?;
    stream.flush()?;
    Ok(())
}

type RouteResult = (&'static str, &'static str, Vec<u8>);

fn route(method: &str, path: &str, body: &[u8], state: &Arc<AppState>) -> Result<RouteResult> {
    if method == "GET" && (path == "/" || path == "/index.html") {
        return Ok((
            "200 OK",
            "text/html; charset=utf-8",
            INDEX_HTML.as_bytes().to_vec(),
        ));
    }
    if method == "GET" && path == "/app.css" {
        return Ok((
            "200 OK",
            "text/css; charset=utf-8",
            STYLE_CSS.as_bytes().to_vec(),
        ));
    }
    if method == "GET" && path == "/app.js" {
        return Ok((
            "200 OK",
            "application/javascript; charset=utf-8",
            APP_JS.as_bytes().to_vec(),
        ));
    }
    if method == "GET" && path == "/favicon.ico" {
        return Ok(("204 No Content", "image/x-icon", Vec::new()));
    }
    if method == "GET" && path == "/api/health" {
        return Ok((
            "200 OK",
            "application/json",
            json_response(json!({
                "status": "ok",
                "workspace": state.workspace.display().to_string(),
                "cli": state.cli.display().to_string()
            })),
        ));
    }
    if method == "GET" && path == "/api/boards" {
        let boards = state.boards.lock().expect("boards lock").clone();
        let mut list = Vec::new();
        for board in boards {
            let detail = state.detail(&board)?;
            list.push(detail.meta);
        }
        return Ok((
            "200 OK",
            "application/json",
            json_response(json!({"boards": list})),
        ));
    }
    if method == "POST" && path == "/api/boards/open" {
        let spec: Value = serde_json::from_slice(body).context("invalid JSON body")?;
        let raw_path = spec
            .get("path")
            .and_then(Value::as_str)
            .context("missing board 'path'")?;
        let candidate = PathBuf::from(raw_path);
        let resolved = if candidate.is_absolute() {
            candidate
        } else {
            state.workspace.join(candidate)
        };
        if !resolved.exists() {
            bail!("board file not found: {}", resolved.display());
        }
        let id = state.next_id("custom");
        let def = BoardDef {
            id: id.clone(),
            name: resolved
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Custom board")
                .to_owned(),
            subtitle: "Custom local KiCad board".into(),
            tag: "LOCAL · CUSTOM".into(),
            description: "Local KiCad board opened from disk. Add ports in the table below to run a sweep, or use Field preview.".into(),
            board_path: resolved,
            ports: Vec::new(),
            defaults: json!({
                "cell_mm": 0.25, "steps": 500, "warmup_steps": 16,
                "cpml_cells": 10, "board_margin_cells": 4, "courant": 0.95,
                "frequency_ghz": 2.0, "tau_steps": 60.0, "amplitude": 1.0,
                "sweep": {"start_ghz": 0.1, "stop_ghz": 4.0, "points": 41},
                "field": {
                    "cell_mm": 0.5, "board_margin_cells": 12, "cpml_cells": 10,
                    "steps": 200, "warmup": 16, "frequency_ghz": 4.0, "tau_steps": 20.0,
                    "width": 480, "height": 480, "slice_z": 17,
                    "source": "dipole", "source_cell": [0, 0, 0], "fps": 10, "clip_seconds": 1.6
                }
            }),
            source_url: None,
            source_commit: None,
            license: None,
            author: None,
            preview_cell_mm: 0.25,
        };
        let detail = state.detail(&def)?;
        state.boards.lock().expect("boards lock").push(def);
        return Ok(("200 OK", "application/json", json_response(detail.meta)));
    }
    if let Some(rest) = path.strip_prefix("/api/boards/") {
        if let Some(id) = rest.strip_suffix("/preview.png") {
            let board = state.board(id)?;
            let detail = state.detail(&board)?;
            return Ok(("200 OK", "image/png", detail.preview_png));
        }
    }
    if method == "POST" && path == "/api/jobs" {
        let spec: Value = serde_json::from_slice(body).context("invalid JSON body")?;
        let board_id = spec
            .get("board_id")
            .and_then(Value::as_str)
            .context("missing board_id")?
            .to_owned();
        let job = spawn_job(state.clone(), board_id, spec)?;
        return Ok(("200 OK", "application/json", json_response(job)));
    }
    if let Some(rest) = path.strip_prefix("/api/jobs/") {
        let (id, tail) = match rest.split_once('/') {
            Some((id, tail)) => (id, Some(tail)),
            None => (rest, None),
        };
        let job = state
            .jobs
            .lock()
            .expect("jobs lock")
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown job '{id}'"))?;
        if let Some(tail) = tail {
            if let Some(name) = tail.strip_prefix("file/") {
                let guard = job.lock().expect("job lock");
                let exists = guard
                    .files
                    .iter()
                    .any(|f| f.get("name").and_then(Value::as_str) == Some(name));
                if !exists {
                    bail!("file '{name}' is not available for job '{id}'");
                }
                let file_path = guard.dir.join(name);
                let bytes = fs::read(&file_path)?;
                let content_type = match Path::new(name).extension().and_then(|e| e.to_str()) {
                    Some("png") => "image/png",
                    Some("gif") => "image/gif",
                    Some("json") => "application/json",
                    Some("log") | Some("txt") => "text/plain; charset=utf-8",
                    Some("s1p") | Some("s2p") => "text/plain; charset=utf-8",
                    _ => "application/octet-stream",
                };
                return Ok(("200 OK", content_type, bytes));
            }
            bail!("not found: {path}");
        }
        let guard = job.lock().expect("job lock");
        return Ok(("200 OK", "application/json", json_response(guard.to_json())));
    }
    bail!("not found: {path}")
}

fn open_browser(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("cmd")
            .args(["/C", "start", "", url])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    let workspace = match args.workspace {
        Some(path) => path,
        None => std::env::current_dir().context("could not read current directory")?,
    };
    let cli = match args.cli {
        Some(path) => path,
        None => PathBuf::from("copperwave"),
    };
    let state = Arc::new(AppState::new(workspace, cli)?);
    let address = format!("127.0.0.1:{}", args.port);
    let listener = TcpListener::bind(&address)
        .with_context(|| format!("failed to bind CopperWave Studio on {address}"))?;
    let url = format!("http://{address}/");
    println!("CopperWave Studio");
    println!("  URL       : {url}");
    println!("  Workspace : {}", state.workspace.display());
    println!("  CLI       : {}", state.cli.display());
    println!("  Local-only: 127.0.0.1, no external requests");
    std::io::stdout().flush().ok();
    if !args.no_open {
        open_browser(&url);
    }
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let state = state.clone();
        thread::spawn(move || {
            if let Err(error) = handle_connection(stream, state) {
                eprintln!("gui request error: {error:#}");
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_one_and_two_port_touchstone() {
        let dir = std::env::temp_dir().join(format!("copperwave_gui_test_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let one = dir.join("one.s1p");
        fs::write(
            &one,
            "# GHz S RI R 50\n! comment\n1.0 0.0 -0.5\n2.0 0.6 0.0\n",
        )
        .unwrap();
        let parsed = parse_touchstone(&one).unwrap();
        assert_eq!(parsed["port_count"], 1);
        assert_eq!(parsed["freq_ghz"].as_array().unwrap().len(), 2);
        assert!(parsed["s21_db"].is_null());
        let two = dir.join("two.s2p");
        fs::write(
            &two,
            "# GHz S RI R 50\n1.0 0.5 0.0 0.5 0.0 0.5 0.0 0.0 0.0\n",
        )
        .unwrap();
        let parsed_two = parse_touchstone(&two).unwrap();
        assert_eq!(parsed_two["port_count"], 2);
        assert!((parsed_two["s11_db"][0].as_f64().unwrap() + 6.020_599_9).abs() < 1e-3);
        assert!((parsed_two["s21_db"][0].as_f64().unwrap() + 6.020_599_9).abs() < 1e-3);
        assert_eq!(parsed_two["s22_db"][0].as_f64().unwrap(), -120.0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_render_and_sweep_summary_lines() {
        let lines = vec![
            "Adapter            : Intel(R) Arc(TM) B580 Graphics".to_owned(),
            "Grid               : 130 x 130 x 84 = 1419600 active cells, dx = 1.000 mm".to_owned(),
            "Device memory      : 21.50 MiB total = fields".to_owned(),
            "Wall-clock time    : 0.754321 s (754.321 ms total timed GPU time across 1 excitation run(s))".to_owned(),
            "Throughput         : 3980.12 MCells/s".to_owned(),
            "Effective bandwidth: 192.04 GB/s".to_owned(),
            "Passivity          : PASS (max column power = 0.9998 at 2.800 GHz on port 1; tolerance 0.020)".to_owned(),
            "Animation          : 16 frames at 10 fps (1.600 s), frame stride 13 steps".to_owned(),
            "Capture            : 103.263 ms chunked ping-pong GPU readback (105.32 MiB copied to staging), CPU raster 172.746 ms".to_owned(),
            "GIF                : field.gif (74723 bytes, 16 frames, fixed 16-color palette)".to_owned(),
        ];
        let summary = parse_summary(&lines);
        assert_eq!(summary["grid_cells"], 1_419_600);
        assert!((summary["wall_s"].as_f64().unwrap() - 0.754_321).abs() < 1e-6);
        assert_eq!(summary["frames"], 16);
        assert!((summary["staging_mib"].as_f64().unwrap() - 105.32).abs() < 1e-6);
        assert_eq!(summary["gif_bytes"], 74_723);
        assert!(summary["passivity"].as_str().unwrap().starts_with("PASS"));
    }

    #[test]
    fn strips_windows_verbatim_prefix_only_for_drive_paths() {
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\F:\CopperWave-master")),
            PathBuf::from(r"F:\CopperWave-master")
        );
        let unc = PathBuf::from(r"\\?\UNC\server\share");
        assert_eq!(strip_verbatim_prefix(unc.clone()), unc);
        let plain = PathBuf::from(r"C:\work");
        assert_eq!(strip_verbatim_prefix(plain.clone()), plain);
    }

    #[test]
    fn loads_builtin_board_library_without_gpu() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let boards = load_builtin_boards(&workspace).unwrap();
        let ids: Vec<&str> = boards.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(ids, vec!["microstrip", "meander", "mifa-public"]);
        let mifa = boards.iter().find(|b| b.id == "mifa-public").unwrap();
        assert_eq!(mifa.ports.len(), 2);
        assert_eq!(mifa.ports[0].x, 107.2);
        assert_eq!(mifa.ports[0].y, 82.0);
        assert_eq!(mifa.ports[0].layer, "dielectric 1");
        assert_eq!(mifa.license.as_deref(), Some("MIT"));
        assert_eq!(
            mifa.source_commit.as_deref(),
            Some("044796988d56a6edeaae07ec8f89c4150ba93d83")
        );
        assert_eq!(mifa.defaults["field"]["slice_z"], 30);
        assert_eq!(mifa.defaults["field"]["source_cell"], json!([65, 65, 46]));
    }

    #[test]
    fn port_def_accepts_board_json_and_gui_shapes() {
        let board_shape = json!({
            "name": "P1", "kicad_xy_mm": [107.2, 82.0], "layer": "dielectric 1",
            "orientation": "+z", "z0_ohm": 50.0, "gap_cells": 1
        });
        let p = PortDef::from_json(&board_shape, 0).unwrap();
        assert_eq!(p.name, "P1");
        assert_eq!(p.x, 107.2);
        assert_eq!(p.layer, "dielectric 1");
        let gui_shape = json!({"name": "P2", "x": 2.5, "y": -1.0});
        let p2 = PortDef::from_json(&gui_shape, 1).unwrap();
        assert_eq!(p2.name, "P2");
        assert_eq!(p2.y, -1.0);
        assert!(PortDef::from_json(&json!({"name": "bad"}), 0).is_err());
    }
}
