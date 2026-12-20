//! Typed KiCad 10.x/11.x `.kicad_pcb` board model and S-expression parser.
//!
//! Coordinates are KiCad millimeters (`+x` right, `+y` down on the canvas).
//! Unknown top-level tokens and unknown children inside recognized items are
//! skipped gracefully; recognized items with missing/invalid required fields
//! are skipped with a warning rather than aborting the whole import.

use crate::error::KicadError;
use crate::geometry::{Point2, local_to_board};
use crate::sexpr::{SExpr, parse_single};

/// A copper, dielectric or other layer entry from the `(layers ...)` table.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerDef {
    /// KiCad layer ordinal.
    pub ordinal: u32,
    /// Layer name such as `F.Cu`, `In1.Cu`, `B.Cu`, `Edge.Cuts`.
    pub name: String,
    /// Layer type token (`signal`, `power`, `user`, ...).
    pub kind: String,
}

/// Stackup layer class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackupKind {
    /// Copper foil layer.
    Copper,
    /// Core / prepreg dielectric layer.
    Dielectric,
    /// Solder mask, silkscreen or other non-conductive stackup entry.
    Other,
}

/// One layer entry parsed from `(setup (stackup ...))`.
#[derive(Clone, Debug, PartialEq)]
pub struct StackupLayer {
    /// Layer name (`F.Cu`, `dielectric 1`, `B.Cu`, ...).
    pub name: String,
    /// Parsed layer kind.
    pub kind: StackupKind,
    /// Thickness in millimeters when present.
    pub thickness_mm: Option<f32>,
    /// Relative permittivity when present (dielectrics).
    pub epsilon_r: Option<f32>,
    /// Material string when present.
    pub material: Option<String>,
}

/// A net declared by `(net code "name")`.
#[derive(Clone, Debug, PartialEq)]
pub struct Net {
    /// Net code.
    pub code: u32,
    /// Net name.
    pub name: String,
}

/// Pad mounting technology.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadKind {
    /// Surface-mount pad.
    Smd,
    /// Plated through-hole pad.
    ThruHole,
    /// Non-plated through-hole (no copper).
    Npth,
    /// KiCad `connect` pad.
    Connect,
}

/// Pad copper shape.
#[derive(Clone, Debug, PartialEq)]
pub enum PadShape {
    /// Axis-aligned (before rotation) rectangle.
    Rect,
    /// Rounded rectangle with KiCad `roundrect_rratio` corner ratio.
    RoundRect {
        /// Corner radius as a fraction of the smaller pad dimension.
        corner_ratio: f32,
    },
    /// Circle (diameter = `size.x`).
    Circle,
    /// Oval / ellipse.
    Oval,
    /// Custom primitives pad (conservatively rasterized as its bounding box).
    Custom,
}

/// Footprint pad with absolute board placement.
#[derive(Clone, Debug, PartialEq)]
pub struct Pad {
    /// Pad number/name (`"1"`, `"GND"`, ...).
    pub name: String,
    /// Mounting technology.
    pub kind: PadKind,
    /// Copper shape.
    pub shape: PadShape,
    /// Absolute pad center in KiCad board millimeters.
    pub position: Point2,
    /// Pad local offset inside the footprint (before footprint rotation).
    pub local_position: Point2,
    /// Absolute pad orientation in degrees (KiCad stores the footprint-rotated
    /// orientation in the pad `(at ...)`).
    pub rotation_deg: f32,
    /// `(width, height)` in millimeters.
    pub size: (f32, f32),
    /// Optional `(drill_x, drill_y)` diameters in millimeters.
    pub drill: Option<(f32, f32)>,
    /// Raw layer names from `(layers ...)`.
    pub layers: Vec<String>,
    /// Net code when present.
    pub net: Option<u32>,
}

/// Footprint instance placed on the board.
#[derive(Clone, Debug, PartialEq)]
pub struct Footprint {
    /// Library identifier string from the footprint head.
    pub lib_id: String,
    /// Reference designator from `(property "Reference" ...)`.
    pub reference: String,
    /// Value from `(property "Value" ...)`.
    pub value: String,
    /// Footprint origin in board coordinates.
    pub position: Point2,
    /// Footprint rotation in degrees (KiCad CCW-on-screen convention).
    pub rotation_deg: f32,
    /// Footprint layer (`F.Cu` / `B.Cu` / ...).
    pub layer: String,
    /// Pads with absolute positions/orientations.
    pub pads: Vec<Pad>,
}

/// Track end-cap style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackCap {
    /// Round caps (KiCad default).
    Round,
    /// Flat / butt caps.
    Flat,
}

/// Straight copper track segment.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackSegment {
    /// Start point in board millimeters.
    pub start: Point2,
    /// End point in board millimeters.
    pub end: Point2,
    /// Trace width in millimeters.
    pub width: f32,
    /// Copper layer name.
    pub layer: String,
    /// Optional net code.
    pub net: Option<u32>,
    /// End-cap style.
    pub cap: TrackCap,
}

