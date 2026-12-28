//! From camera pictures to workspace millimetres: overlay and head-mounted cameras.
use crate::frame::raster_size;
use crate::linalg::levenberg_numeric;
use crate::model::{Intrinsics, Pose, cross, norm};
use crate::{Calibration, CameraError, Frame, Result, Rgba, from_json, to_json};
use serde::{Deserialize, Serialize};
use taglio_geometry::warp::{Homography, solve};
use taglio_geometry::{Contour, PathData, Point, Rect, Segment, Vec2};

/// Marker positions in the workspace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarkerLayout {
    pub points: Vec<Point>,
    /// Diameter of a marker in millimetres.
    pub size: f64,
}
impl MarkerLayout {
    /// `cols` x `rows` markers spread over the area, row by row from the bottom-left. Two by two
    /// is the minimum; three by three also measures the accuracy.
    pub fn grid(area: Rect, cols: u32, rows: u32, size: f64) -> Result<Self> {
        if !(2..=10).contains(&cols) || !(2..=10).contains(&rows) {
            return Err(CameraError::Invalid("use 2 to 10 markers in each direction".into()));
        }
        let a = area.inset(-size / 2.0);
        if !(a.width() > 0.0 && a.height() > 0.0) || area.width() < size || area.height() < size {
            return Err(CameraError::Invalid("the area is too small for these markers".into()));
        }
        let at = |i: u32, n: u32| i as f64 / (n - 1) as f64;
        let points = (0..rows)
            .flat_map(|r| (0..cols).map(move |c| Point::new(a.x0 + a.width() * at(c, cols), a.y0 + a.height() * at(r, rows))))
            .collect();
        let l = Self { points, size };
        l.validate()?;
        Ok(l)
    }
    pub fn validate(&self) -> Result<()> {
        if self.points.len() < 4 {
            return Err(CameraError::Invalid("at least four markers are needed".into()));
        }
        if !(self.size >= 2.0 && self.size <= 200.0) {
            return Err(CameraError::Invalid("markers must be 2 to 200 mm wide".into()));
        }
        let close = |i: usize| self.points[..i].iter().any(|p| !(p.distance(self.points[i]) >= self.size * 1.5));
        if self.points.iter().any(|p| !p.is_finite()) || (1..self.points.len()).any(close) {
            return Err(CameraError::Invalid("markers must be at least one and a half diameters apart".into()));
        }
        Ok(())
    }
    /// Closed shapes to fill: two opposite quarters of a disc per marker. The point where they
    /// meet is the marker position.
    pub fn artwork(&self) -> Result<PathData> {
        self.validate()?;
        let r = self.size / 2.0;
        let quarter = (std::f64::consts::PI / 8.0).tan();
        let mut out = PathData::default();
        for p in &self.points {
            for s in [1.0, -1.0] {
                let mut c = Contour { closed: true, ..Default::default() };
                c.push(*p, Segment::Line);
                c.push(*p + Vec2::new(r * s, 0.0), Segment::Arc { bulge: quarter });
                c.push(*p + Vec2::new(0.0, r * s), Segment::Line);
                out.contours.push(c);
            }
        }
        Ok(out)
    }
    /// Whether a workspace point is dark in the engraved artwork.
    pub fn is_dark(&self, q: Point) -> bool {
        self.points.iter().any(|p| {
            let d = q - *p;
            d.hypot() <= self.size / 2.0 && d.x * d.y > 0.0
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlignOptions {
    /// Refuse alignments whose root mean square error exceeds this.
    pub max_rms_mm: f64,
}
impl Default for AlignOptions {
    fn default() -> Self {
        Self { max_rms_mm: 1.0 }
    }
}
/// Position of a fixed camera over the workspace. File format version 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Alignment {
    pub version: u32,
    pub camera_id: String,
    /// ISO 8601 date given by the caller.
    pub created: String,
    /// Ideal (undistorted, focal length 1) image point to workspace millimetres. Independent of
    /// the resolution.
    pub to_workspace: Homography,
    /// Distance between measured and expected position of every marker.
    pub residuals_mm: Vec<f64>,
    pub rms_mm: f64,
    pub max_mm: f64,
    #[serde(default)]
    pub warnings: Vec<String>,
}
fn twice_area(a: Point, b: Point, c: Point) -> f64 {
    (b - a).cross(c - a)
}
/// How well the best four points span the plane: 1 for a square, 0 when three lie on a line.
fn spread(p: &[Point]) -> f64 {
    let n = p.len();
    let mut best = 0.0f64;
    let size = p.iter().flat_map(|a| p.iter().map(move |b| a.distance(*b))).fold(0.0, f64::max);
    // Far more markers than needed do not have to be searched completely.
    let step = n.div_ceil(14);
    let idx: Vec<usize> = (0..n).step_by(step).collect();
    for (i, &a) in idx.iter().enumerate() {
        for (j, &b) in idx.iter().enumerate().skip(i + 1) {
            for (k, &c) in idx.iter().enumerate().skip(j + 1) {
                for &d in idx.iter().skip(k + 1) {
                    let t = [
                        twice_area(p[a], p[b], p[c]),
                        twice_area(p[a], p[b], p[d]),
                        twice_area(p[a], p[c], p[d]),
                        twice_area(p[b], p[c], p[d]),
                    ];
                    best = best.max(t.iter().fold(f64::MAX, |m, v| m.min(v.abs())));
                }
            }
        }
    }
    2.0 * best / (size * size).max(1e-300)
}
impl Alignment {
    /// Fit from marker positions in the picture (pixels) and in the workspace.
    pub fn fit(cal: &Calibration, pixels: &[Point], workspace: &[Point], created: &str, o: &AlignOptions) -> Result<Self> {
        let fail = |m: String| Err(CameraError::Alignment(m));
        if pixels.len() != workspace.len() || pixels.len() < 4 {
            return fail(format!("{} markers were found; at least four are needed", pixels.len().min(workspace.len())));
        }
        let ideal: Option<Vec<Point>> = pixels.iter().map(|p| cal.intrinsics.undistort(*p)).collect();
        let Some(ideal) = ideal else {
            return fail("a marker lies outside the area covered by the lens calibration".into());
        };
        if spread(&ideal) < 0.03 || spread(workspace) < 0.03 {
            return fail("the markers are repeated or nearly on one line; place them towards the corners of the workspace".into());
        }
        let first = Homography::fit(&ideal, workspace).map_err(|e| CameraError::Alignment(e.to_string()))?;
        let mut h = first;
        if h.0[8].abs() < 1e-12 {
            return fail("the camera looks along the workspace instead of onto it".into());
        }
        h.0 = h.0.map(|v| v / first.0[8]);
        if pixels.len() > 4 {
            // The linear fit minimises an algebraic error; finish with millimetres.
            let mut p = h.0[..8].to_vec();
            let full = |p: &[f64]| Homography([p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7], 1.0]);
            let r = |p: &[f64]| {
                let h = full(p);
                let v: Vec<f64> = ideal.iter().zip(workspace).map(|(a, b)| h.apply(*a) - *b).flat_map(|d| [d.x, d.y]).collect();
                v.iter().all(|v| v.is_finite()).then_some(v)
            };
            if levenberg_numeric(&mut p, 30, r).is_some() {
                h = full(&p);
            }
        }
        let depth = |p: &Point| h.0[6] * p.x + h.0[7] * p.y + h.0[8];
        if ideal.iter().any(|p| depth(p) <= 0.0) {
            return fail("the markers do not form a possible view; check that each marker was matched with its own position".into());
        }
        // Picture rows count downwards, so a view from above mirrors the orientation.
        let c = h.apply(ideal[0]);
        let (dx, dy) = (h.apply(ideal[0] + Vec2::new(1e-5, 0.0)) - c, h.apply(ideal[0] + Vec2::new(0.0, 1e-5)) - c);
        if dx.cross(dy) >= 0.0 {
            return fail("the markers appear mirrored; check their order and switch off mirroring in the camera".into());
        }
        let residuals_mm: Vec<f64> = ideal.iter().zip(workspace).map(|(a, b)| h.apply(*a).distance(*b)).collect();
        let rms_mm = (residuals_mm.iter().map(|r| r * r).sum::<f64>() / residuals_mm.len() as f64).sqrt();
        let max_mm = residuals_mm.iter().copied().fold(0.0, f64::max);
        if !(rms_mm <= o.max_rms_mm) {
            let worst = (0..residuals_mm.len()).fold(0, |a, b| if residuals_mm[b] > residuals_mm[a] { b } else { a });
            return fail(format!(
                "the average error of {rms_mm:.2} mm exceeds {:.2} mm; marker {} is off by {max_mm:.2} mm. Check it and that the material lies flat",
                o.max_rms_mm,
                worst + 1
            ));
        }
        let mut warnings = vec![];
        if pixels.len() == 4 {
            warnings.push(
                "four markers always fit exactly, so the error says nothing about the accuracy; use more markers to measure it".into(),
            );
        }
        Ok(Self {
            version: 1,
            camera_id: cal.camera_id.clone(),
            created: created.into(),
            to_workspace: h,
            residuals_mm,
            rms_mm,
            max_mm,
            warnings,
        })
    }
    /// The same camera looking at a surface `height` millimetres above the plane it was aligned
    /// on, which removes the parallax of thick material.
    pub fn at_height(&self, height: f64) -> Result<Self> {
        let bad = || CameraError::Alignment("the material height is not possible for this camera position".into());
        let inv = self.to_workspace.inverse().ok_or_else(bad)?;
        // Columns are the workspace axes and origin as seen by the camera, up to a common scale.
        let m = inv.0;
        let col = |i: usize| [m[i], m[i + 3], m[i + 6]];
        let scale = (norm(col(0)) + norm(col(1))) / 2.0;
        let sign = if Pose::from_homography(&inv).is_some_and(|p| p.t[2] * m[8] < 0.0) { -1.0 } else { 1.0 };
        let (a, b, t) = (col(0).map(|v| v / scale * sign), col(1).map(|v| v / scale * sign), col(2).map(|v| v / scale * sign));
        let up = cross(a, b);
        let t: [f64; 3] = std::array::from_fn(|i| t[i] + height * up[i]);
        if !height.is_finite() || t[2] <= 0.0 {
            return Err(bad());
        }
        let raised = Homography([a[0], b[0], t[0], a[1], b[1], t[1], a[2], b[2], t[2]]).inverse().ok_or_else(bad)?;
        let to_workspace = Homography(raised.0.map(|v| v / raised.0[8]));
        Ok(Self { to_workspace, ..self.clone() })
    }
    pub fn pixel_to_workspace(&self, lens: &Intrinsics, px: Point) -> Option<Point> {
        let p = lens.undistort(px)?;
        let h = &self.to_workspace.0;
        (h[6] * p.x + h[7] * p.y + h[8] > 1e-12).then(|| self.to_workspace.apply(p))
    }
    pub fn workspace_to_pixel(&self, lens: &Intrinsics, p: Point) -> Option<Point> {
        let q = self.to_workspace.inverse()?.apply(p);
        let h = &self.to_workspace.0;
        (q.is_finite() && h[6] * q.x + h[7] * q.y + h[8] > 1e-12 && lens.is_valid_at(q)).then(|| lens.to_pixel(q))
    }
    pub fn to_json(&self) -> Result<String> {
        to_json(self)
    }
    pub fn from_json(s: &str) -> Result<Self> {
        let a: Self = from_json(s, "camera alignment")?;
        if !a.to_workspace.0.iter().all(|v| v.is_finite()) || a.to_workspace.inverse().is_none() {
            return Err(CameraError::Invalid("the camera alignment file contains impossible values".into()));
        }
        Ok(a)
    }
}

/// Precomputed overlay of a workspace area; use it for live pictures.
#[derive(Debug, Clone)]
pub struct Rectifier {
    source: (u32, u32),
    pub width: u32,
    pub height: u32,
    map: Vec<(f32, f32)>,
}
impl Rectifier {
    /// `size` is the size of the pictures that will come; a calibration made at another
    /// resolution of the same shape is converted.
    pub fn new(cal: &Calibration, align: &Alignment, size: (u32, u32), workspace: Rect, px_per_mm: f64) -> Result<Self> {
        if cal.camera_id != align.camera_id {
            return Err(CameraError::Mismatch(format!(
                "the alignment belongs to camera '{}', the calibration to '{}'; align again",
                align.camera_id, cal.camera_id
            )));
        }
        let (w, h) = raster_size(workspace.width(), workspace.height(), px_per_mm)?;
        let lens = if size == (cal.width, cal.height) { cal.intrinsics } else { cal.rescaled(size.0, size.1)?.intrinsics };
        let inv =
            align.to_workspace.inverse().ok_or_else(|| CameraError::Alignment("the alignment cannot be inverted; align again".into()))?;
        let (sx, sy) = (workspace.width() / w as f64, workspace.height() / h as f64);
        let f = &align.to_workspace.0;
        let mut map = Vec::with_capacity(w as usize * h as usize);
        for y in 0..h {
            for x in 0..w {
                let q = inv.apply(Point::new(workspace.x0 + (x as f64 + 0.5) * sx, workspace.y1 - (y as f64 + 0.5) * sy));
                let seen = q.is_finite() && f[6] * q.x + f[7] * q.y + f[8] > 1e-12 && lens.is_valid_at(q);
                let p = if seen { lens.to_pixel(q) } else { Point::new(-1e6, -1e6) };
                map.push((p.x as f32, p.y as f32));
            }
        }
        Ok(Self { source: size, width: w, height: h, map })
    }
    pub fn apply(&self, f: &Frame) -> Result<Rgba> {
        if f.size() != self.source {
            return Err(CameraError::Mismatch(format!(
                "the camera now delivers {} x {} pixels instead of {} x {}",
                f.width, f.height, self.source.0, self.source.1
            )));
        }
        let mut data = Vec::with_capacity(self.map.len() * 4);
        for &(x, y) in &self.map {
            match f.sample(x as f64, y as f64) {
                Some(c) => data.extend([(c[0] + 0.5) as u8, (c[1] + 0.5) as u8, (c[2] + 0.5) as u8, 255]),
                None => data.extend([0; 4]),
            }
        }
        Ok(Rgba { width: self.width, height: self.height, data })
    }
}
/// Straighten one picture to the workspace. Row 0 is the top edge of `workspace`; parts the camera
/// does not see are transparent.
pub fn rectify(frame: &Frame, cal: &Calibration, align: &Alignment, workspace: Rect, px_per_mm: f64) -> Result<Rgba> {
    Rectifier::new(cal, align, frame.size(), workspace, px_per_mm)?.apply(frame)
}

/// One sighting of a marker by the head camera.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HeadObservation {
    /// Workspace position of the laser spot when the picture was taken.
    pub head: Point,
    pub pixel: Point,
    /// Workspace position of the marker.
    pub marker: Point,
}
/// Camera moving with the laser head, looking straight down. File format version 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeadAlignment {
    pub version: u32,
    pub camera_id: String,
    pub created: String,
    pub width: u32,
    pub height: u32,
    /// From the laser spot to the centre of the picture, in workspace millimetres.
    pub offset: Vec2,
    pub mm_per_px: f64,
    /// Counter-clockwise turn of the camera.
    pub rotation_deg: f64,
    pub rms_mm: f64,
}
impl HeadAlignment {
    /// Fit from sightings of one or more markers from at least two different head positions. Mark
    /// a dot, note the position, then move the head so that the dot appears in different places.
    pub fn fit(camera_id: &str, size: (u32, u32), obs: &[HeadObservation], created: &str, o: &AlignOptions) -> Result<Self> {
        let fail = |m: String| Err(CameraError::Alignment(m));
        if obs.len() < 2 {
            return fail("at least two sightings from different positions are needed; three or more also measure the accuracy".into());
        }
        let far = obs.iter().flat_map(|a| obs.iter().map(move |b| a.pixel.distance(b.pixel))).fold(0.0, f64::max);
        if far < 0.15 * size.0.min(size.1) as f64 {
            return fail("the marker appears in almost the same place in every picture; move the head further between pictures".into());
        }
        let centre = Point::new((size.0 as f64 - 1.0) / 2.0, (size.1 as f64 - 1.0) / 2.0);
        // marker - head = offset + (a, -b; b, a) · (x, -y)
        let mut n = [[0.0; 5]; 4];
        let mut rows = vec![];
        for s in obs {
            let (x, y) = (s.pixel.x - centre.x, centre.y - s.pixel.y);
            let d = s.marker - s.head;
            rows.push(([x, -y, 1.0, 0.0], d.x));
            rows.push(([y, x, 0.0, 1.0], d.y));
        }
        for (r, v) in &rows {
            for i in 0..4 {
                for j in 0..4 {
                    n[i][j] += r[i] * r[j];
                }
                n[i][4] += r[i] * v;
            }
        }
        let Some([a, b, x, y]) = solve(n) else { return fail("the sightings do not determine the camera position".into()) };
        let rms =
            (rows.iter().map(|(r, v)| (r[0] * a + r[1] * b + r[2] * x + r[3] * y - v).powi(2)).sum::<f64>() / obs.len() as f64).sqrt();
        let mm_per_px = a.hypot(b);
        if !(mm_per_px > 1e-5 && mm_per_px < 10.0) {
            return fail(format!("a scale of {mm_per_px:.5} mm per pixel is not plausible"));
        }
        if !(rms <= o.max_rms_mm) {
            return fail(format!(
                "the error of {rms:.2} mm exceeds {:.2} mm; check the positions and that the camera points straight down",
                o.max_rms_mm
            ));
        }
        Ok(Self {
            version: 1,
            camera_id: camera_id.into(),
            created: created.into(),
            width: size.0,
            height: size.1,
            offset: Vec2::new(x, y),
            mm_per_px,
            rotation_deg: b.atan2(a).to_degrees(),
            rms_mm: rms,
        })
    }
    /// Workspace position of a pixel while the laser spot is at `head`.
    pub fn to_workspace(&self, head: Point, px: Point) -> Point {
        let c = Vec2::new(px.x - (self.width as f64 - 1.0) / 2.0, (self.height as f64 - 1.0) / 2.0 - px.y);
        head + self.offset + self.turn(c * self.mm_per_px, 1.0)
    }
    pub fn to_pixel(&self, head: Point, p: Point) -> Point {
        let c = self.turn(p - head - self.offset, -1.0) / self.mm_per_px;
        Point::new(c.x + (self.width as f64 - 1.0) / 2.0, (self.height as f64 - 1.0) / 2.0 - c.y)
    }
    fn turn(&self, v: Vec2, dir: f64) -> Vec2 {
        let (s, c) = (self.rotation_deg.to_radians() * dir).sin_cos();
        Vec2::new(c * v.x - s * v.y, s * v.x + c * v.y)
    }
    pub fn to_json(&self) -> Result<String> {
        to_json(self)
    }
    pub fn from_json(s: &str) -> Result<Self> {
        let a: Self = from_json(s, "head camera alignment")?;
        if !(a.mm_per_px > 0.0 && a.mm_per_px.is_finite() && a.offset.is_finite() && a.rotation_deg.is_finite())
            || a.width == 0
            || a.height == 0
        {
            return Err(CameraError::Invalid("the head camera alignment file contains impossible values".into()));
        }
        Ok(a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CameraSource, LensModel, SyntheticCamera, detect_markers, refine_marker};
    use std::sync::Arc;
    fn cal(lens: Intrinsics) -> Calibration {
        Calibration {
            version: 1,
            camera_id: "simulator:bed".into(),
            width: 640,
            height: 480,
            created: "2025-01-01".into(),
            intrinsics: lens,
            rms_px: 0.1,
            views: vec![],
            warnings: vec![],
        }
    }
    fn lens() -> Intrinsics {
        Intrinsics { d: [-0.18, 0.04, 0.0005, 0.0, 0.0], ..Intrinsics::ideal(640, 480, 500.0) }
    }
    fn bed() -> Rect {
        Rect::new(0.0, 0.0, 400.0, 300.0)
    }
    #[test]
    fn markers_align_and_rectify() {
        let layout = MarkerLayout::grid(bed().inset(-20.0), 3, 3, 24.0).unwrap();
        let l = layout.clone();
        let scene = Arc::new(move |p: Point| {
            if l.is_dark(p) {
                [20; 3]
            } else if p.distance(Point::new(120.0, 200.0)) < 6.0 {
                [220, 30, 30]
            } else {
                [225; 3]
            }
        });
        let fish = Intrinsics { model: LensModel::Fisheye, d: [0.02, -0.004, 0.0, 0.0, 0.0], ..Intrinsics::ideal(640, 480, 260.0) };
        for (lens, dist, spin, turns) in
            [(lens(), 420.0, 3.0, 0), (fish, 210.0, -2.0, 0), (lens(), 520.0, 90.0, 1), (lens(), 520.0, -90.0, 3)]
        {
            let mut cam = SyntheticCamera::new(
                "bed",
                640,
                480,
                lens,
                Pose::looking_at(Point::new(200.0, 150.0), dist, 7.0, -5.0, spin),
                scene.clone(),
            )
            .unwrap();
            cam.noise = 4.0;
            cam.open("simulator:bed").unwrap();
            let f = cam.grab().unwrap();
            let px = detect_markers(&f, &layout, &lens, turns).unwrap();
            let c = cal(lens);
            let off: Vec<f64> =
                px.iter().zip(&layout.points).map(|(p, w)| p.distance(lens.to_pixel(cam.pose.project(*w).unwrap()))).collect();
            assert!(off.iter().all(|d| *d < 0.4), "spin {spin}: {off:?}");
            let a = Alignment::fit(&c, &px, &layout.points, "2025-01-02", &Default::default()).unwrap();
            assert!(a.rms_mm < 0.15, "{}", a.rms_mm);
            assert_eq!(Alignment::from_json(&a.to_json().unwrap()).unwrap(), a);
            let q = Point::new(33.0, 44.0);
            let there = a.workspace_to_pixel(&lens, q).unwrap();
            assert!(there.distance(lens.to_pixel(cam.pose.project(q).unwrap())) < 0.5);
            assert!(a.pixel_to_workspace(&lens, there).unwrap().distance(q) < 1e-6);
            let img = rectify(&f, &c, &a, bed(), 1.0).unwrap();
            assert_eq!((img.width, img.height), (400, 300));
            // The red dot at (120, 200): row 0 is the far edge.
            let red = |x, y| {
                let p = img.pixel(x, y);
                p[3] == 255 && p[0] > 150 && p[1] < 90
            };
            assert!(red(120, 99) && !red(120, 199) && !red(130, 99));
            // Clicking near a marker is enough.
            assert!(refine_marker(&f, px[4] + Vec2::new(5.0, -4.0), 12.0).unwrap().distance(px[4]) < 0.01);
            assert!(refine_marker(&f, px[4] + Vec2::new(40.0, 40.0), 12.0).is_err());
        }
    }
    #[test]
    fn artwork_matches_is_dark() {
        let l = MarkerLayout::grid(bed(), 2, 2, 20.0).unwrap();
        let art = l.artwork().unwrap();
        assert_eq!(art.contours.len(), 8);
        for i in 0..400 {
            let p = Point::new((i % 20) as f64 * 1.13 - 0.4, (i / 20) as f64 * 1.07 - 0.3);
            assert_eq!(art.contains(p, 0.001), l.is_dark(p), "{p:?}");
        }
        assert!(MarkerLayout::grid(Rect::new(0., 0., 30., 30.), 3, 3, 20.0).is_err());
        assert!(MarkerLayout { points: vec![Point::ZERO; 4], size: 10.0 }.validate().is_err());
    }
    fn views(pose: &Pose, p: &[Point]) -> Vec<Point> {
        p.iter().map(|p| lens().to_pixel(pose.project(*p).unwrap())).collect()
    }
    #[test]
    fn poor_alignments_are_refused() {
        let pose = Pose::looking_at(Point::new(200.0, 150.0), 500.0, 10.0, 0.0, 0.0);
        let good: Vec<Point> = MarkerLayout::grid(bed(), 3, 2, 10.0).unwrap().points;
        let (c, o) = (cal(lens()), AlignOptions::default());
        let px = views(&pose, &good);
        let a = Alignment::fit(&c, &px, &good, "", &o).unwrap();
        assert!(a.rms_mm < 1e-6 && a.warnings.is_empty());
        assert_eq!(
            Alignment::fit(&c, &[px[0], px[2], px[3], px[5]], &[good[0], good[2], good[3], good[5]], "", &o).unwrap().warnings.len(),
            1
        );
        let msg = |px: &[Point], w: &[Point]| Alignment::fit(&c, px, w, "", &o).unwrap_err().to_string();
        assert!(msg(&px[..3], &good[..3]).contains("four"));
        let mut off = px.clone();
        off[1].x += 12.0;
        let m = msg(&off, &good);
        assert!(m.contains("exceeds") && m.contains("marker 2"), "{m}");
        let line: Vec<Point> = (0..5).map(|i| Point::new(i as f64 * 50.0, 100.0 + (i % 2) as f64 * 0.5)).collect();
        assert!(msg(&views(&pose, &line), &line).contains("one line"));
        let three = [Point::new(0., 0.), Point::new(100., 0.), Point::new(200., 0.), Point::new(100., 100.)];
        assert!(msg(&views(&pose, &three), &three).contains("one line"));
        let mirrored: Vec<Point> = px.iter().map(|p| Point::new(639.0 - p.x, p.y)).collect();
        assert!(Alignment::fit(&c, &mirrored, &good, "", &AlignOptions { max_rms_mm: 1e9 }).unwrap_err().to_string().contains("mirrored"));
    }
    #[test]
    fn material_height_removes_parallax() {
        let pose = Pose::looking_at(Point::new(200.0, 150.0), 500.0, 12.0, -6.0, 4.0);
        let pts = MarkerLayout::grid(bed(), 3, 3, 10.0).unwrap().points;
        let c = cal(lens());
        let a = Alignment::fit(&c, &views(&pose, &pts), &pts, "", &Default::default()).unwrap();
        // A point 18 mm above the bed, projected by hand.
        let (w, h) = (Point::new(40.0, 60.0), 18.0);
        let m = pose.matrix();
        let q: [f64; 3] = std::array::from_fn(|i| m[i][0] * w.x + m[i][1] * w.y + m[i][2] * h + pose.t[i]);
        assert!(q[2] < pose.t[2] + 200.0);
        let px = c.intrinsics.to_pixel(Point::new(q[0] / q[2], q[1] / q[2]));
        let flat = a.pixel_to_workspace(&c.intrinsics, px).unwrap();
        let raised = a.at_height(h).unwrap().pixel_to_workspace(&c.intrinsics, px).unwrap();
        assert!(flat.distance(w) > 3.0 && raised.distance(w) < 1e-4, "{flat:?} {raised:?}");
        assert!(a.at_height(600.0).is_err());
    }
    #[test]
    fn stale_or_foreign_calibration_is_refused() {
        let pose = Pose::looking_at(Point::new(200.0, 150.0), 500.0, 0.0, 0.0, 0.0);
        let pts = MarkerLayout::grid(bed(), 2, 2, 10.0).unwrap().points;
        let c = cal(lens());
        let a = Alignment::fit(&c, &views(&pose, &pts), &pts, "", &Default::default()).unwrap();
        let mut other = c.clone();
        other.camera_id = "x".into();
        let f = Frame::filled(640, 480, [9; 3]).unwrap();
        assert!(matches!(rectify(&f, &other, &a, bed(), 0.5), Err(CameraError::Mismatch(_))));
        assert!(matches!(rectify(&Frame::filled(640, 360, [9; 3]).unwrap(), &c, &a, bed(), 0.5), Err(CameraError::Mismatch(_))));
        // The same picture at half size needs no new alignment.
        let small = rectify(&Frame::filled(320, 240, [9; 3]).unwrap(), &c, &a, bed(), 0.5).unwrap();
        assert_eq!(small.pixel(100, 75), [9, 9, 9, 255]);
        assert!(rectify(&f, &c, &a, bed(), 1e6).is_err());
        // Far outside the view there is nothing to see.
        assert_eq!(rectify(&f, &c, &a, Rect::new(-5000., 0., -4900., 100.), 0.1).unwrap().pixel(0, 0)[3], 0);
    }
    #[test]
    fn head_camera_offset_and_scale() {
        let truth = HeadAlignment {
            version: 1,
            camera_id: "h".into(),
            created: String::new(),
            width: 640,
            height: 480,
            offset: Vec2::new(42.0, -7.5),
            mm_per_px: 0.05,
            rotation_deg: 1.7,
            rms_mm: 0.0,
        };
        let m = Point::new(100.0, 80.0);
        let obs: Vec<HeadObservation> = [(50., 80.), (62., 92.), (55., 95.)]
            .map(|h| {
                let head = Point::from(h);
                HeadObservation { head, pixel: truth.to_pixel(head, m), marker: m }
            })
            .into();
        let fit = HeadAlignment::fit("h", (640, 480), &obs, "", &Default::default()).unwrap();
        assert!(
            (fit.offset - truth.offset).hypot() < 1e-9
                && (fit.mm_per_px - 0.05).abs() < 1e-12
                && (fit.rotation_deg - 1.7).abs() < 1e-9
                && fit.rms_mm < 1e-9
        );
        assert_eq!(HeadAlignment::from_json(&fit.to_json().unwrap()).unwrap(), fit);
        assert!(HeadAlignment::fit("h", (640, 480), &obs[..1], "", &Default::default()).is_err());
        assert!(HeadAlignment::fit("h", (640, 480), &[obs[0], obs[0]], "", &Default::default()).is_err());
        let mut bad = obs.clone();
        bad[2].pixel.x += 90.0;
        assert!(HeadAlignment::fit("h", (640, 480), &bad, "", &Default::default()).is_err());
    }
}
