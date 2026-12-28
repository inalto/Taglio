//! Deformations and transforms fitted from point pairs.
use crate::{Contour, GeometryError, PathData, Point, Polyline, Rect, Result};
use kurbo::{Affine, Vec2};
use serde::{Deserialize, Serialize};

/// Apply an arbitrary point map. Segments are subdivided to at most `step` mm first, since a
/// non-linear map does not keep lines straight.
pub fn map_path(p: &PathData, step: f64, f: impl Fn(Point) -> Point) -> PathData {
    let step = step.max(1e-3);
    PathData::from_polylines(p.contours.iter().map(|c| {
        let pl = c.flatten(crate::DEFAULT_TOLERANCE);
        let mut pts = vec![];
        for (a, b) in pl.edges() {
            let n = ((a.distance(b) / step).ceil() as usize).clamp(1, 100_000);
            pts.extend((0..n).map(|i| f(a.lerp(b, i as f64 / n as f64))));
        }
        if !pl.closed
            && let Some(l) = pl.pts.last()
        {
            pts.push(f(*l));
        }
        Polyline::new(pts, pl.closed)
    }))
}
fn uv(b: Rect, p: Point) -> (f64, f64) {
    ((p.x - b.x0) / b.width().max(1e-12), (p.y - b.y0) / b.height().max(1e-12))
}
/// Four-corner warp. Corners: bottom-left, bottom-right, top-right, top-left.
pub fn warp4(p: &PathData, bounds: Rect, corners: [Point; 4], step: f64) -> PathData {
    map_path(p, step, |q| {
        let (u, v) = uv(bounds, q);
        corners[0].lerp(corners[1], u).lerp(corners[3].lerp(corners[2], u), v)
    })
}
/// Regular 4 x 4 grid of control points over `b`, row by row from the bottom.
pub fn grid16(b: Rect) -> [Point; 16] {
    std::array::from_fn(|i| Point::new(b.x0 + b.width() * (i % 4) as f64 / 3.0, b.y0 + b.height() * (i / 4) as f64 / 3.0))
}
/// Sixteen-point bicubic Bézier deformation; the regular grid leaves the shape unchanged.
pub fn deform16(p: &PathData, bounds: Rect, grid: &[Point; 16], step: f64) -> PathData {
    let bern = |t: f64| {
        let s = 1.0 - t;
        [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t]
    };
    map_path(p, step, |q| {
        let (u, v) = uv(bounds, q);
        let (bu, bv) = (bern(u), bern(v));
        let s = (0..16).fold(Vec2::ZERO, |acc, i| acc + grid[i].to_vec2() * bu[i % 4] * bv[i / 4]);
        s.to_point()
    })
}
/// Taper warp for conical objects: artwork wraps around a cone whose diameters at the bottom and
/// top of `bounds` differ. The result is the unrolled annular sector, centred on the artwork.
pub fn taper(p: &PathData, bounds: Rect, d_bottom: f64, d_top: f64, step: f64) -> Result<PathData> {
    if !(d_bottom > 0.0 && d_top > 0.0) {
        return Err(GeometryError::Invalid("diameters must be positive".into()));
    }
    let h = bounds.height();
    let dr = (d_bottom - d_top) / 2.0;
    if dr.abs() < 1e-9 {
        return Ok(p.clone());
    }
    if h <= dr.abs() {
        return Err(GeometryError::Invalid("the slant height is too small for this diameter difference".into()));
    }
    // Slant distance from the apex: r / sin(half angle), with sin = |dr| / slant height.
    let sin = dr.abs() / h;
    let r_mid = (d_bottom + d_top) / 4.0;
    let l_mid = r_mid / sin;
    let c = bounds.center();
    let sgn = dr.signum();
    Ok(map_path(p, step, |q| {
        // Bottom wider: the apex is above the artwork.
        let l = l_mid - sgn * (q.y - c.y);
        let a = (q.x - c.x) / l_mid;
        let apex_y = c.y + sgn * l_mid;
        Point::new(c.x + l * a.sin(), apex_y - sgn * l * a.cos())
    }))
}
/// Bend artwork along a path: x runs along the guide, y is the distance to its left.
pub fn bend_along(p: &PathData, guide: &Contour, x0: f64, step: f64) -> Result<PathData> {
    let g = guide.flatten(crate::DEFAULT_TOLERANCE);
    if g.length() < 1e-9 {
        return Err(GeometryError::Empty);
    }
    Ok(map_path(p, step, |q| {
        let s = q.x - x0;
        g.at_length(s).map_or(q, |(o, d)| o + d * (s - s.clamp(0.0, g.length())) + Vec2::new(-d.y, d.x) * q.y)
    }))
}
/// Placements for `count` copies spread along a path.
pub fn along_path(guide: &Contour, count: usize, rotate: bool) -> Vec<(Point, f64)> {
    let g = guide.flatten(crate::DEFAULT_TOLERANCE);
    let n = if g.closed { count } else { count.saturating_sub(1) }.max(1);
    (0..count)
        .filter_map(|i| g.at_length(g.length() * i as f64 / n as f64))
        .map(|(p, d)| (p, if rotate { d.atan2() } else { 0.0 }))
        .collect()
}