/// Curved copper track arc (`start -> mid -> end`).
#[derive(Clone, Debug, PartialEq)]
pub struct TrackArc {
    /// Arc start point.
    pub start: Point2,
    /// Arc midpoint on the curve.
    pub mid: Point2,
    /// Arc end point.
    pub end: Point2,
    /// Trace width in millimeters.
    pub width: f32,
    /// Copper layer name.
    pub layer: String,
    /// Optional net code.
    pub net: Option<u32>,
    /// End-cap style for the sampled polyline.
    pub cap: TrackCap,
}

/// Via / plated hole connecting two copper layers.
#[derive(Clone, Debug, PartialEq)]
pub struct Via {
    /// Via center in board millimeters.
    pub at: Point2,
    /// Outer annular diameter in millimeters.
    pub size: f32,
    /// Drill diameter in millimeters.
    pub drill: f32,
    /// Starting (upper) and ending (lower) copper layer names.
    pub layers: (String, String),
    /// Optional net code.
    pub net: Option<u32>,
}

/// One filled polygon island of a zone.
#[derive(Clone, Debug, PartialEq)]
pub struct ZoneFill {
    /// Copper layer of this fill island.
    pub layer: String,
    /// Polygon vertices in board millimeters.
    pub points: Vec<Point2>,
}

/// Copper zone with its outline polygon and filled islands.
#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    /// Optional net code.
    pub net: Option<u32>,
    /// Primary layer name (may be overridden by each fill island's layer).
    pub layer: String,
    /// Zone outline polygon.
    pub polygon: Vec<Point2>,
    /// Filled polygon islands exported by KiCad.
    pub filled_polygons: Vec<ZoneFill>,
}

/// Board outline primitive on the `Edge.Cuts` layer.
#[derive(Clone, Debug, PartialEq)]
pub enum EdgePrimitive {
    /// Straight outline segment.
    Line {
        /// Start point.
        start: Point2,
        /// End point.
        end: Point2,
    },
    /// Circular outline arc through three points.
    Arc {
        /// Arc start.
        start: Point2,
        /// Arc midpoint on the curve.
        mid: Point2,
        /// Arc end.
        end: Point2,
    },
    /// Axis-aligned rectangle outline.
    Rect {
        /// First corner.
        start: Point2,
        /// Opposite corner.
        end: Point2,
    },
    /// Full circle outline (`end` is a point on the circumference).
    Circle {
        /// Circle center.
        center: Point2,
        /// Point on the circumference (radius anchor).
        end: Point2,
    },
    /// Closed polygon outline.
    Polygon {
        /// Polygon vertices.
        points: Vec<Point2>,
    },
}

/// Parsed KiCad board.
#[derive(Clone, Debug, PartialEq)]
pub struct Board {
    /// `(version ...)` value.
    pub version: Option<u32>,
    /// `(generator ...)` string.
    pub generator: Option<String>,
    /// `(generator_version ...)` string.
    pub generator_version: Option<String>,
    /// `(general (thickness ...))` value in millimeters.
    pub general_thickness_mm: Option<f32>,
    /// Entries from the `(layers ...)` table.
    pub layers: Vec<LayerDef>,
    /// Copper layer names in top-to-bottom order (`F.Cu`, `In1.Cu`, ..., `B.Cu`).
    pub copper_layers: Vec<String>,
    /// Entries from `(setup (stackup ...))` in top-to-bottom order.
    pub stackup: Vec<StackupLayer>,
    /// True when a stackup with at least one copper and one dielectric layer
    /// was parsed from the file.
    pub stackup_parsed: bool,
    /// Declared nets.
    pub nets: Vec<Net>,
    /// Footprints and their absolute pads.
    pub footprints: Vec<Footprint>,
    /// Straight track segments.
    pub segments: Vec<TrackSegment>,
    /// Curved track arcs.
    pub arcs: Vec<TrackArc>,
    /// Vias.
    pub vias: Vec<Via>,
    /// Copper zones and their filled polygons.
    pub zones: Vec<Zone>,
    /// Raw `Edge.Cuts` primitives.
    pub edge_cuts: Vec<EdgePrimitive>,
    /// Non-fatal parser warnings for skipped malformed items.
    pub parse_warnings: Vec<String>,
}

impl Board {
    /// Parses a complete `.kicad_pcb` document.
    pub fn parse(text: &str) -> Result<Self, KicadError> {
        let root = parse_single(text)?;
        Self::from_sexpr(&root)
    }

