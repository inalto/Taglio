//! Node editing, trimming, extending, filleting and intersections.
use crate::{Contour, GeometryError, Node, NodeId, PathData, Point, Result, Segment};
use kurbo::Vec2;

/// Insert a node on segment `seg` at parameter `t`; returns its id.
pub fn insert_node(c: &mut Contour, seg: usize, t: f64) -> Result<NodeId> {
    if seg >= c.segment_count() || !(0.0..=1.0).contains(&t) {
        return Err(GeometryError::NoSuchNode);
    }
    let (a, s, b) = c.segment(seg);
    let (l, p, r) = s.split(a, b, t);
    let id = c.next_id();
    c.nodes[seg].seg = l;
    c.nodes.insert(seg + 1, Node { id, p, smooth: !matches!(s, Segment::Line), seg: r });
    Ok(id)
}
/// Delete a node, joining its neighbours. Returns false when nothing meaningful is left.
pub fn delete_node(c: &mut Contour, id: NodeId) -> Result<bool> {
    let i = c.index_of(id)?;
    let n = c.nodes.len();
    if i > 0 || c.closed {
        let prev = (i + n - 1) % n;
        c.nodes[prev].seg = match (c.nodes[prev].seg, c.nodes[i].seg) {
            (Segment::Cubic { c1, .. }, Segment::Cubic { c2, .. }) => Segment::Cubic { c1, c2 },
            _ => Segment::Line,
        };
    }
    c.nodes.remove(i);
    if c.closed && c.nodes.len() == 2 && c.nodes.iter().all(|n| matches!(n.seg, Segment::Line)) {
        c.closed = false;
    }
    Ok(c.nodes.len() > 1)
}
/// Break the path at a node. A closed contour opens; an open one becomes two.
pub fn break_at(p: &mut PathData, contour: usize, id: NodeId) -> Result<()> {
    let c = p.contours.get_mut(contour).ok_or(GeometryError::NoSuchNode)?;
    let i = c.index_of(id)?;
    if c.closed {
        c.nodes.rotate_left(i);
        let first = c.nodes[0];
        c.closed = false;
        c.push(first.p, Segment::Line);
        Ok(())
    } else if i == 0 || i + 1 == c.nodes.len() {
        Err(GeometryError::Invalid("the path already ends at this node".into()))
    } else {
        let tail = Contour { nodes: c.nodes[i..].to_vec(), closed: false, explicit_start: false };
        c.nodes.truncate(i + 1);
        p.contours.insert(contour + 1, tail);
        Ok(())
    }
}
/// Split every contour into its single primitives.
pub fn explode(p: &PathData) -> PathData {
    let mut out = PathData::default();
    for c in &p.contours {
        for (a, s, b) in c.segments() {
            let mut n = Contour::default();
            n.push(a, s);
            n.push(b, Segment::Line);
            out.contours.push(n);
        }
    }
    out
}
pub fn segment_to_line(c: &mut Contour, seg: usize) -> Result<()> {
    c.nodes.get_mut(seg).ok_or(GeometryError::NoSuchNode)?.seg = Segment::Line;
    Ok(())
}
pub fn segment_to_curve(c: &mut Contour, seg: usize) -> Result<()> {
    if seg >= c.segment_count() {
        return Err(GeometryError::NoSuchNode);
    }
    let (a, s, b) = c.segment(seg);
    let cs = s.to_cubics(a, b);
    if cs.len() == 1 {
        c.nodes[seg].seg = Segment::Cubic { c1: cs[0].0, c2: cs[0].1 };
    } else {
        // An arc may need several curves.
        let first = c.next_id().0;
        c.nodes[seg].seg = Segment::Cubic { c1: cs[0].0, c2: cs[0].1 };
        for k in 1..cs.len() {
            c.nodes.insert(
                seg + k,
                Node { id: NodeId(first + k as u32 - 1), p: cs[k - 1].2, smooth: true, seg: Segment::Cubic { c1: cs[k].0, c2: cs[k].1 } },
            );
        }
    }
    Ok(())
}
fn prev_index(c: &Contour, i: usize) -> Option<usize> {
    if i > 0 {
        Some(i - 1)
    } else if c.closed {
        Some(c.nodes.len() - 1)
    } else {
        None
    }
}
/// Make a node smooth: neighbouring segments become curves with aligned handles.
pub fn make_smooth(c: &mut Contour, id: NodeId) -> Result<()> {
    let i = c.index_of(id)?;
    let n = c.nodes.len();
    let has_next = c.closed || i + 1 < n;
    let (Some(pi), true) = (prev_index(c, i), has_next) else {
        return Err(GeometryError::Invalid("an end node cannot be smooth".into()));
    };
    let id_prev = c.nodes[pi].id;
    segment_to_curve(c, i)?;
    let pi = c.index_of(id_prev)?;
    segment_to_curve(c, pi)?;
    let i = c.index_of(id)?;
    let n = c.nodes.len();
    let (p, prev, next) = (c.nodes[i].p, c.nodes[(i + n - 1) % n].p, c.nodes[(i + 1) % n].p);
    let dir = next - prev;
    if dir.hypot() > 1e-12 {
        let d = dir.normalize();
        if let Segment::Cubic { c1, .. } = &mut c.nodes[i].seg {
            *c1 = p + d * (next.distance(p) / 3.0);
        }
        if let Segment::Cubic { c2, .. } = &mut c.nodes[(i + n - 1) % n].seg {
            *c2 = p - d * (prev.distance(p) / 3.0);
        }
    }
    c.nodes[i].smooth = true;
    Ok(())
}
pub fn make_corner(c: &mut Contour, id: NodeId) -> Result<()> {
    let i = c.index_of(id)?;
    c.nodes[i].smooth = false;
    Ok(())
}
/// Move a node together with its handles.
pub fn move_node(c: &mut Contour, id: NodeId, to: Point) -> Result<()> {
    let i = c.index_of(id)?;
    let d = to - c.nodes[i].p;
    c.nodes[i].p = to;
    if let Segment::Cubic { c1, .. } = &mut c.nodes[i].seg {
        *c1 += d;
    }
    if let Some(pi) = prev_index(c, i)
        && let Segment::Cubic { c2, .. } = &mut c.nodes[pi].seg
    {
        *c2 += d;
    }
    Ok(())
}
/// Move the outgoing (`out = true`) or incoming handle; smooth nodes keep the other aligned.
pub fn move_handle(c: &mut Contour, id: NodeId, out: bool, to: Point) -> Result<()> {
    let i = c.index_of(id)?;
    let pi = prev_index(c, i);
    let (p, smooth) = (c.nodes[i].p, c.nodes[i].smooth);
    let mirror = |h: Point| {
        let d = to - p;
        if d.hypot() < 1e-12 { h } else { p - d.normalize() * h.distance(p) }
    };
    if out {
        let Segment::Cubic { c1, .. } = &mut c.nodes[i].seg else { return Err(GeometryError::NoSuchNode) };
        *c1 = to;
        if smooth && let Some(Segment::Cubic { c2, .. }) = pi.map(|k| &mut c.nodes[k].seg) {
            *c2 = mirror(*c2);
        }
    } else {
        let Some(Segment::Cubic { c2, .. }) = pi.map(|k| &mut c.nodes[k].seg) else { return Err(GeometryError::NoSuchNode) };
        *c2 = to;
        if smooth && let Segment::Cubic { c1, .. } = &mut c.nodes[i].seg {
            *c1 = mirror(*c1);
        }
    }
    Ok(())
}
/// Align nodes to their average X (`vertical`) or Y coordinate.
pub fn align_nodes(c: &mut Contour, ids: &[NodeId], vertical: bool) -> Result<()> {
    let idx = ids.iter().map(|i| c.index_of(*i)).collect::<Result<Vec<_>>>()?;
    if idx.len() < 2 {
        return Err(GeometryError::Invalid("select at least two nodes".into()));
    }
    let avg = idx.iter().map(|&i| if vertical { c.nodes[i].p.x } else { c.nodes[i].p.y }).sum::<f64>() / idx.len() as f64;
    for id in ids {
        let p = c.nodes[c.index_of(*id)?].p;
        move_node(c, *id, if vertical { Point::new(avg, p.y) } else { Point::new(p.x, avg) })?;
    }
    Ok(())
}

