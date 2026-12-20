//! Deterministic 3D conservative voxelizer from a parsed KiCad board into a
//! CopperWave [`Grid`] + [`MaterialGrid`].
//!
//! # Coordinate mapping
//!
//! KiCad board coordinates are millimeters with `+x` right and `+y` down on the
//! canvas. FDTD grid coordinates are right-handed with `+x` right, `+y` up
//! (top view) and `+z` pointing from the bottom of the stackup toward the top
//! (toward the viewer):
//!
//! ```text
//! sim_x_mm = kicad_x - outline_bbox.min_x
//! sim_y_mm = outline_bbox.max_y - kicad_y        (KiCad y is flipped)
//! kicad_x(cell gx) = bbox.min_x + (gx - offset_x + 0.5) * cell_mm
//! kicad_y(cell gy) = bbox.max_y - (gy - offset_y + 0.5) * cell_mm
//! ```
//!
//! The board footprint sits at interior grid indices
//! `[offset, offset + span)` where `offset = cpml_margin_cells +
//! air_margin_cells`, leaving `air_margin_cells` of air and
//! `cpml_margin_cells` reserved physical-core margin on every side. Stackup
//! layers are assigned bottom-to-top to increasing z indices (B.Cu at the
//! lowest z, F.Cu at the highest z).

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use copperwave_core::{Grid, MaterialGrid, MaterialId};

use crate::board::{
    Board, EdgePrimitive, Pad, PadKind, PadShape, StackupKind, TrackArc, TrackCap, TrackSegment,
    Via,
};
use crate::error::KicadError;
use crate::geometry::{
    BBox2, Point2, arc_points, board_to_local, circle_points, local_to_board, point_in_polygon,
    point_in_track, points_bbox, polygon_area, rounded_rect_contains,
};

/// Configuration for conservative 3D voxelization.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoxelOptions {
    /// Uniform FDTD cell size in millimeters (default `0.5`).
    pub cell_mm: f32,
    /// Air cells kept between the board bounding box and the reserved CPML
    /// physical-core margin (default `4`, must be at least 1).
    pub air_margin_cells: u32,
    /// Reserved CPML physical-core margin per side (default `10`). Set to the
    /// active CPML thickness when CPML is enabled; 0 when it is not.
    pub cpml_margin_cells: u32,
    /// Copper layer thickness used when the stackup omits it (default 35 um).
    pub copper_thickness_mm: f32,
    /// Total FR-4 substrate thickness used when no stackup is present
    /// (default 1.6 mm; split across dielectric gaps on multilayer fallback).
    pub substrate_thickness_mm: f32,
    /// Default dielectric relative permittivity (must match core FR-4 = 4.4).
    pub default_epsilon_r: f32,
    /// Assumed via/through-hole plating thickness for barrel geometry.
    pub via_plating_thickness_mm: f32,
}

impl Default for VoxelOptions {
    fn default() -> Self {
        Self {
            cell_mm: 0.5,
            air_margin_cells: 4,
            cpml_margin_cells: 10,
            copper_thickness_mm: 0.035,
            substrate_thickness_mm: 1.6,
            default_epsilon_r: 4.4,
            via_plating_thickness_mm: 0.025,
        }
    }
}

impl VoxelOptions {
    /// Validates all voxelizer options.
    pub fn validate(&self) -> Result<(), KicadError> {
        if !self.cell_mm.is_finite() || self.cell_mm <= 0.0 {
            return Err(KicadError::InvalidOptions(format!(
                "cell_mm must be finite and positive, got {}",
                self.cell_mm
            )));
        }
        if self.air_margin_cells == 0 {
            return Err(KicadError::InvalidOptions(
                "air_margin_cells must be at least 1 (keeps the board out of the CPML margin)"
                    .to_owned(),
            ));
        }
        if !self.copper_thickness_mm.is_finite() || self.copper_thickness_mm <= 0.0 {
            return Err(KicadError::InvalidOptions(format!(
                "copper_thickness_mm must be finite and positive, got {}",
                self.copper_thickness_mm
            )));
        }
        if !self.substrate_thickness_mm.is_finite() || self.substrate_thickness_mm <= 0.0 {
            return Err(KicadError::InvalidOptions(format!(
                "substrate_thickness_mm must be finite and positive, got {}",
                self.substrate_thickness_mm
            )));
        }
        if !self.default_epsilon_r.is_finite() || self.default_epsilon_r <= 1.0 {
            return Err(KicadError::InvalidOptions(format!(
                "default_epsilon_r must be finite and > 1, got {}",
                self.default_epsilon_r
            )));
        }
        if !self.via_plating_thickness_mm.is_finite() || self.via_plating_thickness_mm <= 0.0 {
            return Err(KicadError::InvalidOptions(format!(
                "via_plating_thickness_mm must be finite and positive, got {}",
                self.via_plating_thickness_mm
            )));
        }
        Ok(())
    }
}

/// Whether the stackup was parsed from the board or synthesized from defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackupSource {
    /// Stackup parsed from `(setup (stackup ...))`.
    Parsed,
    /// No usable stackup; default FR-4/copper thicknesses were applied.
    Default,
}

impl StackupSource {
    /// Short lowercase label for reports.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Parsed => "parsed",
            Self::Default => "default",
        }
    }
}

/// Z assignment of one copper or dielectric layer in the interior grid.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerZRange {
    /// Layer name (`F.Cu`, `dielectric 1`, `In1.Cu`, `B.Cu`, ...).
    pub name: String,
    /// Layer kind.
    pub kind: StackupKind,
    /// First interior z index (inclusive; z increases bottom-to-top).
    pub z_start: u32,
    /// One past the last interior z index (exclusive).
    pub z_end: u32,
    /// Number of z cells assigned to this layer.
    pub cells: u32,
    /// Physical thickness from the stackup/options in millimeters.
    pub source_thickness_mm: f32,
    /// Relative permittivity for dielectrics (core material uses FR-4 = 4.4).
    pub epsilon_r: Option<f32>,
}

/// Report produced by [`voxelize_board`].
#[derive(Clone, Debug, PartialEq)]
pub struct VoxelReport {
    /// Board outline bounding box in KiCad millimeters.
    pub board_bbox_mm: BBox2,
    /// Voxel cell size in millimeters.
    pub cell_mm: f32,
    /// Air margin in cells on every side.
    pub air_margin_cells: u32,
    /// Reserved CPML physical-core margin in cells on every side.
    pub cpml_margin_cells: u32,
    /// Interior grid dimensions `[nx, ny, nz]`.
    pub grid_dims: [u32; 3],
    /// Padded field-buffer dimensions `[sx, sy, sz]`.
    pub padded_dims: [u32; 3],
    /// Interior grid index of the board footprint's low corner
    /// `[x0, y0, z0]` (z0 is the bottom of the lowest stackup layer).
    pub board_offset_cells: [u32; 3],
    /// Board footprint extent in cells `[span_x, span_y, span_z]`.
    pub board_span_cells: [u32; 3],
    /// Stackup layers in top-to-bottom order with their z index ranges.
    pub layers: Vec<LayerZRange>,
    /// Number of closed `Edge.Cuts` outline loops.
    pub outline_loop_count: usize,
    /// True when no closed outline was found and a geometry bounding box was
    /// used as a rectangular outline instead.
    pub outline_fallback_bbox: bool,
    /// Stackup provenance.
    pub stackup_source: StackupSource,
    /// Vacuum/air active cells in the whole simulation grid.
    pub vacuum_cells: u64,
    /// FR-4 active cells in the whole simulation grid.
    pub fr4_cells: u64,
    /// PEC/copper active cells in the whole simulation grid.
    pub pec_cells: u64,
    /// `pec_cells / (nx * ny * nz)`.
    pub copper_fill_fraction: f32,
    /// Parser and voxelizer warnings (deterministic order).
    pub warnings: Vec<String>,
}

impl VoxelReport {
    /// Total active cells in the simulation grid.
    pub fn total_cells(&self) -> u64 {
        u64::from(self.grid_dims[0]) * u64::from(self.grid_dims[1]) * u64::from(self.grid_dims[2])
    }

    /// Finds a stackup layer range by name.
    pub fn layer(&self, name: &str) -> Option<&LayerZRange> {
        self.layers.iter().find(|layer| layer.name == name)
    }

    /// Z index of the top copper layer (F.Cu), if present.
    pub fn top_copper_z(&self) -> Option<u32> {
        self.layers
            .iter()
            .filter(|layer| layer.kind == StackupKind::Copper)
            .max_by_key(|layer| layer.z_start)
            .map(|layer| layer.z_start)
    }

    /// Z index of a copper layer by name.
    pub fn copper_layer_z(&self, name: &str) -> Option<u32> {
        self.layer(name)
            .filter(|layer| layer.kind == StackupKind::Copper)
            .map(|layer| layer.z_start)
    }

    /// Default material-slice z index: top copper layer, or grid mid-plane.
    pub fn default_slice_z(&self) -> u32 {
        self.top_copper_z().unwrap_or(self.grid_dims[2] / 2)
    }
}