    /// Builds a board from a parsed top-level `(kicad_pcb ...)` expression.
    pub fn from_sexpr(root: &SExpr) -> Result<Self, KicadError> {
        let items = root.list().ok_or_else(|| {
            KicadError::InvalidBoard(
                "top-level expression must be a (kicad_pcb ...) list".to_owned(),
            )
        })?;
        let head = items.first().and_then(SExpr::text);
        if head != Some("kicad_pcb") {
            return Err(KicadError::InvalidBoard(format!(
                "expected top-level (kicad_pcb ...), found ({}) at line {}, column {}",
                head.unwrap_or("?"),
                root.span.line,
                root.span.column
            )));
        }

        let mut board = Board {
            version: None,
            generator: None,
            generator_version: None,
            general_thickness_mm: None,
            layers: Vec::new(),
            copper_layers: Vec::new(),
            stackup: Vec::new(),
            stackup_parsed: false,
            nets: Vec::new(),
            footprints: Vec::new(),
            segments: Vec::new(),
            arcs: Vec::new(),
            vias: Vec::new(),
            zones: Vec::new(),
            edge_cuts: Vec::new(),
            parse_warnings: Vec::new(),
        };

        for item in items.iter().skip(1) {
            let Some(name) = item.head() else {
                continue;
            };
            match name {
                "version" => {
                    board.version = item.list().and_then(|l| l.get(1)).and_then(parse_u32_node);
                }
                "generator" => {
                    board.generator = item
                        .list()
                        .and_then(|l| l.get(1))
                        .and_then(SExpr::text)
                        .map(str::to_owned);
                }
                "generator_version" => {
                    board.generator_version = item
                        .list()
                        .and_then(|l| l.get(1))
                        .and_then(SExpr::text)
                        .map(str::to_owned);
                }
                "general" => {
                    board.general_thickness_mm = item.child("thickness").and_then(child_f32_at_1);
                }
                "layers" => {
                    parse_layers(item, &mut board.layers);
                }
                "setup" => {
                    if let Some(stackup) = item.child("stackup") {
                        parse_stackup(stackup, &mut board.stackup);
                    }
                }
                "net" => {
                    if let Some(net) = parse_net(item) {
                        board.nets.push(net);
                    }
                }
                "footprint" | "module" => {
                    if let Some(footprint) = parse_footprint(item, &mut board.parse_warnings) {
                        board.footprints.push(footprint);
                    }
                }
                "segment" => {
                    if let Some(segment) = parse_segment(item, &mut board.parse_warnings) {
                        board.segments.push(segment);
                    }
                }
                "arc" => {
                    if let Some(arc) = parse_track_arc(item, &mut board.parse_warnings) {
                        board.arcs.push(arc);
                    }
                }
                "via" => {
                    if let Some(via) = parse_via(item, &mut board.parse_warnings) {
                        board.vias.push(via);
                    }
                }
                "zone" => {
                    if let Some(zone) = parse_zone(item, &mut board.parse_warnings) {
                        board.zones.push(zone);
                    }
                }
                "gr_line" | "gr_arc" | "gr_rect" | "gr_circle" | "gr_poly" => {
                    if let Some(primitive) = parse_edge_primitive(item, &mut board.parse_warnings) {
                        board.edge_cuts.push(primitive);
                    }
                }
                _ => {
                    // Unknown / newer top-level tokens (images, dimensions,
                    // groups, embedded fonts, rules, ...) are skipped.
                }
            }
        }

        board.copper_layers = derive_copper_layers(&board.layers, &board.stackup);
        board.stackup_parsed = {
            let has_copper = board
                .stackup
                .iter()
                .any(|layer| layer.kind == StackupKind::Copper);
            let has_dielectric = board
                .stackup
                .iter()
                .any(|layer| layer.kind == StackupKind::Dielectric);
            has_copper && has_dielectric
        };
        Ok(board)
    }

    /// Resolves raw KiCad layer names (including `*.Cu` and `F&B.Cu`) to
    /// concrete copper layer names in top-to-bottom order.
    pub fn resolve_copper_layers<'a, I>(&self, names: I) -> Vec<String>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut selected: Vec<String> = Vec::new();
        for name in names {
            let mut push = |layer: &str| {
                if self.copper_layers.iter().any(|known| known == layer)
                    && !selected.iter().any(|existing| existing == layer)
                {
                    selected.push(layer.to_owned());
                }
            };
            match name {
                "*.Cu" => {
                    for layer in &self.copper_layers {
                        push(layer);
                    }
                }
                "F&B.Cu" => {
                    push("F.Cu");
                    push("B.Cu");
                }
                other => push(other),
            }
        }
        // Return in canonical top-to-bottom copper order.
        self.copper_layers
            .iter()
            .filter(|layer| selected.iter().any(|s| s == *layer))
            .cloned()
            .collect()
    }

    /// Index of a copper layer in top-to-bottom order.
    pub fn copper_layer_index(&self, name: &str) -> Option<usize> {
        self.copper_layers.iter().position(|layer| layer == name)
    }
}

// ---------------------------------------------------------------------------
// S-expression helper accessors (all panic-free)
// ---------------------------------------------------------------------------

fn parse_u32_node(node: &SExpr) -> Option<u32> {
    node.text()?.trim().parse::<u32>().ok()
}

fn parse_f32_node(node: &SExpr) -> Option<f32> {
    let value = node.text()?.trim().parse::<f32>().ok()?;
    value.is_finite().then_some(value)
}

fn child_text<'a>(expr: &'a SExpr, name: &str) -> Option<&'a str> {
    expr.child(name)?.list()?.get(1)?.text()
}

