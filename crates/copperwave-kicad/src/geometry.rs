//! 2D geometry primitives used by the KiCad parser, outline builder and
//! conservative voxelizer. All coordinates are in KiCad millimeters
//! (`+x` right, `+y` down on the board canvas).

use std::f64::consts::TAU;

/// A 2D point or vector in KiCad millimeters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point2 {
    /// x coordinate (right positive).
    pub x: f32,
    /// y coordinate (down positive in KiCad canvas coordinates).
    pub y: f32,
}

impl Point2 {
    /// Creates a point.
    #[inline]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    /// Euclidean distance to another point.
    #[inline]
    pub fn distance(self, other: Point2) -> f32 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        (dx * dx + dy * dy).sqrt()
    }
}

/// Axis-aligned 2D bounding box in millimeters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BBox2 {
    /// Minimum x.
    pub min_x: f32,
    /// Minimum y (top on the KiCad canvas, low FDTD y after the y flip).
    pub min_y: f32,
    /// Maximum x.
    pub max_x: f32,
    /// Maximum y.
    pub max_y: f32,
}

impl BBox2 {
    /// An empty bounding box (infinities).
    pub const fn empty() -> Self {
        Self {
            min_x: f32::INFINITY,
            min_y: f32::INFINITY,
            max_x: f32::NEG_INFINITY,
            max_y: f32::NEG_INFINITY,
        }
    }

    /// Creates a box from two opposite corners (order independent).
    pub fn from_corners(a: Point2, b: Point2) -> Self {
        Self {
            min_x: a.x.min(b.x),
            min_y: a.y.min(b.y),
            max_x: a.x.max(b.x),
            max_y: a.y.max(b.y),
        }
    }

    /// Creates a zero-area box containing a single point.
    pub fn from_point(point: Point2) -> Self {
        Self {
            min_x: point.x,
            min_y: point.y,
            max_x: point.x,
            max_y: point.y,
        }
    }

    /// Returns `true` when no point has been added.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.min_x > self.max_x || self.min_y > self.max_y
    }

    /// Expands the box to include `point`.
    #[inline]
    pub fn include_point(&mut self, point: Point2) {
        self.min_x = self.min_x.min(point.x);
        self.min_y = self.min_y.min(point.y);
        self.max_x = self.max_x.max(point.x);
        self.max_y = self.max_y.max(point.y);
    }

    /// Expands the box to include another box.
    #[inline]
    pub fn include_box(&mut self, other: BBox2) {
        if other.is_empty() {
            return;
        }
        self.min_x = self.min_x.min(other.min_x);
        self.min_y = self.min_y.min(other.min_y);
        self.max_x = self.max_x.max(other.max_x);
        self.max_y = self.max_y.max(other.max_y);
    }

    /// Returns a copy expanded by `margin` on every side.
    #[inline]
    pub fn expanded(&self, margin: f32) -> BBox2 {
        BBox2 {
            min_x: self.min_x - margin,
            min_y: self.min_y - margin,
            max_x: self.max_x + margin,
            max_y: self.max_y + margin,
        }
    }

    /// Width along x (zero for an empty box).
    #[inline]
    pub fn width(&self) -> f32 {
        if self.is_empty() {
            0.0
        } else {
            self.max_x - self.min_x
        }
    }

    /// Height along y (zero for an empty box).
    #[inline]
    pub fn height(&self) -> f32 {
        if self.is_empty() {
            0.0
        } else {
            self.max_y - self.min_y
        }
    }
}

/// Rotates a vector by `angle_deg` in KiCad's on-screen convention.
///
/// KiCad canvas coordinates have `+y` pointing down; a positive rotation is
/// counter-clockwise as seen on screen. In `(x, y_down)` components that is
/// `x' = x cos a + y sin a`, `y' = -x sin a + y cos a` (so `(1, 0)` rotated by
/// `+90 deg` points up to `(0, -1)`).
#[inline]
pub fn rotate_kicad(vector: Point2, angle_deg: f32) -> Point2 {
    let (sin_a, cos_a) = angle_deg.to_radians().sin_cos();
    Point2::new(
        vector.x * cos_a + vector.y * sin_a,
        -vector.x * sin_a + vector.y * cos_a,
    )
}

