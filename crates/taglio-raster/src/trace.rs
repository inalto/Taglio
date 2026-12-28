//! Bitmap tracing. Region borders are followed along pixel edges, moved to the sub-pixel position of the threshold,
//! split at corners and fitted with cubic curves by least squares. A thinning variant gives centre lines.
use crate::error::{alloc, in_range};
use crate::par::{Progress, par_rows};
use crate::render::check_target;
use crate::{Gray, RasterError, Result};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use taglio_geometry::{Contour, Node, NodeId, PathData, Point, Polyline, Segment, Vec2};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TraceSettings {
    /// Pixels with luma in `low..=high` are traced.
    pub low: u8,
    pub high: u8,
    /// Areas and holes smaller than this many pixels are dropped.
    pub speckle_px: f64,
    /// Direction changes of at least this many degrees stay sharp; 180 rounds everything.
    pub corner: f64,
    /// 0..1, how much pixel stairs are evened out before fitting.
    pub smoothness: f64,
    /// Largest distance between the fitted curves and the evened border, in pixels.
    pub tolerance: f64,
}
impl Default for TraceSettings {
    fn default() -> Self {
        Self { low: 0, high: 127, speckle_px: 4.0, corner: 60.0, smoothness: 0.5, tolerance: 0.6 }
    }
}
fn check(g: &Gray, s: &TraceSettings, mm: (f64, f64)) -> Result<()> {
    check_target(g.width, g.height, mm.0, mm.1)?;
    if g.data.len() != g.width * g.height {
        return Err(RasterError::InvalidSetting("the image size does not match its data".into()));
    }
    // Corner coordinates and neighbour offsets are kept in 32 bits.
    if g.width > 1 << 30 || g.height > 1 << 30 {
        return Err(RasterError::TargetTooLarge { cols: g.width, rows: g.height });
    }
    if s.low > s.high {
        return Err(RasterError::InvalidSetting(format!("the lower threshold ({}) is above the upper one ({})", s.low, s.high)));
    }
    in_range("speckle size", s.speckle_px, 0.0, 1e12)?;
    in_range("corner angle", s.corner, 0.0, 180.0)?;
    in_range("smoothness", s.smoothness, 0.0, 1.0)?;
    in_range("trace tolerance", s.tolerance, 0.01, 100.0)
}

/// Bottom-up bitmap with a one-pixel empty border.
struct Grid {
    w: usize,
    px: Vec<u8>,
}
const INK: u8 = 1;
const SEEN: u8 = 2;
impl Grid {
    fn new(g: &Gray, s: &TraceSettings) -> Result<Self> {
        let w = g.width + 2;
        let mut px = alloc::<u8>(w * (g.height + 2))?;
        for (row, src) in px.chunks_exact_mut(w).skip(1).zip(g.data.chunks_exact(g.width).rev()) {
            row[1..].iter_mut().zip(src).for_each(|(o, v)| *o = u8::from((s.low..=s.high).contains(v)));
        }
        Ok(Self { w, px })
    }
    /// Pixel by bottom-up coordinates; -1 and the size are the border.
    fn at(&self, x: i32, y: i32) -> usize {
        (y + 1) as usize * self.w + (x + 1) as usize
    }
    fn ink(&self, x: i32, y: i32) -> bool {
        self.px[self.at(x, y)] & INK != 0
    }
}
const DIRS: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
/// Pixels left and right of an edge leaving corner (x, y) in direction `d`.
fn sides(x: i32, y: i32, d: usize) -> ((i32, i32), (i32, i32)) {
    match d {
        0 => ((x, y), (x, y - 1)),
        1 => ((x - 1, y), (x, y)),
        2 => ((x - 1, y - 1), (x - 1, y)),
        _ => ((x, y - 1), (x - 1, y - 1)),
    }
}