fn child_f32_at_1(expr: &SExpr) -> Option<f32> {
    expr.list()?.get(1).and_then(parse_f32_node)
}

fn child_f32(expr: &SExpr, name: &str) -> Option<f32> {
    expr.child(name).and_then(child_f32_at_1)
}

fn parse_point_pair(expr: &SExpr) -> Option<Point2> {
    let items = expr.list()?;
    let x = items.get(1).and_then(parse_f32_node)?;
    let y = items.get(2).and_then(parse_f32_node)?;
    Some(Point2::new(x, y))
}

fn parse_xy_point(node: &SExpr) -> Option<Point2> {
    if node.head() != Some("xy") {
        return None;
    }
    parse_point_pair(node)
}

fn child_point(expr: &SExpr, name: &str) -> Option<Point2> {
    parse_point_pair(expr.child(name)?)
}

fn parse_pts(pts_expr: &SExpr) -> Vec<Point2> {
    let mut points = Vec::new();
    if let Some(items) = pts_expr.list() {
        for item in items.iter().skip(1) {
            if let Some(point) = parse_xy_point(item) {
                points.push(point);
            }
        }
    }
    points
}

fn child_pts(expr: &SExpr) -> Option<Vec<Point2>> {
    let pts = expr.child("pts")?;
    Some(parse_pts(pts))
}

fn parse_at(expr: &SExpr) -> Option<(Point2, Option<f32>)> {
    let at = expr.child("at")?.list()?;
    let x = at.get(1).and_then(parse_f32_node)?;
    let y = at.get(2).and_then(parse_f32_node)?;
    let angle = at.get(3).and_then(parse_f32_node);
    Some((Point2::new(x, y), angle))
}

fn parse_cap(expr: &SExpr) -> TrackCap {
    match child_text(expr, "cap") {
        Some("flat") => TrackCap::Flat,
        _ => TrackCap::Round,
    }
}

fn parse_net(expr: &SExpr) -> Option<Net> {
    let items = expr.list()?;
    let code = items.get(1).and_then(parse_u32_node)?;
    let name = items.get(2).and_then(SExpr::text).unwrap_or("").to_owned();
    Some(Net { code, name })
}

fn parse_net_code(expr: &SExpr) -> Option<u32> {
    let net = expr.child("net")?;
    net.list()?.get(1).and_then(parse_u32_node)
}

fn push_warning(warnings: &mut Vec<String>, message: String) {
    if warnings.len() < 512 {
        warnings.push(message);
    }
}

// ---------------------------------------------------------------------------
// Layers / stackup
// ---------------------------------------------------------------------------

fn parse_layers(expr: &SExpr, layers: &mut Vec<LayerDef>) {
    let Some(items) = expr.list() else {
        return;
    };
    for item in items.iter().skip(1) {
        let Some(entry) = item.list() else {
            continue;
        };
        if entry.len() < 3 {
            continue;
        }
        let Some(ordinal) = parse_u32_node(&entry[0]) else {
            continue;
        };
        let Some(name) = entry[1].text() else {
            continue;
        };
        let kind = entry[2].text().unwrap_or("").to_owned();
        layers.push(LayerDef {
            ordinal,
            name: name.to_owned(),
            kind,
        });
    }
}

fn parse_stackup(stackup: &SExpr, layers: &mut Vec<StackupLayer>) {
    for layer_expr in stackup.children("layer") {
        let Some(items) = layer_expr.list() else {
            continue;
        };
        let Some(name) = items.get(1).and_then(SExpr::text) else {
            continue;
        };
        let layer_type = child_text(layer_expr, "type").unwrap_or("");
        let kind = if layer_type.eq_ignore_ascii_case("copper") {
            StackupKind::Copper
        } else if layer_type.eq_ignore_ascii_case("core")
            || layer_type.eq_ignore_ascii_case("prepreg")
            || layer_type.eq_ignore_ascii_case("dielectric")
            || name.to_ascii_lowercase().starts_with("dielectric")
        {
            StackupKind::Dielectric
        } else {
            StackupKind::Other
        };
        let thickness = child_f32(layer_expr, "thickness");
        let epsilon_r = child_f32(layer_expr, "epsilon_r");
        let material = child_text(layer_expr, "material").map(str::to_owned);
        layers.push(StackupLayer {
            name: name.to_owned(),
            kind,
            thickness_mm: thickness,
            epsilon_r,
            material,
        });
    }
}

fn derive_copper_layers(layers: &[LayerDef], stackup: &[StackupLayer]) -> Vec<String> {
    let mut table: Vec<(u32, String)> = layers
        .iter()
        .filter(|layer| {
            layer.name.ends_with(".Cu") && !layer.name.contains('*') && !layer.name.contains('&')
        })
        .map(|layer| (layer.ordinal, layer.name.clone()))
        .collect();
    table.sort_by_key(|(ordinal, _)| *ordinal);
    table.dedup_by(|a, b| a.1 == b.1);
    if table.len() >= 2 {
        return table.into_iter().map(|(_, name)| name).collect();
    }
    let from_stackup: Vec<String> = stackup
        .iter()
        .filter(|layer| layer.kind == StackupKind::Copper)
        .map(|layer| layer.name.clone())
        .collect();
    if from_stackup.len() >= 2 {
        return from_stackup;
    }
    vec!["F.Cu".to_owned(), "B.Cu".to_owned()]
}

