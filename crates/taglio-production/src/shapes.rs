//! Parametric shapes. Lengths are millimetres; results are centred on the origin unless noted.
use crate::{ProductionError, Result, invalid};
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use taglio_geometry::{Affine, Contour, PathData, Point, Polyline, Rect, Segment, Vec2, edit};

fn positive(v: &[(&str, f64)]) -> Result<()> {
    match v.iter().find(|(_, v)| !(*v > 0.0 && *v <= 1e5)) {
        Some((n, _)) => invalid(format!("{n} must be greater than zero")),
        None => Ok(()),
    }
}
fn polar(r: f64, a: f64) -> Point {
    Point::new(r * a.cos(), r * a.sin())
}
fn join(mut a: PathData, b: PathData) -> PathData {
    a.contours.extend(b.contours);
    a
}
pub fn ring(outer_diameter: f64, inner_diameter: f64) -> Result<PathData> {
    positive(&[("the outer diameter", outer_diameter), ("the inner diameter", inner_diameter)])?;
    if inner_diameter >= outer_diameter {
        return invalid("the inner diameter must be smaller than the outer one");
    }
    let c = |d: f64| PathData::ellipse(Point::ZERO, d / 2.0, d / 2.0);
    Ok(join(c(outer_diameter), c(inner_diameter)))
}
/// Star with its first tip pointing up.
pub fn star(tips: u32, outer_radius: f64, inner_radius: f64) -> Result<PathData> {
    positive(&[("the outer radius", outer_radius), ("the inner radius", inner_radius)])?;
    if !(3..=360).contains(&tips) || inner_radius >= outer_radius {
        return invalid("a star needs 3 to 360 tips and an inner radius below the outer one");
    }
    let n = tips * 2;
    let pts = (0..n)
        .map(|i| polar(if i.is_multiple_of(2) { outer_radius } else { inner_radius }, FRAC_PI_2 + TAU * i as f64 / n as f64))
        .collect();
    Ok(PathData::from_polylines([Polyline::new(pts, true)]))
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Gear {
    /// Pitch diameter divided by the number of teeth.
    pub module: f64,
    pub teeth: u32,
    pub pressure_angle_deg: f64,
    /// Zero for none.
    pub bore_diameter: f64,
    /// Total play at the pitch circle; teeth become thinner by half of it.
    pub backlash: f64,
}
impl Default for Gear {
    fn default() -> Self {
        Self { module: 2.0, teeth: 20, pressure_angle_deg: 20.0, bore_diameter: 5.0, backlash: 0.1 }
    }
}
/// Involute spur gear with standard tooth height. Two gears mesh at a distance of
/// module · (teeth1 + teeth2) / 2. Gears below about 17 teeth are not undercut and may bind.
pub fn gear(g: &Gear) -> Result<PathData> {
    positive(&[("the module", g.module)])?;
    if !(6..=400).contains(&g.teeth) || !(10.0..=35.0).contains(&g.pressure_angle_deg) || !(g.bore_diameter >= 0.0 && g.backlash >= 0.0) {
        return invalid("a gear needs 6 to 400 teeth, a pressure angle of 10 to 35 degrees and no negative sizes");
    }
    let (z, m, alpha) = (g.teeth as f64, g.module, g.pressure_angle_deg.to_radians());
    let pitch = m * z / 2.0;
    let (base, tip, root) = (pitch * alpha.cos(), pitch + m, pitch - 1.25 * m);
    if g.bore_diameter / 2.0 >= root - 0.5 * m {
        return invalid("the bore is too large for this gear");
    }
    let inv = |a: f64| a.tan() - a;
    // Half of the angle a tooth covers at radius r.
    let half = |r: f64| PI / (2.0 * z) - g.backlash / (4.0 * pitch) + inv(alpha) - inv((base / r).min(1.0).acos());
    if half(tip) <= 0.0 || half(pitch) <= 0.0 {
        return invalid("the teeth become pointed; use a smaller pressure angle, less backlash or more teeth");
    }
    let start = base.max(root);
    if half(start) >= PI / z {
        return invalid("the teeth touch each other at the root; use more teeth");
    }
    const N: u32 = 10;
    let flank: Vec<(f64, f64)> = (0..=N).map(|i| start + (tip - start) * i as f64 / N as f64).map(|r| (r, half(r))).collect();
    let mut p = vec![];
    for t in 0..g.teeth {
        let c = FRAC_PI_2 + TAU * t as f64 / z;
        // Below the base circle the flank runs straight to the root.
        if start > root + 1e-9 {
            p.push(polar(root, c - flank[0].1));
        }
        p.extend(flank.iter().map(|(r, a)| polar(*r, c - a)));
        p.push(polar(tip, c));
        p.extend(flank.iter().rev().map(|(r, a)| polar(*r, c + a)));
        if start > root + 1e-9 {
            p.push(polar(root, c + flank[0].1));
        }
        p.push(polar(root, c + PI / z));
    }
    let out = PathData::from_polylines([Polyline::new(p, true)]);
    let r = g.bore_diameter / 2.0;
    Ok(if r > 0.0 { join(out, PathData::ellipse(Point::ZERO, r, r)) } else { out })
}
/// Heart that exactly fills the given size.
pub fn heart(width: f64, height: f64) -> Result<PathData> {
    positive(&[("the width", width), ("the height", height)])?;
    let q = |x: f64, y: f64| Point::new(x, y);
    let mut c = Contour { closed: true, ..Default::default() };
    let curve = |c1: Point, c2: Point| Segment::Cubic { c1, c2 };
    c.push(q(0.0, -0.5), curve(q(0.12, -0.3), q(0.5, -0.1)));
    c.push(q(0.5, 0.2), curve(q(0.5, 0.42), q(0.36, 0.5)));
    c.push(q(0.25, 0.5), curve(q(0.12, 0.5), q(0.02, 0.4)));
    c.push(q(0.0, 0.26), curve(q(-0.02, 0.4), q(-0.12, 0.5)));
    c.push(q(-0.25, 0.5), curve(q(-0.36, 0.5), q(-0.5, 0.42)));
    c.push(q(-0.5, 0.2), curve(q(-0.5, -0.1), q(-0.12, -0.3)));
    let p = PathData { contours: vec![c] };
    let Some(b) = p.bounds() else { return invalid("the size") };
    Ok(p.transformed(Affine::scale_non_uniform(width / b.width(), height / b.height()) * Affine::translate(-b.center().to_vec2())))
}
/// Slot with round ends; `length` includes them.
pub fn slot(length: f64, width: f64) -> Result<PathData> {
    positive(&[("the length", length), ("the width", width)])?;
    if width > length {
        return invalid("the slot must be at least as long as wide");
    }
    Ok(PathData::rect(Rect::from_center_size(Point::ZERO, (length, width)), width / 2.0))
}
/// Plus sign with rounded corners.
pub fn cross(size: f64, arm: f64, radius: f64) -> Result<PathData> {
    positive(&[("the size", size), ("the arm width", arm)])?;
    let (s, a) = (size / 2.0, arm / 2.0);
    if arm >= size || !(radius >= 0.0) || radius > a.min((s - a) / 2.0) {
        return invalid("the arms must be narrower than the cross and the radius must fit into them");
    }
    let pts = [(-a, -s), (a, -s), (a, -a), (s, -a), (s, a), (a, a), (a, s), (-a, s), (-a, a), (-s, a), (-s, -a), (-a, -a)].map(Point::from);
    let mut c = Contour::from_points(pts, true);
    if radius > 0.0 {
        edit::fillet(&mut c, radius, None)?;
    }
    Ok(PathData { contours: vec![c] })
}
/// Rounded tag with a hole near its left end. `hole_edge` is the material between hole and edge.
pub fn tag(width: f64, height: f64, radius: f64, hole_diameter: f64, hole_edge: f64) -> Result<PathData> {
    positive(&[("the width", width), ("the height", height), ("the hole", hole_diameter), ("the distance to the edge", hole_edge)])?;
    if !(0.0..=width.min(height) / 2.0).contains(&radius)
        || hole_diameter + 2.0 * hole_edge > height
        || hole_diameter + 2.0 * hole_edge > width
    {
        return invalid("the hole or the corner radius does not fit into the tag");
    }
    let r = hole_diameter / 2.0;
    let hole = PathData::ellipse(Point::new(-width / 2.0 + hole_edge + r, 0.0), r, r);
    Ok(join(PathData::rect(Rect::from_center_size(Point::ZERO, (width, height)), radius), hole))
}
/// Cuts that make a flat sheet bendable around the Y direction. Fills `area` with staggered
/// lines along Y; the sheet must continue on the left and right.
pub fn living_hinge(area: Rect, cut: f64, bridge: f64, spacing: f64) -> Result<PathData> {
    positive(&[
        ("the cut length", cut),
        ("the bridge", bridge),
        ("the line spacing", spacing),
        ("the width", area.width()),
        ("the height", area.height()),
    ])?;
    if cut < 2.0 * bridge {
        return invalid("the cuts must be at least twice as long as the bridges, otherwise the hinge does not bend");
    }
    let columns = (area.width() / spacing + 1e-9).floor() as usize + 1;
    if columns < 3 || columns as f64 * (area.height() / (cut + bridge) + 2.0) > 200_000.0 {
        return invalid("the hinge needs at least three columns and a sensible number of cuts");
    }
    let x0 = area.center().x - (columns - 1) as f64 * spacing / 2.0;
    let pitch = cut + bridge;
    let mut out = vec![];
    for c in 0..columns {
        let x = x0 + c as f64 * spacing;
        // Even columns have a bridge in the middle of the odd columns' cuts. Cuts may run out of
        // the sheet at both ends, so centre the pattern there.
        let shift = if c % 2 == 0 { 0.0 } else { pitch / 2.0 };
        let n = (area.height() / pitch / 2.0).ceil() as i64 + 1;
        for k in -n..=n {
            let y = area.center().y + k as f64 * pitch + shift;
            let (a, b) = ((y - cut / 2.0).max(area.y0), (y + cut / 2.0).min(area.y1));
            if b - a > bridge * 0.25 {
                out.push(Polyline::new(vec![Point::new(x, a), Point::new(x, b)], false));
            }
        }
    }
    Ok(PathData::from_polylines(out))
}

/// Box with finger joints. Sizes are outside dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BoxSpec {
    pub width: f64,
    pub depth: f64,
    pub height: f64,
    pub thickness: f64,
    /// Wanted finger width; adjusted so that an odd number of fingers fits every edge.
    pub finger: f64,
    /// Width of the cut. The outlines grow by half of it, so do not set a kerf in the operation
    /// as well.
    pub kerf: f64,
    /// Extra play per joint.
    pub clearance: f64,
    pub lid: bool,
}
impl Default for BoxSpec {
    fn default() -> Self {
        Self { width: 100.0, depth: 70.0, height: 50.0, thickness: 3.0, finger: 10.0, kerf: 0.15, clearance: 0.0, lid: true }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Panel {
    pub name: String,
    pub width: f64,
    pub height: f64,
    /// Outline with the lower-left corner of the uncompensated panel at the origin.
    pub path: PathData,
}
#[derive(Clone, Copy, PartialEq)]
enum Edge {
    /// Keeps the first, third, ... section and with it the corners.
    Outer,
    /// Keeps the second, fourth, ... section.
    Inner,
    Straight,
}
/// Sections of an edge; the same for both panels that meet there.
fn sections(len: f64, s: &BoxSpec) -> Result<usize> {
    let n = ((len / s.finger - 1.0) / 2.0).round().max(1.0) as usize * 2 + 1;
    let w = len / n as f64;
    if w <= s.thickness * 1.05 {
        return Err(ProductionError::Rejected(format!(
            "the fingers on an edge of {len:.1} mm would be only {w:.1} mm wide; they must be wider than the material ({} mm)",
            s.thickness
        )));
    }
    Ok(n)
}
/// Outline of a panel, counter-clockwise from the bottom edge: bottom, right, top, left.
fn panel(w: f64, h: f64, edges: [Edge; 4], s: &BoxSpec) -> Result<Vec<Point>> {
    let len = [w, h, w, h];
    let n = [sections(w, s)?, sections(h, s)?];
    let depth = |e: usize, i: usize| match edges[e] {
        Edge::Straight => 0.0,
        Edge::Outer => {
            if i % 2 == 1 {
                s.thickness
            } else {
                0.0
            }
        }
        Edge::Inner => {
            if i.is_multiple_of(2) {
                s.thickness
            } else {
                0.0
            }
        }
    };
    let corner = [Point::ZERO, Point::new(w, 0.0), Point::new(w, h), Point::new(0.0, h)];
    let dir = [Vec2::new(1., 0.), Vec2::new(0., 1.), Vec2::new(-1., 0.), Vec2::new(0., -1.)];
    let mut p: Vec<Point> = vec![];
    for e in 0..4 {
        let (count, inward) = (n[e % 2], dir[(e + 1) % 4]);
        let step = len[e] / count as f64;
        // The neighbouring edges decide how much of the corner is gone.
        let (before, after) = (depth((e + 3) % 4, n[(e + 1) % 2] - 1), depth((e + 1) % 4, 0));
        for i in 0..count {
            let a = if i == 0 { before } else { i as f64 * step };
            let b = if i + 1 == count { len[e] - after } else { (i + 1) as f64 * step };
            p.extend([a, b].map(|t| corner[e] + dir[e] * t + inward * depth(e, i)));
        }
    }
    // Keep real corners only.
    p.dedup_by(|a, b| a.distance(*b) < 1e-9);
    while p.len() > 1 && p[0].distance(p[p.len() - 1]) < 1e-9 {
        p.pop();
    }
    let m = p.len();
    Ok((0..m).filter(|&i| (p[i] - p[(i + m - 1) % m]).cross(p[(i + 1) % m] - p[i]).abs() > 1e-9).map(|i| p[i]).collect())
}
/// Move every side of a counter-clockwise outline with right angles outwards by `d`.
fn grow(p: &[Point], d: f64) -> Vec<Point> {
    let n = p.len();
    let out = |a: Point, b: Point| {
        let v = (b - a).normalize();
        Vec2::new(v.y, -v.x) * d
    };
    // Neighbouring sides are perpendicular, so their offsets simply add up.
    (0..n).map(|i| p[i] + out(p[(i + n - 1) % n], p[i]) + out(p[i], p[(i + 1) % n])).collect()
}
/// Panels of a finger-jointed box: front, back, left, right, bottom and, with `lid`, top.
pub fn box_panels(s: &BoxSpec) -> Result<Vec<Panel>> {
    positive(&[
        ("the width", s.width),
        ("the depth", s.depth),
        ("the height", s.height),
        ("the thickness", s.thickness),
        ("the finger width", s.finger),
    ])?;
    if !(0.0..=2.0).contains(&s.kerf) || !(0.0..=1.0).contains(&s.clearance) {
        return invalid("the kerf must be 0 to 2 mm and the clearance 0 to 1 mm");
    }
    if s.width.min(s.depth).min(s.height) <= 3.0 * s.thickness {
        return invalid("the box is too small for this material");
    }
    use Edge::{Inner, Outer, Straight};
    let top = |e: Edge| if s.lid { e } else { Straight };
    // Front and back own all corners, the sides lie between them, bottom and top between all.
    let mut list = vec![
        ("Front", s.width, s.height, [Outer, Outer, top(Outer), Outer]),
        ("Back", s.width, s.height, [Outer, Outer, top(Outer), Outer]),
        ("Left", s.depth, s.height, [Outer, Inner, top(Outer), Inner]),
        ("Right", s.depth, s.height, [Outer, Inner, top(Outer), Inner]),
        ("Bottom", s.width, s.depth, [Inner; 4]),
    ];
    if s.lid {
        list.push(("Top", s.width, s.depth, [Inner; 4]));
    }
    list.into_iter()
        .map(|(name, w, h, e)| {
            let p = grow(&panel(w, h, e, s)?, (s.kerf - s.clearance / 2.0) / 2.0);
            Ok(Panel { name: name.into(), width: w, height: h, path: PathData::from_polylines([Polyline::new(p, true)]) })
        })
        .collect()
}
/// Positions that put the panels side by side, `gap` apart, in rows of at most `max_width`.
pub fn lay_out(panels: &[Panel], gap: f64, max_width: f64) -> Vec<Vec2> {
    let (mut x, mut y, mut row) = (0.0, 0.0, 0.0f64);
    panels
        .iter()
        .map(|p| {
            if x > 0.0 && x + p.width > max_width {
                (x, y, row) = (0.0, y + row + gap, 0.0);
            }
            let at = Vec2::new(x, y);
            x += p.width + gap;
            row = row.max(p.height);
            at
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn size(p: &PathData) -> (f64, f64) {
        let b = p.bounds().unwrap();
        assert!(b.center().to_vec2().hypot() < 0.6, "{b:?}");
        assert!(!edit::self_intersects(p, 0.01));
        (b.width(), b.height())
    }
    fn near(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }
    #[test]
    fn simple_shapes() {
        assert!(near(size(&ring(30.0, 20.0).unwrap()), (30.0, 30.0)));
        assert!(near(size(&heart(40.0, 35.0).unwrap()), (40.0, 35.0)));
        assert!(near(size(&slot(40.0, 8.0).unwrap()), (40.0, 8.0)) && near(size(&slot(8.0, 8.0).unwrap()), (8.0, 8.0)));
        let c = cross(40.0, 12.0, 3.0).unwrap();
        assert!(near(size(&c), (40.0, 40.0)) && c.contours[0].nodes.len() == 24);
        let t = tag(60.0, 25.0, 4.0, 5.0, 3.0).unwrap();
        assert!(near(size(&t), (60.0, 25.0)) && !t.contains(Point::new(-24.5, 0.0), 0.01) && t.contains(Point::ZERO, 0.01));
        let s = star(5, 20.0, 8.0).unwrap();
        assert!(s.contours[0].nodes.len() == 10 && (s.bounds().unwrap().y1 - 20.0).abs() < 1e-9);
        for bad in [
            ring(10.0, 10.0),
            star(2, 5.0, 2.0),
            heart(0.0, 5.0),
            slot(5.0, 6.0),
            cross(20.0, 10.0, 4.0),
            tag(20.0, 10.0, 2.0, 8.0, 2.0),
            ring(f64::NAN, 1.0),
        ] {
            assert!(bad.is_err());
        }
    }
    #[test]
    fn gears_mesh() {
        let (a, b) = (Gear { teeth: 20, ..Default::default() }, Gear { teeth: 31, bore_diameter: 0.0, ..Default::default() });
        let (pa, pb) = (gear(&a).unwrap(), gear(&b).unwrap());
        assert!((size(&pa).1 - 44.0).abs() < 1e-6 && !pa.contains(Point::ZERO, 0.01));
        // Roll both gears and check that they never overlap, yet nearly touch.
        let dist = 51.0;
        let mut gap = f64::MAX;
        for i in 0..12 {
            let turn = i as f64 / 12.0 * TAU / 20.0;
            // A tooth of `a` points at `b`, a space of `b` points back.
            let ma = Affine::rotate(-FRAC_PI_2 + turn);
            let mb = Affine::translate((dist, 0.0)) * Affine::rotate(FRAC_PI_2 + PI / 31.0 - turn * 20.0 / 31.0);
            let (qa, qb) = (pa.transformed(ma), pb.transformed(mb));
            for p in qa.flatten(0.01)[0].pts.iter().filter(|p| p.x > 15.0) {
                assert!(!qb.contains(*p, 0.01), "overlap at {p:?} step {i}");
                gap = gap.min(qb.nearest(*p).unwrap().4);
            }
        }
        assert!(gap < 0.1, "{gap}");
        assert!(
            gear(&Gear { teeth: 5, ..a }).is_err()
                && gear(&Gear { bore_diameter: 34.0, ..a }).is_err()
                && gear(&Gear { backlash: 20.0, ..a }).is_err()
        );
    }
    #[test]
    fn hinge_leaves_staggered_bridges() {
        let r = Rect::new(0.0, 0.0, 20.0, 60.0);
        let h = living_hinge(r, 15.0, 3.0, 1.0).unwrap();
        let b = h.bounds().unwrap();
        assert!(b.x0 >= 0.0 && b.x1 <= 20.0 && b.y0 >= 0.0 && b.y1 <= 60.0);
        // Every column keeps bridges, and no bridge continues straight into the next column.
        let open =
            |x: f64, y: f64| !h.contours.iter().any(|c| (c.nodes[0].p.x - x).abs() < 1e-6 && c.nodes[0].p.y <= y && c.nodes[1].p.y >= y);
        for c in 0..20 {
            let bridges: Vec<f64> = (1..600).map(|i| i as f64 * 0.1).filter(|y| open(c as f64, *y)).collect();
            assert!(!bridges.is_empty() && bridges.iter().all(|y| !open(c as f64 + 1.0, *y)), "column {c}");
        }
        assert!(living_hinge(r, 4.0, 3.0, 1.0).is_err() && living_hinge(r, 15.0, 3.0, 15.0).is_err());
    }
    /// Is this point of the assembled box made of material of the given panel?
    fn owner(p: &Panel, s: &BoxSpec, q: [f64; 3]) -> bool {
        let t = s.thickness;
        let (d, u, v) = match p.name.as_str() {
            "Front" => (q[1], q[0], q[2]),
            "Back" => (s.depth - q[1], q[0], q[2]),
            "Left" => (q[0], q[1], q[2]),
            "Right" => (s.width - q[0], q[1], q[2]),
            "Bottom" => (q[2], q[0], q[1]),
            _ => (s.height - q[2], q[0], q[1]),
        };
        d < t && p.path.contains(Point::new(u, v), 0.001)
    }
    #[test]
    fn box_panels_fill_the_shell_exactly_once() {
        for lid in [true, false] {
            let s = BoxSpec { kerf: 0.0, lid, ..Default::default() };
            let p = box_panels(&s).unwrap();
            assert_eq!(p.len(), if lid { 6 } else { 5 });
            let mut volume = 0.0;
            for a in &p {
                assert!(!edit::self_intersects(&a.path, 0.001));
                volume += a.path.contours[0].signed_area() * s.thickness;
            }
            let (w, d, h, t) = (s.width, s.depth, s.height, s.thickness);
            let hollow = (w - 2.0 * t) * (d - 2.0 * t) * (h - if lid { 2.0 * t } else { t });
            assert!((volume - (w * d * h - hollow)).abs() < 1e-6, "{volume}");
            // Sample the shell: every place belongs to exactly one panel.
            for i in 0..3000u32 {
                let r = |k: u32, m: f64| {
                    ((i.wrapping_mul(2654435761).wrapping_add(k.wrapping_mul(40503).wrapping_mul(i).wrapping_mul(7919)) >> 4) % 9973) as f64
                        / 9973.0
                        * m
                };
                let mut q = [r(1, w), r(2, d), r(3, h)];
                let side = (i % if lid { 6 } else { 5 }) as usize;
                let (axis, far) = ([2, 0, 0, 1, 1, 2][side], [false, false, true, false, true, true][side]);
                q[axis] = 0.05 + (q[axis] / [w, d, h][axis]) * (t - 0.1);
                if far {
                    q[axis] = [w, d, h][axis] - q[axis];
                }
                let n = p.iter().filter(|a| owner(a, &s, q)).count();
                assert_eq!(n, 1, "{q:?} lid {lid}");
            }
        }
    }
    #[test]
    fn kerf_grows_fingers_and_shrinks_gaps() {
        let s = BoxSpec { kerf: 0.2, ..Default::default() };
        let (a, b) = (box_panels(&BoxSpec { kerf: 0.0, ..s }).unwrap(), box_panels(&s).unwrap());
        for (a, b) in a.iter().zip(&b) {
            let (ca, cb) = (&a.path.contours[0], &b.path.contours[0]);
            assert_eq!(ca.nodes.len(), cb.nodes.len());
            assert!((cb.signed_area() - (ca.signed_area() + ca.length() * 0.1 + 4.0 * 0.01)).abs() < 1e-6);
        }
        let play = box_panels(&BoxSpec { clearance: 0.4, ..s }).unwrap();
        assert_eq!(play[0].path.bounds(), a[0].path.bounds());
        for bad in
            [BoxSpec { thickness: 20.0, ..s }, BoxSpec { finger: 2.0, ..s }, BoxSpec { width: 0.0, ..s }, BoxSpec { kerf: -1.0, ..s }]
        {
            assert!(box_panels(&bad).is_err());
        }
        let at = lay_out(&b, 5.0, 220.0);
        for i in 0..6 {
            for j in 0..i {
                let r = |k: usize| Rect::from_origin_size(at[k].to_point(), (b[k].width, b[k].height));
                assert!(r(i).intersect(r(j)).is_zero_area());
            }
        }
    }
}