/// Outlines of all regions as closed contours in millimetres, Y up, the image covering `width_mm` x `height_mm` centred on
/// the origin. Regions run counter-clockwise, their holes are separate clockwise contours.
pub fn trace(g: &Gray, s: &TraceSettings, width_mm: f64, height_mm: f64, progress: &mut dyn FnMut(f64) -> bool) -> Result<PathData> {
    check(g, s, (width_mm, height_mm))?;
    let mut p = Progress::new(progress);
    p.tick(0.0)?;
    let borders = follow(g, s, &mut p.stage(0.0, 0.4))?;
    fit_all(borders, s, g, (width_mm, height_mm), &mut p.stage(0.4, 1.0))
}

fn follow(g: &Gray, s: &TraceSettings, p: &mut Progress<'_>) -> Result<Vec<Line>> {
    let mut grid = Grid::new(g, s)?;
    let (w, h) = (g.width as i32, g.height as i32);
    let luma = |(x, y): (i32, i32)| {
        ((0..w).contains(&x) && (0..h).contains(&y)).then(|| f64::from(g.data[(h - 1 - y) as usize * g.width + x as usize]))
    };
    let mut out = vec![];
    let mut steps = 0u64;
    for y0 in 0..h {
        if y0 % 64 == 0 {
            p.tick(f64::from(y0) / f64::from(h))?;
        }
        for x0 in 0..w {
            // Every border has an edge running in +X with ink above it.
            let i = grid.at(x0, y0);
            if grid.px[i] != INK || grid.ink(x0, y0 - 1) {
                continue;
            }
            let (mut x, mut y, mut d) = (x0, y0, 0);
            let (mut pts, mut corners, mut area) = (vec![], vec![], 0i64);
            loop {
                if d == 0 {
                    let i = grid.at(x, y);
                    grid.px[i] |= SEEN;
                }
                let (a, b) = sides(x, y, d);
                let t = match (luma(a), luma(b)) {
                    (Some(la), Some(lb)) => {
                        let limit = if lb > la { f64::from(s.high) + 0.5 } else { f64::from(s.low) - 0.5 };
                        ((limit - la) / (lb - la)).clamp(0.05, 0.95)
                    }
                    _ => 0.5,
                };
                let c = |v: (i32, i32)| Point::new(f64::from(v.0) + 0.5, f64::from(v.1) + 0.5);
                pts.push(c(a).lerp(c(b), t));
                if corners.len() < 9 {
                    corners.push(Point::new(f64::from(x), f64::from(y)));
                }
                area += i64::from(x) * i64::from(DIRS[d].1);
                (x, y) = (x + DIRS[d].0, y + DIRS[d].1);
                let (left, right) = sides(x, y, d);
                // Pixels touching at a corner stay connected.
                d = if grid.ink(right.0, right.1) {
                    (d + 3) % 4
                } else if grid.ink(left.0, left.1) {
                    d
                } else {
                    (d + 1) % 4
                };
                steps += 1;
                if steps.is_multiple_of(1 << 20) {
                    p.tick(f64::from(y0) / f64::from(h))?;
                }
                if (x, y, d) == (x0, y0, 0) {
                    break;
                }
            }
            if area.unsigned_abs() as f64 >= s.speckle_px {
                out.push(Line { small: (corners.len() <= 8).then_some(corners), pts, closed: true });
            }
        }
    }
    Ok(out)
}