/// 3 x 3 projective transform, row-major.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Homography(pub [f64; 9]);
impl Homography {
    pub const IDENTITY: Self = Self([1., 0., 0., 0., 1., 0., 0., 0., 1.]);
    pub fn apply(&self, p: Point) -> Point {
        let m = &self.0;
        let w = m[6] * p.x + m[7] * p.y + m[8];
        Point::new((m[0] * p.x + m[1] * p.y + m[2]) / w, (m[3] * p.x + m[4] * p.y + m[5]) / w)
    }
    /// Least-squares fit from at least four point pairs.
    pub fn fit(src: &[Point], dst: &[Point]) -> Result<Self> {
        if src.len() < 4 || src.len() != dst.len() {
            return Err(GeometryError::Invalid("at least four matching points are required".into()));
        }
        // Normalise coordinates for conditioning.
        let norm = |v: &[Point]| {
            let c = v.iter().fold(Vec2::ZERO, |a, p| a + p.to_vec2()) / v.len() as f64;
            let s = v.iter().map(|p| (p.to_vec2() - c).hypot()).sum::<f64>() / v.len() as f64;
            (c, std::f64::consts::SQRT_2 / s.max(1e-12))
        };
        let ((cs, ss), (cd, sd)) = (norm(src), norm(dst));
        let mut ata = [[0.0f64; 9]; 8];
        for (p, q) in src.iter().zip(dst) {
            let (x, y) = ((p.x - cs.x) * ss, (p.y - cs.y) * ss);
            let (u, v) = ((q.x - cd.x) * sd, (q.y - cd.y) * sd);
            for (row, r) in [([x, y, 1., 0., 0., 0., -u * x, -u * y], u), ([0., 0., 0., x, y, 1., -v * x, -v * y], v)] {
                for i in 0..8 {
                    for j in 0..8 {
                        ata[i][j] += row[i] * row[j];
                    }
                    ata[i][8] += row[i] * r;
                }
            }
        }
        let h = solve(ata).ok_or(GeometryError::Invalid("the points are collinear or repeated".into()))?;
        let hn = Self([h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], 1.0]);
        let a = Self([ss, 0., -cs.x * ss, 0., ss, -cs.y * ss, 0., 0., 1.]);
        let b = Self([1. / sd, 0., cd.x, 0., 1. / sd, cd.y, 0., 0., 1.]);
        Ok(b.then_after(&hn).then_after(&a))
    }
    /// Matrix product: apply `rhs` first, then `self`.
    pub fn then_after(&self, rhs: &Self) -> Self {
        let mut o = [0.0; 9];
        for r in 0..3 {
            for c in 0..3 {
                o[r * 3 + c] = (0..3).map(|k| self.0[r * 3 + k] * rhs.0[k * 3 + c]).sum();
            }
        }
        Self(o)
    }
    pub fn inverse(&self) -> Option<Self> {
        let m = &self.0;
        let co = |a: usize, b: usize, c: usize, d: usize| m[a] * m[d] - m[b] * m[c];
        let det = m[0] * co(4, 5, 7, 8) - m[1] * co(3, 5, 6, 8) + m[2] * co(3, 4, 6, 7);
        if det.abs() < 1e-300 {
            return None;
        }
        let a = [
            co(4, 5, 7, 8),
            -co(1, 2, 7, 8),
            co(1, 2, 4, 5),
            -co(3, 5, 6, 8),
            co(0, 2, 6, 8),
            -co(0, 2, 3, 5),
            co(3, 4, 6, 7),
            -co(0, 1, 6, 7),
            co(0, 1, 3, 4),
        ];
        Some(Self(a.map(|v| v / det)))
    }
}
/// Gaussian elimination with partial pivoting on an N x (N + 1) system.
pub fn solve<const N: usize, const M: usize>(mut a: [[f64; M]; N]) -> Option<[f64; N]> {
    let scale = a.iter().flatten().fold(0.0f64, |m, v| m.max(v.abs()));
    for i in 0..N {
        let p = (i..N).max_by(|&x, &y| a[x][i].abs().total_cmp(&a[y][i].abs()))?;
        if a[p][i].abs() <= scale * 1e-13 {
            return None;
        }
        a.swap(i, p);
        for r in i + 1..N {
            let f = a[r][i] / a[i][i];
            for c in i..=N {
                a[r][c] -= f * a[i][c];
            }
        }
    }
    let mut x = [0.0; N];
    for i in (0..N).rev() {
        x[i] = (a[i][N] - (i + 1..N).map(|c| a[i][c] * x[c]).sum::<f64>()) / a[i][i];
    }
    Some(x)
}
/// Map two points onto two others by rotation and translation, with optional uniform scaling.
/// Without scaling the midpoints coincide.
pub fn two_point(a: [Point; 2], b: [Point; 2], scale: bool) -> Result<Affine> {
    let (u, v) = (a[1] - a[0], b[1] - b[0]);
    if u.hypot() < 1e-9 || v.hypot() < 1e-9 {
        return Err(GeometryError::Invalid("the two points coincide".into()));
    }
    let s = if scale { v.hypot() / u.hypot() } else { 1.0 };
    let rot = u.cross(v).atan2(u.dot(v));
    let (ma, mb) = (a[0].midpoint(a[1]), b[0].midpoint(b[1]));
    Ok(Affine::translate(mb.to_vec2()) * Affine::rotate(rot) * Affine::scale(s) * Affine::translate(-ma.to_vec2()))
}
/// Mirror across the line through `a` and `b`.
pub fn mirror(a: Point, b: Point) -> Result<Affine> {
    let d = b - a;
    if d.hypot() < 1e-9 {
        return Err(GeometryError::Invalid("the mirror line has no length".into()));
    }
    let r = Affine::rotate(d.atan2());
    let t = Affine::translate(a.to_vec2());
    Ok(t * r * Affine::FLIP_Y * r.inverse() * t.inverse())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sq() -> (PathData, Rect) {
        let r = Rect::new(10., 20., 40., 40.);
        (PathData::rect(r, 0.), r)
    }
    fn close(a: Point, b: Point) -> bool {
        a.distance(b) < 1e-6
    }
    #[test]
    fn identity_warps() {
        let (p, r) = sq();
        let c = [(10., 20.), (40., 20.), (40., 40.), (10., 40.)].map(Point::from);
        for q in [warp4(&p, r, c, 5.), deform16(&p, r, &grid16(r), 5.)] {
            assert!((q.contours[0].signed_area() - 600.).abs() < 1e-6);
        }
    }
    #[test]
    fn taper_preserves_mid_height_length_and_height() {
        let (_, r) = sq();
        let mid = PathData::line(Point::new(10., 30.), Point::new(40., 30.));
        let t = taper(&mid, r, 80., 70., 0.1).unwrap();
        assert!((t.length() - 30.0).abs() < 1e-3, "{}", t.length());
        let wide = taper(&PathData::line(Point::new(10., 20.), Point::new(40., 20.)), r, 80., 70., 0.1).unwrap();
        assert!((wide.length() - 30.0 * 80. / 75.).abs() < 1e-3, "{}", wide.length());
        assert!(taper(&mid, r, -1., 2., 1.).is_err());
    }
    #[test]
    fn homography_round_trip() {
        let h = Homography([1.1, 0.02, 5., -0.03, 0.9, 7., 1e-4, 2e-4, 1.]);
        let s: Vec<Point> = [(0., 0.), (100., 0.), (100., 80.), (0., 80.), (50., 33.)].map(Point::from).to_vec();
        let d: Vec<Point> = s.iter().map(|p| h.apply(*p)).collect();
        let f = Homography::fit(&s, &d).unwrap();
        let i = f.inverse().unwrap();
        for (a, b) in s.iter().zip(&d) {
            assert!(close(f.apply(*a), *b) && close(i.apply(*b), *a));
        }
        assert!(Homography::fit(&[Point::ZERO; 4], &s[..4]).is_err());
    }
    #[test]
    fn two_points_and_mirror() {
        let (a, b) = ([(0., 0.), (10., 0.)].map(Point::from), [(5., 5.), (5., 25.)].map(Point::from));
        let m = two_point(a, b, true).unwrap();
        assert!(close(m * a[0], b[0]) && close(m * a[1], b[1]));
        let n = two_point(a, b, false).unwrap();
        assert!(((n * a[0]).distance(n * a[1]) - 10.).abs() < 1e-9 && close((n * a[0]).midpoint(n * a[1]), Point::new(5., 15.)));
        let k = mirror(Point::ZERO, Point::new(1., 1.)).unwrap();
        assert!(close(k * Point::new(3., 1.), Point::new(1., 3.)));
    }
    #[test]
    fn bending_a_line_follows_the_guide() {
        let guide = PathData::ellipse(Point::ZERO, 10., 10.).contours.remove(0);
        let b = bend_along(&PathData::line(Point::ZERO, Point::new(20., 0.)), &guide, 0., 0.1).unwrap();
        assert!(b.contours[0].nodes.iter().all(|n| (n.p.to_vec2().hypot() - 10.).abs() < 0.05));
        assert_eq!(along_path(&guide, 4, true).len(), 4);
    }
}
