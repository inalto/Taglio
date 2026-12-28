//! Software correction of galvo field distortion from measured crosses.
//!
//! This is Taglio's own correction, applied to the geometry before it is sent. It neither reads
//! nor writes the correction files of controller vendors, and it works on top of whatever
//! correction the controller already applies.
use crate::{ProductionError, Result, from_json, invalid, to_json};
use serde::{Deserialize, Serialize};
use taglio_geometry::{PathData, Point, Rect, Vec2, warp};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CorrectionKind {
    /// Smooth surface of this total degree (1 to 5). Averages out measuring errors.
    Polynomial(u8),
    /// Bilinear interpolation between the measured points of an n x n grid. Passes through every
    /// point, including its measuring error.
    Grid,
}
/// Quality of a fit in millimetres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorrectionReport {
    pub rms_before: f64,
    pub max_before: f64,
    /// Expected error at the measured points after correction. Always near zero for
    /// [`CorrectionKind::Grid`], where it says nothing about the quality.
    pub rms_after: f64,
    pub max_after: f64,
    /// Largest disagreement between correction and distortion model anywhere in the field.
    pub inverse_error: f64,
    pub warnings: Vec<String>,
}
/// File format version 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GalvoCorrection {
    pub version: u32,
    pub kind: CorrectionKind,
    /// Area covered by the measured points.
    pub area: Rect,
    /// Polynomial coefficients (x, y) mapping a wanted position to the commanded one, or the
    /// measured displacement of every grid point, row by row from the bottom-left.
    pub data: Vec<Vec2>,
    /// The same for the distortion itself; empty for grids.
    pub forward: Vec<Vec2>,
    pub report: CorrectionReport,
}
/// Positions slightly outside the measured points may still be corrected.
const OUTSIDE: f64 = 0.15;

