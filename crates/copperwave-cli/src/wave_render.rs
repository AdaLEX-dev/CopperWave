//! Stage 5 wave-propagation frame rendering and animation encoding.
//!
//! Pure-CPU deterministic renderers consume field planes captured from the GPU
//! by [`copperwave_core::FdtdSolver::run_with_field_capture`]:
//! - 2D x-y slice with bilinear field sampling, optional copper trace overlay,
//!   fixed/thresholded or signed-log (dB) color scaling, a copper/cyan diverging
//!   palette, a colorbar and a compact built-in 5x7 bitmap font;
//! - 3D orthographic multi-slice projection (three stacked x-y planes) with
//!   depth-dimmed layer compositing and optional top-copper overlay;
//! - pure-Rust looping GIF encoder (`gif` crate) with a fixed global copper/cyan
//!   palette and bounding-box quantizer;
//! - PNG poster writer (`png` crate) and optional ffmpeg VP9/H.264 encoding.

use std::borrow::Cow;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use copperwave_core::{FieldColorScale, Grid, colormap_with_scale};

fn glyph(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'C' => [
            0b01111, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b01111,
        ],
        'D' => [
            0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'G' => [
            0b01111, 0b10000, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111,
        ],
        'H' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b11111,
        ],
        'J' => [
            0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'N' => [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
        'O' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'Q' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'W' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'Z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        '.' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00110, 0b00110,
        ],
        '-' => [
            0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000,
        ],
        '+' => [
            0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000,
        ],
        '=' => [
            0b00000, 0b00000, 0b11111, 0b00000, 0b11111, 0b00000, 0b00000,
        ],
        '/' => [
            0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000,
        ],
        ':' => [
            0b00000, 0b00110, 0b00110, 0b00000, 0b00110, 0b00110, 0b00000,
        ],
        '>' => [
            0b10000, 0b01000, 0b00100, 0b00010, 0b00100, 0b01000, 0b10000,
        ],
        '<' => [
            0b00001, 0b00010, 0b00100, 0b01000, 0b00100, 0b00010, 0b00001,
        ],
        ' ' => [0; 7],
        _ => [
            0b11111, 0b10001, 0b00110, 0b00100, 0b00110, 0b10001, 0b11111,
        ],
    }
}

/// Width in pixels of `text` drawn at integer `scale`.
pub fn text_width(text: &str, scale: u32) -> u32 {
    if text.is_empty() {
        0
    } else {
        (text.chars().count() as u32 * 6 * scale).saturating_sub(scale)
    }
}