/// Parameters on segment (a,s,b) where it crosses the other segment.
pub fn intersect(a: Point, s: Segment, b: Point, a2: Point, s2: Segment, b2: Point) -> Vec<f64> {
    if let (Segment::Line, Segment::Line) = (s, s2) {
        return line_line(a, b, a2, b2).into_iter().collect();
    }
    // Subdivide both into chords, then refine with Newton-like bisection on the true curves.
    let steps = |s: Segment| if matches!(s, Segment::Line) { 1 } else { 64 };
    let (n, m) = (steps(s), steps(s2));
    let mut out: Vec<f64> = vec![];
    for i in 0..n {
        let (mut t0, mut t1) = (i as f64 / n as f64, (i + 1) as f64 / n as f64);
        let (p, q) = (s.eval(a, b, t0), s.eval(a, b, t1));
        for j in 0..m {
            let (mut u0, mut u1) = (j as f64 / m as f64, (j + 1) as f64 / m as f64);
            let (r, w) = (s2.eval(a2, b2, u0), s2.eval(a2, b2, u1));
            if line_line(p, q, r, w).is_none() {
                continue;
            }
            for _ in 0..8 {
                let (p, q) = (s.eval(a, b, t0), s.eval(a, b, t1));
                let (r, w) = (s2.eval(a2, b2, u0), s2.eval(a2, b2, u1));
                let Some(k) = line_line(p, q, r, w) else { break };
                let l = line_line(r, w, p, q).unwrap_or(0.5);
                let (t, u) = (t0 + (t1 - t0) * k, u0 + (u1 - u0) * l);
                let (dt, du) = ((t1 - t0) * 0.05, (u1 - u0) * 0.05);
                (t0, t1) = ((t - dt).max(0.0), (t + dt).min(1.0));
                (u0, u1) = ((u - du).max(0.0), (u + du).min(1.0));
            }
            let t = (t0 + t1) / 2.0;
            if !out.iter().any(|x| (x - t).abs() < 1e-6) {
                out.push(t);
            }
        }
    }
    out.sort_by(f64::total_cmp);
    out
}
fn line_line(a: Point, b: Point, c: Point, d: Point) -> Option<f64> {
    let (r, s) = (b - a, d - c);
    let den = r.cross(s);
    if den.abs() < 1e-14 {
        return None;
    }
    let (t, u) = ((c - a).cross(s) / den, (c - a).cross(r) / den);
    let e = 1e-9;
    ((-e..=1.0 + e).contains(&t) && (-e..=1.0 + e).contains(&u)).then(|| t.clamp(0.0, 1.0))
}
/// Remove the stretch of `target` around `pick` up to its nearest crossings with `cutters`
/// (which may include the target itself).
pub fn trim(target: &PathData, cutters: &[PathData], pick: Point) -> Result<PathData> {
    let (ci, si, t, ..) = target.nearest(pick).ok_or(GeometryError::Empty)?;
    let c = &target.contours[ci];
    let pos = si as f64 + t;
    let mut cuts: Vec<f64> = vec![];
    let total = c.segment_count();
    let mut test = |i: usize, o: &Contour, own: bool| {
        let (a, s, b) = c.segment(i);
        for (j, (a2, s2, b2)) in o.segments().enumerate() {
            let adjacent = own && (i == j || (i + 1) % total == j || (j + 1) % total == i);
            if !adjacent {
                cuts.extend(intersect(a, s, b, a2, s2, b2).into_iter().map(|t| i as f64 + t));
            }
        }
    };
    for i in 0..total {
        for p in cutters {
            p.contours.iter().for_each(|o| test(i, o, false));
        }
        test(i, c, true);
        target.contours.iter().enumerate().filter(|x| x.0 != ci).for_each(|x| test(i, x.1, false));
    }
    if cuts.is_empty() {
        return Err(GeometryError::NoIntersection);
    }
    cuts.sort_by(f64::total_cmp);
    let below = cuts.iter().rev().find(|x| **x < pos - 1e-9).copied();
    let above = cuts.iter().find(|x| **x > pos + 1e-9).copied();
    let len = total as f64;
    let mut out = target.clone();
    let mut rest = vec![];
    if c.closed {
        let lo = below.unwrap_or_else(|| cuts[cuts.len() - 1] - len);
        let hi = above.unwrap_or_else(|| cuts[0] + len);
        if hi - lo < len - 1e-9 {
            rest.push(sub_contour(c, hi, lo + len));
        } else if cuts.len() == 1 {
            return Err(GeometryError::NoIntersection);
        }
    } else {
        if let Some(b) = below {
            rest.push(sub_contour(c, 0.0, b));
        }
        if let Some(a) = above {
            rest.push(sub_contour(c, a, len));
        }
    }
    out.contours.splice(ci..=ci, rest.into_iter().filter(|c| c.nodes.len() > 1 && c.length() > 1e-9));
    Ok(out)
}
/// Portion of a contour between two positions measured in segments. Positions may exceed the
/// segment count on closed contours.
pub fn sub_contour(c: &Contour, from: f64, to: f64) -> Contour {
    let n = c.segment_count();
    let mut out = Contour::default();
    let mut i = from.floor() as i64;
    while (i as f64) < to - 1e-12 {
        let idx = i.rem_euclid(n as i64) as usize;
        let (a, s, b) = c.segment(idx);
        let t0 = (from - i as f64).clamp(0.0, 1.0);
        let t1 = (to - i as f64).clamp(0.0, 1.0);
        i += 1;
        if t1 - t0 < 1e-12 {
            continue;
        }
        let (seg, p0, p1) = {
            let (l, e, _) = s.split(a, b, t1);
            let l = if t1 >= 1.0 { s } else { l };
            let e = if t1 >= 1.0 { b } else { e };
            if t0 <= 0.0 {
                (l, a, e)
            } else {
                let (_, st, r) = l.split(a, e, t0 / t1);
                (r, st, e)
            }
        };
        if out.nodes.is_empty() {
            out.push(p0, seg);
        } else if let Some(l) = out.nodes.last_mut() {
            l.seg = seg;
        }
        out.push(p1, Segment::Line);
    }
    out
}
/// Extend the end of an open contour nearest to `pick`, along its tangent, to the first cutter.
pub fn extend(target: &PathData, cutters: &[PathData], pick: Point) -> Result<PathData> {
    let mut best: Option<(f64, usize, bool)> = None;
    for (i, c) in target.contours.iter().enumerate().filter(|c| !c.1.closed && c.1.nodes.len() > 1) {
        for (p, end) in [(c.nodes[0].p, false), (c.nodes[c.nodes.len() - 1].p, true)] {
            if best.is_none_or(|b| p.distance(pick) < b.0) {
                best = Some((p.distance(pick), i, end));
            }
        }
    }
    let (_, ci, end) = best.ok_or(GeometryError::Invalid("only open paths can be extended".into()))?;
    let mut out = target.clone();
    let c = &mut out.contours[ci];
    if !end {
        c.reverse();
    }
    let k = c.segment_count() - 1;
    let (a, s, p) = c.segment(k);
    let dir = s.tangent(a, p, 1.0);
    let far = p + dir * 1e5;
    let start = p + dir * 1e-6;
    let hit = cutters
        .iter()
        .flat_map(|q| q.contours.iter())
        .flat_map(|q| q.segments().flat_map(|(a2, s2, b2)| intersect_ray(start, far, a2, s2, b2)).collect::<Vec<_>>())
        .min_by(|x, y| x.distance(p).total_cmp(&y.distance(p)))
        .ok_or(GeometryError::NoIntersection)?;
    if matches!(s, Segment::Line) {
        c.nodes[k + 1].p = hit;
    } else {
        c.push(hit, Segment::Line);
    }
    if !end {
        c.reverse();
    }
    Ok(out)
}
fn intersect_ray(a: Point, b: Point, a2: Point, s2: Segment, b2: Point) -> Vec<Point> {
    // Solve on the cutter's own parameter: the ray is far too long for good precision.
    intersect(a2, s2, b2, a, Segment::Line, b).into_iter().map(|t| s2.eval(a2, b2, t)).collect()
}
/// Round corners between straight segments with the given radius. `only` limits it to one node.
/// Returns the number of rounded corners.
pub fn fillet(c: &mut Contour, radius: f64, only: Option<NodeId>) -> Result<usize> {
    if !(radius > 0.0) {
        return Err(GeometryError::Invalid("the radius must be positive".into()));
    }
    let n = c.nodes.len();
    let src = c.nodes.clone();
    let mut out: Vec<Node> = vec![];
    let mut next = c.next_id().0;
    let mut done = 0;
    for i in 0..n {
        let corner = c.closed || (i > 0 && i + 1 < n);
        let (pi, ni) = ((i + n - 1) % n, (i + 1) % n);
        let wanted = only.is_none_or(|o| o == src[i].id);
        if corner && wanted && matches!(src[pi].seg, Segment::Line) && matches!(src[i].seg, Segment::Line) {
            let (u, v): (Vec2, Vec2) = (src[pi].p - src[i].p, src[ni].p - src[i].p);
            let ang = u.cross(v).atan2(u.dot(v)).abs();
            if ang > 1e-3 && ang < std::f64::consts::PI - 1e-3 {
                let d = radius / (ang / 2.0).tan();
                // Neighbouring corners may share the edge, so each gets at most half of it.
                let share = if only.is_some() { 1.0 } else { 0.5 };
                if d <= u.hypot() * share + 1e-9 && d <= v.hypot() * share + 1e-9 {
                    let turn = -(u.cross(v)).signum();
                    let sweep = (std::f64::consts::PI - ang) * turn;
                    out.push(Node {
                        id: src[i].id,
                        p: src[i].p + u.normalize() * d,
                        smooth: false,
                        seg: Segment::Arc { bulge: (sweep / 4.0).tan() },
                    });
                    out.push(Node { id: NodeId(next), p: src[i].p + v.normalize() * d, smooth: false, seg: src[i].seg });
                    next += 1;
                    done += 1;
                    continue;
                }
            }
        }
        out.push(src[i]);
    }
    if done == 0 {
        return Err(GeometryError::Invalid("no corner has room for this radius".into()));
    }
    c.nodes = out;
    let mut p = PathData { contours: vec![std::mem::take(c)] };
    crate::hygiene::remove_zero_length(&mut p, 1e-9);
    *c = p.contours.remove(0);
    Ok(done)
}
/// True when a flattened path crosses itself.
pub fn self_intersects(p: &PathData, tol: f64) -> bool {
    let mut e: Vec<(Point, Point, usize, usize, usize)> = vec![];
    for (ci, pl) in p.flatten(tol).iter().enumerate() {
        let n = pl.edges().count();
        e.extend(pl.edges().enumerate().map(|(i, (a, b))| (a, b, ci, i, n)));
    }
    e.sort_by(|a, b| a.0.x.min(a.1.x).total_cmp(&b.0.x.min(b.1.x)));
    for i in 0..e.len() {
        let hi = e[i].0.x.max(e[i].1.x);
        for j in i + 1..e.len() {
            if e[j].0.x.min(e[j].1.x) > hi {
                break;
            }
            let adj = e[i].2 == e[j].2 && {
                let (d, n) = (e[i].3.abs_diff(e[j].3), e[i].4);
                d == 1 || d + 1 == n
            };
            if !adj && line_line(e[i].0, e[i].1, e[j].0, e[j].1).is_some() {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Rect;
    fn rect() -> Contour {
        PathData::rect(Rect::new(0., 0., 10., 10.), 0.).contours.remove(0)
    }
    #[test]
    fn insert_then_delete_restores() {
        let mut c = rect();
        let id = insert_node(&mut c, 1, 0.5).unwrap();
        assert_eq!(c.nodes[2].p, Point::new(10., 5.));
        assert!((c.length() - 40.).abs() < 1e-9);
        assert!(delete_node(&mut c, id).unwrap());
        assert_eq!(c, rect());
    }
    #[test]
    fn breaking() {
        let mut p = PathData { contours: vec![rect()] };
        break_at(&mut p, 0, NodeId(2)).unwrap();
        assert!(!p.contours[0].closed && (p.length() - 40.).abs() < 1e-9);
        let mid = p.contours[0].nodes[2].id;
        break_at(&mut p, 0, mid).unwrap();
        assert_eq!(p.contours.len(), 2);
        assert_eq!(explode(&p).contours.len(), 4);
    }
    #[test]
    fn trimming_and_extending() {
        let h = PathData::line(Point::new(0., 0.), Point::new(10., 0.));
        let v1 = PathData::line(Point::new(3., -5.), Point::new(3., 5.));
        let v2 = PathData::line(Point::new(7., -5.), Point::new(7., 5.));
        let t = trim(&h, &[v1.clone(), v2.clone()], Point::new(5., 0.2)).unwrap();
        assert_eq!(t.contours.len(), 2);
        assert!((t.length() - 6.0).abs() < 1e-9);
        let e = extend(&PathData::line(Point::new(5., 0.), Point::new(4., 0.)), &[v1, v2], Point::new(4., 0.)).unwrap();
        assert!((e.length() - 2.0).abs() < 1e-6, "{}", e.length());
        assert_eq!(trim(&h, &[], Point::ZERO), Err(GeometryError::NoIntersection));
    }
    #[test]
    fn trim_circle_with_line() {
        let c = PathData::ellipse(Point::ZERO, 5., 5.);
        let l = PathData::line(Point::new(-10., 0.), Point::new(10., 0.));
        let t = trim(&c, &[l], Point::new(0., 5.)).unwrap();
        assert!((t.length() - std::f64::consts::PI * 5.).abs() < 1e-3, "{}", t.length());
        assert!(t.bounds().unwrap().y1 < 1e-3);
    }
    #[test]
    fn fillets() {
        let mut c = rect();
        assert_eq!(fillet(&mut c, 2.0, None).unwrap(), 4);
        assert!((c.signed_area() - (100. - 4. * (4. - std::f64::consts::PI))).abs() < 0.1, "{}", c.signed_area());
        assert!(fillet(&mut rect(), 6.0, None).is_err());
        let mut full = rect();
        assert_eq!(fillet(&mut full, 5.0, None).unwrap(), 4);
        assert_eq!(full.nodes.len(), 4);
    }
    #[test]
    fn smooth_nodes_keep_handles_aligned() {
        let mut c = rect();
        make_smooth(&mut c, NodeId(1)).unwrap();
        move_handle(&mut c, NodeId(1), true, Point::new(12., 3.)).unwrap();
        let i = c.index_of(NodeId(1)).unwrap();
        let Segment::Cubic { c1, .. } = c.nodes[i].seg else { panic!() };
        let Segment::Cubic { c2, .. } = c.nodes[i - 1].seg else { panic!() };
        let p = c.nodes[i].p;
        assert!((c1 - p).cross(c2 - p).abs() < 1e-9 && (c1 - p).dot(c2 - p) < 0.0);
    }
    #[test]
    fn self_intersection() {
        let bow = Contour::from_points([(0., 0.), (10., 10.), (10., 0.), (0., 10.)].map(Point::from), true);
        assert!(self_intersects(&PathData { contours: vec![bow] }, 0.01));
        assert!(!self_intersects(&PathData { contours: vec![rect()] }, 0.01));
    }
}
