//! Node-based paths made of lines, circular arcs and cubic Béziers.
use crate::{GeometryError, Result};
use kurbo::{Affine, BezPath, CubicBez, ParamCurve, ParamCurveNearest, PathEl, Point, Rect, Shape as _, Vec2};
use serde::{Deserialize, Serialize};

/// Stable handle of a node inside its contour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(pub u32);

/// The primitive leading from a node to the next one.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub enum Segment {
    #[default]
    Line,
    /// Circular arc; bulge = tan(sweep / 4), positive is counter-clockwise.
    Arc {
        bulge: f64,
    },
    Cubic {
        c1: Point,
        c2: Point,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub p: Point,
    #[serde(default)]
    pub smooth: bool,
    #[serde(default)]
    pub seg: Segment,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Contour {
    pub nodes: Vec<Node>,
    pub closed: bool,
    /// The user picked this start point; planners must respect it.
    #[serde(default)]
    pub explicit_start: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PathData {
    pub contours: Vec<Contour>,
}

/// Flattened contour. Closed polylines do not repeat the first point.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Polyline {
    pub pts: Vec<Point>,
    pub closed: bool,
}

/// Centre, radius, start angle and signed sweep of an arc given by its bulge.
pub fn arc_params(a: Point, b: Point, bulge: f64) -> Option<(Point, f64, f64, f64)> {
    let chord = b - a;
    let len = chord.hypot();
    if len < 1e-12 || bulge.abs() < 1e-12 || !bulge.is_finite() {
        return None;
    }
    let sweep = 4.0 * bulge.atan();
    let radius = len * (1.0 + bulge * bulge) / (4.0 * bulge.abs());
    // Signed distance from the chord midpoint to the centre, along the left normal.
    let h = len * (1.0 - bulge * bulge) / (4.0 * bulge);
    let n = Vec2::new(-chord.y, chord.x) / len;
    let c = a.midpoint(b) + n * h;
    Some((c, radius, (a - c).atan2(), sweep))
}

fn arc_steps(r: f64, sweep: f64, tol: f64) -> usize {
    let t = tol.max(1e-6);
    let step = if r <= t { std::f64::consts::FRAC_PI_2 } else { 2.0 * (1.0 - t / r).acos() };
    ((sweep.abs() / step.max(1e-4)).ceil() as usize).clamp(1, 20_000)
}

impl Segment {
    pub fn eval(&self, a: Point, b: Point, t: f64) -> Point {
        match *self {
            Segment::Line => a.lerp(b, t),
            Segment::Arc { bulge } => match arc_params(a, b, bulge) {
                Some((c, r, a0, sw)) => c + Vec2::from_angle(a0 + sw * t) * r,
                None => a.lerp(b, t),
            },
            Segment::Cubic { c1, c2 } => CubicBez::new(a, c1, c2, b).eval(t),
        }
    }
    /// Unit tangent at `t`; zero for degenerate segments.
    pub fn tangent(&self, a: Point, b: Point, t: f64) -> Vec2 {
        let e = 1e-4;
        let (t0, t1) = ((t - e).max(0.0), (t + e).min(1.0));
        let d = self.eval(a, b, t1) - self.eval(a, b, t0);
        if d.hypot() < 1e-15 { Vec2::ZERO } else { d.normalize() }
    }
    pub fn length(&self, a: Point, b: Point) -> f64 {
        use kurbo::ParamCurveArclen;
        match *self {
            Segment::Line => a.distance(b),
            Segment::Arc { bulge } => arc_params(a, b, bulge).map_or(a.distance(b), |(_, r, _, s)| r * s.abs()),
            Segment::Cubic { c1, c2 } => CubicBez::new(a, c1, c2, b).arclen(1e-6),
        }
    }
    /// Split at `t`, returning both halves and the point between them.
    pub fn split(&self, a: Point, b: Point, t: f64) -> (Segment, Point, Segment) {
        let p = self.eval(a, b, t);
        match *self {
            Segment::Line => (Segment::Line, p, Segment::Line),
            Segment::Arc { bulge } => {
                let s = 4.0 * bulge.atan();
                (Segment::Arc { bulge: (s * t / 4.0).tan() }, p, Segment::Arc { bulge: (s * (1.0 - t) / 4.0).tan() })
            }
            Segment::Cubic { c1, c2 } => {
                let c = CubicBez::new(a, c1, c2, b);
                let (l, r) = (c.subsegment(0.0..t), c.subsegment(t..1.0));
                (Segment::Cubic { c1: l.p1, c2: l.p2 }, p, Segment::Cubic { c1: r.p1, c2: r.p2 })
            }
        }
    }
    pub fn reversed(&self) -> Segment {
        match *self {
            Segment::Line => Segment::Line,
            Segment::Arc { bulge } => Segment::Arc { bulge: -bulge },
            Segment::Cubic { c1, c2 } => Segment::Cubic { c1: c2, c2: c1 },
        }
    }
    /// Append flattened points, excluding the start point and including the end point.
    pub fn flatten_into(&self, a: Point, b: Point, tol: f64, out: &mut Vec<Point>) {
        match *self {
            Segment::Line => out.push(b),
            Segment::Arc { bulge } => {
                if let Some((c, r, a0, sw)) = arc_params(a, b, bulge) {
                    let n = arc_steps(r, sw, tol);
                    out.extend((1..n).map(|i| c + Vec2::from_angle(a0 + sw * i as f64 / n as f64) * r));
                }
                out.push(b);
            }
            Segment::Cubic { c1, c2 } => {
                // Equal parameter steps, whose chord error is bounded by the second differences. Libraries
                // that place points by curvature divide by zero on some curves with inflections.
                let bend = (a.to_vec2() - c1.to_vec2() * 2.0 + c2.to_vec2())
                    .hypot()
                    .max((c1.to_vec2() - c2.to_vec2() * 2.0 + b.to_vec2()).hypot());
                let n = (0.75 * bend / tol.max(1e-9)).sqrt().ceil().clamp(1.0, 100_000.0) as usize;
                out.extend((1..n).map(|i| self.eval(a, b, i as f64 / n as f64)));
                out.push(b);
            }
        }
    }
    /// Equivalent cubic segments (one for lines and curves, several for arcs).
    pub fn to_cubics(&self, a: Point, b: Point) -> Vec<(Point, Point, Point)> {
        match *self {
            Segment::Line => vec![(a.lerp(b, 1.0 / 3.0), a.lerp(b, 2.0 / 3.0), b)],
            Segment::Cubic { c1, c2 } => vec![(c1, c2, b)],
            Segment::Arc { bulge } => {
                let Some((c, r, a0, sw)) = arc_params(a, b, bulge) else {
                    return Segment::Line.to_cubics(a, b);
                };
                let n = (sw.abs() / (std::f64::consts::FRAC_PI_4 + 1e-9)).ceil().max(1.0) as usize;
                let d = sw / n as f64;
                let k = 4.0 / 3.0 * (d / 4.0).tan() * r;
                (0..n)
                    .map(|i| {
                        let (s, e) = (a0 + d * i as f64, a0 + d * (i + 1) as f64);
                        let (vs, ve) = (Vec2::from_angle(s), Vec2::from_angle(e));
                        let end = if i + 1 == n { b } else { c + ve * r };
                        (c + vs * r + Vec2::new(-vs.y, vs.x) * k, c + ve * r - Vec2::new(-ve.y, ve.x) * k, end)
                    })
                    .collect()
            }
        }
    }
}

impl Contour {
    pub fn from_points(pts: impl IntoIterator<Item = Point>, closed: bool) -> Self {
        let nodes = pts.into_iter().enumerate().map(|(i, p)| Node { id: NodeId(i as u32), p, smooth: false, seg: Segment::Line });
        Self { nodes: nodes.collect(), closed, explicit_start: false }
    }
    pub fn next_id(&self) -> NodeId {
        NodeId(self.nodes.iter().map(|n| n.id.0 + 1).max().unwrap_or(0))
    }
    pub fn push(&mut self, p: Point, seg: Segment) {
        let id = self.next_id();
        self.nodes.push(Node { id, p, smooth: false, seg });
    }
    pub fn segment_count(&self) -> usize {
        match (self.nodes.len(), self.closed) {
            (0, _) => 0,
            (n, true) if n > 1 => n,
            (n, _) => n - 1,
        }
    }
    /// Segment `i` with its end points.
    pub fn segment(&self, i: usize) -> (Point, Segment, Point) {
        let n = &self.nodes[i];
        (n.p, n.seg, self.nodes[(i + 1) % self.nodes.len()].p)
    }
    pub fn segments(&self) -> impl Iterator<Item = (Point, Segment, Point)> + '_ {
        (0..self.segment_count()).map(|i| self.segment(i))
    }
    pub fn index_of(&self, id: NodeId) -> Result<usize> {
        self.nodes.iter().position(|n| n.id == id).ok_or(GeometryError::NoSuchNode)
    }
    pub fn flatten(&self, tol: f64) -> Polyline {
        let mut pts = Vec::with_capacity(self.nodes.len() + 1);
        if let Some(f) = self.nodes.first() {
            pts.push(f.p);
        }
        for (a, s, b) in self.segments() {
            s.flatten_into(a, b, tol, &mut pts);
        }
        if self.closed && pts.len() > 1 {
            pts.pop();
        }
        pts.dedup_by(|a, b| a.distance_squared(*b) < 1e-18);
        Polyline { pts, closed: self.closed }
    }
    pub fn length(&self) -> f64 {
        self.segments().map(|(a, s, b)| s.length(a, b)).sum()
    }
    pub fn bounds(&self) -> Option<Rect> {
        let first = self.nodes.first()?.p;
        let mut r = Rect::from_points(first, first);
        for (a, s, b) in self.segments() {
            r = r.union_pt(b);
            match s {
                Segment::Line => {}
                Segment::Cubic { c1, c2 } => r = r.union(CubicBez::new(a, c1, c2, b).bounding_box()),
                Segment::Arc { bulge } => {
                    if let Some((c, rad, a0, sw)) = arc_params(a, b, bulge) {
                        for q in 0..4 {
                            let ang = q as f64 * std::f64::consts::FRAC_PI_2;
                            let tau = std::f64::consts::TAU;
                            let d = if sw > 0.0 { (ang - a0).rem_euclid(tau) } else { (a0 - ang).rem_euclid(tau) };
                            if d <= sw.abs() {
                                r = r.union_pt(c + Vec2::from_angle(ang) * rad);
                            }
                        }
                    }
                }
            }
        }
        Some(r)
    }
    /// Signed area; positive for counter-clockwise contours. Open contours are treated as closed.
    pub fn signed_area(&self) -> f64 {
        self.flatten(0.01).signed_area()
    }
    pub fn reverse(&mut self) {
        if self.nodes.len() < 2 {
            return;
        }
        let n = self.nodes.len();
        let segs: Vec<Segment> = self.nodes.iter().map(|n| n.seg.reversed()).collect();
        self.nodes.reverse();
        // After reversal node j is old node n-1-j; its outgoing segment is the old one arriving there.
        for j in 0..n {
            let old = n - 1 - j;
            self.nodes[j].seg = if old > 0 {
                segs[old - 1]
            } else if self.closed {
                segs[n - 1]
            } else {
                Segment::Line
            };
        }
        if self.closed {
            // Keep the same start node.
            self.nodes.rotate_right(1);
        }
    }
    pub fn set_start(&mut self, id: NodeId) -> Result<()> {
        let i = self.index_of(id)?;
        if self.closed {
            self.nodes.rotate_left(i);
        } else if i == self.nodes.len() - 1 {
            self.reverse();
        } else if i != 0 {
            return Err(GeometryError::Invalid("an open path can only start at one of its ends".into()));
        }
        self.explicit_start = true;
        Ok(())
    }
    pub fn transform(&mut self, m: Affine) {
        let c = m.as_coeffs();
        let det = c[0] * c[3] - c[1] * c[2];
        let scale = c[0].hypot(c[1]).max(c[2].hypot(c[3])).max(1e-300);
        let similar =
            (c[0].hypot(c[1]) - c[2].hypot(c[3])).abs() < 1e-9 * scale && (c[0] * c[2] + c[1] * c[3]).abs() < 1e-9 * scale * scale;
        if !similar && self.nodes.iter().any(|n| matches!(n.seg, Segment::Arc { .. })) {
            self.arcs_to_cubics();
        }
        for n in &mut self.nodes {
            n.p = m * n.p;
            match &mut n.seg {
                Segment::Line => {}
                Segment::Arc { bulge } => {
                    if det < 0.0 {
                        *bulge = -*bulge
                    }
                }
                Segment::Cubic { c1, c2 } => {
                    *c1 = m * *c1;
                    *c2 = m * *c2;
                }
            }
        }
    }
    pub fn arcs_to_cubics(&mut self) {
        let mut out = Contour { nodes: vec![], closed: self.closed, explicit_start: self.explicit_start };
        let mut next = self.next_id().0;
        let count = self.segment_count();
        for (i, n) in self.nodes.iter().enumerate() {
            if i < count && matches!(n.seg, Segment::Arc { .. }) {
                let (a, s, b) = self.segment(i);
                let cs = s.to_cubics(a, b);
                let mut id = n.id;
                let mut p = n.p;
                for (k, (c1, c2, e)) in cs.iter().enumerate() {
                    out.nodes.push(Node { id, p, smooth: k > 0 || n.smooth, seg: Segment::Cubic { c1: *c1, c2: *c2 } });
                    id = NodeId(next);
                    next += 1;
                    p = *e;
                }
            } else {
                out.nodes.push(*n);
            }
        }
        *self = out;
    }
    pub fn start(&self) -> Option<Point> {
        self.nodes.first().map(|n| n.p)
    }
    pub fn end(&self) -> Option<Point> {
        if self.closed { self.start() } else { self.nodes.last().map(|n| n.p) }
    }
    /// Nearest position: (segment index, parameter, point, distance).
    pub fn nearest(&self, q: Point) -> Option<(usize, f64, Point, f64)> {
        let mut best: Option<(usize, f64, Point, f64)> = None;
        for (i, (a, s, b)) in self.segments().enumerate() {
            let t = match s {
                Segment::Line => kurbo::Line::new(a, b).nearest(q, 1e-9).t,
                Segment::Cubic { c1, c2 } => CubicBez::new(a, c1, c2, b).nearest(q, 1e-6).t,
                Segment::Arc { bulge } => arc_params(a, b, bulge).map_or_else(
                    || kurbo::Line::new(a, b).nearest(q, 1e-9).t,
                    |(c, _, a0, sw)| {
                        let tau = std::f64::consts::TAU;
                        let ang = (q - c).atan2();
                        let d = if sw > 0.0 { (ang - a0).rem_euclid(tau) } else { (a0 - ang).rem_euclid(tau) };
                        if d <= sw.abs() {
                            d / sw.abs()
                        } else if q.distance(a) < q.distance(b) {
                            0.0
                        } else {
                            1.0
                        }
                    },
                ),
            };
            let p = s.eval(a, b, t);
            let d = p.distance(q);
            if best.is_none_or(|x| d < x.3) {
                best = Some((i, t, p, d));
            }
        }
        best
    }
}

