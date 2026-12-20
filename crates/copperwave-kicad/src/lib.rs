//! # CopperWave KiCad Front-End (Stage 3)
//!
//! Zero-dependency (std + `copperwave-core`) KiCad 10.x/11.x `.kicad_pcb`
//! S-expression parser and deterministic conservative 3D voxelizer.
//!
//! ## Pipeline
//!
//! 1. [`parse_kicad_pcb`] parses the S-expression document into a typed
//!    [`Board`] (stackup, nets, footprints/pads, tracks, arcs, vias, zones,
//!    `Edge.Cuts` primitives). Unknown KiCad tokens are skipped gracefully.
//! 2. [`voxelize_board`] builds closed outline loops from `Edge.Cuts`, applies
//!    the stackup (or 1.6 mm FR-4 + 35 um copper defaults), fills the substrate
//!    with FR-4, stamps conservative PEC copper for tracks, arcs, pads, vias
//!    and filled zones, and returns a [`Grid`](copperwave_core::Grid) +
//!    [`MaterialGrid`](copperwave_core::MaterialGrid) ready for
//!    `FdtdSolver::new_with_ports`.
//! 3. [`write_material_slice_ppm`] exports a P6 material slice for inspection.
//!
//! ## Coordinate mapping (KiCad -> FDTD)
//!
//! - KiCad canvas coordinates: `+x` right, `+y` down, units millimeters.
//! - FDTD grid: `+x` right, `+y` up in the top view (KiCad y is flipped), `+z`
//!   from the bottom of the stackup toward the top (B.Cu lowest, F.Cu highest).
//! - Cell center mapping for interior grid indices `(gx, gy, gz)`:
//!   `kicad_x = bbox.min_x + (gx - offset_x + 0.5) * cell_mm`,
//!   `kicad_y = bbox.max_y - (gy - offset_y + 0.5) * cell_mm`.
//!   The board footprint starts at `offset = cpml_margin_cells +
//!   air_margin_cells`, so neither copper nor FR-4 can touch a CPML slab.
//! - KiCad footprint `(at x y rot)` rotates local pad offsets by `rot` in the
//!   CCW-on-screen convention (`(1,0)` rotated +90 deg points up `(0,-1)`).
//!   Pad `(at x y angle)` angles are treated as absolute orientation (KiCad's
//!   board-file convention); when omitted they inherit the footprint rotation.
//!
//! ## Conservative rasterization
//!
//! Copper shapes are tested at cell centers with a conservative disk dilation
//! of `0.5 * cell_mm * sqrt(2)` (half the cell diagonal). A cell is marked PEC
//! whenever its square can intersect the shape, so sub-cell traces, arcs, pad
//! rings and via barrels never disappear. Substrate/copper layers thinner than
//! one cell are snapped to one z cell. Vias and plated through-holes stamp
//! annular rings on their connected copper layers and a plated barrel annulus
//! across the z span between them; when the drill radius is smaller than the
//! conservative margin the hole is closed conservatively and reported.

pub mod board;
pub mod error;
pub mod geometry;
pub mod sexpr;
pub mod voxel;

pub use board::{
    Board, EdgePrimitive, Footprint, LayerDef, Net, Pad, PadKind, PadShape, StackupKind,
    StackupLayer, TrackArc, TrackCap, TrackSegment, Via, Zone, ZoneFill,
};
pub use error::KicadError;
pub use geometry::{
    BBox2, Point2, arc_points, board_to_local, circle_points, distance_point_segment,
    ellipse_contains, local_to_board, point_in_polygon, point_in_track, points_bbox, polygon_area,
    rotate_kicad, rounded_rect_contains,
};
pub use sexpr::{SExpr, SExprKind, SexprError, Span, parse_sexprs, parse_single};
pub use voxel::{
    LayerZRange, MaterialSliceStats, StackupSource, VoxelOptions, VoxelReport, VoxelizedBoard,
    material_color, voxelize_board, write_material_slice_ppm,
};

/// Parses a complete `.kicad_pcb` text document into a typed [`Board`].
///
/// This is a convenience wrapper around [`Board::parse`].
pub fn parse_kicad_pcb(text: &str) -> Result<Board, KicadError> {
    Board::parse(text)
}