/// Voxelized board ready for [`copperwave_core::FdtdSolver`].
#[derive(Clone, Debug)]
pub struct VoxelizedBoard {
    /// Simulation grid geometry (interior + halo padding).
    pub grid: Grid,
    /// Material assignment for every active cell.
    pub materials: MaterialGrid,
    /// Voxelization report and warnings.
    pub report: VoxelReport,
}

impl PartialEq for VoxelizedBoard {
    fn eq(&self, other: &Self) -> bool {
        self.grid == other.grid && self.materials == other.materials && self.report == other.report
    }
}

/// Statistics returned when exporting a material slice PPM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaterialSliceStats {
    /// Slice width in cells.
    pub width: usize,
    /// Slice height in cells.
    pub height: usize,
    /// Exported z index.
    pub slice_z: u32,
    /// Vacuum pixels in the slice.
    pub vacuum_cells: u64,
    /// FR-4 pixels in the slice.
    pub fr4_cells: u64,
    /// PEC copper pixels in the slice.
    pub pec_cells: u64,
}

/// RGB color used for a material ID in material-slice PPM images.
pub fn material_color(id: MaterialId) -> [u8; 3] {
    match id {
        MaterialId::Vacuum => [10, 13, 20],
        MaterialId::Fr4 => [28, 86, 58],
        MaterialId::Pec => [214, 110, 42],
    }
}

/// Exports an (x, y) material slice at interior z index `z` as a binary PPM.
///
/// Rows are written top-to-bottom with FDTD `+y` upward, matching the KiCad
/// top view: top copper, FR-4 and air are copper, PCB-green and near-black.
pub fn write_material_slice_ppm(
    path: &Path,
    voxelized: &VoxelizedBoard,
    z: u32,
) -> Result<MaterialSliceStats, KicadError> {
    let grid = voxelized.grid;
    if z >= grid.nz {
        return Err(KicadError::InvalidOptions(format!(
            "slice z={z} is outside grid depth {}",
            grid.nz
        )));
    }
    let width = grid.nx as usize;
    let height = grid.ny as usize;
    let mut pixels = Vec::with_capacity(width * height * 3);
    let mut vacuum_cells = 0u64;
    let mut fr4_cells = 0u64;
    let mut pec_cells = 0u64;

    for y in (0..grid.ny).rev() {
        for x in 0..grid.nx {
            let material = voxelized
                .materials
                .get(x, y, z)
                .map_err(|error| KicadError::Grid(error.to_string()))?;
            match material {
                MaterialId::Vacuum => vacuum_cells += 1,
                MaterialId::Fr4 => fr4_cells += 1,
                MaterialId::Pec => pec_cells += 1,
            }
            pixels.extend_from_slice(&material_color(material));
        }
    }

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| KicadError::Io(e.to_string()))?;
        }
    }
    let file = File::create(path).map_err(|e| KicadError::Io(e.to_string()))?;
    let mut writer = BufWriter::new(file);
    write!(writer, "P6\n{} {}\n255\n", width, height).map_err(|e| KicadError::Io(e.to_string()))?;
    writer
        .write_all(&pixels)
        .map_err(|e| KicadError::Io(e.to_string()))?;
    writer.flush().map_err(|e| KicadError::Io(e.to_string()))?;

    Ok(MaterialSliceStats {
        width,
        height,
        slice_z: z,
        vacuum_cells,
        fr4_cells,
        pec_cells,
    })
}

// ---------------------------------------------------------------------------
// Internal planning and rasterization helpers
// ---------------------------------------------------------------------------

struct Outline {
    loops: Vec<Vec<Point2>>,
}

impl Outline {
    fn contains(&self, point: Point2) -> bool {
        let mut inside = false;
        for polygon in &self.loops {
            if point_in_polygon(point, polygon) {
                inside = !inside;
            }
        }
        inside
    }
}

struct RawStackLayer {
    name: String,
    kind: StackupKind,
    thickness_mm: f32,
    epsilon_r: Option<f32>,
}

struct PlannedLayer {
    report: LayerZRange,
    is_outer_copper: bool,
}

#[derive(Default)]
struct FeatureStats {
    narrow_tracks: u32,
    min_narrow_width: f32,
    skipped_layer_items: u32,
    first_skipped_layer: Option<String>,
    small_vias: u32,
    closed_holes: u32,
    custom_pads: u32,
    degenerate_tracks: u32,
}

impl FeatureStats {
    fn note_narrow(&mut self, width: f32) {
        if self.narrow_tracks == 0 || width < self.min_narrow_width {
            self.min_narrow_width = width;
        }
        self.narrow_tracks += 1;
    }

    fn note_skipped_layer(&mut self, layer: &str) {
        if self.first_skipped_layer.is_none() {
            self.first_skipped_layer = Some(layer.to_owned());
        }
        self.skipped_layer_items += 1;
    }
}

struct Rasterizer<'a> {
    materials: &'a mut MaterialGrid,
    outline: &'a Outline,
    bbox: BBox2,
    cell_mm: f32,
    margin_mm: f32,
    plating_thickness_mm: f32,
    offset: [u32; 3],
    span: [u32; 3],
    copper_z: HashMap<String, (u32, u32)>,
}

impl<'a> Rasterizer<'a> {
    fn cell_center(&self, gx: u32, gy: u32) -> Point2 {
        let cell = f64::from(self.cell_mm);
        let x =
            f64::from(self.bbox.min_x) + (f64::from(gx) - f64::from(self.offset[0]) + 0.5) * cell;
        let y =
            f64::from(self.bbox.max_y) - (f64::from(gy) - f64::from(self.offset[1]) + 0.5) * cell;
        Point2::new(x as f32, y as f32)
    }

    /// Candidate grid cell ranges `(gx0, gx1, gy0, gy1)` covering a KiCad-mm
    /// bounding box, padded by one cell and clamped to the board footprint.
    fn candidate_range(&self, geom: BBox2) -> (u32, u32, u32, u32) {
        let cell = f64::from(self.cell_mm);
        let bbox_min_x = f64::from(self.bbox.min_x);
        let bbox_max_y = f64::from(self.bbox.max_y);
        let ox = f64::from(self.offset[0]);
        let oy = f64::from(self.offset[1]);
        let lo_x = ox - 0.5 + (f64::from(geom.min_x) - bbox_min_x) / cell;
        let hi_x = ox - 0.5 + (f64::from(geom.max_x) - bbox_min_x) / cell;
        let lo_y = oy - 0.5 + (bbox_max_y - f64::from(geom.max_y)) / cell;
        let hi_y = oy - 0.5 + (bbox_max_y - f64::from(geom.min_y)) / cell;

        let board_x0 = i64::from(self.offset[0]);
        let board_x1 = i64::from(self.offset[0] + self.span[0]);
        let board_y0 = i64::from(self.offset[1]);
        let board_y1 = i64::from(self.offset[1] + self.span[1]);

        let gx0 = (lo_x.floor() as i64 - 1).clamp(board_x0, board_x1) as u32;
        let gx1 = (hi_x.ceil() as i64 + 2).clamp(i64::from(gx0), board_x1) as u32;
        let gy0 = (lo_y.floor() as i64 - 1).clamp(board_y0, board_y1) as u32;
        let gy1 = (hi_y.ceil() as i64 + 2).clamp(i64::from(gy0), board_y1) as u32;
        (gx0, gx1, gy0, gy1)
    }

    fn set_pec(&mut self, gx: u32, gy: u32, z: u32) {
        let _ = self.materials.set(gx, gy, z, MaterialId::Pec);
    }

    /// Stamps copper on one layer. Returns false when the layer has no z range.
    fn stamp_layer_mask<F>(
        &mut self,
        layer: &str,
        geom_bbox: BBox2,
        stats: &mut FeatureStats,
        predicate: F,
    ) where
        F: Fn(Point2) -> bool,
    {
        let Some(&(z0, z1)) = self.copper_z.get(layer) else {
            stats.note_skipped_layer(layer);
            return;
        };
        let (gx0, gx1, gy0, gy1) = self.candidate_range(geom_bbox);
        for gy in gy0..gy1 {
            for gx in gx0..gx1 {
                let point = self.cell_center(gx, gy);
                if !self.outline.contains(point) {
                    continue;
                }
                if predicate(point) {
                    for z in z0..z1 {
                        self.set_pec(gx, gy, z);
                    }
                }
            }
        }
    }

    fn stamp_segment(&mut self, segment: &TrackSegment, stats: &mut FeatureStats) {
        if segment.width < self.cell_mm {
            stats.note_narrow(segment.width);
        }
        let half_width = 0.5 * segment.width;
        let expanded = half_width + self.margin_mm;
        let mut bbox = BBox2::empty();
        bbox.include_point(segment.start);
        bbox.include_point(segment.end);
        let bbox = bbox.expanded(expanded);
        let round_cap = segment.cap == TrackCap::Round;
        let a = segment.start;
        let b = segment.end;
        let margin = self.margin_mm;
        self.stamp_layer_mask(&segment.layer, bbox, stats, move |point| {
            point_in_track(point, a, b, half_width, margin, round_cap)
        });
    }

