//! Finding calibration patterns and markers in pictures.
//!
//! Chessboard corners and markers are saddle points of brightness: the determinant of the Hessian
//! is strongly negative there and nowhere else on the pattern. Candidates are verified on a ring
//! (four alternating sectors), assembled into a grid by walking from neighbour to neighbour, and
//! refined to a fraction of a pixel from the edge directions around them.
use crate::align::MarkerLayout;
use crate::frame::Gray;
use crate::{CameraError, Frame, Intrinsics, PatternKind, PatternSpec, Result};
use std::collections::{BTreeMap, VecDeque};
use taglio_geometry::warp::Homography;
use taglio_geometry::{Point, Vec2};

#[derive(Debug, Clone, Copy)]
struct Candidate {
    p: Point,
    strength: f64,
    /// Brightness range around the point.
    contrast: f64,
    /// Extent of a disc in pixels, zero for corners.
    size: f64,
}

/// Saddle points of brightness that look like the meeting point of four alternating sectors.
fn saddles(g: &Gray) -> Vec<Candidate> {
    const RING: f64 = 5.0;
    const M: usize = 7;
    let (w, h) = (g.w, g.h);
    if w <= 2 * M || h <= 2 * M {
        return vec![];
    }
    let mut resp = vec![0.0f32; w * h];
    let mut top = 0.0f32;
    for y in M..h - M {
        for x in M..w - M {
            let i = y * w + x;
            let d = &g.data;
            let xx = d[i - 1] + d[i + 1] - 2.0 * d[i];
            let yy = d[i - w] + d[i + w] - 2.0 * d[i];
            let xy = (d[i - w - 1] + d[i + w + 1] - d[i - w + 1] - d[i + w - 1]) * 0.25;
            resp[i] = xy * xy - xx * yy;
            top = top.max(resp[i]);
        }
    }
    let min = (top * 0.03).max(1.0);
    let mut out = vec![];
    for y in M..h - M {
        for x in M..w - M {
            let v = resp[y * w + x];
            if v < min {
                continue;
            }
            let peak = (y - 3..=y + 3).all(|yy| {
                (x - 3..=x + 3).all(|xx| {
                    let o = resp[yy * w + xx];
                    // Break ties by position so that a flat top yields one candidate.
                    o < v || (o == v && (yy, xx) >= (y, x))
                })
            });
            if !peak {
                continue;
            }
            const N: usize = 24;
            let ring: [f64; N] = std::array::from_fn(|k| {
                let a = k as f64 / N as f64 * std::f64::consts::TAU;
                g.sample(x as f64 + RING * a.cos(), y as f64 + RING * a.sin())
            });
            let (lo, hi) = ring.iter().fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
            let (mid, range) = ((lo + hi) / 2.0, hi - lo);
            let turns = (0..N).filter(|&k| (ring[k] > mid) != (ring[(k + 1) % N] > mid)).count();
            let odd = (0..N / 2).map(|k| (ring[k] - ring[k + N / 2]).abs()).sum::<f64>() / (N / 2) as f64;
            if range >= 12.0 && turns == 4 && odd < 0.28 * range {
                out.push(Candidate { p: Point::new(x as f64, y as f64), strength: v as f64, contrast: range, size: 0.0 });
            }
        }
    }
    out.sort_by(|a, b| b.strength.total_cmp(&a.strength));
    out
}
/// Move `p` to the point where the edges around it meet: every brightness gradient in the window
/// must be perpendicular to the line from the corner to its pixel.
fn refine_corner(g: &Gray, start: Point, half: f64) -> Option<Point> {
    let mut c = start;
    let n = half.ceil() as i32;
    for _ in 0..40 {
        if !g.inside(c.x, c.y, half + 1.0) {
            return None;
        }
        let (mut a, mut b, mut d, mut e, mut f) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for j in -n..=n {
            for i in -n..=n {
                let o = Vec2::new(i as f64, j as f64);
                let r2 = o.hypot2() / (half * half);
                if r2 > 1.0 {
                    continue;
                }
                let q = c + o;
                let gx = g.sample(q.x + 0.5, q.y) - g.sample(q.x - 0.5, q.y);
                let gy = g.sample(q.x, q.y + 0.5) - g.sample(q.x, q.y - 0.5);
                let w = (-2.0 * r2).exp();
                let s = gx * o.x + gy * o.y;
                a += w * gx * gx;
                b += w * gx * gy;
                d += w * gy * gy;
                e += w * gx * s;
                f += w * gy * s;
            }
        }
        let det = a * d - b * b;
        if !(det > 1e-6 * (a + d) * (a + d)) || a + d <= 0.0 {
            return None;
        }
        let step = Vec2::new((d * e - b * f) / det, (a * f - b * e) / det);
        c += step;
        if (c - start).hypot() > half {
            return None;
        }
        if step.hypot() < 1e-3 {
            return Some(c);
        }
    }
    Some(c)
}

