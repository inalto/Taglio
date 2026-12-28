//! Line cutting: kerf, ordering, leads, tabs, overcut.
use crate::collect::Item;
use crate::order::{Candidate, Rules, Step, containment, order};
use crate::{Builder, PlanError, power};
use std::result::Result;
use taglio_document::device::{Capability, DeviceProfile};
use taglio_document::geometry::boolean::{Join, offset_regions, regions};
use taglio_document::geometry::{Contour, PathData, Point, Polyline, Segment, Vec2, hygiene};
use taglio_document::plan::*;
use taglio_document::*;

/// Straight or circular primitive; its parameter is proportional to length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Prim {
    pub a: Point,
    pub b: Point,
    pub bulge: f64,
    pub len: f64,
}
impl Prim {
    fn new(a: Point, b: Point, bulge: f64) -> Self {
        Self { a, b, bulge, len: Self::seg(bulge).length(a, b) }
    }
    fn seg(bulge: f64) -> Segment {
        if bulge == 0.0 { Segment::Line } else { Segment::Arc { bulge } }
    }
    fn part(&self, t0: f64, t1: f64) -> Self {
        if self.bulge == 0.0 {
            return Self::new(self.a.lerp(self.b, t0), self.a.lerp(self.b, t1), 0.0);
        }
        let s = Self::seg(self.bulge);
        let sweep = 4.0 * self.bulge.atan() * (t1 - t0);
        Self::new(s.eval(self.a, self.b, t0), s.eval(self.a, self.b, t1), (sweep / 4.0).tan())
    }
    fn tangent(&self, t: f64) -> Vec2 {
        Self::seg(self.bulge).tangent(self.a, self.b, t)
    }
}
/// Lines and arcs of a contour. Curves become lines within `tol`, with arcs recovered if wanted.
pub fn prims(c: &Contour, tol: f64, arcs: bool) -> Vec<Prim> {
    let mut out = vec![];
    for (a, s, b) in c.segments() {
        match s {
            Segment::Line => out.push(Prim::new(a, b, 0.0)),
            Segment::Arc { bulge } if arcs => out.push(Prim::new(a, b, bulge)),
            s => {
                let mut pts = vec![a];
                s.flatten_into(a, b, if arcs { tol / 2.0 } else { tol }, &mut pts);
                let mut p = PathData::from_polylines([Polyline::new(pts, false)]);
                if arcs {
                    hygiene::recover_arcs(&mut p, tol / 2.0);
                }
                for (a, s, b) in p.contours.iter().flat_map(Contour::segments) {
                    out.push(Prim::new(a, b, if let Segment::Arc { bulge } = s { bulge } else { 0.0 }));
                }
            }
        }
    }
    out.retain(|p| p.len > 1e-9);
    out
}
/// Part of a primitive chain between two lengths.
fn slice(v: &[Prim], from: f64, to: f64) -> Vec<Prim> {
    let mut out = vec![];
    let mut s = 0.0;
    for p in v {
        let (a, b) = ((from - s).max(0.0), (to - s).min(p.len));
        if b - a > 1e-9 {
            let whole = a <= 1e-12 && b >= p.len - 1e-12;
            out.push(if whole { *p } else { p.part(a / p.len, b / p.len) });
        }
        s += p.len;
        if s >= to {
            break;
        }
    }
    out
}
pub struct Job {
    pub contour: Contour,
    pub shape: ShapeId,
    /// Tabs placed by hand, as fractions of the original contour length.
    pub manual_tabs: Vec<f64>,
}
/// Apply kerf to a shape's path: closed contours by region, open ones unchanged.
fn kerfed(b: &mut Builder, op: &Operation, it: &Item, kerf: f64, tol: f64) -> Vec<(Contour, Option<usize>)> {
    let src = || it.path.contours.iter().cloned().enumerate().map(|(i, c)| (c, Some(i))).collect::<Vec<_>>();
    if kerf == 0.0 {
        return src();
    }
    let closed: Vec<Polyline> = it.path.contours.iter().filter(|c| c.closed).map(|c| c.flatten(tol / 2.0)).collect();
    let mut out: Vec<_> = src().into_iter().filter(|c| !c.0.closed).collect();
    if !out.is_empty() {
        b.diag(
            Severity::Info,
            "kerf_open",
            format!("'{}': kerf is not applied to open paths", it.shape.label()),
            "Close the paths if they need compensation",
            Some(it.shape.id),
            Some(op.id),
        );
    }
    let regs = regions(&closed);
    let want: usize = regs.iter().map(Vec::len).sum();
    let off = offset_regions(&regs, kerf, Join::Round, tol / 2.0);
    let got: usize = off.iter().map(Vec::len).sum();
    if got < want {
        b.diag(
            Severity::Warning,
            "kerf_lost",
            format!("'{}': kerf compensation removed details smaller than the kerf", it.shape.label()),
            "Check the preview or reduce the kerf",
            Some(it.shape.id),
            Some(op.id),
        );
    }
    let mut p = PathData::from_polylines(off.into_iter().flatten().map(|c| Polyline::new(c, true)));
    hygiene::recover_arcs(&mut p, tol / 2.0);
    for c in p.contours {
        // Hand-placed tabs and start points follow the nearest original contour.
        let q = c.start().unwrap_or(Point::ZERO);
        let near = it
            .path
            .contours
            .iter()
            .enumerate()
            .filter(|x| x.1.closed)
            .filter_map(|(i, o)| o.nearest(q).map(|n| (n.3, i)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|x| x.1);
        out.push((c, near));
    }
    out
}
pub fn cut(
    b: &mut Builder,
    p: &Project,
    dev: &DeviceProfile,
    op: &Operation,
    l: &ProcessSettings,
    items: &[&Item],
    block: &dyn Fn(u32) -> Block,
) -> Result<(), PlanError> {
    let tol = p.optimization.curve_tolerance.max(0.001);
    let mut jobs: Vec<Job> = vec![];
    for it in items.iter().filter(|i| !i.shape.is_raster()) {
        for (mut c, src) in kerfed(b, op, it, l.kerf.0, tol) {
            if c.nodes.len() < 2 {
                continue;
            }
            let mut manual = vec![];
            if let Some(si) = src {
                let orig = &it.path.contours[si];
                manual = it.shape.tabs.iter().filter(|t| t.contour == si).map(|t| t.at).collect();
                if l.kerf.0 != 0.0 && c.closed {
                    if orig.explicit_start
                        && let Some(s) = orig.start()
                    {
                        start_at(&mut c, s);
                        c.explicit_start = true;
                    }
                    // Move tab fractions onto the offset contour.
                    let (of, cf) = (orig.flatten(tol), c.flatten(tol));
                    manual = manual
                        .iter()
                        .filter_map(|t| of.at_length(t * of.length()))
                        .map(|x| length_at(&cf, x.0) / cf.length().max(1e-9))
                        .collect();
                }
            }
            jobs.push(Job { contour: c, shape: it.shape.id, manual_tabs: manual });
        }
    }
    if p.optimization.remove_overlaps {
        let v: Vec<(Contour, usize)> = jobs.iter().enumerate().map(|(i, j)| (j.contour.clone(), i)).collect();
        jobs = hygiene::remove_overlaps(&v, p.optimization.overlap_tolerance.max(1e-4))
            .into_iter()
            .map(|(c, i)| {
                let whole = c == jobs[i].contour;
                Job { contour: c, shape: jobs[i].shape, manual_tabs: if whole { jobs[i].manual_tabs.clone() } else { vec![] } }
            })
            .collect();
    }
    emit(b, p, dev, l, &jobs, block, true)
}
fn start_at(c: &mut Contour, q: Point) {
    if let Some((s, t, _, _)) = c.nearest(q)
        && let Ok(id) = if t < 1e-6 {
            Ok(c.nodes[s].id)
        } else if t > 1.0 - 1e-6 {
            Ok(c.nodes[(s + 1) % c.nodes.len()].id)
        } else {
            taglio_document::geometry::edit::insert_node(c, s, t)
        }
    {
        let keep = c.explicit_start;
        let _ = c.set_start(id);
        c.explicit_start = keep;
    }
}
fn length_at(l: &Polyline, q: Point) -> f64 {
    let (mut s, mut best) = (0.0, (f64::MAX, 0.0));
    for (a, b) in l.edges() {
        let len = a.distance(b);
        let t = if len > 0.0 { ((q - a).dot(b - a) / (len * len)).clamp(0.0, 1.0) } else { 0.0 };
        let d = a.lerp(b, t).distance(q);
        if d < best.0 {
            best = (d, s + t * len);
        }
        s += len;
    }
    best.1
}
/// Order the contours and write their moves, once per pass.
pub fn emit(
    b: &mut Builder,
    p: &Project,
    dev: &DeviceProfile,
    l: &ProcessSettings,
    jobs: &[Job],
    block: &dyn Fn(u32) -> Block,
    sort: bool,
) -> Result<(), PlanError> {
    if jobs.is_empty() {
        return Ok(());
    }
    let o = &p.optimization;
    let tol = o.curve_tolerance.max(0.001);
    let arcs = o.keep_arcs && dev.can(Capability::Arcs) && is_similarity(b);
    let cands: Vec<Candidate> = jobs
        .iter()
        .map(|j| {
            let outline = j.contour.flatten(tol);
            let bounds = outline.bounds().unwrap_or_default();
            let (start, end) = (j.contour.start().unwrap_or_default(), j.contour.end().unwrap_or_default());
            Candidate { outline, bounds, start, end, closed: j.contour.closed, free_start: !j.contour.explicit_start }
        })
        .collect();
    b.tick("Ordering cuts", 0.4)?;
    let tree = containment(&cands);
    let rules = Rules {
        inner_first: o.inner_first,
        nearest: o.reduce_travel,
        choose_start: o.choose_start,
        choose_direction: o.choose_direction,
        heat: o.score_heat.max(0.0),
    };
    for pass in 0..l.passes {
        b.tick("Cutting paths", 0.5)?;
        b.blocks.push(block(pass));
        let steps: Vec<Step> = if sort {
            order(&cands, &tree, &rules, b.pos)
        } else {
            (0..jobs.len()).map(|index| Step { index, reverse: false, start: None }).collect()
        };
        for (k, s) in steps.iter().enumerate() {
            if k % 256 == 0 {
                b.tick("Cutting paths", 0.5 + 0.4 * k as f64 / steps.len() as f64)?;
            }
            let j = &jobs[s.index];
            let hole = tree[s.index].0 % 2 == 1;
            let mut c = j.contour.clone();
            let mut tabs = j.manual_tabs.clone();
            let mut flip = s.reverse;
            if c.closed && l.direction != Direction::AsDrawn {
                let want_ccw = (l.direction == Direction::Conventional) != hole;
                flip = (cands[s.index].outline.signed_area() > 0.0) != want_ccw;
            }
            if flip {
                c.reverse();
                tabs.iter_mut().for_each(|t| *t = 1.0 - *t);
            }
            if let Some(q) = s.start {
                let old = c.flatten(tol);
                let at = length_at(&old, q) / old.length().max(1e-9);
                start_at(&mut c, q);
                tabs.iter_mut().for_each(|t| *t = (*t - at).rem_euclid(1.0));
            }
            let v = prims(&c, tol, arcs);
            b.reserve("The cut path", v.len() as u64)?;
            contour(b, l, &v, c.closed, hole, &tabs, j.shape);
        }
    }
    Ok(())
}
fn is_similarity(b: &Builder) -> bool {
    let c = b.m.as_coeffs();
    (c[0].hypot(c[1]) - c[2].hypot(c[3])).abs() < 1e-9 && (c[0] * c[2] + c[1] * c[3]).abs() < 1e-9
}
/// Tab intervals (start, end) along a contour of the given length, sorted and within range.
fn tab_ranges(l: &ProcessSettings, total: f64, manual: &[f64]) -> Vec<(f64, f64)> {
    let t = &l.tabs;
    if !t.enabled || total < t.width.0 * 2.0 {
        return vec![];
    }
    let mut at: Vec<f64> = manual.iter().map(|f| f * total).collect();
    if at.is_empty() {
        let n = match t.placement {
            TabPlacement::Manual => 0,
            TabPlacement::Count(n) => n as usize,
            TabPlacement::Spacing(s) => (total / s.0).floor() as usize,
        };
        // Tabs may not cover more than half of the contour.
        let n = n.min((total / (2.0 * t.width.0)) as usize);
        at = (0..n).map(|i| total * (i as f64 + 0.5) / n as f64).collect();
    }
    at.sort_by(f64::total_cmp);
    let h = t.width.0 / 2.0;
    let mut out: Vec<(f64, f64)> = vec![];
    for a in at {
        for (x, y) in [(a - h, a + h), (a - h + total, a + h + total), (a - h - total, a + h - total)] {
            let (x, y) = (x.max(0.0), y.min(total));
            if y - x > 1e-9 {
                out.push((x, y));
            }
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f64, f64)> = vec![];
    for r in out {
        match merged.last_mut() {
            Some(m) if r.0 <= m.1 => m.1 = m.1.max(r.1),
            _ => merged.push(r),
        }
    }
    merged
}
fn lead(l: &LeadSettings, p: Point, tangent: Vec2, side: f64, entering: bool) -> (Point, f64) {
    let a = l.angle.0.to_radians();
    let n = Vec2::new(-tangent.y, tangent.x) * side;
    let dir = if entering { -1.0 } else { 1.0 };
    let len = l.length.0;
    match l.kind {
        LeadKind::Line => (p + tangent * (dir * a.cos() * len) + n * (a.sin() * len), 0.0),
        LeadKind::Arc => {
            let th = a.max(0.05);
            let r = len / th;
            let c = p + n * r;
            let v = p - c;
            // Going backwards along the arc for the lead-in, forwards for the lead-out.
            let rot = th * dir * side;
            let (s, k) = rot.sin_cos();
            let q = c + Vec2::new(v.x * k - v.y * s, v.x * s + v.y * k);
            (q, (th / 4.0).tan() * side)
        }
    }
}
/// Lead that stays in the waste. `turn` is how far the contour turns towards the waste at `p`: a
/// contour that starts in a corner of a hole leaves only a narrow wedge, so the lead follows its
/// bisector there. In small holes it is shortened to half the free distance.
#[allow(clippy::too_many_arguments)]
fn safe_lead(l: &LeadSettings, p: Point, tangent: Vec2, side: f64, entering: bool, turn: f64, v: &[Prim], confined: bool) -> (Point, f64) {
    let a = l.angle.0.to_radians();
    let wedge = std::f64::consts::PI - turn;
    // Both leads leave the contour by `a` from the side that the corner takes away.
    let fits = turn <= 1e-3 || (l.kind == LeadKind::Line && a > turn + 0.05);
    let (mut q, mut bulge) = if fits {
        lead(l, p, tangent, side, entering)
    } else {
        // The lead-in is measured from the outgoing tangent backwards, the lead-out mirrored.
        let half = if entering { wedge / 2.0 } else { -wedge / 2.0 + std::f64::consts::PI };
        let d = tangent * half.cos() + Vec2::new(-tangent.y, tangent.x) * side * half.sin();
        (p + d * l.length.0, 0.0)
    };
    if confined {
        let d = q - p;
        let mut free = f64::INFINITY;
        for s in v {
            let mut pts = vec![s.a];
            Prim::seg(s.bulge).flatten_into(s.a, s.b, 0.05, &mut pts);
            for w in pts.windows(2) {
                let e = w[1] - w[0];
                let det = d.cross(e);
                if det.abs() > 1e-12 {
                    let (t, u) = ((w[0] - p).cross(e) / det, (w[0] - p).cross(d) / det);
                    if t > 1e-6 && (0.0..=1.0).contains(&u) {
                        free = free.min(t);
                    }
                }
            }
        }
        if free < 2.0 {
            q = p + d * (free / 2.0);
            // A shortened arc would no longer arrive along the contour.
            if free < 1.0 {
                bulge = 0.0;
            }
        }
    }
    (q, bulge)
}
fn contour(b: &mut Builder, l: &ProcessSettings, v: &[Prim], closed: bool, hole: bool, manual: &[f64], shape: ShapeId) {
    let (Some(first), Some(last)) = (v.first(), v.last()) else { return };
    let id = Some(shape);
    let full = power(l.max_power);
    let total: f64 = v.iter().map(|p| p.len).sum();
    // Left of the direction of travel is the inside of a counter-clockwise contour.
    let area: f64 = v
        .iter()
        .map(|p| {
            let m = Prim::seg(p.bulge).eval(p.a, p.b, 0.5);
            (p.a - first.a).cross(m - first.a) + (m - first.a).cross(p.b - first.a)
        })
        .sum();
    let inside = if area > 0.0 { 1.0 } else { -1.0 };
    // Leads lie in the waste: outside of parts, inside of holes.
    let side = if !closed {
        1.0
    } else if hole {
        inside
    } else {
        -inside
    };
    let toward_waste = |from: Vec2, to: Vec2| if closed { from.cross(to).atan2(from.dot(to)) * side } else { 0.0 };
    let arrive = |b: &mut Builder, q: Point| {
        b.rapid(q, id);
        if l.pierce.0 > 0.0 {
            b.go(MoveKind::Dwell { power: full, millis: l.pierce.0 }, q, id);
        }
    };
    if l.lead_in.enabled {
        let (q, bulge) = safe_lead(
            &l.lead_in,
            first.a,
            first.tangent(0.0),
            side,
            true,
            toward_waste(last.tangent(1.0), first.tangent(0.0)),
            v,
            closed && hole,
        );
        arrive(b, q);
        b.go(MoveKind::Cut { power: full, bulge }, first.a, id);
    } else {
        arrive(b, first.a);
    }
    let tabs = tab_ranges(l, total, manual);
    let run = |b: &mut Builder, from: f64, to: f64, pw: Option<Power>| {
        for q in slice(v, from, to) {
            match pw {
                Some(power) if power > 0 => b.go(MoveKind::Cut { power, bulge: q.bulge }, q.b, id),
                _ => {
                    // Beam off: arcs are followed in short chords, as rapids and coasts are straight.
                    let mut pts = vec![];
                    Prim::seg(q.bulge).flatten_into(q.a, q.b, 0.02, &mut pts);
                    pts.into_iter().for_each(|p| b.go(MoveKind::Coast, p, id));
                }
            }
        }
    };
    let cover = |b: &mut Builder, from: f64, to: f64| {
        let mut s = from;
        for &(x, y) in tabs.iter().filter(|t| t.1 > from && t.0 < to) {
            run(b, s, x.max(from), Some(full));
            let (x, y) = (x.max(from), y.min(to));
            let tab_power = power(l.tabs.power);
            match l.tabs.perforation {
                Some(d) => {
                    let mut t = x;
                    let mut on = false;
                    while t < y - 1e-9 {
                        let e = (t + d.0).min(y);
                        run(b, t, e, Some(if on { full } else { tab_power }));
                        on = !on;
                        t = e;
                    }
                }
                None => run(b, x, y, Some(tab_power)),
            }
            s = y;
        }
        run(b, s, to, Some(full));
    };
    cover(b, 0.0, total);
    let mut end = (last.b, last.tangent(1.0), toward_waste(last.tangent(1.0), first.tangent(0.0)));
    if closed && l.overcut.0 > 0.0 {
        let extra = l.overcut.0.min(total);
        cover(b, 0.0, extra);
        if let Some(q) = slice(v, 0.0, extra).last() {
            end = (q.b, q.tangent(1.0), 0.0);
        }
    }
    if l.lead_out.enabled {
        let (q, bulge) = safe_lead(&l.lead_out, end.0, end.1, side, false, end.2, v, closed && hole);
        b.go(MoveKind::Cut { power: full, bulge }, q, id);
    }
}