// ---------------------------------------------------------------------------
// Footprints and pads
// ---------------------------------------------------------------------------

fn parse_footprint(expr: &SExpr, warnings: &mut Vec<String>) -> Option<Footprint> {
    let items = expr.list()?;
    let lib_id = items.get(1).and_then(SExpr::text).unwrap_or("").to_owned();
    let (position, rotation) = match parse_at(expr) {
        Some((position, rotation)) => (position, rotation.unwrap_or(0.0)),
        None => {
            push_warning(
                warnings,
                format!("skipped footprint '{lib_id}': missing or invalid (at x y [rot])"),
            );
            return None;
        }
    };
    let layer = child_text(expr, "layer").unwrap_or("F.Cu").to_owned();
    let mut reference = String::new();
    let mut value = String::new();
    for property in expr.children("property") {
        let Some(parts) = property.list() else {
            continue;
        };
        let key = parts.get(1).and_then(SExpr::text).unwrap_or("");
        let val = parts.get(2).and_then(SExpr::text).unwrap_or("");
        if key.eq_ignore_ascii_case("Reference") {
            reference = val.to_owned();
        } else if key.eq_ignore_ascii_case("Value") {
            value = val.to_owned();
        }
    }

    let mut pads = Vec::new();
    for pad_expr in expr.children("pad") {
        if let Some(pad) = parse_pad(pad_expr, position, rotation, &layer, &reference, warnings) {
            pads.push(pad);
        }
    }

    Some(Footprint {
        lib_id,
        reference,
        value,
        position,
        rotation_deg: rotation,
        layer,
        pads,
    })
}