struct Line {
    pts: Vec<Point>,
    /// Exact pixel corners of tiny shapes, which have no curves to find.
    small: Option<Vec<Point>>,
    closed: bool,
}
fn fit_all(lines: Vec<Line>, s: &TraceSettings, g: &Gray, mm: (f64, f64), p: &mut Progress<'_>) -> Result<PathData> {
    let mut work: Vec<(Line, Contour)> = lines.into_iter().map(|l| (l, Contour::default())).collect();
    par_rows(&mut work, 1, 8, p, |_, items, cancel| {
        for (l, c) in items {
            *c = fit_line(l, s, s.tolerance, cancel);
            if l.closed && l.small.is_none() {
                keep_area(l, s, c, cancel);
            }
        }
    })?;
    let (kx, ky) = (mm.0 / g.width as f64, mm.1 / g.height as f64);
    let m = |p: Point| Point::new(p.x * kx - mm.0 / 2.0, p.y * ky - mm.1 / 2.0);
    let mut contours: Vec<Contour> = work.into_iter().map(|w| w.1).filter(|c| c.nodes.len() > 1).collect();
    for n in contours.iter_mut().flat_map(|c| &mut c.nodes) {
        n.p = m(n.p);
        if let Segment::Cubic { c1, c2 } = &mut n.seg {
            (*c1, *c2) = (m(*c1), m(*c2));
        }
    }
    // Curve flattening returns NaN for a few tiny S-shaped cubics; straight segments are as good at that size.
    for c in &mut contours {
        if c.flatten(taglio_geometry::DEFAULT_TOLERANCE).pts.iter().any(|p| !p.is_finite()) {
            for i in 0..c.segment_count() {
                let (a, seg, b) = c.segment(i);
                let mut v = vec![];
                seg.flatten_into(a, b, taglio_geometry::DEFAULT_TOLERANCE, &mut v);
                if v.iter().any(|p| !p.is_finite()) {
                    c.nodes[i].seg = Segment::Line;
                }
            }
        }
    }
    p.tick(1.0)?;
    Ok(PathData { contours })
}

fn mean(p: impl Iterator<Item = Point>) -> Point {
    let (sum, n) = p.fold((Vec2::ZERO, 0.0), |(s, n), q| (s + q.to_vec2(), n + 1.0));
    (sum / f64::max(n, 1.0)).to_point()
}
fn unit(v: Vec2) -> Vec2 {
    let l = v.hypot();
    if l > 1e-12 { v / l } else { Vec2::ZERO }
}
/// Sharp points: local maxima of the direction change over arms of about eight pixels.
fn corners(p: &[Point], closed: bool, limit: f64) -> Vec<usize> {
    let n = p.len();
    let k = (n / 8).clamp(2, 8);
    if n < 2 * k + 1 || limit >= 180.0 {
        return vec![];
    }
    let half = (k / 2).max(1);
    let at = |i: usize, o: isize| p[(i as isize + o).rem_euclid(n as isize) as usize];
    let arm = |i: usize, sign: isize| {
        let m = |r: std::ops::RangeInclusive<usize>| mean(r.map(|o| at(i, o as isize * sign)));
        m(k - half..=k) - m(0..=half)
    };
    let turn: Vec<f64> = (0..n)
        .map(|i| {
            if !closed && (i < k || i + k >= n) {
                return 0.0;
            }
            let (a, b) = (-arm(i, -1), arm(i, 1));
            a.cross(b).atan2(a.dot(b)).abs().to_degrees()
        })
        .collect();
    (0..n)
        .filter(|&i| {
            let t = turn[i];
            t >= limit
                && (1..=k as isize).all(|o| {
                    let near = |o: isize| turn[(i as isize + o).rem_euclid(n as isize) as usize];
                    t > near(-o) + 1e-9 && t >= near(o) - 1e-9
                })
        })
        .collect()
}
/// Where the two sides of a corner meet; border points alone would cut it off.
fn sharpen(p: &[Point], i: usize) -> Point {
    let n = p.len();
    let k = (n / 8).clamp(2, 8);
    let at = |o: isize| p[(i as isize + o).rem_euclid(n as isize) as usize];
    let side = |s: isize| {
        if k < 5 { (at(k as isize * s), at(s)) } else { (at(k as isize * s).midpoint(at((k - 1) as isize * s)), at(s).midpoint(at(2 * s))) }
    };
    let ((a, b), (c, d)) = (side(-1), side(1));
    let (u, v) = (b - a, d - c);
    let den = u.cross(v);
    if den.abs() < 1e-9 {
        return p[i];
    }
    let q = a + u * ((c - a).cross(v) / den);
    if q.distance(p[i]) <= 1.5 { q } else { p[i] }
}
/// Taubin's alternating filter: evens out stairs without shrinking. Open lines keep their ends.
fn even_out(p: &mut [Point], closed: bool, passes: usize) {
    let n = p.len();
    if n < 4 {
        return;
    }
    let mut old = p.to_vec();
    for pass in 0..passes * 2 {
        let k = if pass % 2 == 0 { 0.5 } else { -0.52 };
        old.copy_from_slice(p);
        let range = if closed { 0..n } else { 1..n - 1 };
        for i in range {
            let m = old[(i + n - 1) % n].midpoint(old[(i + 1) % n]);
            p[i] = old[i] + (m - old[i]) * k;
        }
    }
}