impl Polyline {
    pub fn new(pts: Vec<Point>, closed: bool) -> Self {
        Self { pts, closed }
    }
    pub fn signed_area(&self) -> f64 {
        let Some(&o) = self.pts.first() else { return 0.0 };
        let n = self.pts.len();
        (0..n).map(|i| (self.pts[i] - o).cross(self.pts[(i + 1) % n] - o)).sum::<f64>() * 0.5
    }
    pub fn length(&self) -> f64 {
        let open: f64 = self.pts.windows(2).map(|w| w[0].distance(w[1])).sum();
        match (self.closed, self.pts.first(), self.pts.last()) {
            (true, Some(a), Some(b)) => open + a.distance(*b),
            _ => open,
        }
    }
    pub fn bounds(&self) -> Option<Rect> {
        let f = *self.pts.first()?;
        Some(self.pts.iter().fold(Rect::from_points(f, f), |r, p| r.union_pt(*p)))
    }
    /// Even-odd point containment.
    pub fn contains(&self, q: Point) -> bool {
        let n = self.pts.len();
        let mut inside = false;
        for i in 0..n {
            let (a, b) = (self.pts[i], self.pts[(i + 1) % n]);
            if (a.y > q.y) != (b.y > q.y) && q.x < (b.x - a.x) * (q.y - a.y) / (b.y - a.y) + a.x {
                inside = !inside;
            }
        }
        inside
    }
    /// Line segments, including the closing one.
    pub fn edges(&self) -> impl Iterator<Item = (Point, Point)> + '_ {
        let n = self.pts.len();
        let m = if self.closed && n > 1 { n } else { n.saturating_sub(1) };
        (0..m).map(move |i| (self.pts[i], self.pts[(i + 1) % n]))
    }
    /// Point and unit tangent at arc length `s` (clamped to the ends).
    pub fn at_length(&self, s: f64) -> Option<(Point, Vec2)> {
        let mut left = s.max(0.0);
        let mut last = None;
        for (a, b) in self.edges() {
            let l = a.distance(b);
            if l < 1e-12 {
                continue;
            }
            let dir = (b - a) / l;
            if left <= l {
                return Some((a + dir * left, dir));
            }
            left -= l;
            last = Some((b, dir));
        }
        last
    }
    pub fn to_contour(&self) -> Contour {
        Contour::from_points(self.pts.iter().copied(), self.closed)
    }
}