fn parse_pad(
    expr: &SExpr,
    footprint_position: Point2,
    footprint_rotation_deg: f32,
    footprint_layer: &str,
    footprint_reference: &str,
    warnings: &mut Vec<String>,
) -> Option<Pad> {
    let items = expr.list()?;
    let name = items.get(1).and_then(SExpr::text).unwrap_or("").to_owned();
    let kind_text = items.get(2).and_then(SExpr::text).unwrap_or("");
    let kind = match kind_text {
        "smd" => PadKind::Smd,
        "thru_hole" => PadKind::ThruHole,
        "npth" => PadKind::Npth,
        "connect" => PadKind::Connect,
        other => {
            push_warning(
                warnings,
                format!(
                    "skipped pad '{name}' in footprint '{footprint_reference}': unknown pad type '{other}'"
                ),
            );
            return None;
        }
    };
    let shape_text = items.get(3).and_then(SExpr::text).unwrap_or("");
    let roundrect_rratio = child_f32(expr, "roundrect_rratio").unwrap_or(0.25);
    let shape = match shape_text {
        "rect" => PadShape::Rect,
        "roundrect" => PadShape::RoundRect {
            corner_ratio: roundrect_rratio,
        },
        "circle" => PadShape::Circle,
        "oval" => PadShape::Oval,
        "custom" => PadShape::Custom,
        other => {
            push_warning(
                warnings,
                format!(
                    "skipped pad '{name}' in footprint '{footprint_reference}': unknown shape '{other}'"
                ),
            );
            return None;
        }
    };

    let Some((local_position, angle)) = parse_at(expr) else {
        push_warning(
            warnings,
            format!("skipped pad '{name}' in footprint '{footprint_reference}': missing (at x y)"),
        );
        return None;
    };
    let Some(size_expr) = expr.child("size").and_then(parse_point_pair) else {
        push_warning(
            warnings,
            format!(
                "skipped pad '{name}' in footprint '{footprint_reference}': missing (size w h)"
            ),
        );
        return None;
    };
    if size_expr.x <= 0.0 || size_expr.y <= 0.0 {
        push_warning(
            warnings,
            format!("skipped pad '{name}' in footprint '{footprint_reference}': non-positive size"),
        );
        return None;
    }

    let drill = expr.child("drill").and_then(parse_drill);
    let mut layers: Vec<String> = expr
        .child("layers")
        .and_then(SExpr::list)
        .map(|parts| {
            parts
                .iter()
                .skip(1)
                .filter_map(SExpr::text)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if layers.is_empty() && kind == PadKind::Smd {
        layers.push(footprint_layer.to_owned());
    }

    let absolute_position =
        local_to_board(local_position, footprint_position, footprint_rotation_deg);
    let rotation_deg = angle.unwrap_or(footprint_rotation_deg);

    Some(Pad {
        name,
        kind,
        shape,
        position: absolute_position,
        local_position,
        rotation_deg,
        size: (size_expr.x, size_expr.y),
        drill,
        layers,
        net: parse_net_code(expr),
    })
}

fn parse_drill(expr: &SExpr) -> Option<(f32, f32)> {
    let items = expr.list()?;
    let mut numbers = Vec::new();
    for item in items.iter().skip(1) {
        if let Some(value) = parse_f32_node(item) {
            numbers.push(value);
        }
    }
    match numbers.as_slice() {
        [diameter] if *diameter > 0.0 => Some((*diameter, *diameter)),
        [x, y, ..] if *x > 0.0 && *y > 0.0 => Some((*x, *y)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Tracks, arcs, vias, zones
// ---------------------------------------------------------------------------

fn parse_segment(expr: &SExpr, warnings: &mut Vec<String>) -> Option<TrackSegment> {
    let start = child_point(expr, "start");
    let end = child_point(expr, "end");
    let width = child_f32(expr, "width");
    let layer = child_text(expr, "layer").map(str::to_owned);
    let (Some(start), Some(end), Some(width), Some(layer)) = (start, end, width, layer) else {
        push_warning(
            warnings,
            "skipped malformed (segment ...): missing start/end/width/layer".to_owned(),
        );
        return None;
    };
    if width <= 0.0 {
        push_warning(
            warnings,
            "skipped (segment ...) with non-positive width".to_owned(),
        );
        return None;
    }
    Some(TrackSegment {
        start,
        end,
        width,
        layer,
        net: parse_net_code(expr),
        cap: parse_cap(expr),
    })
}

fn parse_track_arc(expr: &SExpr, warnings: &mut Vec<String>) -> Option<TrackArc> {
    let start = child_point(expr, "start");
    let mid = child_point(expr, "mid");
    let end = child_point(expr, "end");
    let width = child_f32(expr, "width");
    let layer = child_text(expr, "layer").map(str::to_owned);
    let (Some(start), Some(mid), Some(end), Some(width), Some(layer)) =
        (start, mid, end, width, layer)
    else {
        push_warning(
            warnings,
            "skipped malformed track (arc ...): missing start/mid/end/width/layer".to_owned(),
        );
        return None;
    };
    if width <= 0.0 {
        push_warning(
            warnings,
            "skipped track (arc ...) with non-positive width".to_owned(),
        );
        return None;
    }
    Some(TrackArc {
        start,
        mid,
        end,
        width,
        layer,
        net: parse_net_code(expr),
        cap: parse_cap(expr),
    })
}

fn parse_via(expr: &SExpr, warnings: &mut Vec<String>) -> Option<Via> {
    let Some((at, _)) = parse_at(expr) else {
        push_warning(
            warnings,
            "skipped malformed (via ...): missing (at x y)".to_owned(),
        );
        return None;
    };
    let Some(size) = child_f32(expr, "size") else {
        push_warning(
            warnings,
            "skipped malformed (via ...): missing (size d)".to_owned(),
        );
        return None;
    };
    let Some(drill) = child_f32(expr, "drill") else {
        push_warning(
            warnings,
            "skipped malformed (via ...): missing (drill d)".to_owned(),
        );
        return None;
    };
    if size <= 0.0 || drill <= 0.0 {
        push_warning(
            warnings,
            "skipped (via ...) with non-positive size/drill".to_owned(),
        );
        return None;
    }
    let layers = expr
        .child("layers")
        .and_then(SExpr::list)
        .and_then(|parts| {
            let start = parts.get(1).and_then(SExpr::text)?;
            let end = parts.get(2).and_then(SExpr::text)?;
            Some((start.to_owned(), end.to_owned()))
        })
        .unwrap_or_else(|| ("F.Cu".to_owned(), "B.Cu".to_owned()));
    Some(Via {
        at,
        size,
        drill,
        layers,
        net: parse_net_code(expr),
    })
}

fn parse_zone(expr: &SExpr, warnings: &mut Vec<String>) -> Option<Zone> {
    let layer = child_text(expr, "layer")
        .map(str::to_owned)
        .or_else(|| {
            expr.child("layers")
                .and_then(SExpr::list)
                .and_then(|parts| parts.get(1).and_then(SExpr::text))
                .map(str::to_owned)
        })
        .unwrap_or_default();
    let polygon = expr
        .child("polygon")
        .and_then(child_pts)
        .unwrap_or_default();

    let mut filled_polygons = Vec::new();
    for fill in expr.children("filled_polygon") {
        let fill_layer = child_text(fill, "layer")
            .map(str::to_owned)
            .unwrap_or_else(|| layer.clone());
        let points = child_pts(fill).unwrap_or_default();
        if points.len() >= 3 {
            filled_polygons.push(ZoneFill {
                layer: fill_layer,
                points,
            });
        }
    }

    if filled_polygons.is_empty() {
        push_warning(
            warnings,
            format!(
                "zone on layer '{}' has no filled_polygon; outline only (not stamped as copper)",
                if layer.is_empty() { "?" } else { &layer }
            ),
        );
    }
    if polygon.len() < 3 && filled_polygons.is_empty() {
        push_warning(warnings, "skipped empty (zone ...)".to_owned());
        return None;
    }

    Some(Zone {
        net: parse_net_code(expr),
        layer,
        polygon,
        filled_polygons,
    })
}

// ---------------------------------------------------------------------------
// Edge.Cuts
// ---------------------------------------------------------------------------

fn parse_edge_primitive(expr: &SExpr, warnings: &mut Vec<String>) -> Option<EdgePrimitive> {
    let head = expr.head()?;
    if child_text(expr, "layer") != Some("Edge.Cuts") {
        return None;
    }
    match head {
        "gr_line" => {
            let start = child_point(expr, "start");
            let end = child_point(expr, "end");
            match (start, end) {
                (Some(start), Some(end)) => Some(EdgePrimitive::Line { start, end }),
                _ => {
                    push_warning(warnings, "skipped malformed Edge.Cuts gr_line".to_owned());
                    None
                }
            }
        }
        "gr_arc" => {
            let start = child_point(expr, "start");
            let mid = child_point(expr, "mid");
            let end = child_point(expr, "end");
            match (start, mid, end) {
                (Some(start), Some(mid), Some(end)) => Some(EdgePrimitive::Arc { start, mid, end }),
                _ => {
                    push_warning(
                        warnings,
                        "skipped malformed Edge.Cuts gr_arc (requires start/mid/end)".to_owned(),
                    );
                    None
                }
            }
        }
        "gr_rect" => {
            let start = child_point(expr, "start");
            let end = child_point(expr, "end");
            match (start, end) {
                (Some(start), Some(end)) => Some(EdgePrimitive::Rect { start, end }),
                _ => {
                    push_warning(warnings, "skipped malformed Edge.Cuts gr_rect".to_owned());
                    None
                }
            }
        }
        "gr_circle" => {
            let center = child_point(expr, "center");
            let end = child_point(expr, "end");
            match (center, end) {
                (Some(center), Some(end)) if center.distance(end) > 1.0e-5 => {
                    Some(EdgePrimitive::Circle { center, end })
                }
                _ => {
                    push_warning(warnings, "skipped malformed Edge.Cuts gr_circle".to_owned());
                    None
                }
            }
        }
        "gr_poly" => {
            let points = child_pts(expr).unwrap_or_default();
            if points.len() >= 3 {
                Some(EdgePrimitive::Polygon { points })
            } else {
                push_warning(
                    warnings,
                    "skipped malformed Edge.Cuts gr_poly (fewer than 3 points)".to_owned(),
                );
                None
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_ok(text: &str) -> Board {
        Board::parse(text).unwrap()
    }

    #[test]
    fn parses_minimal_board_with_pad_transform() {
        let text = r#"
(kicad_pcb (version 20260114) (generator "pcbnew") (generator_version "10.0")
  (general (thickness 1.6))
  (layers
    (0 "F.Cu" signal)
    (31 "B.Cu" signal)
    (44 "Edge.Cuts" user)
  )
  (setup (stackup
    (layer "F.Cu" (type "copper") (thickness 0.035))
    (layer "dielectric 1" (type "core") (thickness 1.6) (epsilon_r 4.4) (material "FR4"))
    (layer "B.Cu" (type "copper") (thickness 0.035))
  ))
  (net 0 "") (net 1 "GND")
  (footprint "Test:IC" (layer "F.Cu") (at 10 20 90)
    (property "Reference" "U1" (at 0 0 0) (layer "F.SilkS"))
    (property "Value" "TEST" (at 0 0 0) (layer "F.Fab"))
    (pad "1" smd roundrect (at 2 0 90) (size 1.2 0.8) (roundrect_rratio 0.25)
      (layers "F.Cu" "F.Mask" "F.Paste") (net 1 "GND"))
    (pad "2" smd circle (at 0 1 90) (size 0.7 0.7) (layers "F.Cu") (net 1))
  )
  (segment (start 0 0) (end 5 0) (width 0.25) (layer "F.Cu") (net 1) (cap flat))
  (arc (start 0 0) (mid 1 1) (end 2 0) (width 0.3) (layer "F.Cu") (net 1))
  (via blind (at 3 3) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net 1))
  (zone (net 1) (layer "B.Cu")
    (polygon (pts (xy 0 0) (xy 4 0) (xy 4 4) (xy 0 4)))
    (filled_polygon (layer "B.Cu") (pts (xy 0.5 0.5) (xy 3.5 0.5) (xy 3.5 3.5) (xy 0.5 3.5)))
  )
  (gr_rect (start 0 0) (end 20 15) (layer "Edge.Cuts"))
  (gr_line (start 0 0) (end 1 1) (layer "F.SilkS"))
)"#;
        let board = parse_ok(text);
        assert_eq!(board.version, Some(20260114));
        assert_eq!(board.generator.as_deref(), Some("pcbnew"));
        assert_eq!(board.generator_version.as_deref(), Some("10.0"));
        assert_eq!(board.general_thickness_mm, Some(1.6));
        assert_eq!(
            board.copper_layers,
            vec!["F.Cu".to_owned(), "B.Cu".to_owned()]
        );
        assert!(board.stackup_parsed);
        assert_eq!(board.stackup.len(), 3);
        assert_eq!(board.stackup[1].kind, StackupKind::Dielectric);
        assert_eq!(board.stackup[1].epsilon_r, Some(4.4));
        assert_eq!(board.nets.len(), 2);
        assert_eq!(board.footprints.len(), 1);
        let fp = &board.footprints[0];
        assert_eq!(fp.reference, "U1");
        assert_eq!(fp.value, "TEST");
        assert_eq!(fp.rotation_deg, 90.0);
        assert_eq!(fp.pads.len(), 2);
        // Local (2,0) rotated +90 on screen points up -> (10, 18).
        assert!((fp.pads[0].position.x - 10.0).abs() < 1.0e-5);
        assert!((fp.pads[0].position.y - 18.0).abs() < 1.0e-5);
        assert_eq!(fp.pads[0].rotation_deg, 90.0);
        assert_eq!(fp.pads[0].shape, PadShape::RoundRect { corner_ratio: 0.25 });
        assert_eq!(fp.pads[0].size, (1.2, 0.8));
        assert_eq!(fp.pads[0].net, Some(1));
        assert_eq!(fp.pads[1].position, Point2::new(11.0, 20.0));
        assert_eq!(fp.pads[1].shape, PadShape::Circle);
        assert_eq!(board.segments.len(), 1);
        assert_eq!(board.segments[0].cap, TrackCap::Flat);
        assert_eq!(board.arcs.len(), 1);
        assert_eq!(board.vias.len(), 1);
        assert_eq!(board.vias[0].layers, ("F.Cu".to_owned(), "B.Cu".to_owned()));
        assert_eq!(board.zones.len(), 1);
        assert_eq!(board.zones[0].filled_polygons.len(), 1);
        assert_eq!(board.edge_cuts.len(), 1);
        assert!(matches!(board.edge_cuts[0], EdgePrimitive::Rect { .. }));
        assert!(board.parse_warnings.is_empty());
    }

    #[test]
    fn unknown_tokens_are_skipped_and_malformed_items_warn() {
        let text = r#"
(kicad_pcb (version 20260114)
  (future_top_level (nested 1 2 3))
  (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (future (x 1)))
  (footprint "X:Y" (layer "F.Cu") (at 1 2) (future_child "ok")
    (pad "1" smd rect (at 0 0 0) (size 1 1) (layers "F.Cu") (custom_future 42))
    (pad "2" smd futuristic (at 0 0 0) (size 1 1))
    (pad "3" smd rect (at 0 0 0) (size -1 1))
  )
  (segment (start 0 0) (width 0.2) (layer "F.Cu"))
  (gr_line (start 0 0) (end 1 1) (layer "Edge.Cuts"))
  (unknown_atom)
)"#;
        let board = parse_ok(text);
        assert_eq!(board.footprints.len(), 1);
        assert_eq!(board.footprints[0].pads.len(), 1);
        assert!(board.footprints[0].pads[0].layers == vec!["F.Cu".to_owned()]);
        assert_eq!(board.segments.len(), 0);
        assert_eq!(board.edge_cuts.len(), 1);
        assert_eq!(board.parse_warnings.len(), 3);
        assert!(board.parse_warnings[0].contains("unknown shape"));
        assert!(board.parse_warnings[1].contains("non-positive size"));
        assert!(board.parse_warnings[2].contains("segment"));
    }

    #[test]
    fn malformed_top_level_is_rejected_with_position() {
        let err = Board::parse("(not_a_board (version 1))").unwrap_err();
        assert!(err.to_string().contains("expected top-level"));
        assert!(err.to_string().contains("line 1, column 1"));
        let err = Board::parse("(kicad_pcb (version 1)").unwrap_err();
        assert!(err.to_string().contains("unterminated list"));
    }

    #[test]
    fn wildcard_layer_resolution_and_missing_stackup_fallback() {
        let text = r#"
(kicad_pcb
  (layers (0 "F.Cu" signal) (1 "In1.Cu" power) (31 "B.Cu" signal))
  (gr_rect (start 0 0) (end 5 5) (layer "Edge.Cuts"))
)"#;
        let board = parse_ok(text);
        assert!(!board.stackup_parsed);
        assert_eq!(
            board.copper_layers,
            vec!["F.Cu".to_owned(), "In1.Cu".to_owned(), "B.Cu".to_owned()]
        );
        assert_eq!(
            board.resolve_copper_layers(["*.Cu"]),
            vec!["F.Cu".to_owned(), "In1.Cu".to_owned(), "B.Cu".to_owned()]
        );
        assert_eq!(
            board.resolve_copper_layers(["F&B.Cu", "F.Mask"]),
            vec!["F.Cu".to_owned(), "B.Cu".to_owned()]
        );
        assert!(board.resolve_copper_layers(["F.SilkS"]).is_empty());
    }
}
