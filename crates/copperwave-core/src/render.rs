//! Mid-plane field extraction and dependency-free PPM rendering.
//!
//! The PPM (P6 binary) output needs no image crates and can be converted to
//! PNG or WebM by Stage 5's frame exporter. The diverging colormap maps
//! positive Ez to copper/amber, negative Ez to electric cyan, and zero to a
//! near-black blue.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::error::CoreError;
use crate::grid::Grid;

/// Summary statistics for one extracted 2D field slice.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliceStats {
    /// Slice width in cells.
    pub width: usize,
    /// Slice height in cells.
    pub height: usize,
    /// Most negative value.
    pub min: f32,
    /// Most positive value.
    pub max: f32,
    /// Largest absolute value (used as the colormap normalization).
    pub max_abs: f32,
    /// Root-mean-square amplitude.
    pub rms: f32,
}

/// Extracts the Ez plane at `slice_z` from a padded field buffer.
///
/// The returned values are row-major with `y = 0` at the bottom and
/// `x = 0` at the left, matching the physical grid coordinates.
pub fn extract_ez_slice(
    grid: &Grid,
    padded_ez: &[f32],
    slice_z: u32,
) -> Result<(Vec<f32>, SliceStats), CoreError> {
    if slice_z >= grid.nz {
        return Err(CoreError::InvalidSlice {
            slice_z,
            nz: grid.nz,
        });
    }
    let expected = grid.padded_cells() as usize;
    if padded_ez.len() != expected {
        return Err(CoreError::BufferSize {
            expected,
            actual: padded_ez.len(),
        });
    }

    let width = grid.nx as usize;
    let height = grid.ny as usize;
    let mut values = Vec::with_capacity(width * height);

    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    let mut max_abs = 0.0f32;
    let mut sum_sq = 0.0f64;

    for y in 0..grid.ny {
        for x in 0..grid.nx {
            let index = grid.field_index(x, y, slice_z);
            let value = padded_ez[index];
            if !value.is_finite() {
                return Err(CoreError::NonFiniteField { index, value });
            }
            min = min.min(value);
            max = max.max(value);
            max_abs = max_abs.max(value.abs());
            sum_sq += f64::from(value) * f64::from(value);
            values.push(value);
        }
    }

    let rms = (sum_sq / values.len() as f64).sqrt() as f32;
    Ok((
        values,
        SliceStats {
            width,
            height,
            min,
            max,
            max_abs,
            rms,
        },
    ))
}

/// Extracts the mid-plane (`k = nz / 2`) Ez slice and writes it as a binary PPM.
///
/// Returns the slice statistics for diagnostic printing. Rows are written
/// top-to-bottom with `+y` pointing upward in the rendered image.
pub fn write_ez_midplane_ppm(
    path: &Path,
    grid: &Grid,
    padded_ez: &[f32],
) -> Result<SliceStats, CoreError> {
    let slice_z = grid.nz / 2;
    let (values, stats) = extract_ez_slice(grid, padded_ez, slice_z)?;

    let mut ppm = Vec::with_capacity(stats.width * stats.height * 3);
    for row in (0..stats.height).rev() {
        for col in 0..stats.width {
            let value = values[row * stats.width + col];
            ppm.extend_from_slice(&colormap(value, stats.max_abs));
        }
    }

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let file = File::create(path)?;
    let mut writer = BufWriter::new(file);
    write!(writer, "P6\n{} {}\n255\n", stats.width, stats.height)?;
    writer.write_all(&ppm)?;
    writer.flush()?;
    Ok(stats)
}

/// Color scaling mode for Stage 5 wave renders.
///
/// `Symlog` applies a signed logarithmic/dB mapping clamped to a fixed floor
/// relative to a global reference amplitude, keeping weak outgoing ripples
/// vivid even when a hot source cell is present. `Linear` clamps the linear
/// amplitude to a fixed threshold before feeding the diverging colormap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FieldColorScale {
    /// Signed dB mapping from `-floor_db` (background) to `0 dB` (full color)
    /// relative to `reference`. `floor_db` must be positive (default 40 dB).
    Symlog { reference: f32, floor_db: f32 },
    /// Linear amplitude normalized by the fixed positive `clamp` value.
    Linear { clamp: f32 },
}