fn unit(area: &Rect, p: Point) -> (f64, f64) {
    ((p.x - area.center().x) / (area.width() / 2.0), (p.y - area.center().y) / (area.height() / 2.0))
}
fn terms(degree: u8, x: f64, y: f64) -> Vec<f64> {
    let d = degree as i32;
    (0..=d).flat_map(|t| (0..=t).map(move |j| x.powi(t - j) * y.powi(j))).collect()
}
fn poly(area: &Rect, degree: u8, c: &[Vec2], p: Point) -> Point {
    let (x, y) = unit(area, p);
    p + terms(degree, x, y).iter().zip(c).fold(Vec2::ZERO, |a, (t, c)| a + *c * *t)
}
/// Least-squares coefficients of the displacement `to - from`.
fn fit_poly(area: &Rect, degree: u8, from: &[Point], to: &[Point]) -> Option<Vec<Vec2>> {
    let rows: Vec<Vec<f64>> = from
        .iter()
        .map(|p| {
            let (x, y) = unit(area, *p);
            terms(degree, x, y)
        })
        .collect();
    let n = rows[0].len();
    let mut a = vec![vec![0.0; n + 2]; n];
    for (r, d) in rows.iter().zip(from.iter().zip(to).map(|(f, t)| *t - *f)) {
        for i in 0..n {
            for j in 0..n {
                a[i][j] += r[i] * r[j];
            }
            a[i][n] += r[i] * d.x;
            a[i][n + 1] += r[i] * d.y;
        }
    }
    for i in 0..n {
        let p = (i..n).max_by(|&x, &y| a[x][i].abs().total_cmp(&a[y][i].abs()))?;
        if !(a[p][i].abs() > 1e-9) {
            return None;
        }
        a.swap(i, p);
        for r in 0..n {
            if r != i {
                let f = a[r][i] / a[i][i];
                for c in i..n + 2 {
                    a[r][c] -= f * a[i][c];
                }
            }
        }
    }
    Some((0..n).map(|i| Vec2::new(a[i][n] / a[i][i], a[i][n + 1] / a[i][i])).collect())
}
/// Interpolated displacement; continues linearly outside the grid.
fn bilinear(area: &Rect, data: &[Vec2], p: Point) -> Vec2 {
    let n = (data.len() as f64).sqrt().round() as usize;
    let cell = |v: f64| {
        let v = (v + 1.0) / 2.0 * (n - 1) as f64;
        let i = v.floor().clamp(0.0, (n - 2) as f64);
        (i as usize, v - i)
    };
    let (x, y) = unit(area, p);
    let ((i, u), (j, v)) = (cell(x), cell(y));
    let at = |i: usize, j: usize| data[j * n + i];
    (at(i, j) * (1.0 - u) + at(i + 1, j) * u) * (1.0 - v) + (at(i, j + 1) * (1.0 - u) + at(i + 1, j + 1) * u) * v
}
fn stats(v: impl Iterator<Item = f64> + Clone) -> (f64, f64) {
    let n = v.clone().count().max(1) as f64;
    ((v.clone().map(|e| e * e).sum::<f64>() / n).sqrt(), v.fold(0.0, f64::max))
}
impl GalvoCorrection {
    /// Fit from commanded (`nominal`) and measured positions of the same crosses, for example
    /// from [`crate::generators::FieldTest`]. A grid correction needs a complete n x n grid, row
    /// by row from the bottom-left.
    pub fn fit(nominal: &[Point], measured: &[Point], kind: CorrectionKind) -> Result<Self> {
        if nominal.len() != measured.len() || nominal.len() < 4 {
            return invalid("enter the measured position of every point, at least four");
        }
        if !nominal.iter().chain(measured).all(|p| p.is_finite()) {
            return invalid("a position is not a number");
        }
        let b = |v: &[Point]| v.iter().fold(Rect::from_points(v[0], v[0]), |r, p| r.union_pt(*p));
        let area = b(nominal);
        if !(area.width() > 1.0 && area.height() > 1.0) {
            return invalid("the points must spread over the field");
        }
        let err = || nominal.iter().zip(measured).map(|(a, b)| a.distance(*b));
        let (rms_before, max_before) = stats(err());
        if max_before > 0.15 * area.width().max(area.height()) {
            let i = err().enumerate().fold((0, 0.0), |a, e| if e.1 > a.1 { e } else { a }).0;
            return Err(ProductionError::Rejected(format!(
                "point {} is {max_before:.1} mm away from its place, which is no lens distortion; check the order and the unit of the measurements",
                i + 1
            )));
        }
        let mut warnings = vec![];
        let (data, forward) = match kind {
            CorrectionKind::Polynomial(d) => {
                if !(1..=5).contains(&d) {
                    return invalid("the degree must be 1 to 5");
                }
                let n = (d as usize + 1) * (d as usize + 2) / 2;
                if nominal.len() < n {
                    return Err(ProductionError::Rejected(format!(
                        "degree {d} needs at least {n} points; measure more or lower the degree"
                    )));
                }
                if nominal.len() < n + 2 {
                    warnings.push("hardly more points than unknowns: measuring errors go straight into the correction".into());
                }
                // Cubic lens distortion looks like a scale error at only three positions per axis.
                let lack = || {
                    ProductionError::Rejected(format!(
                        "the points do not determine a surface of degree {d}; measure more points per row or lower the degree"
                    ))
                };
                (fit_poly(&area, d, measured, nominal).ok_or_else(lack)?, fit_poly(&area, d, nominal, measured).ok_or_else(lack)?)
            }
            CorrectionKind::Grid => {
                let n = (nominal.len() as f64).sqrt().round() as usize;
                let at = |i: usize, k: usize, lo: f64, len: f64| lo + len * i as f64 / k as f64;
                let regular = n * n == nominal.len()
                    && n >= 2
                    && nominal.iter().enumerate().all(|(i, p)| {
                        p.distance(Point::new(at(i % n, n - 1, area.x0, area.width()), at(i / n, n - 1, area.y0, area.height())))
                            < 1e-3 * area.width()
                    });
                if !regular {
                    return invalid("a grid correction needs n x n evenly spaced points, row by row from the bottom-left");
                }
                (nominal.iter().zip(measured).map(|(a, b)| *b - *a).collect(), vec![])
            }
        };
        let report = CorrectionReport { rms_before, max_before, rms_after: 0.0, max_after: 0.0, inverse_error: 0.0, warnings };
        let mut c = Self { version: 1, kind, area, data, forward, report };
        // Where would a corrected command land? The measured offset of the nearest state is known
        // only at the crosses, so correct each measured position back to its command.
        let after = || nominal.iter().zip(measured).map(|(n, m)| c.map(*m).map_or(f64::INFINITY, |p| p.distance(*n)));
        let (rms_after, max_after) = stats(after());
        let inverse_error = c.check_inverse()?;
        (c.report.rms_after, c.report.max_after, c.report.inverse_error) = (rms_after, max_after, inverse_error);
        if rms_after > 0.5 * rms_before && rms_before > 0.02 {
            c.report
                .warnings
                .push("the correction removes less than half of the error; check the measurements or use another method".into());
        }
        Ok(c)
    }
    /// Expected landing position of an uncorrected command.
    pub fn distort(&self, p: Point) -> Point {
        match self.kind {
            CorrectionKind::Polynomial(d) => poly(&self.area, d, &self.forward, p),
            CorrectionKind::Grid => p + bilinear(&self.area, &self.data, p),
        }
    }
    fn map(&self, p: Point) -> Option<Point> {
        match self.kind {
            CorrectionKind::Polynomial(d) => Some(poly(&self.area, d, &self.data, p)),
            CorrectionKind::Grid => {
                // Find the command whose displacement leads to `p`.
                let mut c = p;
                for _ in 0..60 {
                    let next = p - bilinear(&self.area, &self.data, c);
                    let step = next.distance(c);
                    c = next;
                    if step < 1e-10 {
                        return Some(c);
                    }
                }
                None
            }
        }
    }
    /// Largest distance between a wanted position and where its corrected command lands, sampled
    /// over the field. Fails if the correction folds over.
    pub fn check_inverse(&self) -> Result<f64> {
        const N: usize = 24;
        let fold =
            || ProductionError::Rejected("the correction folds over inside the field; check the measurements or use a lower degree".into());
        let at = |i: usize, j: usize| {
            Point::new(self.area.x0 + self.area.width() * i as f64 / N as f64, self.area.y0 + self.area.height() * j as f64 / N as f64)
        };
        let mut worst = 0.0f64;
        for j in 0..=N {
            for i in 0..=N {
                let p = at(i, j);
                let c = self.map(p).ok_or_else(fold)?;
                worst = worst.max(self.distort(c).distance(p));
                if i < N && j < N {
                    let (a, b) = (self.map(at(i + 1, j)).ok_or_else(fold)?, self.map(at(i, j + 1)).ok_or_else(fold)?);
                    if !((a - c).cross(b - c) > 0.0) {
                        return Err(fold());
                    }
                }
            }
        }
        Ok(worst)
    }
    fn covers(&self, r: Rect) -> bool {
        let a = self.area.inflate(self.area.width() * OUTSIDE, self.area.height() * OUTSIDE);
        r.x0 >= a.x0 && r.y0 >= a.y0 && r.x1 <= a.x1 && r.y1 <= a.y1
    }
    /// Position to command so that the beam lands on `p`.
    pub fn apply(&self, p: Point) -> Result<Point> {
        let out = || {
            ProductionError::Rejected(format!(
                "the position X {:.1} Y {:.1} lies outside the measured field; move the artwork or measure a larger field",
                p.x, p.y
            ))
        };
        if !p.is_finite() || !self.covers(Rect::from_points(p, p)) {
            return Err(out());
        }
        self.map(p).ok_or_else(out)
    }
    /// Like [`Self::apply`] for moves without the beam: outside the measured field the correction of
    /// its edge is used.
    pub fn apply_near(&self, p: Point) -> Point {
        let a = &self.area;
        let q = Point::new(p.x.clamp(a.x0, a.x1), p.y.clamp(a.y0, a.y1));
        let q = if self.covers(Rect::from_points(p, p)) { p } else { q };
        self.map(q).map_or(p, |m| p + (m - q))
    }
    /// Correct a whole path. Lines are divided into steps of at most `step` mm.
    pub fn apply_path(&self, p: &PathData, step: f64) -> Result<PathData> {
        if let Some(b) = p.bounds()
            && !self.covers(b)
        {
            return Err(ProductionError::Rejected(
                "the artwork reaches beyond the measured field; move it or measure a larger field".into(),
            ));
        }
        // `fit` and `from_json` proved that every position in the field has a solution.
        Ok(warp::map_path(p, step, |q| self.map(q).unwrap_or(q)))
    }
    pub fn to_json(&self) -> Result<String> {
        to_json(self)
    }
    pub fn from_json(s: &str) -> Result<Self> {
        let c: Self = from_json(s)?;
        let bad = |m: &str| Err(ProductionError::BadFile(m.into()));
        let n = match c.kind {
            CorrectionKind::Polynomial(d @ 1..=5) => {
                let n = (d as usize + 1) * (d as usize + 2) / 2;
                if c.forward.len() != n {
                    return bad("coefficients are missing");
                }
                n
            }
            CorrectionKind::Polynomial(_) => return bad("the degree is not supported"),
            CorrectionKind::Grid => (c.data.len() as f64).sqrt().round().max(2.0).powi(2) as usize,
        };
        if c.data.len() != n
            || !c.data.iter().chain(&c.forward).all(|v| v.is_finite())
            || !(c.area.width() > 0.0 && c.area.height() > 0.0 && c.area.is_finite())
        {
            return bad("the correction data is damaged");
        }
        c.check_inverse()?;
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generators::FieldTest;
    fn lens(p: Point) -> Point {
        // Barrel distortion, a slight turn and unequal scale around (55, 55).
        let (x, y) = ((p.x - 55.0) / 50.0, (p.y - 55.0) / 50.0);
        let r = x * x + y * y;
        p + Vec2::new(-0.9 * x * r + 0.3 * y + 0.4 * x * x, -0.7 * y * r - 0.25 * x + 0.5 * y)
    }
    fn points(n: u32) -> (Vec<Point>, Vec<Point>) {
        let p = FieldTest { points: n, ..Default::default() }.nominal().unwrap();
        let m = p.iter().map(|p| lens(*p)).collect();
        (p, m)
    }
    fn worst(c: &GalvoCorrection) -> f64 {
        (0..400)
            .map(|i| Point::new(5.0 + (i % 20) as f64 * 100.0 / 19.0, 5.0 + (i / 20) as f64 * 100.0 / 19.0))
            .map(|p| lens(c.apply(p).unwrap()).distance(p))
            .fold(0.0, f64::max)
    }
    #[test]
    fn corrections_reduce_the_error() {
        let (n, m) = points(3);
        for (kind, limit) in [(CorrectionKind::Polynomial(2), 0.8), (CorrectionKind::Grid, 0.75)] {
            let c = GalvoCorrection::fit(&n, &m, kind).unwrap();
            assert!(c.report.max_before > 1.4 && worst(&c) < limit, "{kind:?} {} {:?}", worst(&c), c.report);
        }
        let (n, m) = points(7);
        for (kind, limit) in [(CorrectionKind::Polynomial(3), 0.05), (CorrectionKind::Polynomial(5), 0.01), (CorrectionKind::Grid, 0.12)] {
            let c = GalvoCorrection::fit(&n, &m, kind).unwrap();
            assert!(
                worst(&c) < limit && c.report.rms_after < 0.03 && c.report.inverse_error < 0.05,
                "{kind:?} {} {:?}",
                worst(&c),
                c.report
            );
        }
    }
    #[test]
    fn files_and_paths() {
        let (n, m) = points(5);
        for kind in [CorrectionKind::Polynomial(3), CorrectionKind::Grid] {
            let c = GalvoCorrection::fit(&n, &m, kind).unwrap();
            assert_eq!(GalvoCorrection::from_json(&c.to_json().unwrap()).unwrap(), c);
            let art = PathData::rect(Rect::new(10., 10., 100., 100.), 0.0);
            let out = c.apply_path(&art, 1.0).unwrap();
            assert!(out.flatten(0.01)[0].pts.iter().all(|p| {
                let q = lens(*p);
                [q.x - 10., q.y - 10., 100. - q.x, 100. - q.y].iter().any(|d| d.abs() < 0.15)
            }));
            assert!(
                c.apply_path(&PathData::rect(Rect::new(10., 10., 200., 100.), 0.0), 1.0).is_err()
                    && c.apply(Point::new(-30.0, 0.0)).is_err()
            );
            let mut broken = c.clone();
            broken.data.pop();
            assert!(GalvoCorrection::from_json(&broken.to_json().unwrap()).is_err());
        }
        assert!(GalvoCorrection::from_json("{\"version\":3}").is_err());
    }
    #[test]
    fn unusable_measurements() {
        let (n, m) = points(3);
        let fit = |n: &[Point], m: &[Point], k| GalvoCorrection::fit(n, m, k).unwrap_err().to_string();
        assert!(fit(&n, &m[..8], CorrectionKind::Grid).contains("every point"));
        let mut swapped = m.clone();
        swapped.swap(0, 8);
        assert!(fit(&n, &swapped, CorrectionKind::Grid).contains("order"));
        assert!(fit(&n, &m, CorrectionKind::Polynomial(3)).contains("at least 10"));
        assert!(fit(&n[..8], &m[..8], CorrectionKind::Grid).contains("n x n"));
        let (n, m) = points(5);
        assert!(fit(&n, &m, CorrectionKind::Polynomial(5)).contains("do not determine"));
    }
}