/// Transforms a local point into board coordinates: rotate by `angle_deg` and
/// translate to `origin`.
#[inline]
pub fn local_to_board(local: Point2, origin: Point2, angle_deg: f32) -> Point2 {
    let rotated = rotate_kicad(local, angle_deg);
    Point2::new(origin.x + rotated.x, origin.y + rotated.y)
}

/// Transforms a board point into the local frame of a rotated shape centered
/// at `center` with orientation `angle_deg` (inverse rotation).
#[inline]
pub fn board_to_local(point: Point2, center: Point2, angle_deg: f32) -> Point2 {
    rotate_kicad(
        Point2::new(point.x - center.x, point.y - center.y),
        -angle_deg,
    )
}

/// Shortest Euclidean distance from `point` to the closed segment `a..b`.
pub fn distance_point_segment(point: Point2, a: Point2, b: Point2) -> f32 {
    let abx = b.x - a.x;
    let aby = b.y - a.y;
    let len_sq = abx * abx + aby * aby;
    if len_sq <= 1.0e-20 {
        return point.distance(a);
    }
    let t = (((point.x - a.x) * abx + (point.y - a.y) * aby) / len_sq).clamp(0.0, 1.0);
    let proj = Point2::new(a.x + t * abx, a.y + t * aby);
    point.distance(proj)
}

/// Conservative point-in-track test.
///
/// The track has half-width `half_width` and is expanded by `margin` on all
/// sides. Round caps include the two end discs; flat caps test the expanded
/// rectangle (extended along the track by `margin`). Passing `margin = 0`
/// gives the exact geometric shape.
pub fn point_in_track(
    point: Point2,
    a: Point2,
    b: Point2,
    half_width: f32,
    margin: f32,
    round_cap: bool,
) -> bool {
    let radius = half_width + margin;
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1.0e-20 {
        return point.distance(a) <= radius;
    }
    if round_cap {
        return distance_point_segment(point, a, b) <= radius;
    }
    let len = len_sq.sqrt();
    let t = ((point.x - a.x) * dx + (point.y - a.y) * dy) / len_sq;
    let margin_t = margin / len;
    if t < -margin_t || t > 1.0 + margin_t {
        return false;
    }
    let cross = (point.x - a.x) * dy - (point.y - a.y) * dx;
    (cross / len).abs() <= radius
}

/// Tests whether a local-frame point lies inside an axis-aligned rounded
/// rectangle centered at the origin with half extents `half_w`, `half_h` and
/// corner radius `corner_radius`.
pub fn rounded_rect_contains(local: Point2, half_w: f32, half_h: f32, corner_radius: f32) -> bool {
    let hw = half_w.abs();
    let hh = half_h.abs();
    let r = corner_radius.clamp(0.0, hw.min(hh));
    let dx = local.x.abs() - (hw - r);
    let dy = local.y.abs() - (hh - r);
    if dx <= 0.0 && dy <= 0.0 {
        return true;
    }
    let ax = dx.max(0.0);
    let ay = dy.max(0.0);
    ax * ax + ay * ay <= r * r
}

/// Tests whether a local-frame point lies inside an axis-aligned ellipse.
pub fn ellipse_contains(local: Point2, radius_x: f32, radius_y: f32) -> bool {
    if radius_x <= 0.0 || radius_y <= 0.0 {
        return false;
    }
    let nx = local.x / radius_x;
    let ny = local.y / radius_y;
    nx * nx + ny * ny <= 1.0
}