/// Strokes thinner than the tolerance would collapse to nothing: such contours are fitted more tightly.
fn keep_area(l: &Line, s: &TraceSettings, c: &mut Contour, cancel: &AtomicBool) {
    let want = Polyline::new(l.pts.clone(), true).signed_area();
    let good = |c: &Contour| (c.signed_area() - want).abs() <= 0.1 * want.abs();
    let mut tol = s.tolerance;
    for _ in 0..3 {
        if good(c) || cancel.load(Ordering::Relaxed) {
            return;
        }
        tol /= 2.0;
        *c = fit_line(l, s, tol, cancel);
    }
    if !good(c) {
        let (p, n) = (&l.pts, l.pts.len());
        let keep = |i: &usize| (p[*i] - p[(i + n - 1) % n]).cross(p[(i + 1) % n] - p[*i]).abs() > 1e-9;
        *c = Contour::from_points((0..n).filter(keep).map(|i| p[i]), true);
    }
}
fn fit_line(l: &Line, s: &TraceSettings, tol: f64, cancel: &AtomicBool) -> Contour {
    if let Some(c) = &l.small {
        let n = c.len();
        let keep = |i: &usize| (c[*i] - c[(i + n - 1) % n]).cross(c[(i + 1) % n] - c[*i]).abs() > 1e-9;
        return Contour::from_points((0..n).filter(keep).map(|i| c[i]), true);
    }
    let passes = (s.smoothness * 10.0).round() as usize;
    let n = l.pts.len();
    let mut marks = corners(&l.pts, l.closed, s.corner);
    let mut nodes: Vec<Node> = vec![];
    let mut add = |sec: &[Point], ends: Option<(Vec2, Vec2)>| {
        let mut smooth = ends.is_some();
        for (a, seg) in fit(sec, ends, tol, cancel) {
            nodes.push(Node { id: NodeId(nodes.len() as u32), p: a, smooth, seg });
            smooth = true;
        }
    };
    if l.closed && marks.is_empty() {
        let mut p = l.pts.clone();
        even_out(&mut p, true, passes);
        let m = (n / 16).max(8).min(n / 8).max(1);
        let t = unit(p[m] - p[n - m]);
        p.push(p[0]);
        add(&p, Some((t, -t)));
    } else {
        let mut src = l.pts.clone();
        marks.iter().for_each(|&i| src[i] = sharpen(&l.pts, i));
        if l.closed {
            let first = marks[0];
            marks.push(first + n);
        } else {
            marks.insert(0, 0);
            marks.push(n - 1);
        }
        for r in marks.windows(2) {
            let mut sec: Vec<Point> = (r[0]..=r[1]).map(|i| src[i % n]).collect();
            even_out(&mut sec, false, passes);
            add(&sec, None);
        }
        if !l.closed {
            nodes.push(Node { id: NodeId(nodes.len() as u32), p: src[n - 1], smooth: false, seg: Segment::Line });
        }
    }
    Contour { nodes, closed: l.closed, explicit_start: false }
}

