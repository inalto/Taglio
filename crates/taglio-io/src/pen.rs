//! Incremental path builder shared by the importers.
use taglio_geometry::{Contour, Node, NodeId, PathData, Point, Segment};

#[derive(Default)]
pub(crate) struct Pen {
    path: PathData,
    cur: Vec<Node>,
    start: Option<Point>,
}
impl Pen {
    pub fn move_to(&mut self, p: Point) {
        self.flush(false);
        self.start = Some(p);
    }
    fn seg(&mut self, seg: Segment, p: Point) {
        if self.cur.is_empty() {
            // Drawing after `close` continues from the start of the closed contour.
            let s = self.start.unwrap_or(p);
            self.start = Some(s);
            self.cur.push(Node { id: NodeId(0), p: s, smooth: false, seg: Segment::Line });
        }
        if let Some(l) = self.cur.last_mut() {
            l.seg = seg;
        }
        let id = NodeId(self.cur.len() as u32);
        self.cur.push(Node { id, p, smooth: false, seg: Segment::Line });
    }
    pub fn line_to(&mut self, p: Point) {
        self.seg(Segment::Line, p);
    }
    pub fn cubic_to(&mut self, c1: Point, c2: Point, p: Point) {
        self.seg(Segment::Cubic { c1, c2 }, p);
    }
    pub fn quad_to(&mut self, q: Point, p: Point) {
        let a = self.current().unwrap_or(q);
        self.cubic_to(a.lerp(q, 2.0 / 3.0), p.lerp(q, 2.0 / 3.0), p);
    }
    pub fn arc_to(&mut self, bulge: f64, p: Point) {
        self.seg(if bulge.abs() < 1e-12 { Segment::Line } else { Segment::Arc { bulge } }, p);
    }
    pub fn close(&mut self) {
        self.flush(true);
    }
    pub fn current(&self) -> Option<Point> {
        self.cur.last().map(|n| n.p).or(self.start)
    }
    fn flush(&mut self, closed: bool) {
        let mut nodes = std::mem::take(&mut self.cur);
        if closed && nodes.len() > 2 && nodes[0].p.distance(nodes[nodes.len() - 1].p) < 1e-7 {
            nodes.pop();
        }
        if nodes.len() > 1 {
            self.path.contours.push(Contour { nodes, closed, explicit_start: false });
        }
    }
    pub fn finish(mut self) -> PathData {
        self.flush(false);
        self.path
    }
}

/// Append `sweep` radians of an arc around `c`, starting at the current point, as bulge arcs.
pub(crate) fn arc_by_center(pen: &mut Pen, c: Point, sweep: f64) {
    let Some(a) = pen.current() else { return };
    let n = (sweep.abs() / (std::f64::consts::PI + 1e-9)).ceil().clamp(1.0, 64.0) as usize;
    let step = sweep / n as f64;
    for i in 1..=n {
        let v = taglio_geometry::Affine::rotate(step * i as f64) * (a - c).to_point();
        pen.arc_to((step / 4.0).tan(), c + v.to_vec2());
    }
}
/// Full circle as two closed half arcs starting at angle zero.
pub(crate) fn circle(c: Point, r: f64) -> PathData {
    let mut p = Pen::default();
    p.move_to(Point::new(c.x + r, c.y));
    p.arc_to(1.0, Point::new(c.x - r, c.y));
    p.arc_to(1.0, Point::new(c.x + r, c.y));
    p.close();
    p.finish()
}
/// Elliptic arc `c + a cos t + b sin t` for `t0..t0 + sweep`, appended as cubics.
pub(crate) fn ellipse_arc(pen: &mut Pen, c: Point, a: taglio_geometry::Vec2, b: taglio_geometry::Vec2, t0: f64, sweep: f64) {
    let n = (sweep.abs() / (std::f64::consts::FRAC_PI_4 + 1e-9)).ceil().clamp(1.0, 64.0) as usize;
    let d = sweep / n as f64;
    let k = 4.0 / 3.0 * (d / 4.0).tan();
    let at = |t: f64| (a * t.cos() + b * t.sin(), b * t.cos() - a * t.sin());
    for i in 0..n {
        let ((p0, d0), (p1, d1)) = (at(t0 + d * i as f64), at(t0 + d * (i + 1) as f64));
        pen.cubic_to(c + p0 + d0 * k, c + p1 - d1 * k, c + p1);
    }
}