/// Maps a signed field value through a [`FieldColorScale`] onto the copper/
/// cyan diverging colormap. The background/zero color is `[5, 8, 13]`.
pub fn colormap_with_scale(value: f32, scale: FieldColorScale) -> [u8; 3] {
    const BASE: [u8; 3] = [5, 8, 13];
    if !value.is_finite() {
        return BASE;
    }
    match scale {
        FieldColorScale::Linear { clamp } => {
            if !clamp.is_finite() || clamp <= 0.0 {
                return BASE;
            }
            colormap(value, clamp)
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
                return BASE;
            }
            let magnitude = f64::from(value.abs() / reference);
            if magnitude <= 0.0 {
                return BASE;
            }
            let db = 20.0 * magnitude.max(1.0e-12).log10();
            let floor = f64::from(floor_db);
            let normalized_db = ((db + floor) / floor).clamp(0.0, 1.0);
            if normalized_db <= 0.0 {
                return BASE;
            }
            let signed = if value >= 0.0 {
                normalized_db
            } else {
                -normalized_db
            };
            diverging_rgb(signed as f32)
        }
    }
}

/// Shared copper/cyan diverging palette used by both `colormap` and
/// `colormap_with_scale`.
fn diverging_rgb(signed_intensity: f32) -> [u8; 3] {
    const BASE: [f64; 3] = [5.0, 8.0, 13.0];
    const POSITIVE: [f64; 3] = [255.0, 176.0, 86.0];
    const NEGATIVE: [f64; 3] = [70.0, 196.0, 255.0];
    let normalized = f64::from(signed_intensity).clamp(-1.0, 1.0);
    let magnitude = normalized.abs().powf(0.62);
    let rgb = if normalized >= 0.0 {
        [
            BASE[0] + (POSITIVE[0] - BASE[0]) * magnitude.powf(0.80),
            BASE[1] + (POSITIVE[1] - BASE[1]) * magnitude.powf(1.35),
            BASE[2] + (POSITIVE[2] - BASE[2]) * magnitude.powf(2.30),
        ]
    } else {
        [
            BASE[0] + (NEGATIVE[0] - BASE[0]) * magnitude.powf(2.20),
            BASE[1] + (NEGATIVE[1] - BASE[1]) * magnitude.powf(1.30),
            BASE[2] + (NEGATIVE[2] - BASE[2]) * magnitude.powf(0.80),
        ]
    };
    [
        rgb[0].round().clamp(0.0, 255.0) as u8,
        rgb[1].round().clamp(0.0, 255.0) as u8,
        rgb[2].round().clamp(0.0, 255.0) as u8,
    ]
}