fn line_distance(p: &[Point]) -> f64 {
    let (a, b) = (p[0], p[p.len() - 1]);
    let d = b - a;
    let l2 = d.hypot2();
    p.iter().map(|q| q.distance(a + d * if l2 > 0.0 { ((*q - a).dot(d) / l2).clamp(0.0, 1.0) } else { 0.0 })).fold(0.0, f64::max)
}
/// Curves through `p` as (start point, segment). `ends` are unit tangents pointing into the section, when prescribed.
fn fit(p: &[Point], ends: Option<(Vec2, Vec2)>, tol: f64, cancel: &AtomicBool) -> Vec<(Point, Segment)> {
    if p.len() < 3 || (ends.is_none() && line_distance(p) <= tol) {
        return vec![(p[0], Segment::Line)];
    }
    let last = p.len() - 1;
    let m = 4.min(last);
    let (t0, t1) =
        ends.unwrap_or_else(|| (unit(mean(p[1..=m].iter().copied()) - p[0]), unit(mean(p[last - m..last].iter().copied()) - p[last])));
    let mut out = vec![];
    let mut stack = vec![(0, last, t0, t1)];
    while let Some((a, b, t0, t1)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let part = &p[a..=b];
        match fit_one(part, t0, t1, tol) {
            Ok((c1, c2)) => out.push((p[a], Segment::Cubic { c1, c2 })),
            Err(worst) => {
                // Staying off the ends bounds the depth.
                let edge = ((b - a) / 8).max(1);
                let at = a + worst.clamp(edge, b - a - edge);
                // Wide enough to see past single pixel steps.
                let m = ((b - a) / 8).max(8).min(at - a).min(b - at);
                let mut t = unit(p[at + m] - p[at - m]);
                if t == Vec2::ZERO {
                    t = unit(p[b] - p[at]);
                }
                stack.push((at, b, t, t1));
                stack.push((a, at, t0, -t));
            }
        }
    }
    out
}
fn bez(c: &[Point; 4], t: f64) -> (Point, Vec2, Vec2) {
    let [a, b, d, e] = c.map(Point::to_vec2);
    let u = 1.0 - t;
    let p = a * (u * u * u) + b * (3.0 * u * u * t) + d * (3.0 * u * t * t) + e * (t * t * t);
    let d1 = ((b - a) * (u * u) + (d - b) * (2.0 * u * t) + (e - d) * (t * t)) * 3.0;
    let d2 = ((d - b * 2.0 + a) * u + (e - d * 2.0 + b) * t) * 6.0;
    (p.to_point(), d1, d2)
}
/// Least-squares cubic with fixed end tangents, or the index of the worst point.
fn fit_one(p: &[Point], t0: Vec2, t1: Vec2, tol: f64) -> std::result::Result<(Point, Point), usize> {
    let n = p.len();
    let (a, b) = (p[0], p[n - 1]);
    let third = a.distance(b) / 3.0;
    if n == 2 {
        return Ok((a + t0 * third, b + t1 * third));
    }
    let mut u = vec![0.0; n];
    for i in 1..n {
        u[i] = u[i - 1] + p[i].distance(p[i - 1]);
    }
    let len = u[n - 1];
    if len < 1e-12 {
        return Ok((a, b));
    }
    u.iter_mut().for_each(|v| *v /= len);
    let mut worst = n / 2;
    for round in 0..5 {
        let (mut c00, mut c01, mut c11, mut x0, mut x1) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (q, &t) in p.iter().zip(&u) {
            let s = 1.0 - t;
            let (b0, b1, b2, b3) = (s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t);
            let (v0, v1) = (t0 * b1, t1 * b2);
            let rest = *q - (a.to_vec2() * (b0 + b1) + b.to_vec2() * (b2 + b3)).to_point();
            c00 += v0.dot(v0);
            c01 += v0.dot(v1);
            c11 += v1.dot(v1);
            x0 += v0.dot(rest);
            x1 += v1.dot(rest);
        }
        let det = c00 * c11 - c01 * c01;
        let (mut l0, mut l1) = if det.abs() > 1e-12 { ((x0 * c11 - x1 * c01) / det, (c00 * x1 - c01 * x0) / det) } else { (third, third) };
        // Handles that point backwards or run away are not usable.
        if l0 < 1e-6 * len || l1 < 1e-6 * len || l0 > len || l1 > len {
            (l0, l1) = (len / 3.0, len / 3.0);
        }
        let c = [a, a + t0 * l0, b + t1 * l1, b];
        let mut max = 0.0;
        for (i, (q, &t)) in p.iter().zip(&u).enumerate().take(n - 1).skip(1) {
            let d = bez(&c, t).0.distance_squared(*q);
            if d > max {
                (max, worst) = (d, i);
            }
        }
        if max <= tol * tol {
            return Ok((c[1], c[2]));
        }
        if max > 16.0 * tol * tol || round == 4 {
            break;
        }
        // Newton step towards the nearest parameter of each point.
        for (q, t) in p.iter().zip(&mut u).take(n - 1).skip(1) {
            let (v, d1, d2) = bez(&c, *t);
            let e = v - *q;
            let den = d1.hypot2() + e.dot(d2);
            if den.abs() > 1e-12 {
                *t = (*t - e.dot(d1) / den).clamp(0.0, 1.0);
            }
        }
    }
    Err(worst)
}