    fn stamp_arc(&mut self, arc: &TrackArc, stats: &mut FeatureStats, arc_tol: f32) {
        if arc.width < self.cell_mm {
            stats.note_narrow(arc.width);
        }
        let Some(points) = arc_points(arc.start, arc.mid, arc.end, arc_tol) else {
            stats.degenerate_tracks += 1;
            return;
        };
        if points.len() < 2 {
            return;
        }
        let half_width = 0.5 * arc.width;
        let bbox = points_bbox(&points).expanded(half_width + self.margin_mm);
        let round_cap = arc.cap == TrackCap::Round;
        let margin = self.margin_mm;
        self.stamp_layer_mask(&arc.layer, bbox, stats, move |point| {
            points
                .windows(2)
                .any(|pair| point_in_track(point, pair[0], pair[1], half_width, margin, round_cap))
        });
    }

    fn stamp_radial_band(
        &mut self,
        z0: u32,
        z1: u32,
        center: Point2,
        inner_radius: f32,
        outer_radius: f32,
    ) {
        if z1 <= z0 || outer_radius <= 0.0 {
            return;
        }
        let bbox = BBox2::from_point(center).expanded(outer_radius + self.margin_mm);
        let (gx0, gx1, gy0, gy1) = self.candidate_range(bbox);
        let margin = self.margin_mm;
        let inner_bound = (inner_radius - margin).max(0.0);
        let outer_bound = outer_radius + margin;
        for gy in gy0..gy1 {
            for gx in gx0..gx1 {
                let point = self.cell_center(gx, gy);
                if !self.outline.contains(point) {
                    continue;
                }
                let d = point.distance(center);
                if d <= outer_bound && d >= inner_bound {
                    for z in z0..z1 {
                        self.set_pec(gx, gy, z);
                    }
                }
            }
        }
    }

    fn stamp_via(&mut self, board: &Board, via: &Via, stats: &mut FeatureStats) {
        let connected =
            connected_copper_layers(board, &via.layers.0, &via.layers.1, &self.copper_z);
        if connected.is_empty() {
            stats.note_skipped_layer(&via.layers.0);
            return;
        }
        if via.size < self.cell_mm {
            stats.small_vias += 1;
        }
        let hole_radius = 0.5 * via.drill;
        let pad_radius = 0.5 * via.size.max(via.drill);
        if hole_radius <= self.margin_mm {
            stats.closed_holes += 1;
        }
        let margin = self.margin_mm;
        let bbox = BBox2::from_point(via.at).expanded(pad_radius + margin);
        let ring = |point: Point2| -> bool {
            let d = point.distance(via.at);
            d <= pad_radius + margin && d >= (hole_radius - margin).max(0.0)
        };
        for layer in &connected {
            self.stamp_layer_mask(layer, bbox, stats, ring);
        }
        // Plated through-hole barrel: copper wall around the drilled hole
        // spanning every z cell between the lowest and highest connected
        // copper layer.
        let z_low = connected
            .iter()
            .filter_map(|layer| self.copper_z.get(layer).map(|&(z0, _)| z0))
            .min();
        let z_high = connected
            .iter()
            .filter_map(|layer| self.copper_z.get(layer).map(|&(_, z1)| z1))
            .max();
        if let (Some(z_low), Some(z_high)) = (z_low, z_high) {
            let barrel_outer = hole_radius + self.plating_thickness_mm;
            self.stamp_radial_band(z_low, z_high, via.at, hole_radius, barrel_outer);
        }
    }

    fn stamp_pad(&mut self, board: &Board, pad: &Pad, stats: &mut FeatureStats) {
        if pad.kind == PadKind::Npth {
            return;
        }
        if pad.shape == PadShape::Custom {
            stats.custom_pads += 1;
        }
        let mut layers = board.resolve_copper_layers(pad.layers.iter().map(String::as_str));
        if layers.is_empty() && pad.kind != PadKind::Smd {
            layers = board.copper_layers.clone();
        }
        if layers.is_empty() {
            stats.note_skipped_layer(pad.layers.first().map(String::as_str).unwrap_or("?"));
            return;
        }
        let margin = self.margin_mm;
        let shape = pad.shape.clone();
        let center = pad.position;
        let angle = pad.rotation_deg;
        let (size_x, size_y) = pad.size;
        let drill = pad.drill;
        let hole_radius = drill.map(|(dx, dy)| 0.5 * dx.min(dy)).unwrap_or(0.0);

        let shape_hit = move |point: Point2| -> bool {
            let local = board_to_local(point, center, angle);
            let half_w = 0.5 * size_x;
            let half_h = 0.5 * size_y;
            match &shape {
                PadShape::Rect => {
                    local.x.abs() <= half_w + margin && local.y.abs() <= half_h + margin
                }
                PadShape::RoundRect { corner_ratio } => {
                    let min_dim = size_x.min(size_y);
                    let radius = (min_dim * corner_ratio.clamp(0.0, 0.5)).clamp(0.0, 0.5 * min_dim);
                    rounded_rect_contains(local, half_w + margin, half_h + margin, radius + margin)
                }
                PadShape::Circle => {
                    let radius = half_w + margin;
                    local.x * local.x + local.y * local.y <= radius * radius
                }
                PadShape::Oval => rounded_rect_contains(
                    local,
                    half_w + margin,
                    half_h + margin,
                    0.5 * size_x.min(size_y) + margin,
                ),
                PadShape::Custom => {
                    local.x.abs() <= half_w + margin && local.y.abs() <= half_h + margin
                }
            }
        };

        let pad_bbox = {
            let mut bbox = BBox2::empty();
            let hw = 0.5 * size_x;
            let hh = 0.5 * size_y;
            for (lx, ly) in [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)] {
                bbox.include_point(local_to_board(Point2::new(lx, ly), center, angle));
            }
            bbox.expanded(margin)
        };

        let is_plated_hole = pad.kind == PadKind::ThruHole && drill.is_some();
        let predicate = move |point: Point2| -> bool {
            if !shape_hit(point) {
                return false;
            }
            if is_plated_hole {
                let d = point.distance(center);
                if d < (hole_radius - margin).max(0.0) {
                    return false;
                }
            }
            true
        };

        let mut connected: Vec<String> = Vec::new();
        for layer in &layers {
            if self.copper_z.contains_key(layer) {
                self.stamp_layer_mask(layer, pad_bbox, stats, &predicate);
                connected.push(layer.clone());
            } else {
                stats.note_skipped_layer(layer);
            }
        }

        if pad.kind == PadKind::ThruHole {
            if let Some((dx, dy)) = drill {
                let hole_radius = 0.5 * dx.min(dy);
                if hole_radius <= self.margin_mm {
                    stats.closed_holes += 1;
                }
                let z_low = connected
                    .iter()
                    .filter_map(|layer| self.copper_z.get(layer).map(|&(z0, _)| z0))
                    .min();
                let z_high = connected
                    .iter()
                    .filter_map(|layer| self.copper_z.get(layer).map(|&(_, z1)| z1))
                    .max();
                if let (Some(z_low), Some(z_high)) = (z_low, z_high) {
                    let barrel_outer = hole_radius + self.plating_thickness_mm;
                    self.stamp_radial_band(z_low, z_high, center, hole_radius, barrel_outer);
                }
            }
        }
    }

    fn stamp_zone_fill(&mut self, layer: &str, points: &[Point2], stats: &mut FeatureStats) {
        if points.len() < 3 {
            return;
        }
        let bbox = points_bbox(points);
        self.stamp_layer_mask(layer, bbox, stats, |point| point_in_polygon(point, points));
    }
}

fn connected_copper_layers(
    board: &Board,
    start_layer: &str,
    end_layer: &str,
    copper_z: &HashMap<String, (u32, u32)>,
) -> Vec<String> {
    let Some(start) = board.copper_layer_index(start_layer) else {
        return Vec::new();
    };
    let Some(end) = board.copper_layer_index(end_layer) else {
        return Vec::new();
    };
    let (low, high) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    board.copper_layers[low..=high]
        .iter()
        .filter(|layer| copper_z.contains_key(*layer))
        .cloned()
        .collect()
}

