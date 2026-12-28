//! Boolean operations, offsets and region helpers.
//!
//! Curves are flattened to the given tolerance first; results are polylines, with circular
//! arcs recovered where that is reliable. Callers that need the original curves keep the source.
use crate::{GeometryError, PathData, Polyline, Result, hygiene};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::float::single::SingleFloatOverlay;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::stroke::offset::StrokeOffset;
use i_overlay::mesh::float::style::{LineCap, LineJoin, OutlineStyle, StrokeStyle};
use kurbo::Point;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoolOp {
    Union,
    Subtract,
    Intersect,
    Exclude,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Join {
    #[default]
    Round,
    Miter,
    Bevel,
}

/// A region: one outer boundary (counter-clockwise) followed by its holes (clockwise).
pub type Region = Vec<Vec<Point>>;
type Raw = Vec<Vec<[f64; 2]>>;

fn raw(polys: &[Polyline]) -> Raw {
    polys.iter().filter(|p| p.pts.len() > 2).map(|p| p.pts.iter().map(|q| [q.x, q.y]).collect()).collect()
}
fn back(shapes: Vec<Vec<Vec<[f64; 2]>>>) -> Vec<Region> {
    shapes.into_iter().map(|s| s.into_iter().map(|c| c.into_iter().map(|[x, y]| Point::new(x, y)).collect()).collect()).collect()
}
/// Normalise closed polylines with the even-odd rule into clean, disjoint regions.
pub fn regions(polys: &[Polyline]) -> Vec<Region> {
    let r = raw(polys);
    if r.is_empty() { vec![] } else { back(r.simplify_shape_as::<i64>(FillRule::EvenOdd)) }
}
pub fn regions_to_path(r: &[Region]) -> PathData {
    PathData::from_polylines(r.iter().flatten().map(|c| Polyline::new(c.clone(), true)))
}
fn closed(p: &PathData, tol: f64) -> Result<Vec<Polyline>> {
    match p.open_count() {
        0 => Ok(p.flatten(tol)),
        n => Err(GeometryError::OpenPath(n)),
    }
}
fn finish(r: Vec<Region>, tol: f64) -> PathData {
    let mut p = regions_to_path(&r);
    hygiene::recover_arcs(&mut p, tol);
    p
}
fn flat(r: Vec<Region>) -> Raw {
    r.into_iter().flatten().map(|c| c.into_iter().map(|p| [p.x, p.y]).collect()).collect()
}
pub fn boolean(a: &PathData, b: &PathData, op: BoolOp, tol: f64) -> Result<PathData> {
    // Each operand is normalised with its own even-odd holes before combining.
    let (ra, rb) = (flat(regions(&closed(a, tol)?)), flat(regions(&closed(b, tol)?)));
    let rule = match op {
        BoolOp::Union => OverlayRule::Union,
        BoolOp::Subtract => OverlayRule::Difference,
        BoolOp::Intersect => OverlayRule::Intersect,
        BoolOp::Exclude => OverlayRule::Xor,
    };
    let out = back(ra.overlay_as::<i64>(&rb, rule, FillRule::NonZero));
    if out.is_empty() { Err(GeometryError::Empty) } else { Ok(finish(out, tol)) }
}
/// Union of any number of paths; overlapping areas become one outline.
pub fn weld(paths: &[PathData], tol: f64) -> Result<PathData> {
    let mut all = Raw::new();
    for p in paths {
        all.extend(flat(regions(&closed(p, tol)?)));
    }
    let out = back(all.simplify_shape_as::<i64>(FillRule::NonZero));
    if out.is_empty() { Err(GeometryError::Empty) } else { Ok(finish(out, tol)) }
}
fn join(j: Join, d: f64, tol: f64) -> LineJoin<f64> {
    match j {
        // Chord length that keeps the sagitta below the tolerance, relative to the radius.
        Join::Round => LineJoin::Round((8.0 * tol / d.abs().max(tol)).sqrt().clamp(0.01, 0.7)),
        Join::Miter => LineJoin::Miter(0.35),
        Join::Bevel => LineJoin::Bevel,
    }
}
/// Offset regions; positive grows the material, negative shrinks it. May return nothing.
pub fn offset_regions(r: &[Region], d: f64, j: Join, tol: f64) -> Vec<Region> {
    if r.is_empty() || d.abs() < 1e-9 {
        return r.to_vec();
    }
    let shapes: Vec<Raw> = r.iter().map(|s| s.iter().map(|c| c.iter().map(|p| [p.x, p.y]).collect()).collect()).collect();
    back(shapes.outline_as::<i64>(&OutlineStyle::new(d).line_join(join(j, d, tol))))
}
/// Offset closed paths outward (d > 0) or inward (d < 0).
pub fn offset(p: &PathData, d: f64, j: Join, tol: f64) -> Result<PathData> {
    if !d.is_finite() {
        return Err(GeometryError::Invalid("offset distance".into()));
    }
    let out = offset_regions(&regions(&closed(p, tol)?), d, j, tol);
    if out.is_empty() { Err(GeometryError::Empty) } else { Ok(finish(out, tol)) }
}
/// Outline around open or closed lines at distance `d` on both sides.
pub fn stroke(p: &PathData, d: f64, j: Join, tol: f64) -> Result<PathData> {
    if !(d > 0.0) {
        return Err(GeometryError::Invalid("the stroke distance must be positive".into()));
    }
    let ratio = (8.0 * tol / d.max(tol)).sqrt().clamp(0.01, 0.7);
    let mut all = Raw::new();
    for pl in p.flatten(tol) {
        let line: Vec<[f64; 2]> = pl.pts.iter().map(|q| [q.x, q.y]).collect();
        let st = StrokeStyle::new(2.0 * d).line_join(join(j, d, tol)).start_cap(LineCap::Round(ratio)).end_cap(LineCap::Round(ratio));
        all.extend(line.stroke_as::<i64>(st, pl.closed).into_iter().flatten());
    }
    let out = if all.is_empty() { vec![] } else { back(all.simplify_shape_as::<i64>(FillRule::NonZero)) };
    if out.is_empty() { Err(GeometryError::Empty) } else { Ok(finish(out, tol)) }
}
/// Resize the width of slots: edges whose facing distance equals `from` (± `tol`) move to `to`.
/// Works on rectangular tabs/slots made of straight edges.
pub fn resize_slots(p: &PathData, from: f64, to: f64, tol: f64) -> Result<(PathData, usize)> {
    if !(from > 0.0 && to > 0.0) {
        return Err(GeometryError::Invalid("slot widths must be positive".into()));
    }
    let mut out = p.clone();
    let mut hits = 0;
    for c in &mut out.contours {
        let n = c.nodes.len();
        let count = c.segment_count();
        if n < 4 {
            continue;
        }
        let src: Vec<Point> = c.nodes.iter().map(|x| x.p).collect();
        for i in 0..count {
            // A slot bottom is a straight edge of the slot width whose neighbours are
            // perpendicular and run in opposite directions.
            let (a, b) = (src[i], src[(i + 1) % n]);
            if !matches!(c.nodes[i].seg, crate::Segment::Line) || (a.distance(b) - from).abs() > tol {
                continue;
            }
            if !c.closed && (i == 0 || i + 2 >= n) {
                continue;
            }
            let (prev, next) = (src[(i + n - 1) % n], src[(i + 2) % n]);
            let e = (b - a).normalize();
            let (u, v) = (a - prev, next - b);
            if u.hypot() < 1e-9
                || v.hypot() < 1e-9
                || u.normalize().dot(e).abs() > 1e-3
                || v.normalize().dot(e).abs() > 1e-3
                || u.dot(v) > 0.0
            {
                continue;
            }
            let half = e * ((to - from) / 2.0);
            for (k, d) in [((i + n - 1) % n, -half), (i, -half), ((i + 1) % n, half), ((i + 2) % n, half)] {
                c.nodes[k].p += d;
            }
            hits += 1;
        }
    }
    Ok((out, hits))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Rect;
    fn sq(x: f64, y: f64, s: f64) -> PathData {
        PathData::rect(Rect::new(x, y, x + s, y + s), 0.0)
    }
    fn area(p: &PathData) -> f64 {
        regions(&p.flatten(0.001)).iter().flatten().map(|c| Polyline::new(c.clone(), true).signed_area()).sum()
    }
    #[test]
    fn boolean_areas() {
        let (a, b) = (sq(0., 0., 10.), sq(5., 5., 10.));
        for (op, want) in [(BoolOp::Union, 175.), (BoolOp::Subtract, 75.), (BoolOp::Intersect, 25.), (BoolOp::Exclude, 150.)] {
            assert!((area(&boolean(&a, &b, op, 0.01).unwrap()) - want).abs() < 1e-3, "{op:?}");
        }
        assert_eq!(boolean(&a, &sq(50., 50., 1.), BoolOp::Intersect, 0.01), Err(GeometryError::Empty));
    }
    #[test]
    fn open_paths_are_rejected() {
        let l = PathData::line(Point::ZERO, Point::new(1., 1.));
        assert_eq!(boolean(&sq(0., 0., 1.), &l, BoolOp::Union, 0.01), Err(GeometryError::OpenPath(1)));
    }
    #[test]
    fn offsets() {
        let g = offset(&sq(0., 0., 10.), 1.0, Join::Miter, 0.01).unwrap();
        assert!((area(&g) - 144.0).abs() < 0.01, "{}", area(&g));
        let r = offset(&sq(0., 0., 10.), 1.0, Join::Round, 0.005).unwrap();
        assert!((area(&r) - (140.0 + std::f64::consts::PI)).abs() < 0.05, "{}", area(&r));
        let s = offset(&sq(0., 0., 10.), -1.0, Join::Round, 0.01).unwrap();
        assert!((area(&s) - 64.0).abs() < 0.01);
        assert_eq!(offset(&sq(0., 0., 10.), -6.0, Join::Round, 0.01), Err(GeometryError::Empty));
    }
    #[test]
    fn offset_shrinks_holes_when_growing() {
        let mut p = sq(0., 0., 20.);
        p.contours.extend(sq(5., 5., 10.).contours);
        let g = offset(&p, 1.0, Join::Miter, 0.01).unwrap();
        assert!((area(&g) - (22. * 22. - 64.)).abs() < 0.01, "{}", area(&g));
    }
    #[test]
    fn stroke_of_line() {
        let s = stroke(&PathData::line(Point::ZERO, Point::new(10., 0.)), 1.0, Join::Round, 0.002).unwrap();
        assert!((area(&s) - (20. + std::f64::consts::PI)).abs() < 0.05, "{}", area(&s));
    }
    #[test]
    fn slots() {
        // 20 x 10 plate with a 3 mm wide, 5 mm deep slot in its top edge.
        let pts = [(0., 0.), (20., 0.), (20., 10.), (11.5, 10.), (11.5, 5.), (8.5, 5.), (8.5, 10.), (0., 10.)];
        let p = PathData { contours: vec![crate::Contour::from_points(pts.map(Point::from), true)] };
        let (r, n) = resize_slots(&p, 3.0, 4.0, 0.05).unwrap();
        assert_eq!(n, 1);
        assert!((area(&p) - area(&r) - 5.0).abs() < 1e-6);
    }
}