/// Walk over the candidates and give each its row and column. `choice` selects the second axis: on
/// a tilted disc grid a diagonal can be mistaken for it, so the caller tries several.
fn grow(c: &[Candidate], seed: usize, choice: usize, link: &dyn Fn(usize, usize) -> bool) -> BTreeMap<(i32, i32), usize> {
    let mut grid = BTreeMap::new();
    let mut near: Vec<(f64, usize)> = (0..c.len()).filter(|&i| i != seed).map(|i| (c[i].p.distance(c[seed].p), i)).collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.truncate(12);
    near.retain(|&(_, i)| link(seed, i));
    let Some(&(_, first)) = near.first() else { return grid };
    let u = c[first].p - c[seed].p;
    let slant = |v: Vec2| u.dot(v).abs() / (u.hypot() * v.hypot());
    let mut second: Vec<Vec2> =
        near.iter().map(|&(_, i)| c[i].p - c[seed].p).filter(|v| slant(*v) < 0.77 && v.hypot() < 2.2 * u.hypot()).collect();
    second.sort_by(|a, b| slant(*a).total_cmp(&slant(*b)));
    let Some(&v) = second.get(choice) else { return grid };
    let mut used = vec![false; c.len()];
    used[seed] = true;
    grid.insert((0, 0), seed);
    let mut queue = VecDeque::from([((0, 0), seed, u, v)]);
    while let Some(((i, j), at, u, v)) = queue.pop_front() {
        for (di, dj) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let key = (i + di, j + dj);
            if grid.contains_key(&key) || key.0.abs() > 130 || key.1.abs() > 130 {
                continue;
            }
            let step = u * di as f64 + v * dj as f64;
            let want = c[at].p + step;
            let hit = (0..c.len()).filter(|&k| !used[k]).map(|k| (c[k].p.distance(want), k)).min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((d, k)) = hit
                && d < 0.3 * step.hypot()
                && link(at, k)
            {
                used[k] = true;
                grid.insert(key, k);
                let real = (c[k].p - c[at].p) * (di + dj) as f64;
                queue.push_back((key, k, if di != 0 { real } else { u }, if dj != 0 { real } else { v }));
            }
        }
    }
    grid
}
enum Fit {
    Found(Vec<usize>),
    /// Largest number of connected features.
    Partial(usize),
    TooBig,
}
/// Cut the requested grid out of the grown one and order it like [`PatternSpec::points`].
fn arrange(c: &[Candidate], grid: &BTreeMap<(i32, i32), usize>, cols: i32, rows: i32) -> Fit {
    if (grid.len() as i64) < cols as i64 * rows as i64 {
        return Fit::Partial(grid.len());
    }
    let (i0, i1) = grid.keys().fold((i32::MAX, i32::MIN), |(a, b), k| (a.min(k.0), b.max(k.0)));
    let (j0, j1) = grid.keys().fold((i32::MAX, i32::MIN), |(a, b), k| (a.min(k.1), b.max(k.1)));
    let mut best: Option<(f64, Vec<usize>)> = None;
    let mut windows = 0;
    for swap in [false, true] {
        let (w, h) = if swap { (rows, cols) } else { (cols, rows) };
        if swap && cols == rows {
            continue;
        }
        for i in i0..=i1 - w + 1 {
            for j in j0..=j1 - h + 1 {
                if !(0..w * h).all(|k| grid.contains_key(&(i + k % w, j + k / w))) {
                    continue;
                }
                windows += 1;
                for variant in 0..8 {
                    let (sw, fc, fr) = (variant & 1 == 1, variant & 2 != 0, variant & 4 != 0);
                    if (if sw { (h, w) } else { (w, h) }) != (cols, rows) {
                        continue;
                    }
                    let at = |c: i32, r: i32| {
                        let (c, r) = (if fc { cols - 1 - c } else { c }, if fr { rows - 1 - r } else { r });
                        let (a, b) = if sw { (r, c) } else { (c, r) };
                        grid[&(i + a, j + b)]
                    };
                    let along = c[at(cols - 1, 0)].p - c[at(0, 0)].p;
                    let up = c[at(0, rows - 1)].p - c[at(0, 0)].p;
                    // Seen from the front, with picture rows counting downwards.
                    if along.cross(up) >= 0.0 {
                        continue;
                    }
                    let upright = along.x / along.hypot() - up.y / up.hypot();
                    if best.as_ref().is_none_or(|b| upright > b.0) {
                        best = Some((upright, (0..rows).flat_map(|r| (0..cols).map(move |c| (c, r))).map(|(c, r)| at(c, r)).collect()));
                    }
                }
            }
        }
    }
    match best {
        Some(b) if windows == 1 => Fit::Found(b.1),
        Some(_) => Fit::TooBig,
        None => Fit::Partial(grid.len()),
    }
}
fn assemble(c: &[Candidate], spec: &PatternSpec, link: &dyn Fn(usize, usize) -> bool) -> Fit {
    let mut best = Fit::Partial(0);
    let mut tried = vec![false; c.len()];
    let mut seeds = 0;
    for s in 0..c.len() {
        if tried[s] || seeds == 25 {
            continue;
        }
        seeds += 1;
        for choice in 0..4 {
            let g = grow(c, s, choice, link);
            if g.len() > 8 {
                // Another start inside the same connected grid gives the same answer.
                g.values().for_each(|&i| tried[i] = true);
            }
            match arrange(c, &g, spec.cols as i32, spec.rows as i32) {
                Fit::Partial(n) => {
                    if matches!(best, Fit::Partial(m) if n > m) {
                        best = Fit::Partial(n);
                    }
                }
                Fit::Found(v) => return Fit::Found(v),
                Fit::TooBig => best = Fit::TooBig,
            }
        }
    }
    best
}