/// Builds a board outline outline from Edge.Cuts primitives.
fn outline_loops_from_edges(
    edge_cuts: &[EdgePrimitive],
    arc_tol: f32,
    warnings: &mut Vec<String>,
) -> Vec<Vec<Point2>> {
    let mut open: Vec<Vec<Point2>> = Vec::new();
    let mut closed: Vec<Vec<Point2>> = Vec::new();
    let mut degenerate_arcs = 0u32;

    for primitive in edge_cuts {
        match primitive {
            EdgePrimitive::Line { start, end } => {
                if start.distance(*end) > 1.0e-6 {
                    open.push(vec![*start, *end]);
                }
            }
            EdgePrimitive::Arc { start, mid, end } => {
                if let Some(points) = arc_points(*start, *mid, *end, arc_tol) {
                    open.push(points);
                } else {
                    degenerate_arcs += 1;
                    if start.distance(*end) > 1.0e-6 {
                        open.push(vec![*start, *end]);
                    }
                }
            }
            EdgePrimitive::Rect { start, end } => {
                let bbox = BBox2::from_corners(*start, *end);
                if bbox.width() > 1.0e-6 && bbox.height() > 1.0e-6 {
                    closed.push(vec![
                        Point2::new(bbox.min_x, bbox.min_y),
                        Point2::new(bbox.max_x, bbox.min_y),
                        Point2::new(bbox.max_x, bbox.max_y),
                        Point2::new(bbox.min_x, bbox.max_y),
                    ]);
                }
            }
            EdgePrimitive::Circle { center, end } => {
                let radius = center.distance(*end);
                let points = circle_points(*center, radius, arc_tol);
                if points.len() >= 3 {
                    closed.push(points);
                }
            }
            EdgePrimitive::Polygon { points } => {
                let mut cleaned = points.clone();
                while cleaned.len() > 1 && cleaned[0].distance(cleaned[cleaned.len() - 1]) <= 1.0e-6
                {
                    cleaned.pop();
                }
                if cleaned.len() >= 3 && polygon_area(&cleaned) > 1.0e-8 {
                    closed.push(cleaned);
                }
            }
        }
    }
    if degenerate_arcs > 0 {
        warnings.push(format!(
            "{degenerate_arcs} degenerate Edge.Cuts arc(s) were treated as straight segments"
        ));
    }

    // Join open line/arc pieces into closed loops. Endpoint tolerance is
    // 0.01 mm, which absorbs typical KiCad coordinate rounding.
    const JOIN_TOL_MM: f32 = 0.01;
    let mut used = vec![false; open.len()];
    let mut open_chains = 0u32;
    for seed in 0..open.len() {
        if used[seed] {
            continue;
        }
        used[seed] = true;
        let mut chain = open[seed].clone();
        loop {
            let first = chain[0];
            let last = chain[chain.len() - 1];
            if chain.len() >= 4 && first.distance(last) <= JOIN_TOL_MM {
                break;
            }
            let mut extended = false;
            for (index, piece) in open.iter().enumerate() {
                if used[index] || piece.len() < 2 {
                    continue;
                }
                let piece_first = piece[0];
                let piece_last = piece[piece.len() - 1];
                if piece_first.distance(last) <= JOIN_TOL_MM {
                    used[index] = true;
                    chain.extend_from_slice(&piece[1..]);
                    extended = true;
                    break;
                }
                if piece_last.distance(last) <= JOIN_TOL_MM {
                    used[index] = true;
                    chain.extend(piece[..piece.len() - 1].iter().rev().copied());
                    extended = true;
                    break;
                }
            }
            if extended {
                continue;
            }
            // Try extending at the front as well (handles chains seeded in the
            // middle or oriented in the opposite direction).
            let first_point = chain[0];
            for (index, piece) in open.iter().enumerate() {
                if used[index] || piece.len() < 2 {
                    continue;
                }
                let piece_first = piece[0];
                let piece_last = piece[piece.len() - 1];
                if piece_last.distance(first_point) <= JOIN_TOL_MM {
                    used[index] = true;
                    let mut next = piece[..piece.len() - 1].to_vec();
                    next.extend_from_slice(&chain);
                    chain = next;
                    extended = true;
                    break;
                }
                if piece_first.distance(first_point) <= JOIN_TOL_MM {
                    used[index] = true;
                    let mut next: Vec<Point2> = piece[1..].iter().rev().copied().collect();
                    next.extend_from_slice(&chain);
                    chain = next;
                    extended = true;
                    break;
                }
            }
            if !extended {
                break;
            }
        }
        let first = chain[0];
        let last = chain[chain.len() - 1];
        if chain.len() >= 4 && first.distance(last) <= JOIN_TOL_MM {
            chain.pop();
            if chain.len() >= 3 && polygon_area(&chain) > 1.0e-8 {
                closed.push(chain);
            }
        } else {
            open_chains += 1;
        }
    }
    if open_chains > 0 {
        warnings.push(format!(
            "{open_chains} open Edge.Cuts chain(s) could not be closed and were ignored"
        ));
    }
    closed
}

fn board_geometry_bbox(board: &Board, arc_tol: f32) -> BBox2 {
    let mut bbox = BBox2::empty();
    for primitive in &board.edge_cuts {
        match primitive {
            EdgePrimitive::Line { start, end } => {
                bbox.include_point(*start);
                bbox.include_point(*end);
            }
            EdgePrimitive::Arc { start, mid, end } => {
                if let Some(points) = arc_points(*start, *mid, *end, arc_tol) {
                    for point in points {
                        bbox.include_point(point);
                    }
                } else {
                    bbox.include_point(*start);
                    bbox.include_point(*mid);
                    bbox.include_point(*end);
                }
            }
            EdgePrimitive::Rect { start, end } => {
                bbox.include_point(*start);
                bbox.include_point(*end);
            }
            EdgePrimitive::Circle { center, end } => {
                let radius = center.distance(*end);
                bbox.include_box(BBox2::from_point(*center).expanded(radius));
            }
            EdgePrimitive::Polygon { points } => bbox.include_box(points_bbox(points)),
        }
    }
    for segment in &board.segments {
        let half = 0.5 * segment.width;
        let mut seg_box = BBox2::empty();
        seg_box.include_point(segment.start);
        seg_box.include_point(segment.end);
        bbox.include_box(seg_box.expanded(half));
    }
    for arc in &board.arcs {
        let half = 0.5 * arc.width;
        if let Some(points) = arc_points(arc.start, arc.mid, arc.end, arc_tol) {
            bbox.include_box(points_bbox(&points).expanded(half));
        } else {
            let mut arc_box = BBox2::empty();
            arc_box.include_point(arc.start);
            arc_box.include_point(arc.mid);
            arc_box.include_point(arc.end);
            bbox.include_box(arc_box.expanded(half));
        }
    }
    for footprint in &board.footprints {
        for pad in &footprint.pads {
            let hw = 0.5 * pad.size.0;
            let hh = 0.5 * pad.size.1;
            for (lx, ly) in [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)] {
                bbox.include_point(local_to_board(
                    Point2::new(lx, ly),
                    pad.position,
                    pad.rotation_deg,
                ));
            }
        }
    }
    for via in &board.vias {
        bbox.include_box(BBox2::from_point(via.at).expanded(0.5 * via.size));
    }
    for zone in &board.zones {
        if !zone.polygon.is_empty() {
            bbox.include_box(points_bbox(&zone.polygon));
        }
        for fill in &zone.filled_polygons {
            bbox.include_box(points_bbox(&fill.points));
        }
    }
    bbox
}

fn plan_stackup(
    board: &Board,
    options: &VoxelOptions,
    warnings: &mut Vec<String>,
) -> (Vec<RawStackLayer>, StackupSource) {
    let mut raw: Vec<RawStackLayer> = Vec::new();
    if board.stackup_parsed {
        let mut missing_copper = 0u32;
        let mut missing_dielectric = 0u32;
        for layer in &board.stackup {
            match layer.kind {
                StackupKind::Copper => {
                    let thickness = match layer.thickness_mm {
                        Some(value) if value.is_finite() && value > 0.0 => value,
                        _ => {
                            missing_copper += 1;
                            options.copper_thickness_mm
                        }
                    };
                    raw.push(RawStackLayer {
                        name: layer.name.clone(),
                        kind: StackupKind::Copper,
                        thickness_mm: thickness,
                        epsilon_r: None,
                    });
                }
                StackupKind::Dielectric => {
                    let thickness = match layer.thickness_mm {
                        Some(value) if value.is_finite() && value > 0.0 => value,
                        _ => {
                            missing_dielectric += 1;
                            options.substrate_thickness_mm
                        }
                    };
                    let epsilon_r = match layer.epsilon_r {
                        Some(value) if value.is_finite() && value > 1.0 => value,
                        _ => options.default_epsilon_r,
                    };
                    if (epsilon_r - options.default_epsilon_r).abs()
                        > 0.05 * options.default_epsilon_r
                    {
                        warnings.push(format!(
                            "stackup dielectric '{}' epsilon_r {:.2} differs from core FR-4 ({:.2}); MaterialId::Fr4 (4.4) is used",
                            layer.name, epsilon_r, options.default_epsilon_r
                        ));
                    }
                    raw.push(RawStackLayer {
                        name: layer.name.clone(),
                        kind: StackupKind::Dielectric,
                        thickness_mm: thickness,
                        epsilon_r: Some(epsilon_r),
                    });
                }
                StackupKind::Other => {}
            }
        }
        if missing_copper > 0 {
            warnings.push(format!(
                "{missing_copper} copper stackup layer(s) missing thickness; using default {:.3} mm",
                options.copper_thickness_mm
            ));
        }
        if missing_dielectric > 0 {
            warnings.push(format!(
                "{missing_dielectric} dielectric stackup layer(s) missing thickness; using default {:.3} mm",
                options.substrate_thickness_mm
            ));
        }
        if raw.iter().any(|layer| layer.kind == StackupKind::Copper)
            && raw
                .iter()
                .any(|layer| layer.kind == StackupKind::Dielectric)
        {
            return (raw, StackupSource::Parsed);
        }
        raw.clear();
    }

    // Fallback stackup: use the declared copper layer order and split the
    // default 1.6 mm FR-4 total evenly across the dielectric gaps.
    let mut copper_layers = board.copper_layers.clone();
    if copper_layers.len() < 2 {
        copper_layers = vec!["F.Cu".to_owned(), "B.Cu".to_owned()];
    }
    let gaps = (copper_layers.len() - 1).max(1);
    let dielectric_thickness = options.substrate_thickness_mm / gaps as f32;
    warnings.push(format!(
        "no usable (setup (stackup ...)) found; using default {:.3} mm total FR-4 ({:.3} mm per gap) and {:.3} mm copper layers",
        options.substrate_thickness_mm, dielectric_thickness, options.copper_thickness_mm
    ));
    for (index, name) in copper_layers.iter().enumerate() {
        raw.push(RawStackLayer {
            name: name.clone(),
            kind: StackupKind::Copper,
            thickness_mm: options.copper_thickness_mm,
            epsilon_r: None,
        });
        if index + 1 < copper_layers.len() {
            raw.push(RawStackLayer {
                name: format!("dielectric {}", index + 1),
                kind: StackupKind::Dielectric,
                thickness_mm: dielectric_thickness,
                epsilon_r: Some(options.default_epsilon_r),
            });
        }
    }
    (raw, StackupSource::Default)
}