/// Even-odd ray-casting point-in-polygon test. Boundary points are treated
/// inclusively when they lie on a horizontal ray crossing.
pub fn point_in_polygon(point: Point2, polygon: &[Point2]) -> bool {
    if polygon.len() < 3 {
        return false;
    }
    let px = f64::from(point.x);
    let py = f64::from(point.y);
    let mut inside = false;
    let mut previous = polygon[polygon.len() - 1];
    for &current in polygon {
        let xi = f64::from(current.x);
        let yi = f64::from(current.y);
        let xj = f64::from(previous.x);
        let yj = f64::from(previous.y);
        // Half-open edge rule avoids double counting vertices.
        let crosses = (yi > py) != (yj > py);
        if crosses {
            let x_intersection = (xj - xi) * (py - yi) / (yj - yi) + xi;
            if px < x_intersection {
                inside = !inside;
            }
        }
        previous = current;
    }
    inside
}

/// Unsigned polygon area (shoelace formula, mm^2).
pub fn polygon_area(polygon: &[Point2]) -> f32 {
    if polygon.len() < 3 {
        return 0.0;
    }
    let mut area = 0.0f64;
    let mut previous = polygon[polygon.len() - 1];
    for &current in polygon {
        area += f64::from(previous.x) * f64::from(current.y)
            - f64::from(current.x) * f64::from(previous.y);
        previous = current;
    }
    (0.5 * area.abs()) as f32
}

/// Bounding box of a point sequence.
pub fn points_bbox(points: &[Point2]) -> BBox2 {
    let mut bbox = BBox2::empty();
    for &point in points {
        bbox.include_point(point);
    }
    bbox
}

fn ccw_delta(start: f64, end: f64) -> f64 {
    let mut delta = (end - start).rem_euclid(TAU);
    if delta < 1.0e-12 {
        delta = 0.0;
    }
    delta
}

/// Samples a circular arc through `start -> mid -> end` into a polyline whose
/// maximum chord sagitta does not exceed `max_sagitta_mm`.
///
/// Returns `None` for degenerate inputs (coincident or collinear points, or a
/// closed start==end arc). The returned polyline includes both endpoints
/// exactly and has at least two points.
pub fn arc_points(
    start: Point2,
    mid: Point2,
    end: Point2,
    max_sagitta_mm: f32,
) -> Option<Vec<Point2>> {
    if !start.x.is_finite()
        || !start.y.is_finite()
        || !mid.x.is_finite()
        || !mid.y.is_finite()
        || !end.x.is_finite()
        || !end.y.is_finite()
    {
        return None;
    }
    if start.distance(end) <= 1.0e-6 {
        return None;
    }
    let ax = f64::from(start.x);
    let ay = f64::from(start.y);
    let bx = f64::from(mid.x);
    let by = f64::from(mid.y);
    let cx = f64::from(end.x);
    let cy = f64::from(end.y);

    let a2 = ax * ax + ay * ay;
    let b2 = bx * bx + by * by;
    let c2 = cx * cx + cy * cy;
    let d = 2.0 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
    if d.abs() < 1.0e-9 {
        return None;
    }
    let ux = (a2 * (by - cy) + b2 * (cy - ay) + c2 * (ay - by)) / d;
    let uy = (a2 * (cx - bx) + b2 * (ax - cx) + c2 * (bx - ax)) / d;
    let radius = ((ax - ux).powi(2) + (ay - uy).powi(2)).sqrt();
    if !radius.is_finite() || radius <= 0.0 {
        return None;
    }

    let a0 = (ay - uy).atan2(ax - ux);
    let am = (by - uy).atan2(bx - ux);
    let a1 = (cy - uy).atan2(cx - ux);
    let total_ccw = ccw_delta(a0, a1);
    if total_ccw <= 1.0e-12 {
        return None;
    }
    let mid_ccw = ccw_delta(a0, am);
    let sweep = if mid_ccw <= total_ccw + 1.0e-9 {
        total_ccw
    } else {
        total_ccw - TAU
    };

    let sag = f64::from(max_sagitta_mm.max(1.0e-4));
    let ratio = (1.0 - (sag / radius).min(2.0)).clamp(-1.0, 1.0);
    let max_step = 2.0 * ratio.acos();
    let segments = if max_step <= 1.0e-9 {
        4096
    } else {
        ((sweep.abs() / max_step).ceil() as usize).clamp(1, 4096)
    };

    let mut points = Vec::with_capacity(segments + 1);
    points.push(start);
    for step in 1..segments {
        let t = step as f64 / segments as f64;
        let angle = a0 + sweep * t;
        points.push(Point2::new(
            (ux + radius * angle.cos()) as f32,
            (uy + radius * angle.sin()) as f32,
        ));
    }
    points.push(end);
    Some(points)
}

