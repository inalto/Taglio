//! Lens calibration from several pictures of a flat pattern.
use crate::linalg::{Normal, levenberg};
use crate::model::project;
use crate::{CameraError, Frame, Intrinsics, LensModel, PatternSpec, Pose, Result, from_json, to_json};
use serde::{Deserialize, Serialize};
use taglio_geometry::warp::{Homography, solve};
use taglio_geometry::{Point, Vec2};

/// The pattern as seen in one picture.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub label: String,
    pub image: Vec<Point>,
    /// Matching points of the flat pattern in millimetres.
    pub board: Vec<Point>,
}
impl View {
    /// Detect the pattern in a picture.
    pub fn detect(label: impl Into<String>, frame: &Frame, spec: &PatternSpec) -> Result<Self> {
        Ok(Self { label: label.into(), image: crate::detect_pattern(frame, spec)?, board: spec.points() })
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct CalibrationOptions {
    pub model: LensModel,
    /// At least this many good views must remain; never less than 3.
    pub min_views: usize,
    /// A view is dropped if its error exceeds this many times the median error ...
    pub outlier_factor: f64,
    /// ... and this many pixels.
    pub outlier_floor_px: f64,
    /// Directions of the pattern must differ by at least this angle, otherwise the focal length
    /// cannot be told from the distance.
    pub min_tilt_deg: f64,
    /// Refuse results worse than this.
    pub max_rms_px: f64,
    /// Disc radius for circle grids: removes the small shift between the centre of a disc and the
    /// centre of its picture. See [`PatternSpec::disc_radius`].
    pub disc_radius: Option<f64>,
}
impl Default for CalibrationOptions {
    fn default() -> Self {
        Self {
            model: LensModel::Standard,
            min_views: 5,
            outlier_factor: 2.5,
            outlier_floor_px: 0.4,
            min_tilt_deg: 12.0,
            max_rms_px: 2.0,
            disc_radius: None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewReport {
    pub label: String,
    /// Reprojection error; for rejected views the value that led to the rejection.
    pub rms_px: f64,
    pub used: bool,
    pub pose: Pose,
}
/// Lens calibration of one camera at one resolution. File format version 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Calibration {
    pub version: u32,
    /// [`crate::CameraInfo::id`] of the calibrated camera.
    pub camera_id: String,
    pub width: u32,
    pub height: u32,
    /// ISO 8601 date given by the caller.
    pub created: String,
    pub intrinsics: Intrinsics,
    /// Root mean square reprojection error over all used views, in pixels.
    pub rms_px: f64,
    pub views: Vec<ViewReport>,
    #[serde(default)]
    pub warnings: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Validity {
    Valid,
    /// Same shape of picture at another size: use [`Calibration::rescaled`].
    NeedsRescale,
    /// Usable, but older than the limit.
    Stale {
        days: i64,
    },
    WrongCamera,
    WrongResolution,
}

fn residual(k: &Intrinsics, p: &Pose, v: &View, out: &mut Vec<Vec2>) -> Option<()> {
    let m = p.matrix();
    for (b, i) in v.board.iter().zip(&v.image) {
        out.push(k.to_pixel(project(&m, p.t, *b)?) - *i);
    }
    Some(())
}
fn rms_of(k: &Intrinsics, p: &Pose, v: &View) -> Option<f64> {
    let mut r = vec![];
    residual(k, p, v, &mut r)?;
    Some((r.iter().map(|e| e.hypot2()).sum::<f64>() / r.len() as f64).sqrt())
}
fn dims(m: LensModel) -> usize {
    if m == LensModel::Standard { 9 } else { 8 }
}
fn unpack(p: &[f64], model: LensModel, i: usize) -> Pose {
    let o = dims(model) + i * 6;
    Pose { r: [p[o], p[o + 1], p[o + 2]], t: [p[o + 3], p[o + 4], p[o + 5]] }
}
fn lens_of(p: &[f64], model: LensModel) -> Option<Intrinsics> {
    let mut d = [0.0; 5];
    let n = dims(model) - 4;
    d[..n].copy_from_slice(&p[4..4 + n]);
    let k = Intrinsics { model, fx: p[0], fy: p[1], cx: p[2], cy: p[3], d };
    k.is_sane().then_some(k)
}
/// Refine lens and poses together by minimising the reprojection error.
fn bundle(k: &mut Intrinsics, poses: &mut [Pose], views: &[&View], iterations: usize) -> Option<f64> {
    let (model, nk) = (k.model, dims(k.model));
    let n = nk + poses.len() * 6;
    let mut p = vec![k.fx, k.fy, k.cx, k.cy];
    p.extend(&k.d[..nk - 4]);
    poses.iter().for_each(|q| p.extend(q.r.iter().chain(&q.t)));
    let cost = |p: &[f64]| {
        let k = lens_of(p, model)?;
        let mut r = vec![];
        for (i, v) in views.iter().enumerate() {
            residual(&k, &unpack(p, model, i), v, &mut r)?;
        }
        Some(r.iter().map(|e| e.hypot2()).sum::<f64>()).filter(|c| c.is_finite())
    };
    let linearise = |p: &[f64]| {
        let mut o = Normal { jtj: vec![0.0; n * n], jtr: vec![0.0; n], cost: 0.0 };
        for (i, v) in views.iter().enumerate() {
            let idx: Vec<usize> = (0..nk).chain(nk + i * 6..nk + i * 6 + 6).collect();
            let eval = |q: &[f64]| {
                let mut r = Vec::with_capacity(v.board.len());
                residual(&lens_of(q, model)?, &unpack(q, model, i), v, &mut r)?;
                Some(r)
            };
            let r = eval(p)?;
            let mut cols = Vec::with_capacity(idx.len());
            for &c in &idx {
                let h = (p[c].abs() * 1e-6).max(1e-7);
                let mut q = p.to_vec();
                q[c] = p[c] + h;
                let a = eval(&q)?;
                q[c] = p[c] - h;
                let b = eval(&q)?;
                cols.push(a.iter().zip(&b).map(|(a, b)| (*a - *b) / (2.0 * h)).collect::<Vec<Vec2>>());
            }
            o.cost += r.iter().map(|e| e.hypot2()).sum::<f64>();
            for (a, &ia) in idx.iter().enumerate() {
                o.jtr[ia] += cols[a].iter().zip(&r).map(|(j, r)| j.dot(*r)).sum::<f64>();
                for (b, &ib) in idx.iter().enumerate() {
                    o.jtj[ia * n + ib] += cols[a].iter().zip(&cols[b]).map(|(x, y)| x.dot(*y)).sum::<f64>();
                }
            }
        }
        Some(o)
    };
    let c = levenberg(&mut p, iterations, linearise, cost)?;
    *k = lens_of(&p, model)?;
    poses.iter_mut().enumerate().for_each(|(i, q)| *q = unpack(&p, model, i));
    let count: usize = views.iter().map(|v| v.board.len()).sum();
    Some((c / count as f64).sqrt())
}
/// Closed-form focal length after Zhang, with the principal point in the middle and square axes:
/// for each view the images h1, h2 of the board axes satisfy h1·W·h2 = 0 and h1·W·h1 = h2·W·h2 with
/// W = diag(1/fx², 1/fy², 1).
fn closed_form(views: &[&View], c: Point) -> Option<(f64, f64)> {
    let mut m = [[0.0; 3]; 2];
    for v in views {
        let img: Vec<Point> = v.image.iter().map(|p| (*p - c).to_point()).collect();
        let h = Homography::fit(&v.board, &img).ok()?.0;
        let s = 1.0 / (h[0].hypot(h[3])).max(1e-12);
        let (a, b) = ([h[0] * s, h[3] * s, h[6] * s], [h[1] * s, h[4] * s, h[7] * s]);
        for (row, r) in [
            ([a[0] * b[0], a[1] * b[1]], -a[2] * b[2]),
            ([a[0] * a[0] - b[0] * b[0], a[1] * a[1] - b[1] * b[1]], b[2] * b[2] - a[2] * a[2]),
        ] {
            for i in 0..2 {
                m[i][0] += row[i] * row[0];
                m[i][1] += row[i] * row[1];
                m[i][2] += row[i] * r;
            }
        }
    }
    let [x, y] = solve(m)?;
    (x > 0.0 && y > 0.0).then(|| (1.0 / x.sqrt(), 1.0 / y.sqrt()))
}
fn start_poses(k: &Intrinsics, views: &[&View]) -> Option<Vec<Pose>> {
    views
        .iter()
        .map(|v| {
            let pairs: Vec<(Point, Point)> = v.board.iter().zip(&v.image).filter_map(|(b, i)| Some((*b, k.undistort(*i)?))).collect();
            let (b, i): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
            let p = Pose::from_homography(&Homography::fit(&b, &i).ok()?)?;
            rms_of(k, &p, v).filter(|e| e.is_finite())?;
            Some(p)
        })
        .collect()
}
fn solve_views(model: LensModel, w: u32, h: u32, views: &[&View]) -> Option<(Intrinsics, Vec<Pose>)> {
    let base = Intrinsics { model, ..Intrinsics::ideal(w, h, 1.0) };
    let size = w.max(h) as f64;
    let mut starts: Vec<(f64, f64)> = match model {
        LensModel::Standard => [0.6, 0.9, 1.4, 2.5].map(|f| (f * size, f * size)).to_vec(),
        LensModel::Fisheye => [0.22, 0.3, 0.4, 0.55, 0.8].map(|f| (f * size, f * size)).to_vec(),
    };
    if model == LensModel::Standard
        && let Some(f) = closed_form(views, Point::new(base.cx, base.cy))
            .filter(|f| f.0 > 0.2 * size && f.0 < 20.0 * size && (0.5..2.0).contains(&(f.0 / f.1)))
    {
        starts.insert(0, f);
    }
    // A few steps from every start, then finish the most promising one.
    let mut best: Option<(f64, Intrinsics, Vec<Pose>)> = None;
    for (fx, fy) in starts {
        let mut k = Intrinsics { fx, fy, ..base };
        let Some(mut poses) = start_poses(&k, views) else { continue };
        if let Some(e) = bundle(&mut k, &mut poses, views, 12)
            && best.as_ref().is_none_or(|b| e < b.0)
        {
            best = Some((e, k, poses));
            if e < 0.5 {
                break;
            }
        }
    }
    let (_, mut k, mut poses) = best?;
    bundle(&mut k, &mut poses, views, 100)?;
    Some((k, poses))
}
/// Move the measured disc centres to where the true centres appear.
fn correct_discs(k: &Intrinsics, pose: &Pose, original: &View, radius: f64) -> View {
    let mut v = original.clone();
    for (i, b) in v.image.iter_mut().zip(&original.board) {
        let ring: Option<Vec<Point>> = (0..48)
            .map(|j| {
                let a = j as f64 / 48.0 * std::f64::consts::TAU;
                pose.project(*b + Vec2::from_angle(a) * radius).map(|p| k.to_pixel(p))
            })
            .collect();
        let (Some(ring), Some(c)) = (ring, pose.project(*b).map(|p| k.to_pixel(p))) else { continue };
        let (mut area, mut m) = (0.0, Vec2::ZERO);
        for j in 0..ring.len() {
            let (p, q) = (ring[j] - c, ring[(j + 1) % ring.len()] - c);
            let x = p.cross(q);
            area += x;
            m += (p + q) * x / 3.0;
        }
        if area.abs() > 1e-6 {
            *i -= m / area;
        }
    }
    v
}

/// Calibrate a lens. `created` is stored as given; pass the current date in ISO 8601.
pub fn calibrate(camera_id: &str, width: u32, height: u32, created: &str, views: &[View], o: &CalibrationOptions) -> Result<Calibration> {
    let fail = |m: String| Err(CameraError::Calibration(m));
    let need = o.min_views.max(3);
    if views.len() < need {
        return fail(format!(
            "{} pictures with a visible pattern are not enough; take at least {need}, tilting the pattern differently each time",
            views.len()
        ));
    }
    let area = |p: &Point| p.x >= -1.0 && p.y >= -1.0 && p.x <= width as f64 && p.y <= height as f64;
    for v in views {
        if v.image.len() != v.board.len() || v.board.len() < 6 || !v.board.iter().all(|p| p.is_finite()) {
            return fail(format!("picture '{}' needs at least 6 matching points", v.label));
        }
        if !v.image.iter().all(area) {
            return fail(format!("picture '{}' was taken at another resolution than {width} x {height}", v.label));
        }
        if Homography::fit(&v.board, &v.image).is_err() || Homography::fit(&v.image, &v.board).is_err() {
            return fail(format!("the points of picture '{}' lie on one line", v.label));
        }
    }
    let mut used: Vec<usize> = (0..views.len()).collect();
    let mut dropped: Vec<(usize, f64, Pose)> = vec![];
    let (k, poses, errors) = loop {
        let now: Vec<&View> = used.iter().map(|&i| &views[i]).collect();
        let Some((mut k, mut poses)) = solve_views(o.model, width, height, &now) else {
            return fail("no lens explains these pictures; check the pattern size and the lens type (standard or fisheye)".into());
        };
        let mut fixed: Vec<View> = vec![];
        if let Some(r) = o.disc_radius {
            for _ in 0..2 {
                fixed = now.iter().zip(&poses).map(|(v, p)| correct_discs(&k, p, v, r)).collect();
                let refs: Vec<&View> = fixed.iter().collect();
                if bundle(&mut k, &mut poses, &refs, 30).is_none() {
                    return fail("the disc radius does not fit the pictures".into());
                }
            }
        }
        let e: Vec<f64> = (0..now.len()).map(|i| rms_of(&k, &poses[i], fixed.get(i).unwrap_or(now[i])).unwrap_or(f64::INFINITY)).collect();
        let mut sorted = e.clone();
        sorted.sort_by(f64::total_cmp);
        let median = sorted[(sorted.len() - 1) / 2];
        let worst = (0..e.len()).fold(0, |a, b| if e[b] > e[a] { b } else { a });
        if e[worst] > (o.outlier_factor * median).max(o.outlier_floor_px) {
            // One at a time: a single bad picture disturbs the error of all others.
            dropped.push((used[worst], e[worst], poses[worst]));
            used.remove(worst);
            if used.len() < need {
                return fail(format!(
                    "only {} usable pictures remain after removing bad ones; take sharper pictures of a flat pattern",
                    used.len()
                ));
            }
            continue;
        }
        break (k, poses, e);
    };
    let normals: Vec<[f64; 3]> = poses.iter().map(|p| p.matrix()).map(|m| [m[0][2], m[1][2], m[2][2]]).collect();
    let tilt = normals
        .iter()
        .flat_map(|a| normals.iter().map(move |b| (0..3).map(|i| a[i] * b[i]).sum::<f64>().clamp(-1.0, 1.0).acos()))
        .fold(0.0, f64::max)
        .to_degrees();
    if tilt < o.min_tilt_deg {
        return fail(format!(
            "the pattern was held almost the same way in all pictures (directions differ by {tilt:.0} degrees); tilt it by 20 to 40 degrees in different directions"
        ));
    }
    let count: usize = used.iter().map(|&i| views[i].board.len()).sum();
    let sum: f64 = errors.iter().zip(&used).map(|(e, &i)| e * e * views[i].board.len() as f64).sum();
    let rms = (sum / count as f64).sqrt();
    if !(rms <= o.max_rms_px) {
        return fail(format!(
            "the error of {rms:.2} pixels is too high (limit {:.2}); use a flat, sharp pattern and check the lens type",
            o.max_rms_px
        ));
    }
    if (0..used.len()).any(|i| views[used[i]].image.iter().any(|p| k.undistort(*p).is_none())) {
        return fail("the fitted lens folds over inside the picture; add pictures near the edges or choose the other lens type".into());
    }
    let mut warnings = vec![];
    // Which cells of a 4 x 4 raster contain pattern points?
    let mut cells = [false; 16];
    for p in used.iter().flat_map(|&i| &views[i].image) {
        let c = |v: f64, n: u32| ((v / n as f64 * 4.0) as i64).clamp(0, 3) as usize;
        cells[c(p.y, height) * 4 + c(p.x, width)] = true;
    }
    let covered = cells.iter().filter(|c| **c).count();
    if covered < 12 {
        warnings.push(format!(
            "the pattern covered only {} % of the picture; correction near the edges is uncertain. Add pictures there",
            covered * 100 / 16
        ));
    }
    if (k.fx / k.fy - 1.0).abs() > 0.05 {
        warnings
            .push("horizontal and vertical scale differ by more than 5 %; check that the pattern was printed without stretching".into());
    }
    if rms > 1.0 {
        warnings.push(format!("the error of {rms:.2} pixels is high; expect visible misalignment"));
    }
    let mut reports: Vec<(usize, ViewReport)> = used
        .iter()
        .zip(errors.iter().zip(&poses))
        .map(|(&i, (e, p))| (i, ViewReport { label: views[i].label.clone(), rms_px: *e, used: true, pose: *p }))
        .collect();
    // A value that JSON can carry, even for a view the lens could not explain at all.
    reports.extend(
        dropped.into_iter().map(|(i, e, p)| (i, ViewReport { label: views[i].label.clone(), rms_px: e.min(1e6), used: false, pose: p })),
    );
    reports.sort_by_key(|r| r.0);
    Ok(Calibration {
        version: 1,
        camera_id: camera_id.into(),
        width,
        height,
        created: created.into(),
        intrinsics: k,
        rms_px: rms,
        views: reports.into_iter().map(|r| r.1).collect(),
        warnings,
    })
}

/// Days since 1970-01-01 of the date at the start of an ISO 8601 text.
fn day_number(s: &str) -> Option<i64> {
    let mut it = s.get(..10)?.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (it.next()??, it.next()??, it.next()??);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Years start in March so that the leap day comes last.
    let y = if m <= 2 { y - 1 } else { y };
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    Some(era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468)
}
fn same_shape(a: (u32, u32), b: (u32, u32)) -> bool {
    let (x, y) = (b.0 as f64 / a.0 as f64, b.1 as f64 / a.1 as f64);
    (x / y - 1.0).abs() < 0.01
}
impl Calibration {
    /// Is this calibration usable for the given camera now? `today` is an ISO 8601 date;
    /// `max_age_days` of `None` never expires.
    pub fn check(&self, camera_id: &str, size: (u32, u32), today: &str, max_age_days: Option<i64>) -> Validity {
        if self.camera_id != camera_id {
            return Validity::WrongCamera;
        }
        if size != (self.width, self.height) {
            return if size.0 > 0 && size.1 > 0 && same_shape((self.width, self.height), size) {
                Validity::NeedsRescale
            } else {
                Validity::WrongResolution
            };
        }
        if let Some(max) = max_age_days {
            // An unreadable date counts as too old.
            let days = day_number(today).zip(day_number(&self.created)).map_or(i64::MAX, |(a, b)| a - b);
            if days > max {
                return Validity::Stale { days };
            }
        }
        Validity::Valid
    }
    /// Convert to another resolution of the same picture. Refused when the proportions differ,
    /// because the camera then crops its sensor in an unknown way.
    pub fn rescaled(&self, width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0 || !same_shape((self.width, self.height), (width, height)) {
            return Err(CameraError::Mismatch(format!(
                "it was made at {} x {} and cannot be converted to {width} x {height}; calibrate again at that resolution",
                self.width, self.height
            )));
        }
        let (sx, sy) = (width as f64 / self.width as f64, height as f64 / self.height as f64);
        Ok(Self { width, height, intrinsics: self.intrinsics.scaled(sx, sy), ..self.clone() })
    }
    pub fn to_json(&self) -> Result<String> {
        to_json(self)
    }
    pub fn from_json(s: &str) -> Result<Self> {
        let c: Self = from_json(s, "camera calibration")?;
        if !c.intrinsics.is_sane() || c.width == 0 || c.height == 0 {
            return Err(CameraError::Invalid("the camera calibration file contains impossible values".into()));
        }
        Ok(c)
    }
}

/// Precomputed lens correction for a stream of pictures.
#[derive(Debug, Clone)]
pub struct UndistortMap {
    source: (u32, u32),
    pub width: u32,
    pub height: u32,
    /// Distortion-free lens of the corrected picture.
    pub lens: Intrinsics,
    map: Vec<(f32, f32)>,
}
impl UndistortMap {
    /// `zoom` scales the focal length of the result: 1 keeps the centre at its size, smaller
    /// values show more of the edges.
    pub fn new(c: &Calibration, width: u32, height: u32, zoom: f64) -> Result<Self> {
        if width == 0 || height == 0 || width as u64 * height as u64 > crate::frame::MAX_PIXELS || !(zoom > 0.01 && zoom < 100.0) {
            return Err(CameraError::Invalid("size or zoom of the corrected picture".into()));
        }
        let f = c.intrinsics.fx * width as f64 / c.width as f64 * zoom;
        let lens = Intrinsics::ideal(width, height, f);
        let map = (0..height)
            .flat_map(|y| (0..width).map(move |x| Point::new((x as f64 - lens.cx) / f, (y as f64 - lens.cy) / f)))
            .map(|p| if c.intrinsics.is_valid_at(p) { c.intrinsics.to_pixel(p) } else { Point::new(-1e6, -1e6) })
            .map(|p| (p.x as f32, p.y as f32))
            .collect();
        Ok(Self { source: (c.width, c.height), width, height, lens, map })
    }
    /// Areas outside the original picture become black.
    pub fn apply(&self, f: &Frame) -> Result<Frame> {
        if f.size() != self.source {
            return Err(CameraError::Mismatch(format!(
                "the picture has {} x {} pixels instead of {} x {}",
                f.width, f.height, self.source.0, self.source.1
            )));
        }
        let rgb = self.map.iter().flat_map(|&(x, y)| f.sample(x as f64, y as f64).unwrap_or_default().map(|v| v.round() as u8)).collect();
        Frame::new(self.width, self.height, rgb)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::source::pattern_scene;
    use crate::{CameraSource, PatternKind, SyntheticCamera};
    pub(crate) fn shots(spec: PatternSpec, lens: Intrinsics, dist: f64, n: usize) -> Vec<View> {
        let c = spec.bounds().center();
        let mut cam =
            SyntheticCamera::new("t", 640, 480, lens, Pose::looking_at(c, dist, 0.0, 0.0, 0.0), pattern_scene(spec, Point::ZERO)).unwrap();
        cam.noise = 4.0;
        cam.open("simulator:t").unwrap();
        let tilts = [
            (0., 0., 0.),
            (28., 5., 10.),
            (-25., 10., -8.),
            (6., 30., 5.),
            (-5., -30., 0.),
            (20., -20., 90.),
            (-22., 22., 45.),
            (32., 0., -30.),
        ];
        (0..n)
            .map(|i| {
                let (a, b, s) = tilts[i];
                let shift = Point::new(c.x + [0., 18., -18., 15.][i % 4], c.y + [0., 8., -8.][i % 3]);
                cam.pose = Pose::looking_at(shift, dist * (1.0 + 0.05 * (i % 3) as f64), a, b, s);
                View::detect(format!("shot {i}"), &cam.grab().unwrap(), &spec).unwrap_or_else(|e| panic!("shot {i}: {e}"))
            })
            .collect()
    }
    fn close(k: &Intrinsics, t: &Intrinsics) {
        assert!((k.fx / t.fx - 1.0).abs() < 0.01 && (k.fy / t.fy - 1.0).abs() < 0.01, "{k:?}");
        assert!((k.cx - t.cx).abs() < 4.0 && (k.cy - t.cy).abs() < 4.0, "{k:?}");
        // The whole mapping matters more than single coefficients. Compare where the pattern was seen.
        for (x, y) in [(170.0, 130.0), (320.0, 90.0), (470.0, 340.0)] {
            let p = Point::new(x, y);
            let q = k.undistort(p).unwrap();
            assert!(t.to_pixel(q).distance(p) < 0.5, "{:?} at {p:?} {k:?}", t.to_pixel(q));
        }
    }
    #[test]
    fn standard_lens_is_recovered() {
        let truth =
            Intrinsics { fx: 530.0, fy: 527.0, cx: 326.0, cy: 236.0, d: [-0.21, 0.06, 0.0006, -0.0004, 0.0], model: LensModel::Standard };
        for kind in [PatternKind::Chessboard, PatternKind::CircleGrid] {
            let spec = PatternSpec { kind, cols: 9, rows: 6, pitch: 15.0 };
            let o = CalibrationOptions { disc_radius: spec.disc_radius(), ..Default::default() };
            let c = calibrate("cam", 640, 480, "2025-01-01", &shots(spec, truth, 215.0, 8), &o).unwrap();
            assert!(c.rms_px < 0.3, "{}", c.rms_px);
            assert!(c.views.iter().all(|v| v.used && v.rms_px < 0.4));
            close(&c.intrinsics, &truth);
        }
    }
    #[test]
    fn fisheye_lens_is_recovered() {
        let truth =
            Intrinsics { fx: 240.0, fy: 240.0, cx: 316.0, cy: 243.0, d: [0.025, -0.008, 0.001, 0.0, 0.0], model: LensModel::Fisheye };
        let spec = PatternSpec { cols: 8, rows: 6, pitch: 15.0, ..Default::default() };
        let o = CalibrationOptions { model: LensModel::Fisheye, ..Default::default() };
        let c = calibrate("cam", 640, 480, "2025-01-01", &shots(spec, truth, 80.0, 8), &o).unwrap();
        assert!(c.rms_px < 0.3, "{}", c.rms_px);
        close(&c.intrinsics, &truth);
    }
    /// Exact projections without rendering.
    fn exact(lens: &Intrinsics, tilts: &[(f64, f64)]) -> Vec<View> {
        let board = PatternSpec::default().points();
        let c = Point::new(60.0, 37.5);
        tilts
            .iter()
            .enumerate()
            .map(|(i, &(a, b))| {
                let p = Pose::looking_at(c, 230.0 + i as f64, a, b, 0.0);
                View {
                    label: i.to_string(),
                    image: board.iter().map(|q| lens.to_pixel(p.project(*q).unwrap())).collect(),
                    board: board.clone(),
                }
            })
            .collect()
    }
    const TILTS: [(f64, f64); 7] = [(0., 0.), (25., 0.), (-25., 5.), (0., 25.), (3., -28.), (20., 20.), (-18., -20.)];
    #[test]
    fn bad_views_are_dropped_and_poor_sets_refused() {
        let lens = Intrinsics { d: [-0.1, 0.02, 0.0, 0.0, 0.0], ..Intrinsics::ideal(640, 480, 600.0) };
        let mut v = exact(&lens, &TILTS);
        for (i, p) in v[2].image.iter_mut().enumerate() {
            p.x += (i % 5) as f64 * 3.0 - 6.0;
        }
        let o = CalibrationOptions::default();
        let c = calibrate("cam", 640, 480, "2025-01-01", &v, &o).unwrap();
        assert!(!c.views[2].used && c.views.iter().filter(|v| v.used).count() == 6);
        assert!((c.intrinsics.fx - 600.0).abs() < 0.1 && c.rms_px < 1e-3, "{c:?}");
        let msg = |v: &[View]| calibrate("cam", 640, 480, "", v, &o).unwrap_err().to_string();
        assert!(msg(&v[..4]).contains("not enough"));
        assert!(msg(&v[..5]).contains("remain"));
        assert!(msg(&exact(&lens, &[(1., 0.), (0., 0.), (2., 1.), (0., 2.), (1., 1.)])).contains("same way"));
        let mut line = exact(&lens, &TILTS);
        line[0].image = (0..54).map(|i| Point::new(i as f64, i as f64)).collect();
        assert!(msg(&line).contains("one line"));
    }
    #[test]
    fn persistence_age_and_scaling() {
        let lens = Intrinsics::ideal(640, 480, 600.0);
        let c = calibrate("cam", 640, 480, "2024-02-28T10:00:00", &exact(&lens, &TILTS), &Default::default()).unwrap();
        assert_eq!(Calibration::from_json(&c.to_json().unwrap()).unwrap(), c);
        assert!(Calibration::from_json("{}").is_err() && Calibration::from_json("[").is_err());
        assert!(matches!(
            Calibration::from_json(&c.to_json().unwrap().replacen("\"version\": 1", "\"version\": 2", 1)),
            Err(CameraError::Unsupported(_))
        ));
        let s = (640, 480);
        assert_eq!(c.check("cam", s, "2024-03-01", Some(2)), Validity::Valid);
        assert_eq!(c.check("cam", s, "2024-03-02", Some(2)), Validity::Stale { days: 3 });
        assert_eq!(c.check("cam", s, "2031-01-01", None), Validity::Valid);
        assert_eq!(c.check("other", s, "2024-03-01", None), Validity::WrongCamera);
        assert_eq!(c.check("cam", (1280, 960), "2024-03-01", None), Validity::NeedsRescale);
        assert_eq!(c.check("cam", (1280, 720), "2024-03-01", None), Validity::WrongResolution);
        let big = c.rescaled(1280, 960).unwrap();
        let p = Point::new(0.2, -0.1);
        let (a, b) = (c.intrinsics.to_pixel(p), big.intrinsics.to_pixel(p));
        assert!(((a.x + 0.5) * 2.0 - 0.5 - b.x).abs() < 1e-9 && ((a.y + 0.5) * 2.0 - 0.5 - b.y).abs() < 1e-9);
        assert!(c.rescaled(1280, 720).is_err());
        assert_eq!(day_number("1970-01-01"), Some(0));
        assert_eq!(day_number("2000-03-01"), Some(11017));
    }
    #[test]
    fn undistorted_pictures_have_straight_lines() {
        let spec = PatternSpec::default();
        let lens = Intrinsics { d: [-0.25, 0.06, 0.0, 0.0, 0.0], ..Intrinsics::ideal(640, 480, 520.0) };
        let mut cam = SyntheticCamera::new(
            "t",
            640,
            480,
            lens,
            Pose::looking_at(spec.bounds().center(), 200.0, 0.0, 0.0, 0.0),
            pattern_scene(spec, Point::ZERO),
        )
        .unwrap();
        cam.open("simulator:t").unwrap();
        let mut c = calibrate("simulator:t", 640, 480, "", &exact(&lens, &TILTS), &Default::default()).unwrap();
        c.intrinsics = lens;
        let map = UndistortMap::new(&c, 640, 480, 1.0).unwrap();
        let bend = |f: &Frame| {
            let p = detect_top_row(f, &spec);
            let (a, b) = (p[0], p[8]);
            p.iter().map(|q| ((b - a).cross(*q - a) / (b - a).hypot()).abs()).fold(0.0, f64::max)
        };
        let raw = cam.grab().unwrap();
        let (before, after) = (bend(&raw), bend(&map.apply(&raw).unwrap()));
        assert!(before > 1.5 && after < 0.3, "{before} {after}");
        assert!(map.apply(&Frame::filled(64, 48, [0; 3]).unwrap()).is_err());
    }
    fn detect_top_row(f: &Frame, s: &PatternSpec) -> Vec<Point> {
        crate::detect_pattern(f, s).unwrap()[45..].to_vec()
    }
}