fn assign_z_ranges(
    raw: &[RawStackLayer],
    options: &VoxelOptions,
    offset_z: u32,
    warnings: &mut Vec<String>,
) -> Result<Vec<PlannedLayer>, KicadError> {
    let cell = options.cell_mm;
    let cell_f64 = f64::from(cell);
    let mut cells_per_layer: Vec<u32> = Vec::with_capacity(raw.len());
    let mut thin_copper = 0u32;
    for layer in raw {
        let ideal = f64::from(layer.thickness_mm) / cell_f64;
        let rounded = ideal.round().max(1.0);
        if rounded > f64::from(u32::MAX) {
            return Err(KicadError::InvalidOptions(format!(
                "layer '{}' maps to too many z cells",
                layer.name
            )));
        }
        let cells = rounded as u32;
        if layer.kind == StackupKind::Copper && layer.thickness_mm < cell {
            thin_copper += 1;
        }
        if layer.kind == StackupKind::Dielectric && layer.thickness_mm < cell {
            warnings.push(format!(
                "cell size {:.3} mm exceeds dielectric '{}' thickness {:.3} mm; snapped to 1 z cell (conservative)",
                cell, layer.name, layer.thickness_mm
            ));
        }
        cells_per_layer.push(cells);
    }
    if thin_copper > 0 {
        warnings.push(format!(
            "{thin_copper} copper layer(s) are thinner than cell size {:.3} mm; each snapped to 1 z cell (conservative overfill)",
            cell
        ));
    }
    let copper_indices: Vec<usize> = raw
        .iter()
        .enumerate()
        .filter(|(_, layer)| layer.kind == StackupKind::Copper)
        .map(|(index, _)| index)
        .collect();
    let first_copper = copper_indices.first().copied();
    let last_copper = copper_indices.last().copied();

    let mut z_starts = vec![0u32; raw.len()];
    let mut z_cursor = u64::from(offset_z);
    for index in (0..raw.len()).rev() {
        z_starts[index] = u32::try_from(z_cursor)
            .map_err(|_| KicadError::InvalidOptions("z grid extent overflows u32".to_owned()))?;
        z_cursor = z_cursor
            .checked_add(u64::from(cells_per_layer[index]))
            .ok_or_else(|| KicadError::InvalidOptions("z grid extent overflows u64".to_owned()))?;
    }
    if z_cursor > u64::from(u32::MAX) {
        return Err(KicadError::InvalidOptions(
            "z grid extent overflows u32".to_owned(),
        ));
    }

    let mut planned = Vec::with_capacity(raw.len());
    for (index, layer) in raw.iter().enumerate() {
        let cells = cells_per_layer[index];
        let z_start = z_starts[index];
        let z_end = z_start + cells;
        let is_outer_copper = layer.kind == StackupKind::Copper
            && (Some(index) == first_copper || Some(index) == last_copper);
        planned.push(PlannedLayer {
            report: LayerZRange {
                name: layer.name.clone(),
                kind: layer.kind,
                z_start,
                z_end,
                cells,
                source_thickness_mm: layer.thickness_mm,
                epsilon_r: layer.epsilon_r,
            },
            is_outer_copper,
        });
    }
    Ok(planned)
}

/// Deterministically voxelizes a parsed KiCad board into a 3D material grid.
pub fn voxelize_board(board: &Board, options: &VoxelOptions) -> Result<VoxelizedBoard, KicadError> {
    options.validate()?;
    let mut warnings = Vec::new();
    for warning in &board.parse_warnings {
        warnings.push(warning.clone());
    }

    let arc_tol = (options.cell_mm * 0.25).max(1.0e-3);
    let loops = outline_loops_from_edges(&board.edge_cuts, arc_tol, &mut warnings);

    let mut outline_fallback_bbox = false;
    let (loops, outline_bbox) = if loops.is_empty() {
        let fallback = board_geometry_bbox(board, arc_tol);
        if fallback.is_empty() || fallback.width() <= 1.0e-6 || fallback.height() <= 1.0e-6 {
            return Err(KicadError::EmptyBoard(
                "no closed Edge.Cuts outline and no copper geometry to infer a bounding box"
                    .to_owned(),
            ));
        }
        outline_fallback_bbox = true;
        warnings.push(format!(
            "Edge.Cuts outline is empty or not closed; using geometry bounding box [{:.3}, {:.3}] x [{:.3}, {:.3}] mm as a rectangular outline",
            fallback.min_x, fallback.max_x, fallback.min_y, fallback.max_y
        ));
        let polygon = vec![
            Point2::new(fallback.min_x, fallback.min_y),
            Point2::new(fallback.max_x, fallback.min_y),
            Point2::new(fallback.max_x, fallback.max_y),
            Point2::new(fallback.min_x, fallback.max_y),
        ];
        (vec![polygon], fallback)
    } else {
        let mut bbox = BBox2::empty();
        for polygon in &loops {
            bbox.include_box(points_bbox(polygon));
        }
        (loops, bbox)
    };
    if outline_bbox.width() <= 1.0e-6 || outline_bbox.height() <= 1.0e-6 {
        return Err(KicadError::EmptyBoard(
            "board outline has zero width or height".to_owned(),
        ));
    }
    let outline = Outline {
        loops: loops.clone(),
    };

    // Board footprint spans in cells.
    let cell_f64 = f64::from(options.cell_mm);
    let span_x = ((f64::from(outline_bbox.width()) / cell_f64).ceil() as u64).max(1);
    let span_y = ((f64::from(outline_bbox.height()) / cell_f64).ceil() as u64).max(1);
    if span_x > u64::from(u32::MAX) || span_y > u64::from(u32::MAX) {
        return Err(KicadError::InvalidOptions(
            "board outline maps to too many grid cells".to_owned(),
        ));
    }
    let cf = u64::from(options.cpml_margin_cells);
    let af = u64::from(options.air_margin_cells);
    let nx64 = 2 * cf + 2 * af + span_x;
    let ny64 = 2 * cf + 2 * af + span_y;
    let offset_x = u32::try_from(cf + af)
        .map_err(|_| KicadError::InvalidOptions("x offset overflows u32".to_owned()))?;
    let offset_y = offset_x;

    // Stackup and z planning.
    let (raw_stack, stackup_source) = plan_stackup(board, options, &mut warnings);
    let offset_z = offset_x;
    let planned = assign_z_ranges(&raw_stack, options, offset_z, &mut warnings)?;
    let span_z: u64 = planned
        .iter()
        .map(|layer| u64::from(layer.report.cells))
        .sum();
    let nz64 = 2 * cf + 2 * af + span_z;
    let nx = u32::try_from(nx64)
        .map_err(|_| KicadError::InvalidOptions("x grid extent overflows u32".to_owned()))?;
    let ny = u32::try_from(ny64)
        .map_err(|_| KicadError::InvalidOptions("y grid extent overflows u32".to_owned()))?;
    let nz = u32::try_from(nz64)
        .map_err(|_| KicadError::InvalidOptions("z grid extent overflows u32".to_owned()))?;
    let grid = Grid::new(nx, ny, nz).map_err(|error| KicadError::Grid(error.to_string()))?;

    let span = [span_x as u32, span_y as u32, span_z as u32];
    let offset = [offset_x, offset_y, offset_z];

    // Material grid starts as vacuum; fill FR-4 in dielectric slabs and in
    // non-outer copper slabs (embedded inner copper layers are surrounded by
    // dielectric), all clipped to the outline.
    let mut materials = MaterialGrid::vacuum(&grid);
    for layer in &planned {
        let range = &layer.report;
        let fill_fr4 = layer.report.kind == StackupKind::Dielectric
            || (layer.report.kind == StackupKind::Copper && !layer.is_outer_copper);
        if !fill_fr4 {
            continue;
        }
        for z in range.z_start..range.z_end {
            for gy in offset_y..offset_y + span[1] {
                for gx in offset_x..offset_x + span[0] {
                    let point = Rasterizer::cell_center_for(
                        outline_bbox,
                        options.cell_mm,
                        offset_x,
                        offset_y,
                        gx,
                        gy,
                    );
                    if outline.contains(point) {
                        let _ = materials.set(gx, gy, z, MaterialId::Fr4);
                    }
                }
            }
        }
    }

    let mut copper_z: HashMap<String, (u32, u32)> = HashMap::new();
    for layer in &planned {
        if layer.report.kind == StackupKind::Copper {
            copper_z.insert(
                layer.report.name.clone(),
                (layer.report.z_start, layer.report.z_end),
            );
        }
    }

    let margin_mm = 0.5 * options.cell_mm * std::f32::consts::SQRT_2;
    let mut stats = FeatureStats {
        narrow_tracks: 0,
        min_narrow_width: f32::INFINITY,
        skipped_layer_items: 0,
        first_skipped_layer: None,
        small_vias: 0,
        closed_holes: 0,
        custom_pads: 0,
        degenerate_tracks: 0,
    };

    // Rasterize copper features.
    {
        let mut raster = Rasterizer {
            materials: &mut materials,
            outline: &outline,
            bbox: outline_bbox,
            cell_mm: options.cell_mm,
            margin_mm,
            plating_thickness_mm: options.via_plating_thickness_mm,
            offset,
            span,
            copper_z,
        };
        for segment in &board.segments {
            raster.stamp_segment(segment, &mut stats);
        }
        for arc in &board.arcs {
            raster.stamp_arc(arc, &mut stats, arc_tol);
        }
        for vias in &board.vias {
            raster.stamp_via(board, vias, &mut stats);
        }
        for footprint in &board.footprints {
            for pad in &footprint.pads {
                raster.stamp_pad(board, pad, &mut stats);
            }
        }
        for zone in &board.zones {
            for fill in &zone.filled_polygons {
                let layer = if fill.layer.is_empty() {
                    zone.layer.as_str()
                } else {
                    fill.layer.as_str()
                };
                if layer.is_empty() {
                    stats.note_skipped_layer("?");
                } else {
                    raster.stamp_zone_fill(layer, &fill.points, &mut stats);
                }
            }
        }
    }

    if stats.narrow_tracks > 0 {
        warnings.push(format!(
            "{} track/arc item(s) are narrower than cell size {:.3} mm (minimum width {:.3} mm); conservatively overfilled with half-diagonal dilation",
            stats.narrow_tracks, options.cell_mm, stats.min_narrow_width
        ));
    }
    if stats.small_vias > 0 {
        warnings.push(format!(
            "{} via(s) are smaller than cell size {:.3} mm; conservatively overfilled",
            stats.small_vias, options.cell_mm
        ));
    }
    if stats.closed_holes > 0 {
        warnings.push(format!(
            "{} via/through-hole drill hole(s) are not resolved at cell size {:.3} mm (hole radius <= conservative margin); conservatively filled as solid PEC barrels",
            stats.closed_holes, options.cell_mm
        ));
    }
    if stats.custom_pads > 0 {
        warnings.push(format!(
            "{} custom pad(s) conservatively rasterized as their rotated bounding rectangle",
            stats.custom_pads
        ));
    }
    if stats.degenerate_tracks > 0 {
        warnings.push(format!(
            "{} degenerate track arc(s) could not be sampled and were skipped",
            stats.degenerate_tracks
        ));
    }
    if stats.skipped_layer_items > 0 {
        warnings.push(format!(
            "{} copper item(s) reference layers absent from the stackup and were skipped (first: '{}')",
            stats.skipped_layer_items,
            stats.first_skipped_layer.as_deref().unwrap_or("?")
        ));
    }

    let vacuum_cells = materials.count(MaterialId::Vacuum) as u64;
    let fr4_cells = materials.count(MaterialId::Fr4) as u64;
    let pec_cells = materials.count(MaterialId::Pec) as u64;
    let total_cells = grid.interior_cells();
    let layers: Vec<LayerZRange> = planned.into_iter().map(|layer| layer.report).collect();

    let report = VoxelReport {
        board_bbox_mm: outline_bbox,
        cell_mm: options.cell_mm,
        air_margin_cells: options.air_margin_cells,
        cpml_margin_cells: options.cpml_margin_cells,
        grid_dims: [nx, ny, nz],
        padded_dims: [grid.sx, grid.sy, grid.sz],
        board_offset_cells: offset,
        board_span_cells: span,
        layers,
        outline_loop_count: outline.loops.len(),
        outline_fallback_bbox,
        stackup_source,
        vacuum_cells,
        fr4_cells,
        pec_cells,
        copper_fill_fraction: pec_cells as f32 / total_cells.max(1) as f32,
        warnings,
    };

    Ok(VoxelizedBoard {
        grid,
        materials,
        report,
    })
}