/// Draws uppercase 5x7 bitmap text into an RGB canvas.
#[allow(clippy::too_many_arguments)]
pub fn draw_text(
    canvas: &mut [u8],
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    text: &str,
    color: [u8; 3],
    scale: u32,
) {
    if scale == 0 {
        return;
    }
    let mut cursor_x = x;
    for ch in text.chars() {
        let rows = glyph(ch);
        for (row, bits) in rows.iter().enumerate() {
            for col in 0..5u32 {
                if bits & (1 << (4 - col)) == 0 {
                    continue;
                }
                for sy in 0..scale {
                    for sx in 0..scale {
                        let px = cursor_x + (col * scale + sx) as i32;
                        let py = y + (row as u32 * scale + sy) as i32;
                        if px >= 0 && py >= 0 && px < width as i32 && py < height as i32 {
                            let idx = ((py as u32 * width + px as u32) * 3) as usize;
                            canvas[idx..idx + 3].copy_from_slice(&color);
                        }
                    }
                }
            }
        }
        cursor_x += (6 * scale) as i32;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_text_right(
    canvas: &mut [u8],
    width: u32,
    height: u32,
    right_x: i32,
    y: i32,
    text: &str,
    color: [u8; 3],
    scale: u32,
) {
    let x = right_x - text_width(text, scale) as i32;
    draw_text(canvas, width, height, x, y, text, color, scale);
}

#[allow(clippy::too_many_arguments)]
pub fn fill_rect(
    canvas: &mut [u8],
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: [u8; 3],
) {
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w).min(width as i32);
    let y1 = (y + h).min(height as i32);
    for py in y0..y1 {
        for px in x0..x1 {
            let idx = ((py as u32 * width + px as u32) * 3) as usize;
            canvas[idx..idx + 3].copy_from_slice(&color);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_line(
    canvas: &mut [u8],
    width: u32,
    height: u32,
    mut x0: i32,
    mut y0: i32,
    x1: i32,
    y1: i32,
    color: [u8; 3],
) {
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    loop {
        if x0 >= 0 && y0 >= 0 && x0 < width as i32 && y0 < height as i32 {
            let idx = ((y0 as u32 * width + x0 as u32) * 3) as usize;
            canvas[idx..idx + 3].copy_from_slice(&color);
        }
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_frame_rect(
    canvas: &mut [u8],
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: [u8; 3],
) {
    draw_line(canvas, width, height, x, y, x + w - 1, y, color);
    draw_line(
        canvas,
        width,
        height,
        x + w - 1,
        y,
        x + w - 1,
        y + h - 1,
        color,
    );
    draw_line(
        canvas,
        width,
        height,
        x + w - 1,
        y + h - 1,
        x,
        y + h - 1,
        color,
    );
    draw_line(canvas, width, height, x, y + h - 1, x, y, color);
}

/// Extracts one x-y plane from a padded field buffer (row-major, y = 0 at bottom).
pub fn extract_plane(grid: &Grid, padded: &[f32], slice_z: u32) -> Result<Vec<f32>> {
    if slice_z >= grid.nz {
        bail!("slice z={slice_z} is outside grid depth {}", grid.nz);
    }
    let nx = grid.nx as usize;
    let ny = grid.ny as usize;
    let mut values = Vec::with_capacity(nx * ny);
    for y in 0..grid.ny {
        for x in 0..grid.nx {
            let value = padded[grid.field_index(x, y, slice_z)];
            if !value.is_finite() {
                bail!("non-finite field value {value} at ({x}, {y}, {slice_z})");
            }
            values.push(value);
        }
    }
    Ok(values)
}

/// Root-mean-square amplitude of a slice/plane.
pub fn rms(values: &[f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let sum: f64 = values.iter().map(|v| f64::from(*v) * f64::from(*v)).sum();
    (sum / values.len() as f64).sqrt() as f32
}

/// Maximum absolute value across a slice/plane.
pub fn max_abs(values: &[f32]) -> f32 {
    values.iter().fold(0.0f32, |acc, v| acc.max(v.abs()))
}

/// Signed normalized intensity (|t| in 0..=1) used to weight 3D plane compositing.
pub fn scale_intensity(value: f32, scale: FieldColorScale) -> f32 {
    if !value.is_finite() {
        return 0.0;
    }
    match scale {
        FieldColorScale::Linear { clamp } => {
            if !clamp.is_finite() || clamp <= 0.0 {
                0.0
            } else {
                (value.abs() / clamp).clamp(0.0, 1.0)
            }
        }
        FieldColorScale::Symlog {
            reference,
            floor_db,
        } => {
            if !reference.is_finite()
                || reference <= 0.0
                || !floor_db.is_finite()
                || floor_db <= 0.0
            {
                return 0.0;
            }
            let magnitude = (value.abs() / reference) as f64;
            if magnitude <= 0.0 {
                return 0.0;
            }
            let db = 20.0 * magnitude.max(1.0e-12).log10();
            let floor = f64::from(floor_db);
            (((db + floor) / floor).clamp(0.0, 1.0)) as f32
        }
    }
}

/// Returns the color at `fraction` in `0..=1` of a vertical signed colorbar
/// (0 = top / positive full scale, 0.5 = zero, 1 = bottom / negative full scale).
pub fn colorbar_rgb(fraction: f32, scale: FieldColorScale) -> [u8; 3] {
    let f = fraction.clamp(0.0, 1.0) as f64;
    let signed = 1.0 - 2.0 * f; // +1 top .. -1 bottom
    if signed.abs() < 1.0e-9 {
        return [5, 8, 13];
    }
    let sign = if signed >= 0.0 { 1.0 } else { -1.0 };
    match scale {
        FieldColorScale::Linear { clamp } => {
            colormap_with_scale((sign * signed.abs() * f64::from(clamp)) as f32, scale)
        }
        FieldColorScale::Symlog {
            reference,
            floor_db,
        } => {
            if !reference.is_finite()
                || reference <= 0.0
                || !floor_db.is_finite()
                || floor_db <= 0.0
            {
                return [5, 8, 13];
            }
            let db = -f64::from(floor_db) * (1.0 - signed.abs());
            let value = sign * f64::from(reference) * 10.0_f64.powf(db / 20.0);
            colormap_with_scale(value as f32, scale)
        }
    }
}

fn sample_bilinear(values: &[f32], nx: usize, ny: usize, u: f32, v: f32) -> f32 {
    let u = u.clamp(0.0, (nx - 1) as f32);
    let v = v.clamp(0.0, (ny - 1) as f32);
    let x0 = u.floor() as usize;
    let y0 = v.floor() as usize;
    let x1 = (x0 + 1).min(nx - 1);
    let y1 = (y0 + 1).min(ny - 1);
    let fx = u - x0 as f32;
    let fy = v - y0 as f32;
    let v00 = values[y0 * nx + x0];
    let v10 = values[y0 * nx + x1];
    let v01 = values[y1 * nx + x0];
    let v11 = values[y1 * nx + x1];
    (v00 * (1.0 - fx) + v10 * fx) * (1.0 - fy) + (v01 * (1.0 - fx) + v11 * fx) * fy
}

/// Common frame caption metadata.
#[derive(Clone, Copy, Debug)]
pub struct FrameCaption<'a> {
    pub mode: &'a str,
    pub field: &'a str,
    pub scale: &'a str,
    pub step: u32,
    pub frame_index: usize,
    pub frame_count: usize,
    pub step_time_s: f64,
    pub grid_dims: [u32; 3],
}

fn time_label(seconds: f64) -> String {
    if seconds >= 1.0e-9 {
        format!("{:.3} NS", seconds * 1.0e9)
    } else if seconds >= 1.0e-12 {
        format!("{:.2} PS", seconds * 1.0e12)
    } else {
        format!("{:.2} FS", seconds * 1.0e15)
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_axis_ticks(
    canvas: &mut [u8],
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: [u8; 3],
) {
    for i in 1..5 {
        let tx = x + w * i / 5;
        let ty = y + h * i / 5;
        fill_rect(canvas, width, height, tx, y + h - 1, 1, 5, color);
        fill_rect(canvas, width, height, tx, y - 4, 1, 5, color);
        fill_rect(canvas, width, height, x, ty, 5, 1, color);
        fill_rect(canvas, width, height, x + w - 1, ty, 4, 1, color);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_colorbar(
    canvas: &mut [u8],
    width: u32,
    height: u32,
    bar_x: i32,
    bar_y: i32,
    bar_w: i32,
    bar_h: i32,
    scale: FieldColorScale,
    caption: &FrameCaption<'_>,
) {
    if bar_h < 16 {
        return;
    }
    let border = [78, 84, 98];
    let text_color = [176, 180, 188];
    let y0 = bar_y.max(0);
    let y1 = (bar_y + bar_h).min(height as i32);
    for py in y0..y1 {
        let fraction = if bar_h > 1 {
            (py - bar_y) as f32 / (bar_h - 1) as f32
        } else {
            0.0
        };
        let rgb = colorbar_rgb(fraction, scale);
        fill_rect(canvas, width, height, bar_x, py, bar_w, 1, rgb);
    }
    draw_frame_rect(
        canvas,
        width,
        height,
        bar_x - 1,
        bar_y - 1,
        bar_w + 2,
        bar_h + 2,
        border,
    );
    let top_label = match scale {
        FieldColorScale::Symlog { .. } => "+0 DB".to_owned(),
        FieldColorScale::Linear { .. } => "+MAX".to_owned(),
    };
    let bottom_label = match scale {
        FieldColorScale::Symlog { floor_db, .. } => format!("-{:.0} DB", floor_db),
        FieldColorScale::Linear { .. } => "-MAX".to_owned(),
    };
    let label_x = bar_x + bar_w + 5;
    draw_text(
        canvas,
        width,
        height,
        label_x,
        bar_y - 9,
        &top_label,
        text_color,
        1,
    );
    draw_text(
        canvas,
        width,
        height,
        label_x,
        bar_y + bar_h - 5,
        &bottom_label,
        text_color,
        1,
    );
    draw_text(
        canvas,
        width,
        height,
        label_x,
        bar_y + bar_h + 10,
        caption.field,
        [255, 176, 86],
        1,
    );
    draw_text(
        canvas,
        width,
        height,
        label_x,
        bar_y + bar_h + 21,
        "T",
        [70, 196, 255],
        1,
    );
}

/// Renders a 2D x-y field slice into an RGB image (width*height*3 bytes).
#[allow(clippy::too_many_arguments)]
pub fn render_2d_frame(
    grid: &Grid,
    values: &[f32],
    copper_mask: Option<&[bool]>,
    width: u32,
    height: u32,
    scale: FieldColorScale,
    caption: &FrameCaption<'_>,
) -> Result<Vec<u8>> {
    let nx = grid.nx as usize;
    let ny = grid.ny as usize;
    if values.len() != nx * ny {
        bail!("slice has {} values, expected {nx}x{ny}", values.len());
    }
    if let Some(mask) = copper_mask {
        if mask.len() != nx * ny {
            bail!("copper mask has {} cells, expected {nx}x{ny}", mask.len());
        }
    }
    let background = [7, 10, 16];
    let mut canvas = vec![0u8; (width * height * 3) as usize];
    for px in canvas.chunks_exact_mut(3) {
        px.copy_from_slice(&background);
    }

    let top = 34i32;
    let bottom = 36i32;
    let left = 24i32;
    let right = 78i32;
    let plot_w = (width as i32 - left - right).max(32);
    let plot_h = (height as i32 - top - bottom).max(32);
    let grid_aspect = nx as f64 / ny as f64;
    let plot_aspect = plot_w as f64 / plot_h as f64;
    let (draw_w, draw_h) = if plot_aspect > grid_aspect {
        let h = plot_h;
        let w = ((h as f64 * grid_aspect).round() as i32).max(1);
        (w, h)
    } else {
        let w = plot_w;
        let h = ((w as f64 / grid_aspect).round() as i32).max(1);
        (w, h)
    };
    let draw_x = left + (plot_w - draw_w) / 2;
    let draw_y = top + (plot_h - draw_h) / 2;

    for py in draw_y..draw_y + draw_h {
        let fy = (py - draw_y) as f32 / draw_h as f32;
        // Image top corresponds to +y (FDTD y-up coordinate).
        let gy = ny as f32 - 0.5 - fy * ny as f32;
        for px in draw_x..draw_x + draw_w {
            let fx = (px - draw_x) as f32 / draw_w as f32;
            let gx = fx * nx as f32 - 0.5;
            let value = sample_bilinear(values, nx, ny, gx, gy);
            let mut rgb = colormap_with_scale(value, scale);
            if let Some(mask) = copper_mask {
                let cx = gx.round().clamp(0.0, (nx - 1) as f32) as usize;
                let cy = gy.round().clamp(0.0, (ny - 1) as f32) as usize;
                if mask[cy * nx + cx] {
                    let copper = [214.0f32, 110.0, 42.0];
                    for c in 0..3 {
                        rgb[c] = (f32::from(rgb[c]) * 0.70 + copper[c] * 0.30).round() as u8;
                    }
                }
            }
            let idx = ((py as u32 * width + px as u32) * 3) as usize;
            canvas[idx..idx + 3].copy_from_slice(&rgb);
        }
    }

    let border = [58, 64, 78];
    draw_frame_rect(
        &mut canvas,
        width,
        height,
        draw_x - 1,
        draw_y - 1,
        draw_w + 2,
        draw_h + 2,
        border,
    );
    draw_axis_ticks(
        &mut canvas,
        width,
        height,
        draw_x,
        draw_y,
        draw_w,
        draw_h,
        [95, 102, 118],
    );

    let title = format!("COPPERWAVE 2D {} {}", caption.mode, caption.field);
    draw_text(
        &mut canvas,
        width,
        height,
        left,
        7,
        &title,
        [238, 233, 220],
        2,
    );
    let frame_text = format!(
        "FRAME {:03}/{:03}",
        caption.frame_index + 1,
        caption.frame_count
    );
    draw_text_right(
        &mut canvas,
        width,
        height,
        width as i32 - 12,
        9,
        &frame_text,
        [176, 180, 188],
        1,
    );

    let grid_text = format!(
        "GRID {}X{}X{}",
        caption.grid_dims[0], caption.grid_dims[1], caption.grid_dims[2]
    );
    draw_text(
        &mut canvas,
        width,
        height,
        left,
        height as i32 - 27,
        &grid_text,
        [130, 136, 148],
        1,
    );
    let time_text = format!(
        "STEP {:04}  T={}",
        caption.step,
        time_label(caption.step_time_s)
    );
    draw_text(
        &mut canvas,
        width,
        height,
        left + 118,
        height as i32 - 27,
        &time_text,
        [238, 233, 220],
        1,
    );
    let scale_text = format!("SCALE {}", caption.scale);
    draw_text(
        &mut canvas,
        width,
        height,
        left,
        height as i32 - 14,
        &scale_text,
        [176, 180, 188],
        1,
    );

    let bar_x = width as i32 - 58;
    let bar_w = 12;
    let bar_h = (plot_h - 70).clamp(50, 220);
    let bar_y = top + (plot_h - bar_h) / 2 - 4;
    draw_colorbar(
        &mut canvas,
        width,
        height,
        bar_x,
        bar_y,
        bar_w,
        bar_h,
        scale,
        caption,
    );
    Ok(canvas)
}

/// Renders 3D orthographic multi-slice planes into an RGB image.
#[allow(clippy::too_many_arguments)]
pub fn render_3d_frame(
    grid: &Grid,
    planes: &[Vec<f32>],
    plane_z: &[u32],
    copper_mask: Option<&[bool]>,
    width: u32,
    height: u32,
    scale: FieldColorScale,
    caption: &FrameCaption<'_>,
) -> Result<Vec<u8>> {
    let nx = grid.nx as usize;
    let ny = grid.ny as usize;
    if planes.is_empty() || planes.len() != plane_z.len() {
        bail!("3D render needs one slice value buffer per z plane");
    }
    for plane in planes {
        if plane.len() != nx * ny {
            bail!("3D plane has {} values, expected {nx}x{ny}", plane.len());
        }
    }
    if let Some(mask) = copper_mask {
        if mask.len() != nx * ny {
            bail!("copper mask has {} cells, expected {nx}x{ny}", mask.len());
        }
    }
    let background = [6, 9, 15];
    let mut canvas = vec![0u8; (width * height * 3) as usize];
    for px in canvas.chunks_exact_mut(3) {
        px.copy_from_slice(&background);
    }

    let top_margin = 34.0f64;
    let bottom_margin = 34.0f64;
    let usable_h = (height as f64 - top_margin - bottom_margin).max(64.0);
    let usable_w = (width as f64 - 150.0).max(64.0); // leave right margin for colorbar/labels
    let max_dim = nx.max(ny) as f64;
    let scale_x = nx as f64 / max_dim;
    let scale_y = ny as f64 / max_dim;
    let half_w = scale_x * 0.5;
    let half_h = scale_y * 0.5;
    let base = half_w + half_h;
    let spacing_factor = 0.22;
    let s_by_w = usable_w / (1.732_050_8 * base);
    let s_by_h = usable_h / (base + 2.0 * spacing_factor);
    let s = s_by_w.min(s_by_h).max(8.0);
    let a = 0.866_025_4 * s;
    let b = 0.5 * s;
    let spacing = s * spacing_factor;
    let cx = (width as f64 - 116.0) * 0.5;
    let cy0 = top_margin + usable_h * 0.5 + 2.0;
    let n_planes = planes.len();
    let copper_on_top = copper_mask;

    // Faint vertical corner guides connecting the lowest and highest planes.
    let z_half = (n_planes as f64 - 1.0) * 0.5;
    for &(u, v) in &[
        (-half_w, -half_h),
        (half_w, -half_h),
        (half_w, half_h),
        (-half_w, half_h),
    ] {
        let x_screen = cx + (u - v) * a;
        let y_bottom = cy0 + z_half * spacing + (u + v) * b;
        let y_top = cy0 - z_half * spacing + (u + v) * b;
        draw_line(
            &mut canvas,
            width,
            height,
            x_screen.round() as i32,
            y_bottom.round() as i32,
            x_screen.round() as i32,
            y_top.round() as i32,
            [34, 42, 56],
        );
    }

    for (plane_index, plane_values) in planes.iter().enumerate() {
        let z_offset = (plane_index as f64 - z_half) * spacing;
        let cy = cy0 - z_offset;
        let corners = [
            (-half_w, -half_h),
            (half_w, -half_h),
            (half_w, half_h),
            (-half_w, half_h),
        ];
        let projected: Vec<(f64, f64)> = corners
            .iter()
            .map(|&(u, v)| (cx + (u - v) * a, cy + (u + v) * b))
            .collect();
        let min_x = projected
            .iter()
            .map(|p| p.0)
            .fold(f64::INFINITY, f64::min)
            .floor() as i32;
        let max_x = projected
            .iter()
            .map(|p| p.0)
            .fold(f64::NEG_INFINITY, f64::max)
            .ceil() as i32;
        let min_y = projected
            .iter()
            .map(|p| p.1)
            .fold(f64::INFINITY, f64::min)
            .floor() as i32;
        let max_y = projected
            .iter()
            .map(|p| p.1)
            .fold(f64::NEG_INFINITY, f64::max)
            .ceil() as i32;
        let plane_depth = if n_planes == 1 {
            1.0
        } else {
            0.60 + 0.40 * plane_index as f32 / (n_planes - 1) as f32
        };
        let use_copper = copper_on_top.filter(|_| plane_index + 1 == n_planes);
        for py in min_y.max(0)..=max_y.min(height as i32 - 1) {
            let dy = py as f64 - cy;
            for px in min_x.max(0)..=max_x.min(width as i32 - 1) {
                let dx = px as f64 - cx;
                let u = 0.5 * (dx / a + dy / b);
                let v = 0.5 * (dy / b - dx / a);
                if u.abs() > half_w || v.abs() > half_h {
                    continue;
                }
                let gx = (u / half_w * 0.5 + 0.5) * (nx - 1) as f64;
                let gy = (v / half_h * 0.5 + 0.5) * (ny - 1) as f64;
                let value = sample_bilinear(plane_values, nx, ny, gx as f32, gy as f32);
                let intensity = scale_intensity(value, scale);
                let idx = ((py as u32 * width + px as u32) * 3) as usize;
                // Faint sheet tint so the plane geometry is visible even at zero field.
                let tint_alpha = 0.18 * plane_depth;
                for c in 0..3 {
                    let tint = [9.0f32, 13.0, 21.0][c];
                    canvas[idx + c] = (f32::from(canvas[idx + c]) * (1.0 - tint_alpha)
                        + tint * tint_alpha)
                        .round() as u8;
                }
                if intensity > 0.004 {
                    let mut rgb = colormap_with_scale(value, scale);
                    if let Some(mask) = use_copper {
                        let mx = gx.round().clamp(0.0, (nx - 1) as f64) as usize;
                        let my = gy.round().clamp(0.0, (ny - 1) as f64) as usize;
                        if mask[my * nx + mx] {
                            let copper = [214.0f32, 110.0, 42.0];
                            for c in 0..3 {
                                rgb[c] =
                                    (f32::from(rgb[c]) * 0.68 + copper[c] * 0.32).round() as u8;
                            }
                        }
                    }
                    let alpha =
                        ((0.16 + 0.84 * intensity.powf(0.55)) * plane_depth).clamp(0.0, 0.97);
                    for c in 0..3 {
                        canvas[idx + c] = (f32::from(canvas[idx + c]) * (1.0 - alpha)
                            + f32::from(rgb[c]) * alpha)
                            .round() as u8;
                    }
                }
            }
        }
        let edge_color = if plane_index + 1 == n_planes {
            [128, 136, 154]
        } else {
            [62, 72, 92]
        };
        for edge in 0..4 {
            let (x0, y0) = projected[edge];
            let (x1, y1) = projected[(edge + 1) % 4];
            draw_line(
                &mut canvas,
                width,
                height,
                x0.round() as i32,
                y0.round() as i32,
                x1.round() as i32,
                y1.round() as i32,
                edge_color,
            );
        }
        if let Some(z) = plane_z.get(plane_index) {
            let (label_x, label_y) = projected[1];
            let label = format!("Z={}", z);
            draw_text(
                &mut canvas,
                width,
                height,
                label_x.round() as i32 + 5,
                label_y.round() as i32 - 3,
                &label,
                [142, 150, 166],
                1,
            );
        }
    }

    let title = format!("COPPERWAVE 3D {} {}", caption.mode, caption.field);
    draw_text(
        &mut canvas,
        width,
        height,
        24,
        7,
        &title,
        [238, 233, 220],
        2,
    );
    let frame_text = format!(
        "FRAME {:03}/{:03}",
        caption.frame_index + 1,
        caption.frame_count
    );
    draw_text_right(
        &mut canvas,
        width,
        height,
        width as i32 - 12,
        9,
        &frame_text,
        [176, 180, 188],
        1,
    );
    let grid_text = format!(
        "GRID {}X{}X{}",
        caption.grid_dims[0], caption.grid_dims[1], caption.grid_dims[2]
    );
    draw_text(
        &mut canvas,
        width,
        height,
        24,
        height as i32 - 26,
        &grid_text,
        [130, 136, 148],
        1,
    );
    let time_text = format!(
        "STEP {:04}  T={}",
        caption.step,
        time_label(caption.step_time_s)
    );
    draw_text(
        &mut canvas,
        width,
        height,
        144,
        height as i32 - 26,
        &time_text,
        [238, 233, 220],
        1,
    );
    let scale_text = format!("SCALE {}", caption.scale);
    draw_text(
        &mut canvas,
        width,
        height,
        24,
        height as i32 - 13,
        &scale_text,
        [176, 180, 188],
        1,
    );

    let bar_x = width as i32 - 58;
    let bar_w = 12;
    let bar_h = (height as i32 - 150).clamp(60, 240);
    let bar_y = 56;
    draw_colorbar(
        &mut canvas,
        width,
        height,
        bar_x,
        bar_y,
        bar_w,
        bar_h,
        scale,
        caption,
    );
    Ok(canvas)
}

/// Writes a binary P6 PPM image.
pub fn write_ppm(path: &Path, width: u32, height: u32, rgb: &[u8]) -> Result<()> {
    if rgb.len() != (width as usize) * (height as usize) * 3 {
        bail!(
            "PPM buffer has {} bytes, expected {}",
            rgb.len(),
            width * height * 3
        );
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let file =
        File::create(path).with_context(|| format!("failed to create {}", path.display()))?;
    let mut writer = BufWriter::new(file);
    write!(writer, "P6\n{} {}\n255\n", width, height)?;
    writer.write_all(rgb)?;
    writer.flush()?;
    Ok(())
}

/// Writes an 8-bit RGB PNG image.
pub fn write_png(path: &Path, width: u32, height: u32, rgb: &[u8]) -> Result<()> {
    if rgb.len() != (width as usize) * (height as usize) * 3 {
        bail!(
            "PNG buffer has {} bytes, expected {}",
            rgb.len(),
            width * height * 3
        );
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let file =
        File::create(path).with_context(|| format!("failed to create {}", path.display()))?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header()?;
    png_writer.write_image_data(rgb)?;
    Ok(())
}

/// Number of intensity levels per sign in the fixed GIF palette. 8 levels on
/// each side (16 colors total) keeps the 640x640 looping GIF comfortably
/// inside the 2.5 MB website budget while preserving the copper/cyan look.
pub const GIF_PALETTE_LEVELS: usize = 8;

/// Fixed copper/cyan palette used by the looping GIF encoder (levels negative
/// followed by levels positive; 16 colors total).
pub fn build_gif_palette() -> Vec<u8> {
    let levels = GIF_PALETTE_LEVELS;
    let mut palette = vec![0u8; levels * 2 * 3];
    let linear = FieldColorScale::Linear { clamp: 1.0 };
    for i in 0..levels {
        let v = -(i as f32 / (levels - 1) as f32);
        let rgb = colormap_with_scale(v, linear);
        palette[i * 3..i * 3 + 3].copy_from_slice(&rgb);
    }
    for i in 0..levels {
        let v = i as f32 / (levels - 1) as f32;
        let rgb = colormap_with_scale(v, linear);
        let offset = (levels + i) * 3;
        palette[offset..offset + 3].copy_from_slice(&rgb);
    }
    palette
}

/// Precomputed nearest-palette lookup for 5-bit-per-channel RGB colors.
pub fn build_gif_lookups(palette: &[u8]) -> Vec<u8> {
    let mut lookup = vec![0u8; 32 * 32 * 32];
    let color_count = palette.len() / 3;
    for r5 in 0..32u32 {
        for g5 in 0..32u32 {
            for b5 in 0..32u32 {
                let r = (r5 * 8 + 4) as i32;
                let g = (g5 * 8 + 4) as i32;
                let b = (b5 * 8 + 4) as i32;
                let mut best = 0usize;
                let mut best_dist = i32::MAX;
                for index in 0..color_count {
                    let dr = r - i32::from(palette[index * 3]);
                    let dg = g - i32::from(palette[index * 3 + 1]);
                    let db = b - i32::from(palette[index * 3 + 2]);
                    let dist = dr * dr + dg * dg + db * db;
                    if dist < best_dist {
                        best_dist = dist;
                        best = index;
                    }
                }
                let key = ((r5 << 10) | (g5 << 5) | b5) as usize;
                lookup[key] = best as u8;
            }
        }
    }
    lookup
}

/// Looping animated GIF writer with a fixed global palette.
pub struct GifLoopWriter {
    encoder: gif::Encoder<BufWriter<File>>,
    width: u16,
    height: u16,
    delay_cs: u16,
    palette: Vec<u8>,
    lookup: Vec<u8>,
    frames_written: usize,
}

impl GifLoopWriter {
    pub fn create(path: &Path, width: u32, height: u32, fps: u32) -> Result<Self> {
        if width == 0 || height == 0 || width > u16::MAX as u32 || height > u16::MAX as u32 {
            bail!("GIF dimensions {width}x{height} are outside the supported range");
        }
        if fps == 0 || fps > 120 {
            bail!("GIF fps must lie in 1..=120, got {fps}");
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let file =
            File::create(path).with_context(|| format!("failed to create {}", path.display()))?;
        let palette = build_gif_palette();
        let lookup = build_gif_lookups(&palette);
        let mut encoder =
            gif::Encoder::new(BufWriter::new(file), width as u16, height as u16, &palette)
                .context("failed to initialize GIF encoder")?;
        encoder.set_repeat(gif::Repeat::Infinite)?;
        let delay_cs = ((100.0 / f64::from(fps)).round() as u32).clamp(1, 65_535) as u16;
        Ok(Self {
            encoder,
            width: width as u16,
            height: height as u16,
            delay_cs,
            palette,
            lookup,
            frames_written: 0,
        })
    }

    #[allow(clippy::field_reassign_with_default)]
    pub fn write_frame(&mut self, rgb: &[u8]) -> Result<()> {
        let expected = usize::from(self.width) * usize::from(self.height) * 3;
        if rgb.len() != expected {
            bail!("GIF frame has {} bytes, expected {expected}", rgb.len());
        }
        let pixel_count = usize::from(self.width) * usize::from(self.height);
        let mut indices = Vec::with_capacity(pixel_count);
        for pixel in rgb.chunks_exact(3) {
            let key = (usize::from(pixel[0] >> 3) << 10)
                | (usize::from(pixel[1] >> 3) << 5)
                | usize::from(pixel[2] >> 3);
            indices.push(self.lookup[key]);
        }
        let mut frame = gif::Frame::default();
        frame.width = self.width;
        frame.height = self.height;
        frame.delay = self.delay_cs;
        frame.dispose = gif::DisposalMethod::Keep;
        frame.buffer = Cow::Owned(indices);
        self.encoder
            .write_frame(&frame)
            .context("failed to encode GIF frame")?;
        self.frames_written += 1;
        Ok(())
    }

    pub fn frames_written(&self) -> usize {
        self.frames_written
    }

    pub fn palette(&self) -> &[u8] {
        &self.palette
    }
}

/// Locates an ffmpeg executable from an explicit path, environment, PATH or
/// common tool-bundle locations.
pub fn find_ffmpeg(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit {
        if path.is_file() {
            return Some(path.to_path_buf());
        }
    }
    for key in ["COPPERWAVE_FFMPEG", "FFMPEG"] {
        if let Some(value) = std::env::var_os(key) {
            let path = PathBuf::from(value);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&paths) {
            for name in ["ffmpeg.exe", "ffmpeg"] {
                let candidate = directory.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    let candidates = [
        PathBuf::from("F:/CopperWaveTools1/ffmpeg/bin/ffmpeg.exe"),
        PathBuf::from("F:/CopperWaveTools1/ffmpeg.exe"),
        PathBuf::from("F:/HannahLLMProject/tools/ffmpeg/ffmpeg.exe"),
        PathBuf::from("C:/ffmpeg/bin/ffmpeg.exe"),
        PathBuf::from("/usr/bin/ffmpeg"),
        PathBuf::from("/usr/local/bin/ffmpeg"),
        PathBuf::from("/opt/homebrew/bin/ffmpeg"),
    ];
    candidates.into_iter().find(|path| path.is_file())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoCodec {
    Vp9Webm,
    H264Mp4,
}

#[derive(Clone, Debug)]
pub struct VideoEncodeReport {
    pub codec: VideoCodec,
    pub path: PathBuf,
    pub bytes: u64,
    pub crf: u32,
    pub attempts: usize,
    pub command: Vec<String>,
}

fn ffmpeg_args(
    codec: VideoCodec,
    fps: u32,
    input_pattern: &Path,
    output: &Path,
    crf: u32,
) -> Vec<String> {
    let mut args = vec![
        "-y".to_owned(),
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
        "-framerate".to_owned(),
        fps.to_string(),
        "-start_number".to_owned(),
        "0".to_owned(),
        "-i".to_owned(),
        input_pattern.to_string_lossy().into_owned(),
    ];
    match codec {
        VideoCodec::Vp9Webm => args.extend(
            [
                "-c:v",
                "libvpx-vp9",
                "-b:v",
                "0",
                "-crf",
                &crf.to_string(),
                "-pix_fmt",
                "yuv420p",
                "-row-mt",
                "1",
                "-deadline",
                "good",
                "-cpu-used",
                "2",
                "-auto-alt-ref",
                "0",
                "-an",
            ]
            .into_iter()
            .map(str::to_owned),
        ),
        VideoCodec::H264Mp4 => args.extend(
            [
                "-c:v",
                "libx264",
                "-preset",
                "slow",
                "-crf",
                &crf.to_string(),
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "+faststart",
                "-an",
            ]
            .into_iter()
            .map(str::to_owned),
        ),
    }
    args.push(output.to_string_lossy().into_owned());
    args
}

/// Encodes a PPM frame sequence to VP9/WebM or H.264/MP4 via ffmpeg, retrying
/// with a higher CRF until the file fits `max_bytes`.
pub fn encode_video_ffmpeg(
    ffmpeg: &Path,
    codec: VideoCodec,
    fps: u32,
    input_pattern: &Path,
    output: &Path,
    max_bytes: u64,
    crf_ladder: &[u32],
) -> Result<VideoEncodeReport> {
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut last_report: Option<VideoEncodeReport> = None;
    for (attempt_index, &crf) in crf_ladder.iter().enumerate() {
        let attempts = attempt_index + 1;
        let args = ffmpeg_args(codec, fps, input_pattern, output, crf);
        let status = Command::new(ffmpeg)
            .args(&args)
            .status()
            .with_context(|| format!("failed to launch {}", ffmpeg.display()))?;
        if !status.success() {
            bail!(
                "ffmpeg exited with {status} while encoding {}",
                output.display()
            );
        }
        let bytes = std::fs::metadata(output).map(|m| m.len()).unwrap_or(0);
        let mut full_command = vec![ffmpeg.to_string_lossy().into_owned()];
        full_command.extend(args);
        let report = VideoEncodeReport {
            codec,
            path: output.to_path_buf(),
            bytes,
            crf,
            attempts,
            command: full_command,
        };
        let fits = bytes <= max_bytes;
        last_report = Some(report);
        if fits {
            break;
        }
    }
    last_report.ok_or_else(|| anyhow::anyhow!("no CRF values supplied for ffmpeg encoding"))
}

/// Builds a ready-to-run ffmpeg command string for a PPM sequence.
pub fn ffmpeg_ready_command(
    ffmpeg: &Path,
    codec: VideoCodec,
    fps: u32,
    pattern: &Path,
    output: &Path,
) -> String {
    let crf = match codec {
        VideoCodec::Vp9Webm => 36,
        VideoCodec::H264Mp4 => 24,
    };
    format!(
        "\"{}\" {}",
        ffmpeg.display(),
        ffmpeg_args(codec, fps, pattern, output, crf).join(" ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn solid_frame(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for _ in 0..(width * height) {
            rgb.extend_from_slice(&color);
        }
        rgb
    }

    #[test]
    fn bitmap_font_draws_visible_text_and_widths() {
        let mut canvas = vec![0u8; 64 * 16 * 3];
        draw_text(&mut canvas, 64, 16, 2, 2, "EZ 2.4", [255, 255, 255], 1);
        assert!(text_width("EZ 2.4", 1) > 20);
        assert!(canvas.iter().any(|&v| v > 0));
        let dark = vec![0u8; 64 * 16 * 3];
        draw_text(&mut dark.clone(), 64, 16, 100, 100, "A", [255, 255, 255], 1);
        assert!(
            dark.iter().all(|&v| v == 0),
            "out-of-bounds text must be clipped"
        );
    }

    #[test]
    fn symlog_colormap_keeps_weak_waves_visible_and_signs_distinct() {
        let scale = FieldColorScale::Symlog {
            reference: 1.0,
            floor_db: 40.0,
        };
        let zero = colormap_with_scale(0.0, scale);
        assert_eq!(zero, [5, 8, 13]);
        let weak_pos = colormap_with_scale(10.0_f32.powf(-30.0 / 20.0), scale);
        let weak_neg = colormap_with_scale(-10.0_f32.powf(-30.0 / 20.0), scale);
        assert!(weak_pos[0] > zero[0]);
        assert!(weak_neg[2] > zero[2]);
        let mid_pos = colormap_with_scale(0.1, scale);
        assert!(mid_pos[0] > weak_pos[0]);
        assert!(scale_intensity(0.1, scale) > scale_intensity(0.0316, scale));
        assert_eq!(colorbar_rgb(0.5, scale), [5, 8, 13]);
    }

    #[test]
    fn render_2d_frame_has_exact_dimensions_and_is_deterministic() {
        let grid = Grid::new(16, 12, 6).unwrap();
        let mut values = vec![0.0f32; 16 * 12];
        for y in 0..12 {
            for x in 0..16 {
                let fx = x as f32 - 8.0;
                let fy = y as f32 - 6.0;
                values[y * 16 + x] = (-(fx * fx + fy * fy) / 18.0).exp() * (fx * 0.5).sin();
            }
        }
        let mut mask = vec![false; 16 * 12];
        mask[3 * 16 + 4] = true;
        let scale = FieldColorScale::Symlog {
            reference: 1.0,
            floor_db: 40.0,
        };
        let caption = FrameCaption {
            mode: "SLICE",
            field: "EZ",
            scale: "SYMLOG -40..0 DB",
            step: 12,
            frame_index: 2,
            frame_count: 10,
            step_time_s: 22.0e-12,
            grid_dims: grid.dims(),
        };
        let a = render_2d_frame(&grid, &values, Some(&mask), 320, 240, scale, &caption).unwrap();
        let b = render_2d_frame(&grid, &values, Some(&mask), 320, 240, scale, &caption).unwrap();
        assert_eq!(a.len(), 320 * 240 * 3);
        assert_eq!(a, b, "CPU frame rendering must be deterministic");
        let base = [7u8, 10, 16];
        assert!(
            a.chunks_exact(3).any(|p| p != base),
            "frame must contain drawn content"
        );

        let linear = FieldColorScale::Linear { clamp: 0.5 };
        let caption_linear = FrameCaption {
            scale: "LINEAR CLAMP 0.5",
            ..caption
        };
        let c = render_2d_frame(&grid, &values, None, 320, 240, linear, &caption_linear).unwrap();
        assert_eq!(c.len(), 320 * 240 * 3);
        assert_ne!(a, c);
    }

    #[test]
    fn render_3d_frame_has_requested_dimensions_and_is_deterministic() {
        let grid = Grid::new(16, 12, 8).unwrap();
        let mut plane = vec![0.0f32; 16 * 12];
        for y in 0..12 {
            for x in 0..16 {
                plane[y * 16 + x] = ((x as f32 * 0.4).sin() * (y as f32 * 0.3).cos()).abs();
            }
        }
        let planes = vec![plane.clone(), plane.clone(), plane];
        let scale = FieldColorScale::Symlog {
            reference: 1.0,
            floor_db: 40.0,
        };
        let caption = FrameCaption {
            mode: "MULTI-SLICE",
            field: "EZ",
            scale: "SYMLOG -40..0 DB",
            step: 24,
            frame_index: 3,
            frame_count: 12,
            step_time_s: 44.0e-12,
            grid_dims: grid.dims(),
        };
        let a =
            render_3d_frame(&grid, &planes, &[2, 4, 6], None, 480, 300, scale, &caption).unwrap();
        let b =
            render_3d_frame(&grid, &planes, &[2, 4, 6], None, 480, 300, scale, &caption).unwrap();
        assert_eq!(a.len(), 480 * 300 * 3);
        assert_eq!(a, b);
        let bg = [6u8, 9, 15];
        assert!(a.chunks_exact(3).any(|p| p != bg));
        assert!(
            render_3d_frame(
                &grid,
                &planes[..1],
                &[2, 4],
                None,
                480,
                300,
                scale,
                &caption
            )
            .is_err()
        );
    }

    #[test]
    fn gif_writer_has_header_infinite_loop_metadata_frames_and_global_palette() {
        let dir = std::env::temp_dir().join(format!("copperwave-gif-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loop.gif");
        let width = 32u32;
        let height = 24u32;
        let mut writer = GifLoopWriter::create(&path, width, height, 30).unwrap();
        assert_eq!(writer.palette().len(), GIF_PALETTE_LEVELS * 2 * 3);
        let first = solid_frame(width, height, [220, 120, 40]);
        let second = solid_frame(width, height, [60, 190, 250]);
        writer.write_frame(&first).unwrap();
        writer.write_frame(&second).unwrap();
        assert_eq!(writer.frames_written(), 2);
        drop(writer);

        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..6], b"GIF89a");
        let netscape = bytes
            .windows(11)
            .position(|w| w == b"NETSCAPE2.0")
            .expect("GIF must carry NETSCAPE2.0 loop extension");
        assert_eq!(bytes[netscape + 13], 0, "loop count 0 means loop forever");
        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::Indexed);
        let mut decoder = options.read_info(Cursor::new(&bytes)).unwrap();
        let mut frames = 0usize;
        let mut delays = Vec::new();
        while let Some(frame) = decoder.read_next_frame().unwrap() {
            frames += 1;
            delays.push(frame.delay);
            assert_eq!(
                (u32::from(frame.width), u32::from(frame.height)),
                (width, height)
            );
        }
        assert_eq!(frames, 2);
        assert_eq!(delays, vec![3, 3]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ppm_and_png_files_have_valid_signatures_and_payloads() {
        let dir =
            std::env::temp_dir().join(format!("copperwave-image-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let rgb = solid_frame(8, 6, [12, 34, 56]);
        let ppm_path = dir.join("frame.ppm");
        write_ppm(&ppm_path, 8, 6, &rgb).unwrap();
        let ppm = std::fs::read(&ppm_path).unwrap();
        assert!(ppm.starts_with(b"P6\n8 6\n255\n"));
        assert_eq!(ppm.len(), b"P6\n8 6\n255\n".len() + rgb.len());
        let png_path = dir.join("poster.png");
        write_png(&png_path, 8, 6, &rgb).unwrap();
        let png = std::fs::read(&png_path).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let decoder = png::Decoder::new(Cursor::new(&png));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (8, 6));
        assert_eq!(&buf[..rgb.len()], &rgb[..]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
