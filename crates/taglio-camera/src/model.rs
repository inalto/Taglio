//! Lens models and plane poses.
//!
//! A point (X, Y, Z) in front of the camera first becomes the ideal image point
//! x = X/Z, y = Y/Z, which the lens then displaces:
//!
//! * `Standard`: with r² = x² + y², x' = x·(1 + k1 r² + k2 r⁴ + k3 r⁶) + 2 p1 x y + p2 (r² + 2x²) and
//!   y' = y·(...) + p1 (r² + 2y²) + 2 p2 x y.
//! * `Fisheye` (equidistant): θ = atan r, θd = θ·(1 + k1 θ² + k2 θ⁴ + k3 θ⁶ + k4 θ⁸), (x', y') = (x, y)·θd/r.
//!
//! The pixel is (fx x' + cx, fy y' + cy).
use serde::{Deserialize, Serialize};
use taglio_geometry::Point;
use taglio_geometry::warp::Homography;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LensModel {
    #[default]
    Standard,
    /// For lenses with a field of view beyond about 110 degrees.
    Fisheye,
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Intrinsics {
    pub model: LensModel,
    pub fx: f64,
    pub fy: f64,
    pub cx: f64,
    pub cy: f64,
    /// Standard: k1, k2, p1, p2, k3. Fisheye: k1..k4, the last value is unused.
    pub d: [f64; 5],
}
impl Intrinsics {
    /// Distortion-free lens with the principal point in the middle.
    pub fn ideal(width: u32, height: u32, focal_px: f64) -> Self {
        Self {
            model: LensModel::Standard,
            fx: focal_px,
            fy: focal_px,
            cx: (width as f64 - 1.0) / 2.0,
            cy: (height as f64 - 1.0) / 2.0,
            d: [0.0; 5],
        }
    }
    /// Displace an ideal image point.
    pub fn distort(&self, p: Point) -> Point {
        let r2 = p.x * p.x + p.y * p.y;
        match self.model {
            LensModel::Standard => {
                let [k1, k2, p1, p2, k3] = self.d;
                let k = 1.0 + r2 * (k1 + r2 * (k2 + r2 * k3));
                Point::new(
                    p.x * k + 2.0 * p1 * p.x * p.y + p2 * (r2 + 2.0 * p.x * p.x),
                    p.y * k + p1 * (r2 + 2.0 * p.y * p.y) + 2.0 * p2 * p.x * p.y,
                )
            }
            LensModel::Fisheye => {
                let r = r2.sqrt();
                if r < 1e-9 {
                    return p;
                }
                let k = self.fisheye_radius(r.atan()) / r;
                Point::new(p.x * k, p.y * k)
            }
        }
    }
    fn fisheye_radius(&self, t: f64) -> f64 {
        let t2 = t * t;
        t * (1.0 + t2 * (self.d[0] + t2 * (self.d[1] + t2 * (self.d[2] + t2 * self.d[3]))))
    }
    /// Ideal image point to pixel.
    pub fn to_pixel(&self, p: Point) -> Point {
        let q = self.distort(p);
        Point::new(self.fx * q.x + self.cx, self.fy * q.y + self.cy)
    }
    /// True where the lens model does not fold back onto itself, i.e. the ideal point is really
    /// what the pixel shows.
    pub fn is_valid_at(&self, p: Point) -> bool {
        match self.model {
            LensModel::Standard => {
                let (a, b, c, d) = self.jacobian(p);
                // Both the area and the radial direction must keep their sign.
                let radial = p.x * (a * p.x + b * p.y) + p.y * (c * p.x + d * p.y);
                a * d - b * c > 1e-3 && radial >= 0.0
            }
            LensModel::Fisheye => {
                let t = p.to_vec2().hypot().atan();
                self.fisheye_radius(t + 1e-4) > self.fisheye_radius((t - 1e-4).max(0.0))
            }
        }
    }
    fn jacobian(&self, p: Point) -> (f64, f64, f64, f64) {
        const H: f64 = 1e-6;
        let dx = (self.distort(Point::new(p.x + H, p.y)) - self.distort(Point::new(p.x - H, p.y))) / (2.0 * H);
        let dy = (self.distort(Point::new(p.x, p.y + H)) - self.distort(Point::new(p.x, p.y - H))) / (2.0 * H);
        (dx.x, dy.x, dx.y, dy.y)
    }
    /// Pixel to ideal image point. `None` where the lens model has no solution (outside its
    /// useful field, or 90 degrees and more off axis).
    pub fn undistort(&self, px: Point) -> Option<Point> {
        let q = Point::new((px.x - self.cx) / self.fx, (px.y - self.cy) / self.fy);
        match self.model {
            LensModel::Standard => {
                let mut p = q;
                for _ in 0..30 {
                    let e = self.distort(p) - q;
                    let (a, b, c, d) = self.jacobian(p);
                    let det = a * d - b * c;
                    if !(det.abs() > 1e-6) {
                        return None;
                    }
                    let s = taglio_geometry::Vec2::new((d * e.x - b * e.y) / det, (a * e.y - c * e.x) / det);
                    // Limit the step so that the iteration stays on the branch around the axis.
                    let s = s * (0.3 / s.hypot().max(0.3));
                    p -= s;
                    if s.hypot() < 1e-12 {
                        break;
                    }
                }
                ((self.distort(p) - q).hypot() < 1e-8 && self.is_valid_at(p)).then_some(p)
            }
            LensModel::Fisheye => {
                let rd = q.to_vec2().hypot();
                if rd < 1e-9 {
                    return Some(q);
                }
                // Walk to the first crossing, then bisect: safe for any coefficients.
                const MAX: f64 = 1.553; // 89 degrees
                let step = MAX / 64.0;
                let (mut lo, mut prev) = (0.0, 0.0);
                let mut hi = None;
                for i in 1..=64 {
                    let t = step * i as f64;
                    let r = self.fisheye_radius(t);
                    if r < prev {
                        return None;
                    }
                    if r >= rd {
                        hi = Some(t);
                        break;
                    }
                    (lo, prev) = (t, r);
                }
                let mut hi = hi?;
                for _ in 0..45 {
                    let m = 0.5 * (lo + hi);
                    if self.fisheye_radius(m) < rd { lo = m } else { hi = m }
                }
                let k = (0.5 * (lo + hi)).tan() / rd;
                Some(Point::new(q.x * k, q.y * k))
            }
        }
    }
    /// The same lens at another resolution of the same sensor area.
    pub fn scaled(&self, sx: f64, sy: f64) -> Self {
        Self { fx: self.fx * sx, fy: self.fy * sy, cx: (self.cx + 0.5) * sx - 0.5, cy: (self.cy + 0.5) * sy - 0.5, ..*self }
    }
    pub(crate) fn is_sane(&self) -> bool {
        [self.fx, self.fy, self.cx, self.cy].iter().chain(&self.d).all(|v| v.is_finite()) && self.fx > 0.0 && self.fy > 0.0
    }
}

/// Position of a plane in front of the camera: camera point = R · plane point + t.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pose {
    /// Rodrigues vector: axis times angle in radians.
    pub r: [f64; 3],
    pub t: [f64; 3],
}
pub(crate) type Mat3 = [[f64; 3]; 3];
pub(crate) fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub(crate) fn norm(a: [f64; 3]) -> f64 {
    a.iter().map(|v| v * v).sum::<f64>().sqrt()
}
impl Pose {
    pub(crate) fn matrix(&self) -> Mat3 {
        let a = norm(self.r);
        let (s, c) = if a < 1e-8 { (1.0, 0.5) } else { (a.sin() / a, (1.0 - a.cos()) / (a * a)) };
        let [x, y, z] = self.r;
        let k = [[0.0, -z, y], [z, 0.0, -x], [-y, x, 0.0]];
        std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                let k2: f64 = (0..3).map(|m| k[i][m] * k[m][j]).sum();
                f64::from(u8::from(i == j)) + s * k[i][j] + c * k2
            })
        })
    }
    pub(crate) fn from_matrix(m: &Mat3, t: [f64; 3]) -> Self {
        // Through a quaternion: well conditioned for every angle.
        let tr = m[0][0] + m[1][1] + m[2][2];
        let q = if tr > 0.0 {
            let s = (tr + 1.0).sqrt() * 2.0;
            [s / 4.0, (m[2][1] - m[1][2]) / s, (m[0][2] - m[2][0]) / s, (m[1][0] - m[0][1]) / s]
        } else {
            let i = (0..3).fold(0, |b, i| if m[i][i] > m[b][b] { i } else { b });
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            let s = (1.0 + m[i][i] - m[j][j] - m[k][k]).max(1e-12).sqrt() * 2.0;
            let mut q = [(m[k][j] - m[j][k]) / s, 0.0, 0.0, 0.0];
            q[i + 1] = s / 4.0;
            q[j + 1] = (m[j][i] + m[i][j]) / s;
            q[k + 1] = (m[k][i] + m[i][k]) / s;
            q
        };
        let v = norm([q[1], q[2], q[3]]);
        let f = if v < 1e-12 { 2.0 } else { 2.0 * v.atan2(q[0]) / v };
        Self { r: [q[1] * f, q[2] * f, q[3] * f], t }
    }
    /// Camera above a horizontal plane (Y up on the plane, Y down in the picture), looking at
    /// `target` from `distance`, then tilted about the plane's X and Y axes and spun about the
    /// optical axis. Degrees.
    pub fn looking_at(target: Point, distance: f64, tilt_x: f64, tilt_y: f64, spin: f64) -> Self {
        let rot = |axis: usize, deg: f64| {
            let mut r = [0.0; 3];
            r[axis] = deg.to_radians();
            Pose { r, t: [0.0; 3] }.matrix()
        };
        let mul =
            |a: &Mat3, b: &Mat3| -> Mat3 { std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum())) };
        let m = mul(&mul(&rot(2, spin), &rot(0, 180.0)), &mul(&rot(0, tilt_x), &rot(1, tilt_y)));
        let t = std::array::from_fn(|i| -(m[i][0] * target.x + m[i][1] * target.y) + if i == 2 { distance } else { 0.0 });
        Self::from_matrix(&m, t)
    }
    /// Ideal image point of a point on the plane; `None` behind the camera.
    pub fn project(&self, p: Point) -> Option<Point> {
        project(&self.matrix(), self.t, p)
    }
    /// Plane to ideal image, as a homography.
    pub fn homography(&self) -> Homography {
        let m = self.matrix();
        Homography([m[0][0], m[0][1], self.t[0], m[1][0], m[1][1], self.t[1], m[2][0], m[2][1], self.t[2]])
    }
    /// Split a plane-to-ideal-image homography into rotation and translation.
    pub fn from_homography(h: &Homography) -> Option<Self> {
        let m = h.0;
        let (a, b, t) = ([m[0], m[3], m[6]], [m[1], m[4], m[7]], [m[2], m[5], m[8]]);
        let s = 2.0 / (norm(a) + norm(b)) * if t[2] < 0.0 { -1.0 } else { 1.0 };
        if !s.is_finite() {
            return None;
        }
        // Closest pair of orthonormal axes: symmetric about the bisector.
        let (a, b) = (a.map(|v| v / norm(a) * s.signum()), b.map(|v| v / norm(b) * s.signum()));
        let sum: [f64; 3] = std::array::from_fn(|i| a[i] + b[i]);
        let dif: [f64; 3] = std::array::from_fn(|i| a[i] - b[i]);
        let (ns, nd) = (norm(sum) * std::f64::consts::SQRT_2, norm(dif) * std::f64::consts::SQRT_2);
        if !(ns > 1e-9 && nd > 1e-9) {
            return None;
        }
        let r1: [f64; 3] = std::array::from_fn(|i| sum[i] / ns + dif[i] / nd);
        let r2: [f64; 3] = std::array::from_fn(|i| sum[i] / ns - dif[i] / nd);
        let r3 = cross(r1, r2);
        let m: Mat3 = std::array::from_fn(|i| [r1[i], r2[i], r3[i]]);
        Some(Self::from_matrix(&m, t.map(|v| v * s)))
    }
}
pub(crate) fn project(m: &Mat3, t: [f64; 3], p: Point) -> Option<Point> {
    let c: [f64; 3] = std::array::from_fn(|i| m[i][0] * p.x + m[i][1] * p.y + t[i]);
    (c[2] > 1e-9).then(|| Point::new(c[0] / c[2], c[1] / c[2]))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn undistort_inverts_distort() {
        let std = Intrinsics { d: [-0.28, 0.09, 0.0008, -0.0005, -0.01], ..Intrinsics::ideal(640, 480, 520.0) };
        let fish = Intrinsics { model: LensModel::Fisheye, d: [0.03, -0.01, 0.002, -0.0005, 0.0], ..Intrinsics::ideal(640, 480, 220.0) };
        for k in [std, fish] {
            for (x, y) in [(0.0, 0.0), (0.3, -0.2), (-0.55, 0.4), (0.01, 0.6)] {
                let p = Point::new(x, y);
                assert!(k.undistort(k.to_pixel(p)).unwrap().distance(p) < 1e-7, "{k:?} {p:?}");
            }
        }
        assert!(std.undistort(Point::new(1e5, 0.0)).is_none() && fish.undistort(Point::new(1e5, 0.0)).is_none());
    }
    #[test]
    fn pose_survives_homography() {
        for (a, b, c) in [(0.0, 0.0, 0.0), (30.0, -12.0, 5.0), (-20.0, 25.0, 170.0)] {
            let p = Pose::looking_at(Point::new(50.0, 20.0), 400.0, a, b, c);
            let q = Pose::from_homography(&p.homography()).unwrap();
            for w in [Point::new(0.0, 0.0), Point::new(90.0, 60.0)] {
                assert!(p.project(w).unwrap().distance(q.project(w).unwrap()) < 1e-9);
            }
            assert!(p.project(Point::new(50.0, 20.0)).unwrap().to_vec2().hypot() < 1e-12);
        }
        // Workspace up is up in the picture.
        let p = Pose::looking_at(Point::ZERO, 100.0, 0.0, 0.0, 0.0);
        assert!(p.project(Point::new(0.0, 10.0)).unwrap().y < 0.0 && p.project(Point::new(10.0, 0.0)).unwrap().x > 0.0);
    }
}