/// Maps a signed field value to an RGB triple using a signed-power diverging
/// colormap normalized by `max_abs`.
pub fn colormap(value: f32, max_abs: f32) -> [u8; 3] {
    if !value.is_finite() || max_abs <= 0.0 || !max_abs.is_finite() {
        return [5, 8, 13];
    }
    diverging_rgb(value / max_abs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_field(grid: &Grid) -> Vec<f32> {
        let mut field = vec![0.0f32; grid.padded_cells() as usize];
        for z in 0..grid.nz {
            for y in 0..grid.ny {
                for x in 0..grid.nx {
                    let fx = x as f32 - grid.nx as f32 * 0.5;
                    let fy = y as f32 - grid.ny as f32 * 0.5;
                    let fz = z as f32 - grid.nz as f32 * 0.5;
                    let value = (fx * 0.25).sin() * (-(fx * fx + fy * fy + fz * fz) / 64.0).exp();
                    field[grid.field_index(x, y, z)] = value;
                }
            }
        }
        field
    }

    #[test]
    fn extraction_picks_requested_plane_and_statistics() {
        let grid = Grid::new(16, 12, 8).unwrap();
        let field = synthetic_field(&grid);
        let (slice, stats) = extract_ez_slice(&grid, &field, 4).unwrap();
        assert_eq!(slice.len(), 16 * 12);
        assert_eq!((stats.width, stats.height), (16, 12));
        let expected_center = field[grid.field_index(8, 6, 4)];
        assert_eq!(slice[6 * 16 + 8], expected_center);
        assert!(stats.max_abs > 0.0);
        assert!(stats.min <= stats.max);
        assert!(stats.rms > 0.0);

        let (_, again) = extract_ez_slice(&grid, &field, 4).unwrap();
        assert_eq!(stats, again);
    }

    #[test]
    fn ppm_header_payload_and_orientation_are_correct() {
        let grid = Grid::new(8, 6, 4).unwrap();
        let mut field = vec![0.0f32; grid.padded_cells() as usize];
        let z = grid.nz / 2;
        field[grid.field_index(1, 0, z)] = 1.0; // bottom-left area: positive
        field[grid.field_index(6, 5, z)] = -1.0; // top-right area: negative

        let dir = std::env::temp_dir().join("copperwave-render-test");
        let path = dir.join("slice.ppm");
        let stats = write_ez_midplane_ppm(&path, &grid, &field).unwrap();
        assert_eq!((stats.width, stats.height), (8, 6));

        let bytes = std::fs::read(&path).unwrap();
        let header = b"P6\n8 6\n255\n";
        assert_eq!(&bytes[..header.len()], header);
        let pixels = &bytes[header.len()..];
        assert_eq!(pixels.len(), 8 * 6 * 3);

        // PPM row 0 is the top of the image, which corresponds to y = 5.
        let top_right = &pixels[6 * 3..6 * 3 + 3];
        let bottom_left = &pixels[(5 * 8 + 1) * 3..(5 * 8 + 1) * 3 + 3];
        assert!(
            top_right[2] > top_right[0],
            "negative field must be cyan/blue"
        );
        assert!(
            bottom_left[0] > bottom_left[2],
            "positive field must be copper/amber"
        );

        let center = &pixels[(3 * 8 + 4) * 3..(3 * 8 + 4) * 3 + 3];
        assert_eq!(center, &[5, 8, 13]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn symlog_and_linear_scales_preserve_sign_and_reveal_weak_fields() {
        let symlog = FieldColorScale::Symlog {
            reference: 1.0,
            floor_db: 40.0,
        };
        let zero = colormap_with_scale(0.0, symlog);
        assert_eq!(zero, [5, 8, 13]);
        let full_pos = colormap_with_scale(1.0, symlog);
        let full_neg = colormap_with_scale(-1.0, symlog);
        assert!(full_pos[0] > full_pos[2], "positive should be copper/amber");
        assert!(full_neg[2] > full_neg[0], "negative should be cyan/blue");
        assert_eq!(
            colormap_with_scale(1.0e-6, symlog),
            zero,
            "below -40 dB is background"
        );
        let weak_pos = colormap_with_scale(10.0_f32.powf(-30.0 / 20.0), symlog);
        let mid_pos = colormap_with_scale(10.0_f32.powf(-20.0 / 20.0), symlog);
        assert!(weak_pos[0] > zero[0], "a -30 dB wave must stay visible");
        assert!(
            mid_pos[0] > weak_pos[0],
            "brightness must grow with amplitude"
        );
        let weak_neg = colormap_with_scale(-10.0_f32.powf(-30.0 / 20.0), symlog);
        assert!(weak_neg[2] > weak_neg[0], "negative weak wave stays cyan");
        let mid_neg = colormap_with_scale(-0.1, symlog);
        assert!(
            mid_neg[2] > weak_neg[2],
            "negative brightness must grow with amplitude"
        );
        assert!(colormap_with_scale(f32::NAN, symlog) == zero);
        assert!(
            colormap_with_scale(
                1.0,
                FieldColorScale::Symlog {
                    reference: 0.0,
                    floor_db: 40.0
                }
            ) == zero
        );

        let linear = FieldColorScale::Linear { clamp: 0.25 };
        let clamped = colormap_with_scale(10.0, linear);
        let full = colormap_with_scale(0.25, linear);
        assert_eq!(clamped, full);
        assert_eq!(colormap_with_scale(0.0, linear), zero);
        assert_eq!(colormap(0.125, 0.25), colormap_with_scale(0.125, linear));
    }

    #[test]
    fn non_finite_values_are_rejected() {
        let grid = Grid::new(8, 8, 8).unwrap();
        let mut field = vec![0.0f32; grid.padded_cells() as usize];
        field[grid.field_index(2, 2, 4)] = f32::NAN;
        assert!(matches!(
            extract_ez_slice(&grid, &field, 4),
            Err(CoreError::NonFiniteField { .. })
        ));
        assert!(matches!(
            extract_ez_slice(&grid, &field, 8),
            Err(CoreError::InvalidSlice { .. })
        ));
    }
}