impl<'a> Rasterizer<'a> {
    fn cell_center_for(
        bbox: BBox2,
        cell_mm: f32,
        offset_x: u32,
        offset_y: u32,
        gx: u32,
        gy: u32,
    ) -> Point2 {
        let cell = f64::from(cell_mm);
        let x = f64::from(bbox.min_x) + (f64::from(gx) - f64::from(offset_x) + 0.5) * cell;
        let y = f64::from(bbox.max_y) - (f64::from(gy) - f64::from(offset_y) + 0.5) * cell;
        Point2::new(x as f32, y as f32)
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Board;

    const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

    fn microstrip_board() -> Board {
        let path = format!("{FIXTURES}/microstrip_fixture.kicad_pcb");
        let text = std::fs::read_to_string(path).unwrap();
        Board::parse(&text).unwrap()
    }

    fn complex_board() -> Board {
        let path = format!("{FIXTURES}/complex_fixture.kicad_pcb");
        let text = std::fs::read_to_string(path).unwrap();
        Board::parse(&text).unwrap()
    }

    fn test_options() -> VoxelOptions {
        VoxelOptions {
            cell_mm: 0.25,
            air_margin_cells: 4,
            cpml_margin_cells: 10,
            ..Default::default()
        }
    }

    #[test]
    fn microstrip_fixture_voxelizes_deterministically() {
        let board = microstrip_board();
        let options = test_options();
        let first = voxelize_board(&board, &options).unwrap();
        let second = voxelize_board(&board, &options).unwrap();
        assert_eq!(first, second, "voxelization must be deterministic");

        let report = &first.report;
        assert_eq!(report.grid_dims, [108, 76, 36]);
        assert_eq!(report.board_offset_cells, [14, 14, 14]);
        assert_eq!(report.board_span_cells, [80, 48, 8]);
        assert_eq!(report.stackup_source, StackupSource::Parsed);
        assert_eq!(report.layers.len(), 3);
        let f_cu = report.layer("F.Cu").unwrap();
        let b_cu = report.layer("B.Cu").unwrap();
        let dielectric = &report.layers[1];
        assert_eq!(f_cu.kind, StackupKind::Copper);
        assert_eq!(b_cu.kind, StackupKind::Copper);
        assert_eq!(dielectric.kind, StackupKind::Dielectric);
        assert_eq!(f_cu.z_start, 21);
        assert_eq!(b_cu.z_start, 14);
        assert_eq!(dielectric.z_start, 15);
        assert_eq!(dielectric.z_end, 21);
        assert_eq!(dielectric.cells, 6);
        assert_eq!(report.default_slice_z(), 21);
        assert_eq!(report.outline_loop_count, 1);
        assert!(!report.outline_fallback_bbox);
        assert!(report.pec_cells > 0 && report.fr4_cells > 0 && report.vacuum_cells > 0);
        assert_eq!(
            report.vacuum_cells + report.fr4_cells + report.pec_cells,
            report.total_cells()
        );
        assert!(report.copper_fill_fraction > 0.01 && report.copper_fill_fraction < 0.5);

        // Material checks at known cells. Board center trace: kicad x=110, y=106.
        let gx = 14 + ((110.0_f32 - 100.0) / 0.25_f32 - 0.5).round() as u32;
        let gy = 14 + ((112.0_f32 - 106.0) / 0.25_f32 - 0.5).round() as u32;
        assert_eq!(first.materials.get(gx, gy, 21).unwrap(), MaterialId::Pec);
        // FR-4 interior below the trace.
        assert_eq!(first.materials.get(gx, gy, 18).unwrap(), MaterialId::Fr4);
        // Top-left board corner cell (outside trace and pads) is air on F.Cu.
        assert_eq!(first.materials.get(16, 16, 21).unwrap(), MaterialId::Vacuum);
        // Ground plane on B.Cu covers the corner region.
        assert_eq!(first.materials.get(16, 16, 14).unwrap(), MaterialId::Pec);
        // Every copper/FR-4 cell stays strictly inside the board footprint and
        // away from CPML slabs and air margins.
        let [ox, oy, oz] = report.board_offset_cells;
        let [sx, sy, sz] = report.board_span_cells;
        for z in 0..report.grid_dims[2] {
            for y in 0..report.grid_dims[1] {
                for x in 0..report.grid_dims[0] {
                    if first.materials.get(x, y, z).unwrap() != MaterialId::Vacuum {
                        let in_board = x >= ox
                            && x < ox + sx
                            && y >= oy
                            && y < oy + sy
                            && z >= oz
                            && z < oz + sz;
                        assert!(in_board, "material leaked outside board at ({x},{y},{z})");
                        let in_cpml = x < report.cpml_margin_cells
                            || y < report.cpml_margin_cells
                            || z < report.cpml_margin_cells
                            || x >= report.grid_dims[0] - report.cpml_margin_cells
                            || y >= report.grid_dims[1] - report.cpml_margin_cells
                            || z >= report.grid_dims[2] - report.cpml_margin_cells;
                        assert!(!in_cpml, "material touched CPML slab at ({x},{y},{z})");
                    }
                }
            }
        }
        // Material packing is consistent with the voxel grid.
        let words = first.materials.pack_words();
        assert_eq!(words.len(), (first.materials.len()).div_ceil(16));
        assert_eq!(
            first.materials.count(MaterialId::Pec) as u64,
            report.pec_cells
        );
        // A normal 0.25 mm import triggers only the copper-thickness snap warning.
        assert_eq!(report.warnings.len(), 1, "warnings: {:?}", report.warnings);
        assert!(report.warnings[0].contains("copper layer"));
    }

    #[test]
    fn complex_fixture_features_are_present() {
        let board = complex_board();
        let options = test_options();
        let voxelized = voxelize_board(&board, &options).unwrap();
        let report = &voxelized.report;
        assert_eq!(report.stackup_source, StackupSource::Parsed);
        // 5 stackup layers: F.Cu, dielectric 1, In1.Cu, dielectric 2, B.Cu.
        assert_eq!(report.layers.len(), 5);
        assert_eq!(report.outline_loop_count, 1);
        assert!(!report.outline_fallback_bbox);
        assert!(report.warnings.iter().any(|w| w.contains("copper layer")));
        assert!(voxelized.materials.count(MaterialId::Pec) > 0);
        assert!(voxelized.materials.count(MaterialId::Fr4) > 0);

        // Inner-layer filled zone produces PEC cells on In1.Cu.
        let in1_z = report.copper_layer_z("In1.Cu").unwrap();
        let mut in1_pec = 0u64;
        for y in 0..report.grid_dims[1] {
            for x in 0..report.grid_dims[0] {
                if voxelized.materials.get(x, y, in1_z).unwrap() == MaterialId::Pec {
                    in1_pec += 1;
                }
            }
        }
        assert!(in1_pec > 100, "inner copper zone was not rasterized");
        // Inner copper layer outside zone/tracks defaults to FR-4 (embedded).
        let [ox, oy, _] = report.board_offset_cells;
        let mut in1_fr4 = 0u64;
        for y in oy..oy + report.board_span_cells[1] {
            for x in ox..ox + report.board_span_cells[0] {
                if voxelized.materials.get(x, y, in1_z).unwrap() == MaterialId::Fr4 {
                    in1_fr4 += 1;
                }
            }
        }
        assert!(in1_fr4 > 0, "inner copper layer has no FR-4 background");
    }

    #[test]
    fn synthetic_board_rasterizes_pads_tracks_and_orientation() {
        // 10 x 9 mm board, cell 0.5 mm, air 1, cpml 0. Bbox x 0..10, y 0..9.
        // Four widely separated pads exercise rect (rotated 90 deg), roundrect,
        // circle and oval rasterization, plus the KiCad y -> FDTD y flip.
        let text = r#"
(kicad_pcb (version 20260114)
  (layers (0 "F.Cu" signal) (31 "B.Cu" signal))
  (setup (stackup
    (layer "F.Cu" (type "copper") (thickness 0.035))
    (layer "dielectric 1" (type "core") (thickness 1.0) (epsilon_r 4.4))
    (layer "B.Cu" (type "copper") (thickness 0.035))
  ))
  (footprint "T:P" (layer "F.Cu") (at 5 4.5 0)
    (property "Reference" "U1" (at 0 0 0))
    (pad "1" smd rect (at -3 -2.5 90) (size 2.0 1.0) (layers "F.Cu"))
    (pad "2" smd roundrect (at 3 -2.5 0) (size 1.0 1.0) (roundrect_rratio 0.25) (layers "F.Cu"))
    (pad "3" smd circle (at -3 2.5 0) (size 0.8 0.8) (layers "F.Cu"))
    (pad "4" smd oval (at 3 2.5 0) (size 1.4 0.6) (layers "F.Cu"))
  )
  (gr_rect (start 0 0) (end 10 9) (layer "Edge.Cuts"))
)"#;
        let board = Board::parse(text).unwrap();
        let options = VoxelOptions {
            cell_mm: 0.5,
            air_margin_cells: 1,
            cpml_margin_cells: 0,
            ..Default::default()
        };
        let voxelized = voxelize_board(&board, &options).unwrap();
        let r = &voxelized.report;
        // span: ceil(10/0.5)=20, ceil(9/0.5)=18, z: B.Cu 1 + FR4 2 + F.Cu 1 = 4.
        assert_eq!(r.board_span_cells, [20, 18, 4]);
        assert_eq!(r.grid_dims, [22, 20, 6]);
        assert_eq!(r.board_offset_cells, [1, 1, 1]);
        assert_eq!(r.outline_loop_count, 1);
        let fz = r.copper_layer_z("F.Cu").unwrap();
        let cell_center = |gx: u32, gy: u32| -> Point2 {
            Point2::new(
                ((f64::from(gx) - 1.0 + 0.5) * 0.5) as f32,
                (9.0 - (f64::from(gy) - 1.0 + 0.5) * 0.5) as f32,
            )
        };
        // Local helper: cell index whose center is nearest and <= target
        // coordinate, then step offsets in cells from a pad-center anchor.
        let anchor = |x: f32, y: f32| -> (u32, u32) {
            let gx = (0.5 + f64::from(x) / 0.5).floor() as u32;
            let gy = (0.5 + f64::from(9.0 - y) / 0.5).floor() as u32;
            (gx, gy)
        };
        let pec =
            |gx: u32, gy: u32| voxelized.materials.get(gx, gy, fz).unwrap() == MaterialId::Pec;

        // Pad 1: center (2,2), rect 2.0 x 1.0 rotated +90 deg. On screen the
        // 2.0 mm dimension becomes vertical: local.x spans +-1.0 (vertical)
        // and local.y spans +-0.5 (horizontal), plus conservative margin.
        let (ax, ay) = anchor(2.0, 2.0);
        assert!(pec(ax, ay), "rotated rect pad center cell must be copper");
        assert!(pec(ax + 2, ay + 2), "conservative rotated-pad overfill");
        assert!(pec(ax, ay + 3), "vertical extent reaches gy+3 (1.25 mm)");
        assert!(
            !pec(ax + 3, ay),
            "horizontal extent stops before gx+3 (1.25 mm)"
        );
        assert!(
            !pec(ax, ay + 4),
            "vertical extent stops before gy+4 (1.75 mm)"
        );

        // Pad 2: center (8,2), roundrect 1.0 x 1.0, corner ratio 0.25.
        let (bx, by) = anchor(8.0, 2.0);
        assert!(pec(bx, by) && pec(bx + 1, by + 1));
        // Cell at (+0.75, +0.75) from the center lies in the rounded-off
        // corner of the conservative shape (a square rect would include it).
        assert!(
            !pec(bx + 2, by + 2),
            "roundrect corner should be clipped at (+0.75, +0.75)"
        );
        assert!(pec(bx + 2, by), "roundrect horizontal mid-cell is copper");
        assert!(!pec(bx + 3, by), "roundrect horizontal extent stops early");

        // Pad 3: center (2,7), circle diameter 0.8 mm.
        let (cx, cy) = anchor(2.0, 7.0);
        assert!(pec(cx, cy), "circle pad center cell must be copper");
        assert!(pec(cx + 1, cy), "circle covers +0.25 mm offset");
        assert!(!pec(cx + 2, cy), "circle does not reach +0.75 mm offset");

        // Pad 4: center (8,7), oval 1.4 x 0.6 mm (horizontal stadium).
        let (dx, dy) = anchor(8.0, 7.0);
        assert!(
            pec(dx, dy) && pec(dx + 2, dy),
            "oval long axis covers +0.75 mm"
        );
        assert!(
            !pec(dx + 2, dy + 2),
            "oval narrow axis stops before +0.75 mm"
        );
        assert!(pec(dx + 1, dy + 1), "oval covers +-0.25 mm diagonal");

        // Y flip check: KiCad y=2 (top of board) maps to high FDTD y indices
        // (gy=14 in an 18-cell-high board, above the grid mid-plane), while its
        // KiCad coordinate itself is near the board top. PPM rows are written
        // from high FDTD y (top) to low FDTD y (bottom).
        let top_pad_kicad = cell_center(ax, ay);
        assert!(
            top_pad_kicad.y < 4.5,
            "KiCad top pad should stay near KiCad y=2, got {}",
            top_pad_kicad.y
        );
        assert!(
            ay > r.grid_dims[1] / 2,
            "KiCad top (small y) must map to high FDTD y index, got gy={ay}"
        );
        let bottom_cell = cell_center(ax, 2);
        assert!(
            bottom_cell.y > 8.0,
            "low FDTD y index should map to large KiCad y, got {}",
            bottom_cell.y
        );
        assert_eq!(
            voxelized.materials.get(2, 2, fz).unwrap(),
            MaterialId::Vacuum
        );
        // No copper on outer layers at the board edge band outside pads.
        assert!(!pec(1, 1));
        assert!(!pec(20, 18));

        // Slice PPM export writes a valid P6 image with top-down rows.
        let dir = std::env::temp_dir().join("copperwave-kicad-slice-test");
        std::fs::create_dir_all(&dir).unwrap();
        let ppm_path = dir.join("slice.ppm");
        let stats = write_material_slice_ppm(&ppm_path, &voxelized, fz).unwrap();
        assert_eq!((stats.width, stats.height), (22, 20));
        assert_eq!(stats.vacuum_cells + stats.fr4_cells + stats.pec_cells, 440);
        let ppm = std::fs::read(&ppm_path).unwrap();
        assert!(ppm.starts_with(b"P6\n22 20\n255\n"));
        assert_eq!(ppm.len(), b"P6\n22 20\n255\n".len() + 22 * 20 * 3);
        // The top-left PPM pixel is FDTD (x=0, y=ny-1), which is vacuum; a
        // copper pixel on F.Cu must have the copper RGB color somewhere.
        let copper_rgb = material_color(MaterialId::Pec);
        let header = b"P6\n22 20\n255\n";
        assert!(
            ppm[header.len()..]
                .chunks_exact(3)
                .any(|pixel| pixel == copper_rgb)
        );
        // Out-of-range slice z is rejected cleanly.
        assert!(matches!(
            write_material_slice_ppm(&ppm_path, &voxelized, 99),
            Err(KicadError::InvalidOptions(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn thin_trace_and_substrate_emit_warnings_and_do_not_disappear() {
        let text = r#"
(kicad_pcb (version 20260114)
  (layers (0 "F.Cu" signal) (31 "B.Cu" signal))
  (setup (stackup
    (layer "F.Cu" (type "copper") (thickness 0.035))
    (layer "dielectric 1" (type "core") (thickness 0.40) (epsilon_r 4.4))
    (layer "B.Cu" (type "copper") (thickness 0.035))
  ))
  (segment (start 1 1) (end 5 1) (width 0.10) (layer "F.Cu"))
  (gr_rect (start 0 0) (end 6 3) (layer "Edge.Cuts"))
)"#;
        let board = Board::parse(text).unwrap();
        let options = VoxelOptions {
            cell_mm: 0.5,
            air_margin_cells: 1,
            cpml_margin_cells: 0,
            ..Default::default()
        };
        let voxelized = voxelize_board(&board, &options).unwrap();
        let report = &voxelized.report;
        assert!(report.pec_cells > 0, "thin trace disappeared");
        let joined = report.warnings.join("\n");
        assert!(joined.contains("narrower than cell size"), "{joined}");
        assert!(joined.contains("exceeds dielectric"), "{joined}");
        assert!(joined.contains("copper layer"), "{joined}");
        // FR-4 layer 0.4 mm < cell 0.5 -> snapped to 1 cell, not dropped.
        let dielectric = &report.layers[1];
        assert_eq!(dielectric.kind, StackupKind::Dielectric);
        assert_eq!(dielectric.cells, 1);
    }

    #[test]
    fn missing_stackup_and_empty_outline_fallback_warn() {
        let text = r#"
(kicad_pcb (version 20260114)
  (layers (0 "F.Cu" signal) (31 "B.Cu" signal))
  (pad "1" smd rect (size 1 1))
  (segment (start 2 2) (end 8 2) (width 0.5) (layer "F.Cu"))
  (via (at 4 4) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu"))
)"#;
        // Note: top-level (pad ...) is not a KiCad token and is skipped; the
        // segment and via provide the fallback geometry.
        let board = Board::parse(text).unwrap();
        let options = VoxelOptions {
            cell_mm: 0.5,
            air_margin_cells: 2,
            cpml_margin_cells: 2,
            ..Default::default()
        };
        let voxelized = voxelize_board(&board, &options).unwrap();
        let report = &voxelized.report;
        assert_eq!(report.stackup_source, StackupSource::Default);
        assert!(report.outline_fallback_bbox);
        assert_eq!(report.outline_loop_count, 1);
        assert_eq!(report.layers.len(), 3);
        let dielectric = &report.layers[1];
        assert!((dielectric.source_thickness_mm - 1.6).abs() < 1.0e-5);
        let f_cu = report.layer("F.Cu").unwrap();
        assert!((f_cu.source_thickness_mm - 0.035).abs() < 1.0e-5);
        let joined = report.warnings.join("\n");
        assert!(
            joined.contains("no usable (setup (stackup ...))"),
            "{joined}"
        );
        assert!(joined.contains("Edge.Cuts outline is empty"), "{joined}");
        assert!(report.pec_cells > 0);
    }

    #[test]
    fn completely_empty_board_is_rejected() {
        let board =
            Board::parse("(kicad_pcb (version 20260114) (layers (0 \"F.Cu\" signal)))").unwrap();
        let err = voxelize_board(&board, &test_options()).unwrap_err();
        assert!(matches!(err, KicadError::EmptyBoard(_)));
    }

    #[test]
    fn invalid_options_are_rejected() {
        let board = microstrip_board();
        let bad = VoxelOptions {
            cell_mm: 0.0,
            ..Default::default()
        };
        assert!(matches!(
            voxelize_board(&board, &bad),
            Err(KicadError::InvalidOptions(_))
        ));
        let bad = VoxelOptions {
            air_margin_cells: 0,
            ..Default::default()
        };
        assert!(matches!(
            voxelize_board(&board, &bad),
            Err(KicadError::InvalidOptions(_))
        ));
        let bad = VoxelOptions {
            default_epsilon_r: 1.0,
            ..Default::default()
        };
        assert!(matches!(
            voxelize_board(&board, &bad),
            Err(KicadError::InvalidOptions(_))
        ));
    }

    #[test]
    fn ring_hole_is_preserved_when_grid_resolves_it() {
        // 2 x 2 mm board on a 0.1 mm grid with a 1.0 mm drill / 1.6 mm via.
        // The 0.5 mm hole radius is much larger than the 0.0707 mm margin, so
        // the center must remain non-copper while the barrel wall is PEC.
        let text = r#"
(kicad_pcb (version 20260114)
  (layers (0 "F.Cu" signal) (31 "B.Cu" signal))
  (setup (stackup
    (layer "F.Cu" (type "copper") (thickness 0.035))
    (layer "dielectric 1" (type "core") (thickness 0.4) (epsilon_r 4.4))
    (layer "B.Cu" (type "copper") (thickness 0.035))
  ))
  (via (at 1.0 1.0) (size 1.6) (drill 1.0) (layers "F.Cu" "B.Cu"))
  (gr_rect (start 0 0) (end 2 2) (layer "Edge.Cuts"))
)"#;
        let board = Board::parse(text).unwrap();
        let options = VoxelOptions {
            cell_mm: 0.1,
            air_margin_cells: 1,
            cpml_margin_cells: 0,
            ..Default::default()
        };
        let voxelized = voxelize_board(&board, &options).unwrap();
        let report = &voxelized.report;
        let fz = report.copper_layer_z("F.Cu").unwrap();
        let die_z = report.layers[1].z_start;
        // Board bbox 2x2 -> 20x20 cells at offset (1,1); via center (1,1).
        // Cell centers: x = (gx-1+0.5)*0.1, y = 2 - (gy-1+0.5)*0.1.
        // Nearest four cell centers sit at distance sqrt(0.05^2+0.05^2)=0.0707
        // from (1,1); next ring is 0.158. Hole radius - margin = 0.429, so
        // cells within d < 0.429 stay non-copper.
        let center_cell = |gx: u32, gy: u32| (gx, gy);
        let gx = 11;
        let gy = 11;
        let near = center_cell(gx, gy);
        assert_ne!(
            voxelized.materials.get(near.0, near.1, fz).unwrap(),
            MaterialId::Pec,
            "hole center must not be copper when the grid resolves the drill"
        );
        assert_ne!(
            voxelized.materials.get(near.0, near.1, die_z).unwrap(),
            MaterialId::Pec,
            "hole center in the barrel must stay open"
        );
        // A cell at radius ~0.54 from the via center hits the annular ring.
        let ring_gx = 16; // x = (16-1+0.5)*0.1 = 1.55 -> dx = 0.55
        assert_eq!(
            voxelized.materials.get(ring_gx, 11, fz).unwrap(),
            MaterialId::Pec
        );
        // In the dielectric, radius 0.55 is outside the 0.525 barrel wall, so
        // the same cell is not copper; radius ~0.55 versus barrel 0.525.
        // Check a cell closer to the hole radius (0.45-0.525 range): x=1.45
        // -> gx=15 (center 1.45, dx=0.45), which lies inside inner-margin
        // 0.429 and barrel outer+margin, so it is PEC in the barrel.
        assert_eq!(
            voxelized.materials.get(15, 11, die_z).unwrap(),
            MaterialId::Pec
        );
    }
}