/// Find the pattern and return its features in picture coordinates, ordered like
/// [`PatternSpec::points`]. The whole pattern must be visible with a blank border.
pub fn detect_pattern(frame: &Frame, spec: &PatternSpec) -> Result<Vec<Point>> {
    spec.validate()?;
    let g = frame.gray();
    let mut most = 0;
    let mut note = |f: Fit| match f {
        Fit::Found(v) => Ok(Some(v)),
        Fit::Partial(n) => {
            most = most.max(n);
            Ok(None)
        }
        Fit::TooBig => Err(CameraError::NotFound(format!(
            "the visible pattern is larger than {} x {}; check the number of columns and rows",
            spec.cols, spec.rows
        ))),
    };
    if spec.kind == PatternKind::CircleGrid {
        let soft = g.blur(0.8);
        for part in [10, 24, 50] {
            for light in [false, true] {
                let c = discs(&soft, (g.w.max(g.h) / part).max(4), light);
                let link = |a: usize, b: usize| (0.45..2.2).contains(&(c[a].size / c[b].size)) && c[a].p.distance(c[b].p) > 0.7 * c[a].size;
                if let Some(v) = note(assemble(&c, spec, &link))? {
                    return Ok(v.into_iter().map(|i| c[i].p).collect());
                }
            }
        }
    } else {
        let sharp = g.blur(0.6);
        let mut level = g;
        for k in 0..3 {
            if k > 0 {
                level = level.half();
            }
            let soft = level.blur(1.3);
            let mut c = saddles(&soft);
            c.truncate(4000);
            let link = |a: usize, b: usize| {
                let (p, d) = (c[a].p.midpoint(c[b].p), c[b].p - c[a].p);
                let n = Vec2::new(-d.y, d.x) * 0.3;
                let (l, r) = (p + n, p - n);
                // A side of a square separates dark from light; a diagonal does not.
                (soft.sample(l.x, l.y) - soft.sample(r.x, r.y)).abs() > 0.35 * c[a].contrast.max(c[b].contrast)
            };
            let Some(v) = note(assemble(&c, spec, &link))? else { continue };
            let s = f64::from(1 << k);
            let rough: Vec<Point> = v.iter().map(|&i| Point::new((c[i].p.x + 0.5) * s - 0.5, (c[i].p.y + 0.5) * s - 0.5)).collect();
            let cols = spec.cols as usize;
            let fine = rough.iter().enumerate().map(|(i, p)| {
                let x = if i % cols > 0 { i - 1 } else { i + 1 };
                let y = if i >= cols { i - cols } else { i + cols };
                let gap = p.distance(rough[x]).min(p.distance(rough[y]));
                refine_corner(&sharp, *p, (gap * 0.38).clamp(2.5, 14.0))
            });
            if let Some(v) = fine.collect::<Option<Vec<_>>>() {
                return Ok(v);
            }
        }
    }
    Err(CameraError::NotFound(format!(
        "{} of {} features are connected. Show the whole pattern with a blank border, avoid glare and blur, and check columns and rows",
        most.min(spec.count()),
        spec.count()
    )))
}