// ---- centre lines -------------------------------------------------------------------------------

/// Centre lines of strokes: the traced pixels are thinned to one-pixel lines and fitted as open (or looping) contours.
/// Side branches up to half the local stroke width are removed. Isolated dots, which have no direction, give no line.
pub fn trace_centerline(
    g: &Gray,
    s: &TraceSettings,
    width_mm: f64,
    height_mm: f64,
    progress: &mut dyn FnMut(f64) -> bool,
) -> Result<PathData> {
    check(g, s, (width_mm, height_mm))?;
    let mut p = Progress::new(progress);
    p.tick(0.0)?;
    let mut grid = Grid::new(g, s)?;
    drop_specks(&mut grid, s.speckle_px)?;
    let depth = thin(&mut grid, &mut p.stage(0.0, 0.7))?;
    let first = skeleton_lines(&grid);
    for l in first.iter().filter(|l| l.spur) {
        // The stroke's half width where the branch leaves it.
        let foot = l.px[l.px.len() - 1];
        if l.px.len() <= usize::from(depth[foot]) * 3 / 2 + 2 {
            l.px[..l.px.len() - 1].iter().for_each(|i| grid.px[*i] = 0);
        }
    }
    p.tick(0.75)?;
    let point = |i: &usize| Point::new((i % grid.w) as f64 - 0.5, (i / grid.w) as f64 - 0.5);
    let lines =
        skeleton_lines(&grid).into_iter().map(|l| Line { pts: l.px.iter().map(point).collect(), small: None, closed: l.closed }).collect();
    fit_all(lines, s, g, (width_mm, height_mm), &mut p.stage(0.8, 1.0))
}
/// The eight neighbours, counter-clockwise from +X.
fn around(w: usize) -> [isize; 8] {
    let w = w as isize;
    [1, w + 1, w, w - 1, -1, -w - 1, -w, 1 - w]
}
fn drop_specks(g: &mut Grid, min: f64) -> Result<()> {
    let ring = around(g.w);
    let mut part = vec![];
    for i in 0..g.px.len() {
        if g.px[i] != INK {
            continue;
        }
        part.clear();
        part.push(i);
        g.px[i] |= SEEN;
        let mut k = 0;
        while k < part.len() {
            for o in ring {
                let j = part[k].wrapping_add_signed(o);
                if g.px[j] == INK {
                    g.px[j] |= SEEN;
                    part.push(j);
                }
            }
            k += 1;
        }
        if (part.len() as f64) < min {
            part.iter().for_each(|j| g.px[*j] = 0);
        }
    }
    g.px.iter_mut().for_each(|v| *v &= INK);
    Ok(())
}
/// Zhang-Suen thinning. Returns for every pixel left the number of layers peeled around it.
fn thin(g: &mut Grid, p: &mut Progress<'_>) -> Result<Vec<u16>> {
    let ring = around(g.w);
    let mut depth = alloc::<u16>(g.px.len())?;
    let mut round = 0u16;
    let mut gone = vec![];
    // Only pixels next to a removed one can change, so the work shrinks with the border.
    let mut check: Vec<usize> = (0..g.px.len()).filter(|i| g.px[*i] == INK).collect();
    let (total, mut removed) = (check.len().max(1), 0);
    loop {
        round = round.saturating_add(1);
        let mut touched = vec![];
        for half in 0..2 {
            gone.clear();
            for &i in &check {
                if g.px[i] == 0 {
                    continue;
                }
                let v: [bool; 8] = std::array::from_fn(|k| g.px[i.wrapping_add_signed(ring[k])] != 0);
                let count = v.iter().filter(|b| **b).count();
                let rises = (0..8).filter(|k| !v[*k] && v[(k + 1) % 8]).count();
                let [e, n, w, s] = [v[0], v[2], v[4], v[6]];
                let side = if half == 0 { !(n && e && s) && !(e && s && w) } else { !(n && e && w) && !(n && s && w) };
                if (2..=6).contains(&count) && rises == 1 && side {
                    gone.push(i);
                }
            }
            removed += gone.len();
            for &i in &gone {
                g.px[i] = 0;
                touched.extend(ring.map(|o| i.wrapping_add_signed(o)));
            }
        }
        for i in &touched {
            depth[*i] = round;
        }
        touched.retain(|i| g.px[*i] != 0);
        check = touched;
        check.sort_unstable();
        check.dedup();
        if check.is_empty() {
            return Ok(depth);
        }
        p.tick(removed as f64 / total as f64)?;
    }
}
struct Skeleton {
    px: Vec<usize>,
    closed: bool,
    /// Runs from a free end to a junction.
    spur: bool,
}
fn skeleton_lines(g: &Grid) -> Vec<Skeleton> {
    let ring = around(g.w);
    let ink = |i: usize, k: usize| g.px[i.wrapping_add_signed(ring[k % 8])] != 0;
    // A diagonal step only counts when no straight detour exists.
    let links = |i: usize| (0..8).filter(|k| ink(i, *k) && (k % 2 == 0 || !(ink(i, k + 1) || ink(i, k + 7)))).fold(0u8, |a, k| a | 1 << k);
    let mut used = vec![0u8; g.px.len()];
    let mut out = vec![];
    for loops in [false, true] {
        for i in (0..g.px.len()).filter(|i| g.px[*i] != 0) {
            let start = links(i);
            if !loops && start.count_ones() == 2 {
                continue;
            }
            for k in 0..8 {
                if start & !used[i] & 1 << k == 0 {
                    continue;
                }
                let (mut px, mut at, mut dir) = (vec![i], i, k);
                loop {
                    used[at] |= 1 << dir;
                    at = at.wrapping_add_signed(ring[dir]);
                    used[at] |= 1 << ((dir + 4) % 8);
                    px.push(at);
                    let l = links(at);
                    let next = l & !used[at];
                    if l.count_ones() != 2 || at == i || next == 0 {
                        break;
                    }
                    dir = next.trailing_zeros() as usize;
                }
                let closed = at == i && px.len() > 3;
                if closed {
                    px.pop();
                }
                let (a, b) = (start.count_ones(), links(at).count_ones());
                if a > 2 && b == 1 {
                    px.reverse();
                }
                out.push(Skeleton { px, closed, spur: (a == 1 && b > 2) || (a > 2 && b == 1) });
            }
        }
    }
    out
}
