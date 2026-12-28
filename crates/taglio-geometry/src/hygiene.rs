//! Path clean-up: joining, duplicates, overlaps, simplification and arc recovery.
use crate::path::arc_params;
use crate::{Contour, GeometryError, Node, NodeId, PathData, Point, Result, Segment};
use std::collections::HashMap;

pub fn remove_zero_length(p: &mut PathData, tol: f64) {
    for c in &mut p.contours {
        let mut i = 0;
        while c.nodes.len() > 1 && i < c.segment_count() {
            let (a, s, b) = c.segment(i);
            if s.length(a, b) <= tol {
                let next = (i + 1) % c.nodes.len();
                c.nodes[i].seg = c.nodes[next].seg;
                c.nodes[i].smooth &= c.nodes[next].smooth;
                c.nodes.remove(next);
            } else {
                i += 1;
            }
        }
    }
}
/// Close every open contour whose ends are within `tol`; returns how many were closed.
/// With `tol = None` every open contour is closed with a straight line.
pub fn close_paths(p: &mut PathData, tol: Option<f64>) -> usize {
    let mut n = 0;
    for c in p.contours.iter_mut().filter(|c| !c.closed && c.nodes.len() > 1) {
        let gap = c.nodes[0].p.distance(c.nodes[c.nodes.len() - 1].p);
        if tol.is_none_or(|t| gap <= t) && (gap > 0.0 || c.nodes.len() > 2) {
            if gap <= tol.unwrap_or(1e-9) {
                c.nodes.pop();
            } else if let Some(l) = c.nodes.last_mut() {
                l.seg = Segment::Line;
            }
            c.closed = true;
            n += 1;
        }
    }
    n
}
/// Join open contours whose ends touch within `tol`. Returns the number of joins.
pub fn auto_join(p: &mut PathData, tol: f64) -> usize {
    let (open, mut done): (Vec<Contour>, Vec<Contour>) = p.contours.drain(..).partition(|c| !c.closed && c.nodes.len() > 1);
    let cell = tol.max(1e-9);
    let ends = |c: &Contour| [c.nodes[0].p, c.nodes[c.nodes.len() - 1].p];
    // Which contours have an end in a cell; the flag tells the last point from the first.
    let mut grid: HashMap<(i64, i64), Vec<(usize, bool)>> = Default::default();
    for (i, c) in open.iter().enumerate() {
        for (q, last) in ends(c).into_iter().zip([false, true]) {
            grid.entry(key(q, cell)).or_default().push((i, last));
        }
    }
    let mut open: Vec<Option<Contour>> = open.into_iter().map(Some).collect();
    let mut joins = 0;
    while let Some(slot) = open.pop() {
        let Some(mut cur) = slot else { continue };
        let mut id = cur.next_id().0;
        // Extend the end as far as possible, then turn around once and extend the start.
        for flipped in [false, true] {
            if flipped {
                cur.reverse();
            }
            loop {
                let e = cur.nodes[cur.nodes.len() - 1].p;
                let (kx, ky) = key(e, cell);
                let near = (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (kx + dx, ky + dy))).filter_map(|k| grid.get(&k)).flatten();
                // The nearest end; on ties the first contour, so that the result is always the same.
                let best = near
                    .filter_map(|&(i, last)| {
                        let d = ends(open.get(i)?.as_ref()?)[usize::from(last)].distance(e);
                        (d <= tol).then_some((d, i, last))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
                let Some(mut o) = best.and_then(|(_, i, last)| open[i].take().map(|o| (o, last))).map(|(mut o, last)| {
                    if last {
                        o.reverse();
                    }
                    o
                }) else {
                    break;
                };
                if let Some(l) = cur.nodes.last_mut() {
                    l.seg = o.nodes[0].seg;
                }
                for n in o.nodes.drain(1..) {
                    cur.nodes.push(Node { id: NodeId(id), ..n });
                    id += 1;
                }
                joins += 1;
            }
        }
        cur.reverse();
        let mut one = PathData { contours: vec![cur] };
        joins += close_paths(&mut one, Some(tol));
        done.append(&mut one.contours);
    }
    p.contours = done;
    joins
}

fn key(p: Point, tol: f64) -> (i64, i64) {
    ((p.x / tol).round() as i64, (p.y / tol).round() as i64)
}
/// True when both contours trace the same line, regardless of direction and start point.
pub fn same_contour(a: &Contour, b: &Contour, tol: f64) -> bool {
    if a.closed != b.closed || (a.length() - b.length()).abs() > tol * 4.0 {
        return false;
    }
    let (fa, fb) = (a.flatten(tol / 2.0), b.flatten(tol / 2.0));
    let near = |p: &[Point], c: &Contour| p.iter().all(|q| c.nearest(*q).is_some_and(|n| n.3 <= tol));
    near(&fa.pts, b) && near(&fb.pts, a)
}
/// Indices of contours that duplicate an earlier one.
pub fn find_duplicates(contours: &[Contour], tol: f64) -> Vec<usize> {
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    let mut dup = vec![];
    let cell = (tol * 4.0).max(1e-6);
    for (i, c) in contours.iter().enumerate() {
        let Some(b) = c.bounds() else { continue };
        let (kx, ky) = key(b.center(), cell);
        let hit = (-1..=1)
            .flat_map(|dx| (-1..=1).map(move |dy| (kx + dx, ky + dy)))
            .filter_map(|k| grid.get(&k))
            .flatten()
            .any(|&j| same_contour(&contours[j], c, tol));
        if hit {
            dup.push(i);
        } else {
            grid.entry((kx, ky)).or_default().push(i);
        }
    }
    dup
}

/// Remove straight stretches that lie on top of one already kept. Each input is a contour plus an
/// opaque tag; the result keeps the tag so callers can preserve provenance.
pub fn remove_overlaps<T: Clone>(items: &[(Contour, T)], tol: f64) -> Vec<(Contour, T)> {
    // Kept intervals are stored per quantised supporting line.
    let mut lines: HashMap<(i64, i64), Vec<(f64, f64)>> = HashMap::new();
    let mut curves: Vec<(Point, Segment, Point)> = vec![];
    let mut out = vec![];
    for (c, tag) in items {
        let mut run = Contour::default();
        let mut parts: Vec<Contour> = vec![];
        let mut dropped = false;
        let flush = |run: &mut Contour, parts: &mut Vec<Contour>| {
            if run.nodes.len() > 1 {
                parts.push(std::mem::take(run));
            } else {
                run.nodes.clear();
            }
        };
        let add = |run: &mut Contour, parts: &mut Vec<Contour>, a: Point, s: Segment, b: Point| {
            if run.nodes.last().is_none_or(|l| l.p.distance(a) > 1e-9) {
                flush(run, parts);
                run.push(a, s);
            } else if let Some(l) = run.nodes.last_mut() {
                l.seg = s;
            }
            run.push(b, Segment::Line);
        };
        for (a, s, b) in c.segments() {
            if !matches!(s, Segment::Line) {
                let same = |x: &(Point, Segment, Point)| {
                    let close = |p: Point, q: Point| p.distance(q) <= tol;
                    let m = s.eval(a, b, 0.5);
                    let q = s.eval(a, b, 0.25);
                    (close(x.0, a) && close(x.2, b) && close(x.1.eval(x.0, x.2, 0.5), m) && close(x.1.eval(x.0, x.2, 0.25), q))
                        || (close(x.0, b) && close(x.2, a) && close(x.1.eval(x.0, x.2, 0.5), m) && close(x.1.eval(x.0, x.2, 0.75), q))
                };
                if curves.iter().any(same) {
                    dropped = true;
                } else {
                    curves.push((a, s, b));
                    add(&mut run, &mut parts, a, s, b);
                }
                continue;
            }
            let len = a.distance(b);
            if len < 1e-9 {
                continue;
            }
            let mut d = (b - a) / len;
            if d.x < -1e-9 || (d.x.abs() <= 1e-9 && d.y < 0.0) {
                d = -d;
            }
            let (ang, off) = (d.y.atan2(d.x), d.cross(a.to_vec2()));
            let (ka, ko) = ((ang * 2e3).round() as i64, (off / tol).round() as i64);
            let (t0, t1) = (d.dot(a.to_vec2()), d.dot(b.to_vec2()));
            let (lo, hi) = (t0.min(t1), t0.max(t1));
            let mut free = vec![(lo, hi)];
            for k in (-1..=1).flat_map(|i| (-1..=1).map(move |j| (ka + i, ko + j))) {
                for &(u, v) in lines.get(&k).into_iter().flatten() {
                    free = free.into_iter().flat_map(|(p, q)| [(p, q.min(u)), (p.max(v), q)]).filter(|(p, q)| q - p > tol).collect();
                }
            }
            if free.len() == 1 && free[0] == (lo, hi) {
                add(&mut run, &mut parts, a, s, b);
            } else {
                dropped = true;
                if t0 > t1 {
                    free.sort_by(|x, y| y.0.total_cmp(&x.0));
                } else {
                    free.sort_by(|x, y| x.0.total_cmp(&y.0));
                }
                for (p, q) in &free {
                    let (s0, s1) = if t0 > t1 { (*q, *p) } else { (*p, *q) };
                    let at = |t: f64| a.lerp(b, (t - t0) / (t1 - t0));
                    add(&mut run, &mut parts, at(s0), Segment::Line, at(s1));
                }
            }
            lines.entry((ka, ko)).or_default().extend(free);
        }
        flush(&mut run, &mut parts);
        if dropped {
            out.extend(parts.into_iter().map(|p| (p, tag.clone())));
        } else {
            out.push((c.clone(), tag.clone()));
        }
    }
    out
}

/// Ramer-Douglas-Peucker on straight runs; curves are kept.
pub fn simplify(p: &mut PathData, tol: f64) {
    for c in &mut p.contours {
        let n = c.nodes.len();
        if n < 3 {
            continue;
        }
        let mut keep = vec![false; n];
        // Anchor nodes next to curves; runs of lines between anchors are reduced.
        let line = |i: usize| matches!(c.nodes[i].seg, Segment::Line);
        let mut anchors: Vec<usize> = (0..n).filter(|&i| i == 0 || i == n - 1 || !line(i) || !line(i - 1)).collect();
        if c.closed && anchors.len() == 2 {
            // A closed polygon needs a far anchor so that it cannot collapse.
            let far =
                (0..n).max_by(|&a, &b| c.nodes[0].p.distance(c.nodes[a].p).total_cmp(&c.nodes[0].p.distance(c.nodes[b].p))).unwrap_or(0);
            anchors.push(far);
            anchors.sort_unstable();
            anchors.dedup();
        }
        anchors.iter().for_each(|&i| keep[i] = true);
        let mut stack: Vec<(usize, usize)> = anchors.windows(2).map(|w| (w[0], w[1])).collect();
        while let Some((a, b)) = stack.pop() {
            let l = kurbo::Line::new(c.nodes[a].p, c.nodes[b].p);
            let far = (a + 1..b)
                .map(|i| (i, kurbo::ParamCurveNearest::nearest(&l, c.nodes[i].p, 1e-9).distance_sq.sqrt()))
                .max_by(|x, y| x.1.total_cmp(&y.1));
            if let Some((i, d)) = far.filter(|f| f.1 > tol) {
                let _ = d;
                keep[i] = true;
                stack.push((a, i));
                stack.push((i, b));
            }
        }
        let mut it = keep.iter();
        c.nodes.retain(|_| *it.next().unwrap_or(&true));
    }
    p.contours.retain(|c| c.nodes.len() > 1);
}

fn circle(a: Point, b: Point, c: Point) -> Option<(Point, f64)> {
    let (u, v) = (b - a, c - a);
    let d = 2.0 * u.cross(v);
    if d.abs() < 1e-9 {
        return None;
    }
    let (uu, vv) = (u.hypot2(), v.hypot2());
    let o = kurbo::Vec2::new(v.y * uu - u.y * vv, u.x * vv - v.x * uu) / d;
    Some((a + o, o.hypot()))
}
/// Replace runs of short straight edges lying on a common circle by arcs.
/// Requires at least four consistent edges so that ordinary polygons are never altered.
pub fn recover_arcs(p: &mut PathData, tol: f64) -> usize {
    let mut made = 0;
    for c in &mut p.contours {
        if c.closed && c.nodes.len() > 4 {
            // Start at the sharpest corner, so no arc straddles the seam.
            let n = c.nodes.len();
            let turn = |i: usize| {
                let (a, b, d) = (c.nodes[(i + n - 1) % n].p, c.nodes[i].p, c.nodes[(i + 1) % n].p);
                ((b - a).cross(d - b)).atan2((b - a).dot(d - b)).abs()
            };
            if !c.explicit_start {
                let best = (0..n).max_by(|&a, &b| turn(a).total_cmp(&turn(b)).then(b.cmp(&a))).unwrap_or(0);
                c.nodes.rotate_left(best);
            }
        }
        let n = c.nodes.len();
        let last = c.segment_count();
        let mut out: Vec<Node> = vec![];
        let mut i = 0;
        while i < last {
            let at = |k: usize| c.nodes[k % n].p;
            let mut end = i;
            if i + 4 <= last
                && (i..i + 4).all(|k| matches!(c.nodes[k].seg, Segment::Line))
                && let Some((o, r)) = circle(at(i), at(i + 2), at(i + 4)).filter(|x| x.1 < 1e4)
            {
                let dir = (at(i + 1) - at(i)).cross(at(i + 2) - at(i + 1)).signum();
                let mut k = i;
                let mut sweep = 0.0;
                while k < last && matches!(c.nodes[k].seg, Segment::Line) {
                    let (a, b) = (at(k), at(k + 1));
                    let step = (a - o).cross(b - o).atan2((a - o).dot(b - o)) * dir;
                    let sag = r - a.midpoint(b).distance(o);
                    if (b.distance(o) - r).abs() > tol * 0.5 || sag.abs() > tol * 2.0 || !(1e-6..0.8).contains(&step) || sweep + step > 5.8
                    {
                        break;
                    }
                    sweep += step;
                    k += 1;
                }
                if k - i >= 4 {
                    end = k;
                    out.push(Node { seg: Segment::Arc { bulge: (sweep / 4.0).tan() * dir }, ..c.nodes[i] });
                    made += 1;
                }
            }
            if end == i {
                out.push(c.nodes[i]);
                i += 1;
            } else {
                i = end;
            }
        }
        if !c.closed {
            out.extend(c.nodes.last().copied());
        }
        if out.len() > 1 {
            c.nodes = out;
        }
    }
    made
}
/// Check that a path can be filled.
pub fn check_fill(p: &PathData) -> Result<()> {
    match p.open_count() {
        0 => Ok(()),
        n => Err(GeometryError::OpenPath(n)),
    }
}
/// Radius of an arc segment, for display.
pub fn arc_radius(a: Point, s: Segment, b: Point) -> Option<f64> {
    if let Segment::Arc { bulge } = s { arc_params(a, b, bulge).map(|x| x.1) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Rect;
    fn open(p: &[(f64, f64)]) -> Contour {
        Contour::from_points(p.iter().map(|&q| q.into()), false)
    }
    #[test]
    fn joins_square_from_loose_lines() {
        let mut p = PathData {
            contours: vec![
                open(&[(0., 0.), (1., 0.)]),
                open(&[(1., 1.), (1., 0.001)]),
                open(&[(0., 1.), (1., 1.)]),
                open(&[(0., 1.), (0., 0.)]),
            ],
        };
        assert_eq!(auto_join(&mut p, 0.01), 4);
        assert_eq!(p.contours.len(), 1);
        assert!(p.contours[0].closed);
        assert_eq!(p.contours[0].nodes.len(), 4);
    }
    #[test]
    fn duplicates_ignore_direction_and_start() {
        let a = PathData::rect(Rect::new(0., 0., 5., 3.), 1.0).contours.remove(0);
        let mut b = a.clone();
        b.reverse();
        let id = b.nodes[2].id;
        b.set_start(id).unwrap();
        let c = PathData::rect(Rect::new(0., 0., 5., 3.1), 1.0).contours.remove(0);
        assert_eq!(find_duplicates(&[a, b, c], 0.01), vec![1]);
    }
    #[test]
    fn overlap_between_adjacent_squares() {
        let a = PathData::rect(Rect::new(0., 0., 10., 10.), 0.).contours.remove(0);
        let b = PathData::rect(Rect::new(10., 0., 20., 10.), 0.).contours.remove(0);
        let r = remove_overlaps(&[(a, 1), (b, 2)], 0.01);
        assert!((r.iter().map(|c| c.0.length()).sum::<f64>() - 70.0).abs() < 1e-6);
        assert_eq!(r[0].1, 1);
    }
    #[test]
    fn partial_overlap() {
        let r = remove_overlaps(&[(open(&[(2., 0.), (5., 0.)]), 0), (open(&[(10., 0.), (0., 0.)]), 0)], 0.01);
        assert!((r.iter().map(|c| c.0.length()).sum::<f64>() - 10.0).abs() < 1e-6);
        assert_eq!(r.len(), 3);
        assert!(r[1].0.nodes[0].p.x > r[2].0.nodes[0].p.x, "direction is preserved");
    }
    #[test]
    fn arcs_come_back_from_flattened_circle() {
        let c = PathData::ellipse(Point::new(3., 4.), 10., 10.);
        let mut f = PathData::from_polylines(c.flatten(0.01));
        assert!(recover_arcs(&mut f, 0.02) >= 1);
        assert!(f.node_count() < 12);
        assert!((f.contours[0].signed_area() - std::f64::consts::PI * 100.).abs() < 0.5);
        let mut hex = PathData::polygon(Point::ZERO, 10., 6).unwrap();
        assert_eq!(recover_arcs(&mut hex, 0.02), 0);
    }
    #[test]
    fn simplify_keeps_shape() {
        let mut c = open(&(0..=100).map(|i| (i as f64, if i == 50 { 5.0 } else { 0.0 })).collect::<Vec<_>>());
        c.nodes[10].p.y = 0.001;
        let mut p = PathData { contours: vec![c] };
        simplify(&mut p, 0.01);
        assert_eq!(p.contours[0].nodes.len(), 5);
    }
}
