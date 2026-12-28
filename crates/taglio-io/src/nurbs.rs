//! B-splines to cubic Béziers: exact for polynomial splines up to degree three, otherwise within
//! a tolerance.
use crate::pen::Pen;
use taglio_geometry::{PathData, Point, Segment, Vec2};

const MAX_DEGREE: usize = 15;
/// Homogeneous control point.
type H = [f64; 3];

pub(crate) struct Spline {
    pub degree: usize,
    pub knots: Vec<f64>,
    pub points: Vec<Point>,
    /// Empty for polynomial splines.
    pub weights: Vec<f64>,
}
impl Spline {
    fn check(&self) -> Result<(), &'static str> {
        let (p, n) = (self.degree, self.points.len());
        if !(1..=MAX_DEGREE).contains(&p) {
            return Err("its degree is not supported");
        }
        if n <= p || self.knots.len() != n + p + 1 {
            return Err("its knots and control points do not match");
        }
        if self.knots.iter().any(|k| !k.is_finite()) || self.knots.windows(2).any(|w| w[1] < w[0]) || self.knots[n] - self.knots[p] <= 0.0 {
            return Err("its knots are not in ascending order");
        }
        if !self.weights.is_empty() && (self.weights.len() != n || self.weights.iter().any(|w| !(w.is_finite() && *w > 0.0))) {
            return Err("its weights are invalid");
        }
        Ok(())
    }
    fn homogeneous(&self) -> Vec<H> {
        let w = |i: usize| self.weights.get(i).copied().unwrap_or(1.0);
        self.points.iter().enumerate().map(|(i, p)| [p.x * w(i), p.y * w(i), w(i)]).collect()
    }
    /// One Bézier piece of the spline's own degree for every non-empty knot span. Its control
    /// points are blossom values, evaluated with de Boor's scheme.
    fn beziers(&self) -> Vec<Vec<H>> {
        let (p, u, c) = (self.degree, &self.knots, self.homogeneous());
        let spans = (p..c.len()).filter(|&k| u[k] < u[k + 1]);
        let piece = |k: usize| {
            let control = |ends: usize| {
                let mut d = c[k - p..=k].to_vec();
                for r in 1..=p {
                    let t = if r <= ends { u[k + 1] } else { u[k] };
                    for j in (r..=p).rev() {
                        let (lo, hi) = (u[j + k - p], u[j + 1 + k - r]);
                        let a = (t - lo) / (hi - lo);
                        d[j] = std::array::from_fn(|i| d[j - 1][i] * (1.0 - a) + d[j][i] * a);
                    }
                }
                d[p]
            };
            (0..=p).map(control).collect()
        };
        spans.map(piece).collect()
    }
    pub fn to_path(&self, tol: f64) -> Result<PathData, &'static str> {
        self.check()?;
        let rational = self.weights.windows(2).any(|w| (w[0] - w[1]).abs() > 1e-12 * w[0]);
        let mut pen = Pen::default();
        let flat = |h: H| Point::new(h[0] / h[2], h[1] / h[2]);
        for (i, b) in self.beziers().iter().enumerate() {
            if i == 0 {
                pen.move_to(flat(b[0]));
            }
            match (&b[..], rational) {
                (_, true) => fit(&mut pen, b, 0.0, 1.0, tol, 0),
                ([_, e], _) => pen.line_to(flat(*e)),
                ([_, q, e], _) => pen.quad_to(flat(*q), flat(*e)),
                ([_, c1, c2, e], _) => pen.cubic_to(flat(*c1), flat(*c2), flat(*e)),
                _ => fit(&mut pen, b, 0.0, 1.0, tol, 0),
            }
        }
        let p = pen.finish();
        if p.is_empty() { Err("it has no length") } else { Ok(p) }
    }
}
/// Point and derivative of a rational Bézier piece (de Casteljau).
fn eval(b: &[H], t: f64) -> (Point, Vec2) {
    let mut w = [[0.0; 3]; MAX_DEGREE + 1];
    let n = b.len();
    w[..n].copy_from_slice(b);
    for k in (2..n).rev() {
        for i in 0..k {
            w[i] = std::array::from_fn(|d| w[i][d] * (1.0 - t) + w[i + 1][d] * t);
        }
    }
    let q: H = std::array::from_fn(|d| w[0][d] * (1.0 - t) + w[1][d] * t);
    let dq: H = std::array::from_fn(|d| (w[1][d] - w[0][d]) * (n - 1) as f64);
    let p = Point::new(q[0] / q[2], q[1] / q[2]);
    (p, Vec2::new(dq[0] - p.x * dq[2], dq[1] - p.y * dq[2]) / q[2])
}
/// Hermite cubics, halved until they stay within the tolerance.
fn fit(pen: &mut Pen, b: &[H], t0: f64, t1: f64, tol: f64, depth: u32) {
    let ((p0, d0), (p1, d1)) = (eval(b, t0), eval(b, t1));
    let k = (t1 - t0) / 3.0;
    let (c1, c2) = (p0 + d0 * k, p1 - d1 * k);
    let c = Segment::Cubic { c1, c2 };
    // Comparing at equal parameters overestimates the distance, so this is safe.
    let ok = (1..8).all(|i| {
        let s = i as f64 / 8.0;
        c.eval(p0, p1, s).distance(eval(b, t0 + (t1 - t0) * s).0) <= tol * 0.5
    });
    if ok || depth >= 12 {
        pen.cubic_to(c1, c2, p1);
    } else {
        let m = (t0 + t1) / 2.0;
        fit(pen, b, t0, m, tol, depth + 1);
        fit(pen, b, m, t1, tol, depth + 1);
    }
}
/// Natural cubic spline through points, parametrised by chord length.
pub(crate) fn through_points(pts: &[Point], closed: bool) -> PathData {
    let mut p: Vec<Point> = pts.to_vec();
    p.dedup_by(|a, b| a.distance(*b) < 1e-9);
    if closed && p.len() > 2 && p[0].distance(p[p.len() - 1]) > 1e-9 {
        p.push(p[0]);
    }
    let mut pen = Pen::default();
    let n = p.len();
    if n < 2 {
        return pen.finish();
    }
    let h: Vec<f64> = p.windows(2).map(|w| w[0].distance(w[1])).collect();
    // Tangents m from the tridiagonal continuity equations (Thomas algorithm).
    let (mut c, mut m) = (vec![0.0; n], vec![Vec2::ZERO; n]);
    let slope = |i: usize| (p[i + 1] - p[i]) / h[i];
    for i in 0..n {
        let (lo, di, up, r) = if i == 0 {
            (0.0, 2.0, 1.0, slope(0) * 3.0)
        } else if i == n - 1 {
            (1.0, 2.0, 0.0, slope(n - 2) * 3.0)
        } else {
            (h[i], 2.0 * (h[i - 1] + h[i]), h[i - 1], (slope(i - 1) * h[i] + slope(i) * h[i - 1]) * 3.0)
        };
        let (pc, pm) = if i == 0 { (0.0, Vec2::ZERO) } else { (c[i - 1], m[i - 1]) };
        let den = di - lo * pc;
        c[i] = up / den;
        m[i] = (r - pm * lo) / den;
    }
    for i in (0..n - 1).rev() {
        m[i] = m[i] - m[i + 1] * c[i];
    }
    pen.move_to(p[0]);
    for i in 0..n - 1 {
        pen.cubic_to(p[i] + m[i] * (h[i] / 3.0), p[i + 1] - m[i + 1] * (h[i] / 3.0), p[i + 1]);
    }
    if closed {
        pen.close();
    }
    pen.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn de_boor(s: &Spline, t: f64) -> Point {
        let (p, n) = (s.degree, s.points.len());
        let k = (s.knots.partition_point(|x| *x <= t) - 1).clamp(p, n - 1);
        let h = s.homogeneous();
        let mut d: Vec<H> = (0..=p).map(|j| h[j + k - p]).collect();
        for r in 1..=p {
            for j in (r..=p).rev() {
                let a = (t - s.knots[j + k - p]) / (s.knots[j + 1 + k - r] - s.knots[j + k - p]);
                d[j] = std::array::from_fn(|i| d[j - 1][i] * (1. - a) + d[j][i] * a);
            }
        }
        Point::new(d[p][0] / d[p][2], d[p][1] / d[p][2])
    }
    fn pts() -> Vec<Point> {
        [(0., 0.), (10., 20.), (25., 18.), (30., -5.), (45., 3.), (60., 10.), (70., 0.)].map(Point::from).to_vec()
    }
    fn check(s: &Spline, tol: f64) {
        let path = s.to_path(0.001).unwrap();
        assert_eq!(path.contours.len(), 1);
        let (lo, hi) = (s.knots[s.degree], s.knots[s.points.len()]);
        for i in 0..=200 {
            let q = de_boor(s, lo + (hi - lo) * i as f64 / 200.);
            let d = path.nearest(q).unwrap().4;
            assert!(d < tol, "{d} at {i}, degree {}", s.degree);
        }
        let c = &path.contours[0];
        assert!(c.start().unwrap().distance(de_boor(s, lo)) < 1e-9 && c.end().unwrap().distance(de_boor(s, hi)) < 1e-9);
    }
    #[test]
    fn clamped_and_open_knots() {
        for degree in 1..=5usize {
            let n = pts().len();
            let clamped = (0..n + degree + 1).map(|i| (i as f64 - degree as f64).clamp(0., (n - degree) as f64)).collect();
            let uniform = (0..n + degree + 1).map(|i| i as f64).collect();
            for knots in [clamped, uniform] {
                for weights in [vec![], vec![1., 2., 0.5, 1., 3., 1., 1.]] {
                    check(&Spline { degree, knots: Vec::clone(&knots), points: pts(), weights }, 1.1e-3);
                }
            }
        }
    }
    #[test]
    fn repeated_inner_knots() {
        check(&Spline { degree: 3, knots: vec![0., 0., 0., 0., 1., 1., 1., 2., 2., 2., 2.], points: pts(), weights: vec![] }, 1e-6);
        check(&Spline { degree: 3, knots: vec![0., 0., 0., 0., 1., 1., 2., 3., 3., 3., 3.], points: pts(), weights: vec![] }, 1e-6);
    }
    #[test]
    fn invalid_splines_are_refused() {
        let s = |degree, knots: Vec<f64>| Spline { degree, knots, points: pts(), weights: vec![] }.to_path(0.01).is_err();
        assert!(s(3, vec![]) && s(0, vec![0.; 8]) && s(99, vec![0.; 107]) && s(3, vec![0.; 11]) && s(3, vec![f64::NAN; 11]));
        assert!(s(3, vec![0., 0., 0., 0., 2., 1., 3., 4., 4., 4., 4.]));
    }
    #[test]
    fn interpolation_passes_through_points() {
        let p = through_points(&pts(), false);
        assert_eq!(p.contours[0].nodes.iter().map(|n| n.p).collect::<Vec<_>>(), pts());
    }
}