/// Samples a full circle into a closed polygon (first point not repeated) with
/// maximum chord sagitta `max_sagitta_mm`.
pub fn circle_points(center: Point2, radius: f32, max_sagitta_mm: f32) -> Vec<Point2> {
    if !radius.is_finite() || radius <= 0.0 || !center.x.is_finite() || !center.y.is_finite() {
        return Vec::new();
    }
    let r = f64::from(radius);
    let sag = f64::from(max_sagitta_mm.max(1.0e-4));
    let ratio = (1.0 - (sag / r).min(2.0)).clamp(-1.0, 1.0);
    let max_step = 2.0 * ratio.acos();
    let segments = if max_step <= 1.0e-9 {
        4096
    } else {
        ((TAU / max_step).ceil() as usize).clamp(24, 4096)
    };
    let mut points = Vec::with_capacity(segments);
    for index in 0..segments {
        let angle = TAU * index as f64 / segments as f64;
        points.push(Point2::new(
            (f64::from(center.x) + r * angle.cos()) as f32,
            (f64::from(center.y) + r * angle.sin()) as f32,
        ));
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn kicad_rotation_is_ccw_on_screen() {
        let p = rotate_kicad(Point2::new(1.0, 0.0), 90.0);
        assert!(approx(p.x, 0.0, 1.0e-6) && approx(p.y, -1.0, 1.0e-6));
        let p = rotate_kicad(Point2::new(0.0, 1.0), 90.0);
        assert!(approx(p.x, 1.0, 1.0e-6) && approx(p.y, 0.0, 1.0e-6));
        let abs = local_to_board(Point2::new(2.0, 0.0), Point2::new(10.0, 20.0), 90.0);
        assert!(approx(abs.x, 10.0, 1.0e-5) && approx(abs.y, 18.0, 1.0e-5));
        let local = board_to_local(abs, Point2::new(10.0, 20.0), 90.0);
        assert!(approx(local.x, 2.0, 1.0e-5) && approx(local.y, 0.0, 1.0e-5));
    }

    #[test]
    fn polygon_point_and_bbox_helpers() {
        // L-shaped concave polygon.
        let poly = [
            Point2::new(0.0, 0.0),
            Point2::new(3.0, 0.0),
            Point2::new(3.0, 1.0),
            Point2::new(1.0, 1.0),
            Point2::new(1.0, 3.0),
            Point2::new(0.0, 3.0),
        ];
        assert!(point_in_polygon(Point2::new(0.5, 2.5), &poly));
        assert!(point_in_polygon(Point2::new(2.5, 0.5), &poly));
        assert!(!point_in_polygon(Point2::new(2.5, 2.5), &poly));
        assert!(!point_in_polygon(Point2::new(-0.5, 0.5), &poly));
        assert!(approx(polygon_area(&poly), 5.0, 1.0e-5));
        let bbox = points_bbox(&poly);
        assert_eq!(
            (bbox.min_x, bbox.min_y, bbox.max_x, bbox.max_y),
            (0.0, 0.0, 3.0, 3.0)
        );
        assert_eq!((bbox.width(), bbox.height()), (3.0, 3.0));
        assert!(BBox2::empty().is_empty());
    }

    #[test]
    fn segment_distance_and_round_flat_caps() {
        let a = Point2::new(0.0, 0.0);
        let b = Point2::new(4.0, 0.0);
        assert!(approx(
            distance_point_segment(Point2::new(2.0, 1.0), a, b),
            1.0,
            1.0e-6
        ));
        assert!(approx(
            distance_point_segment(Point2::new(5.0, 0.0), a, b),
            1.0,
            1.0e-6
        ));
        let beyond = Point2::new(4.15, 0.0);
        assert!(point_in_track(beyond, a, b, 0.2, 0.0, true));
        assert!(!point_in_track(beyond, a, b, 0.2, 0.0, false));
        assert!(point_in_track(Point2::new(4.15, 0.0), a, b, 0.2, 0.0, true));
        assert!(point_in_track(
            Point2::new(4.05, 0.0),
            a,
            b,
            0.2,
            0.2,
            false
        ));
        assert!(point_in_track(
            Point2::new(2.0, 0.35),
            a,
            b,
            0.2,
            0.2,
            false
        ));
        assert!(!point_in_track(
            Point2::new(2.0, 0.45),
            a,
            b,
            0.2,
            0.2,
            false
        ));
        // Zero-length degenerate track behaves as a disc.
        assert!(point_in_track(Point2::new(0.1, 0.0), a, a, 0.2, 0.0, false));
    }

    #[test]
    fn rounded_rect_and_ellipse_containment() {
        assert!(rounded_rect_contains(Point2::new(0.0, 0.0), 2.0, 1.0, 0.4));
        assert!(rounded_rect_contains(Point2::new(1.8, 0.8), 2.0, 1.0, 0.4));
        // Inside bounding box near the corner, but outside the rounded corner.
        assert!(!rounded_rect_contains(Point2::new(1.9, 0.9), 2.0, 1.0, 0.4));
        assert!(!rounded_rect_contains(
            Point2::new(1.95, 0.95),
            2.0,
            1.0,
            0.4
        ));
        assert!(!rounded_rect_contains(Point2::new(2.1, 0.5), 2.0, 1.0, 0.0));
        assert!(rounded_rect_contains(
            Point2::new(0.99, 0.99),
            2.0,
            1.0,
            0.0
        ));
        assert!(ellipse_contains(Point2::new(1.0, 0.0), 2.0, 1.0));
        assert!(!ellipse_contains(Point2::new(1.5, 0.8), 2.0, 1.0));
    }

    #[test]
    fn arc_and_circle_sampling_respect_sagitta_and_endpoints() {
        let start = Point2::new(2.0, 0.0);
        let mid = Point2::new(2.0_f32.sqrt(), 2.0_f32.sqrt());
        let end = Point2::new(0.0, 2.0);
        let pts = arc_points(start, mid, end, 0.05).unwrap();
        assert_eq!(pts[0], start);
        assert_eq!(*pts.last().unwrap(), end);
        assert!(pts.len() > 4);
        // Radius is 2; verify each sampled vertex lies on the circle.
        for p in &pts {
            assert!(approx((p.x * p.x + p.y * p.y).sqrt(), 2.0, 2.0e-3));
        }
        // Every chord sagitta must be <= requested bound (within fp tolerance).
        for pair in pts.windows(2) {
            let chord = pair[0].distance(pair[1]);
            let radius = 2.0f32;
            let half = (chord / (2.0 * radius)).clamp(-1.0, 1.0);
            let sag = radius * (1.0 - half.asin().cos());
            assert!(sag <= 0.05 + 1.0e-4, "sagitta {sag} too large");
        }
        // A clockwise sweep (mid below the chord) also follows the short arc.
        let mid_cw = Point2::new(2.0_f32.sqrt(), -2.0_f32.sqrt());
        let end_cw = Point2::new(0.0, -2.0);
        let pts_cw = arc_points(start, mid_cw, end_cw, 0.05).unwrap();
        assert_eq!(pts_cw[0], start);
        assert_eq!(*pts_cw.last().unwrap(), end_cw);
        assert!(pts_cw.iter().all(|p| p.y <= 1.0e-3));
        assert!(pts_cw.len() > 4);

        let circle = circle_points(Point2::new(1.0, 2.0), 3.0, 0.05);
        assert!(circle.len() >= 24);
        for p in &circle {
            assert!(approx(p.distance(Point2::new(1.0, 2.0)), 3.0, 1.0e-2));
        }
        assert!(arc_points(start, Point2::new(1.0, 1.0), end, 0.05).is_none()); // collinear
        assert!(arc_points(start, mid, start, 0.05).is_none());
    }
}