/// Elliptic spots darker (or lighter) than their surroundings.
fn discs(g: &Gray, window: usize, light: bool) -> Vec<Candidate> {
    let (w, h) = (g.w, g.h);
    let mean = g.local_mean(window);
    let sign = if light { 1.0 } else { -1.0 };
    let mut mask: Vec<bool> = g.data.iter().zip(&mean.data).map(|(v, m)| (v - m) * sign > 7.0).collect();
    let mut out = vec![];
    let mut stack = vec![];
    for start in 0..w * h {
        if !mask[start] {
            continue;
        }
        mask[start] = false;
        stack.push(start);
        let (mut n, mut sx, mut sy, mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        let mut border = false;
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            let (fx, fy) = (x as f64, y as f64);
            n += 1.0;
            sx += fx;
            sy += fy;
            xx += fx * fx;
            yy += fy * fy;
            xy += fx * fy;
            border |= x == 0 || y == 0 || x + 1 == w || y + 1 == h;
            let around = [(x > 0, i.wrapping_sub(1)), (x + 1 < w, i + 1), (y > 0, i.wrapping_sub(w)), (y + 1 < h, i + w)];
            for (ok, k) in around {
                if ok && mask[k] {
                    mask[k] = false;
                    stack.push(k);
                }
            }
        }
        if border || n < 12.0 || n > (w * h) as f64 / 40.0 {
            continue;
        }
        let c = Point::new(sx / n, sy / n);
        // A pixel is a small square, which adds 1/12 to the variance.
        let (a, d, b) = (xx / n - c.x * c.x + 1.0 / 12.0, yy / n - c.y * c.y + 1.0 / 12.0, xy / n - c.x * c.y);
        let det = a * d - b * b;
        let (half, root) = ((a + d) / 2.0, (((a - d) / 2.0).powi(2) + b * b).sqrt());
        let fill = n / (4.0 * std::f64::consts::PI * det.max(1e-9).sqrt());
        if !(0.85..1.12).contains(&fill) || (half - root) / (half + root) < 0.1 {
            continue;
        }
        // Mahalanobis distance: 1 on the outline of the ellipse.
        let dist = |x: f64, y: f64| ((d * x * x - 2.0 * b * x * y + a * y * y) / det / 4.0).sqrt();
        let reach = 2.0 * (half + root).sqrt() * 1.6 + 1.0;
        let (mut inner, mut outer) = ((0.0, 0.0), (0.0, 0.0));
        let r = reach.ceil() as i64;
        let (cx, cy) = (c.x.round() as i64, c.y.round() as i64);
        let cells = (-r..=r)
            .flat_map(|j| (-r..=r).map(move |i| (cx + i, cy + j)))
            .filter(|&(x, y)| x >= 0 && y >= 0 && x < w as i64 && y < h as i64);
        let cells: Vec<(f64, f64, f64, f64)> =
            cells.map(|(x, y)| (x as f64, y as f64, g.at(x as usize, y as usize) as f64, dist(x as f64 - c.x, y as f64 - c.y))).collect();
        for &(_, _, v, m) in &cells {
            if m < 0.6 {
                inner = (inner.0 + v, inner.1 + 1.0);
            } else if (1.35..1.6).contains(&m) {
                outer = (outer.0 + v, outer.1 + 1.0);
            }
        }
        if inner.1 == 0.0 || outer.1 == 0.0 {
            continue;
        }
        let (inner, outer) = (inner.0 / inner.1, outer.0 / outer.1);
        if (inner - outer) * f64::from(sign) < 10.0 {
            continue;
        }
        let (mut s, mut m) = (0.0, Vec2::ZERO);
        for &(x, y, v, k) in &cells {
            if k < 1.5 {
                let t = ((v - outer) / (inner - outer)).clamp(0.0, 1.0);
                s += t;
                m += Vec2::new(x, y) * t;
            }
        }
        out.push(Candidate { p: (m / s).to_point(), strength: n, contrast: (inner - outer).abs(), size: 2.0 * n.sqrt() });
    }
    out.sort_by(|a, b| b.strength.total_cmp(&a.strength));
    out.truncate(4000);
    out
}

