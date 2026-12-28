//! Recognising the standard cubic approximation of circular and elliptic arcs.
//!
//! SVG and PDF have no arcs once parsed: a circle arrives as four cubics that are off by up to
//! 0.027 % of the radius. Finding the arc again removes that error and keeps real arcs for the
//! controller. Only control points that match the approximation formula are touched, so free-form
//! curves stay exactly as drawn.
use crate::pen::{Pen, ellipse_arc};
use taglio_geometry::{PathData, Point, Segment, Vec2};

/// Coordinates in these files are rounded, often to single precision.
const ROUNDING: f64 = 3e-4;

/// Bulge of the circular arc that this cubic approximates.
fn circular(p0: Point, c1: Point, c2: Point, p3: Point) -> Option<f64> {
    let (d, e1, e2) = (p3 - p0, c1 - p0, p3 - c2);
    if d.hypot() < 1e-3 || e1.hypot() < 1e-4 || e2.hypot() < 1e-4 {
        return None;
    }
    // The angle between tangent and chord is half the sweep, on both ends.
    let (s, e) = (e1.cross(d).atan2(e1.dot(d)), d.cross(e2).atan2(d.dot(e2)));
    let sweep = s + e;
    if !(0.03..=2.2).contains(&sweep.abs()) || (s - e).abs() > 0.004 + 2.0 * ROUNDING / e1.hypot().min(e2.hypot()) {
        return None;
    }
    let bulge = (sweep / 4.0).tan();
    let r = d.hypot() * (1.0 + bulge * bulge) / (4.0 * bulge.abs());
    let arm = 4.0 / 3.0 * bulge.abs() * r;
    if (e1.hypot() - arm).abs() > arm * 0.002 + ROUNDING || (e2.hypot() - arm).abs() > arm * 0.002 + ROUNDING {
        return None;
    }
    let (c, r, _, _) = taglio_geometry::path::arc_params(p0, p3, bulge)?;
    let q = (sweep / 4.0).abs();
    let bound = 1.4 * 2.0 / 27.0 * q.sin().powi(6) / q.cos().powi(2) * r + ROUNDING;
    let curve = Segment::Cubic { c1, c2 };
    (1..8).all(|i| (curve.eval(p0, p3, i as f64 / 8.0).distance(c) - r).abs() <= bound).then_some(bulge)
}
/// Centre, conjugate half axes and sweep of the elliptic arc that this cubic approximates.
fn elliptic(p0: Point, c1: Point, c2: Point, p3: Point) -> Option<(Point, Vec2, Vec2, f64)> {
    let (d, e1, e2) = (p3 - p0, c1 - p0, p3 - c2);
    let den = d.cross(e1);
    if den.abs() < 1e-6 {
        return None;
    }
    // For the standard approximation this ratio is 2/3 (1 - tan²(sweep/4)), whatever the ellipse.
    let t2 = 1.0 - 1.5 * e2.cross(e1) / den;
    if !(0.05..0.34).contains(&t2) {
        return None;
    }
    let t = t2.sqrt();
    let (sweep, m) = (4.0 * t.atan(), 4.0 / 3.0 * t);
    let b = e1 / m;
    let a = (b * sweep.cos() - e2 / m) / sweep.sin();
    let c = p0 - a;
    let end = c + a * sweep.cos() + b * sweep.sin();
    (end.distance(p3) <= 1e-4 * a.hypot().max(b.hypot()) + ROUNDING).then_some((c, a, b, sweep))
}
/// Replace recognised arcs: circular ones by arcs, elliptic ones by more accurate cubics.
pub(crate) fn recover(p: &PathData) -> PathData {
    if !p.contours.iter().any(|c| c.nodes.iter().any(|n| matches!(n.seg, Segment::Cubic { .. }))) {
        return p.clone();
    }
    let mut pen = Pen::default();
    for c in &p.contours {
        let Some(s) = c.start() else { continue };
        pen.move_to(s);
        for (a, seg, b) in c.segments() {
            match seg {
                Segment::Line => pen.line_to(b),
                Segment::Arc { bulge } => pen.arc_to(bulge, b),
                Segment::Cubic { c1, c2 } => {
                    if let Some(k) = circular(a, c1, c2, b) {
                        pen.arc_to(k, b);
                    } else if let Some((o, u, v, sweep)) = elliptic(a, c1, c2, b) {
                        ellipse_arc(&mut pen, o, u, v, 0.0, sweep);
                    } else {
                        pen.cubic_to(c1, c2, b);
                    }
                }
            }
        }
        if c.closed {
            pen.close();
        }
    }
    pen.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use taglio_geometry::Affine;
    fn quarter(m: Affine) -> PathData {
        let k = 0.5522847498;
        let mut p = Pen::default();
        p.move_to(m * Point::new(1., 0.));
        p.cubic_to(m * Point::new(1., k), m * Point::new(k, 1.), m * Point::new(0., 1.));
        p.finish()
    }
    #[test]
    fn circle_quarter_becomes_an_arc() {
        let r = recover(&quarter(Affine::translate((10., 20.)) * Affine::rotate(0.3) * Affine::scale(100.)));
        let Segment::Arc { bulge } = r.contours[0].nodes[0].seg else { panic!("{r:?}") };
        assert!((bulge - (std::f64::consts::PI / 8.).tan()).abs() < 1e-6);
    }
    #[test]
    fn ellipse_is_refined() {
        let m = Affine::rotate(0.4) * Affine::scale_non_uniform(100., 40.);
        let r = recover(&quarter(m));
        assert!(r.node_count() > 2);
        for (a, s, b) in r.contours[0].segments() {
            for i in 0..=8 {
                let q = m.inverse() * s.eval(a, b, i as f64 / 8.);
                assert!((q.to_vec2().hypot() - 1.).abs() < 1e-5);
            }
        }
    }
    #[test]
    fn free_curves_are_untouched() {
        let mut p = Pen::default();
        p.move_to(Point::ZERO);
        p.cubic_to(Point::new(10., 0.), Point::new(20., 30.), Point::new(40., 10.));
        p.cubic_to(Point::new(50., -10.), Point::new(30., 5.), Point::new(3., 3.));
        let p = p.finish();
        assert_eq!(recover(&p), p);
    }
}