impl PathData {
    pub fn is_empty(&self) -> bool {
        self.contours.iter().all(|c| c.nodes.is_empty())
    }
    pub fn from_polylines(p: impl IntoIterator<Item = Polyline>) -> Self {
        Self { contours: p.into_iter().map(|p| p.to_contour()).collect() }
    }
    pub fn line(a: Point, b: Point) -> Self {
        Self { contours: vec![Contour::from_points([a, b], false)] }
    }
    /// Rectangle with its corner at (x, y); a positive radius rounds the corners.
    pub fn rect(r: Rect, radius: f64) -> Self {
        let rad = radius.clamp(0.0, r.width().min(r.height()) / 2.0);
        let (x0, y0, x1, y1) = (r.x0, r.y0, r.x1, r.y1);
        if rad <= 1e-9 {
            return Self { contours: vec![Contour::from_points([(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(Point::from), true)] };
        }
        let arc = Segment::Arc { bulge: (std::f64::consts::PI / 8.0).tan() };
        let pts = [
            ((x0 + rad, y0), Segment::Line),
            ((x1 - rad, y0), arc),
            ((x1, y0 + rad), Segment::Line),
            ((x1, y1 - rad), arc),
            ((x1 - rad, y1), Segment::Line),
            ((x0 + rad, y1), arc),
            ((x0, y1 - rad), Segment::Line),
            ((x0, y0 + rad), arc),
        ];
        let mut c = Contour { closed: true, ..Default::default() };
        for (p, s) in pts {
            c.push(p.into(), s);
        }
        let mut path = Self { contours: vec![c] };
        crate::hygiene::remove_zero_length(&mut path, 1e-9);
        path
    }
    pub fn ellipse(center: Point, rx: f64, ry: f64) -> Self {
        let mut c = Contour { closed: true, ..Default::default() };
        let b = Segment::Arc { bulge: (std::f64::consts::PI / 8.0).tan() };
        for v in [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)] {
            c.push(v.into(), b);
        }
        for n in &mut c.nodes {
            n.smooth = true;
        }
        c.transform(Affine::new([rx, 0.0, 0.0, ry, center.x, center.y]));
        Self { contours: vec![c] }
    }
    pub fn polygon(center: Point, radius: f64, sides: u32) -> Result<Self> {
        if !(3..=1000).contains(&sides) {
            return Err(GeometryError::Invalid(format!("a polygon needs 3 to 1000 sides, got {sides}")));
        }
        let pts = (0..sides)
            .map(|i| center + Vec2::from_angle(std::f64::consts::FRAC_PI_2 + std::f64::consts::TAU * i as f64 / sides as f64) * radius);
        Ok(Self { contours: vec![Contour::from_points(pts, true)] })
    }
    pub fn from_bez(b: &BezPath) -> Self {
        let mut out = Self::default();
        let mut cur: Option<Contour> = None;
        let mut close = |c: Option<Contour>, closed: bool| {
            if let Some(mut c) = c {
                if closed && c.nodes.len() > 1 {
                    let (f, l) = (c.nodes[0].p, c.nodes[c.nodes.len() - 1].p);
                    if f.distance(l) < 1e-9 {
                        c.nodes.pop();
                    }
                }
                c.closed = closed;
                if !c.nodes.is_empty() {
                    out.contours.push(c);
                }
            }
        };
        let mut start = Point::ZERO;
        let set = |c: &mut Contour, s: Segment, p: Point| {
            if let Some(l) = c.nodes.last_mut() {
                l.seg = s;
            }
            c.push(p, Segment::Line);
        };
        for el in b.elements() {
            if !matches!(el, PathEl::MoveTo(_) | PathEl::ClosePath) && cur.is_none() {
                cur = Some(Contour::from_points([start], false));
            }
            match (*el, cur.as_mut()) {
                (PathEl::MoveTo(p), _) => {
                    close(cur.take(), false);
                    start = p;
                    cur = Some(Contour::from_points([p], false));
                }
                (PathEl::LineTo(p), Some(c)) => set(c, Segment::Line, p),
                (PathEl::QuadTo(q, p), Some(c)) => {
                    let a = c.nodes[c.nodes.len() - 1].p;
                    set(c, Segment::Cubic { c1: a.lerp(q, 2.0 / 3.0), c2: p.lerp(q, 2.0 / 3.0) }, p)
                }
                (PathEl::CurveTo(c1, c2, p), Some(c)) => set(c, Segment::Cubic { c1, c2 }, p),
                (PathEl::ClosePath, _) => close(cur.take(), true),
                _ => {}
            }
        }
        close(cur.take(), false);
        out.contours.retain(|c| c.nodes.len() > 1);
        out
    }
    pub fn to_bez(&self) -> BezPath {
        let mut b = BezPath::new();
        for c in &self.contours {
            let Some(s) = c.start() else { continue };
            b.move_to(s);
            for (a, s, e) in c.segments() {
                match s {
                    Segment::Line => b.line_to(e),
                    _ => s.to_cubics(a, e).into_iter().for_each(|(c1, c2, p)| b.curve_to(c1, c2, p)),
                }
            }
            if c.closed {
                b.close_path();
            }
        }
        b
    }
    pub fn from_svg(d: &str) -> Result<Self> {
        BezPath::from_svg(d).map(|b| Self::from_bez(&b)).map_err(|e| GeometryError::Invalid(format!("SVG path: {e}")))
    }
    pub fn transform(&mut self, m: Affine) {
        self.contours.iter_mut().for_each(|c| c.transform(m));
    }
    pub fn transformed(&self, m: Affine) -> Self {
        let mut s = self.clone();
        s.transform(m);
        s
    }
    pub fn bounds(&self) -> Option<Rect> {
        crate::union_bounds(self.contours.iter().map(Contour::bounds))
    }
    pub fn flatten(&self, tol: f64) -> Vec<Polyline> {
        self.contours.iter().filter(|c| c.nodes.len() > 1).map(|c| c.flatten(tol)).collect()
    }
    pub fn length(&self) -> f64 {
        self.contours.iter().map(Contour::length).sum()
    }
    pub fn open_count(&self) -> usize {
        self.contours.iter().filter(|c| !c.closed).count()
    }
    pub fn node_count(&self) -> usize {
        self.contours.iter().map(|c| c.nodes.len()).sum()
    }
    pub fn reverse(&mut self) {
        self.contours.iter_mut().for_each(Contour::reverse);
    }
    /// Even-odd containment across all closed contours.
    pub fn contains(&self, p: Point, tol: f64) -> bool {
        self.contours.iter().filter(|c| c.closed && c.flatten(tol).contains(p)).count() % 2 == 1
    }
    /// Nearest position: (contour, segment, parameter, point, distance).
    pub fn nearest(&self, q: Point) -> Option<(usize, usize, f64, Point, f64)> {
        self.contours
            .iter()
            .enumerate()
            .filter_map(|(i, c)| c.nearest(q).map(|(s, t, p, d)| (i, s, t, p, d)))
            .min_by(|a, b| a.4.total_cmp(&b.4))
    }
}