fn marker_candidates(g: &Gray) -> Vec<Candidate> {
    let sharp = g.blur(0.6);
    let mut c = saddles(&g.blur(1.3));
    c.truncate(80);
    c.into_iter().filter_map(|c| refine_corner(&sharp, c.p, 5.0).map(|p| Candidate { p, ..c })).collect()
}
/// Exact centre of the marker closest to a point the user clicked.
pub fn refine_marker(frame: &Frame, near: Point, search_px: f64) -> Result<Point> {
    marker_candidates(&frame.gray())
        .into_iter()
        .map(|c| c.p)
        .filter(|p| p.distance(near) <= search_px)
        .min_by(|a, b| a.distance(near).total_cmp(&b.distance(near)))
        .ok_or_else(|| {
            CameraError::NotFound(format!(
                "there is no marker within {search_px:.0} pixels; click closer to its centre or improve the light"
            ))
        })
}
/// Four outermost points in the order bottom-left, bottom-right, top-right, top-left (Y up).
fn extremes(p: &[Point]) -> [usize; 4] {
    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(a, b)| {
        let key = |i: usize| a * p[i].x + b * p[i].y;
        (0..p.len()).fold(0, |m, i| if key(i) > key(m) { i } else { m })
    })
}
/// Find all markers of a layout, in layout order. `quarter_turns` says how often the camera is
/// turned counter-clockwise relative to the workspace: 0 if the top of the picture shows the far
/// side.
pub fn detect_markers(frame: &Frame, layout: &MarkerLayout, lens: &Intrinsics, quarter_turns: u8) -> Result<Vec<Point>> {
    layout.validate()?;
    let c: Vec<(Point, Point)> =
        marker_candidates(&frame.gray()).into_iter().filter_map(|c| lens.undistort(c.p).map(|q| (c.p, q))).collect();
    let n = layout.points.len();
    let corners = extremes(&layout.points);
    for take in n..=c.len().min(n + 8) {
        let up: Vec<Point> =
            c[..take].iter().map(|(_, q)| (0..quarter_turns % 4).fold(Point::new(q.x, -q.y), |p, _| Point::new(-p.y, p.x))).collect();
        let e = extremes(&up);
        let Ok(h) = Homography::fit(&corners.map(|i| layout.points[i]), &e.map(|i| c[i].1)) else { continue };
        let pitch = c[e[0]].1.distance(c[e[1]].1).min(c[e[1]].1.distance(c[e[2]].1)) / (n as f64).sqrt();
        let mut used = vec![false; take];
        let found: Option<Vec<Point>> = layout
            .points
            .iter()
            .map(|p| {
                let want = h.apply(*p);
                let k = (0..take).filter(|&k| !used[k]).min_by(|&a, &b| c[a].1.distance(want).total_cmp(&c[b].1.distance(want)))?;
                used[k] = true;
                (c[k].1.distance(want) < pitch * 0.15).then_some(c[k].0)
            })
            .collect();
        if let Some(f) = found {
            return Ok(f);
        }
    }
    Err(CameraError::NotFound(format!(
        "{} marker-like points were seen but not the expected {n}; check that all markers are visible, or click them by hand",
        c.len()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::pattern_scene;
    use crate::{CameraSource, LensModel, Pose, SyntheticCamera};
    pub fn shoot(spec: PatternSpec, lens: Intrinsics, pose: Pose, noise: f64) -> Frame {
        let mut c = SyntheticCamera::new("t", 640, 480, lens, pose, pattern_scene(spec, Point::ZERO)).unwrap();
        c.noise = noise;
        c.open("simulator:t").unwrap();
        c.grab().unwrap()
    }
    fn check(spec: PatternSpec, lens: Intrinsics, pose: Pose, limit: f64) {
        let f = shoot(spec, lens, pose, 6.0);
        let found = detect_pattern(&f, &spec).unwrap();
        let e = spec.points().into_iter().zip(&found).map(|(b, i)| lens.to_pixel(pose.project(b).unwrap()).distance(*i));
        let rms = (e.map(|e| e * e).sum::<f64>() / found.len() as f64).sqrt();
        assert!(rms < limit, "{spec:?} {pose:?} rms {rms}");
    }
    #[test]
    fn finds_boards_and_discs_with_subpixel_accuracy() {
        let std = Intrinsics { d: [-0.22, 0.05, 0.0, 0.0, 0.0], ..Intrinsics::ideal(640, 480, 520.0) };
        let fish = Intrinsics { model: LensModel::Fisheye, d: [0.02, -0.005, 0.0, 0.0, 0.0], ..Intrinsics::ideal(640, 480, 230.0) };
        for kind in [PatternKind::Chessboard, PatternKind::CircleGrid] {
            let s = PatternSpec { kind, cols: 9, rows: 6, pitch: 15.0 };
            let c = Point::new(60.0, 37.5);
            check(s, std, Pose::looking_at(c, 240.0, 0.0, 0.0, 0.0), 0.12);
            check(s, std, Pose::looking_at(c, 260.0, 32.0, -15.0, 20.0), 0.15);
            check(s, fish, Pose::looking_at(c, 90.0, 10.0, 20.0, -10.0), 0.25);
        }
    }
    #[test]
    fn explains_what_is_missing() {
        let s = PatternSpec { cols: 7, rows: 5, ..Default::default() };
        let lens = Intrinsics::ideal(640, 480, 520.0);
        let pose = Pose::looking_at(Point::new(45.0, 30.0), 260.0, 5.0, 5.0, 0.0);
        let f = shoot(s, lens, pose, 2.0);
        let e = detect_pattern(&f, &PatternSpec { cols: 6, ..s }).unwrap_err().to_string();
        assert!(e.contains("larger"), "{e}");
        let e = detect_pattern(&f, &PatternSpec { cols: 9, ..s }).unwrap_err().to_string();
        assert!(e.contains("35 of 45"), "{e}");
        assert!(detect_pattern(&Frame::filled(640, 480, [128; 3]).unwrap(), &s).is_err());
        assert!(detect_pattern(&Frame::filled(5, 5, [128; 3]).unwrap(), &s).is_err());
    }
}
