//! Calibration targets, both as artwork to engrave or print and as known points.
use crate::{CameraError, Result};
use serde::{Deserialize, Serialize};
use taglio_geometry::{PathData, Point, Rect};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PatternKind {
    #[default]
    Chessboard,
    /// Rows and columns of filled discs.
    CircleGrid,
}
/// A flat target with its lower-left feature at the origin of its own coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PatternSpec {
    pub kind: PatternKind,
    /// Features per row: *inner* corners of the chessboard (squares - 1), or discs.
    pub cols: u32,
    pub rows: u32,
    /// Distance between neighbouring features in millimetres.
    pub pitch: f64,
}
impl Default for PatternSpec {
    fn default() -> Self {
        Self { kind: PatternKind::Chessboard, cols: 9, rows: 6, pitch: 15.0 }
    }
}
impl PatternSpec {
    pub fn validate(&self) -> Result<()> {
        if !(3..=60).contains(&self.cols) || !(3..=60).contains(&self.rows) {
            return Err(CameraError::Invalid("the pattern needs 3 to 60 features in each direction".into()));
        }
        if !(self.pitch >= 0.5 && self.pitch <= 500.0) {
            return Err(CameraError::Invalid("the pattern pitch must be 0.5 to 500 mm".into()));
        }
        Ok(())
    }
    pub fn count(&self) -> usize {
        self.cols as usize * self.rows as usize
    }
    /// Known feature positions, row by row from the bottom.
    pub fn points(&self) -> Vec<Point> {
        (0..self.rows).flat_map(|r| (0..self.cols).map(move |c| Point::new(c as f64 * self.pitch, r as f64 * self.pitch))).collect()
    }
    pub fn disc_radius(&self) -> Option<f64> {
        (self.kind == PatternKind::CircleGrid).then_some(self.pitch * 0.25)
    }
    /// Area covered by the artwork. Keep at least one more pitch blank around it.
    pub fn bounds(&self) -> Rect {
        let m = if self.kind == PatternKind::Chessboard { self.pitch } else { self.pitch * 0.25 };
        Rect::new(-m, -m, (self.cols - 1) as f64 * self.pitch + m, (self.rows - 1) as f64 * self.pitch + m)
    }
    /// Closed shapes to fill: dark squares or discs.
    pub fn artwork(&self) -> Result<PathData> {
        self.validate()?;
        let mut out = PathData::default();
        if let Some(r) = self.disc_radius() {
            for p in self.points() {
                out.contours.extend(PathData::ellipse(p, r, r).contours);
            }
        } else {
            for r in 0..=self.rows {
                for c in (r % 2..=self.cols).step_by(2) {
                    let (x, y) = ((c as f64 - 1.0) * self.pitch, (r as f64 - 1.0) * self.pitch);
                    out.contours.extend(PathData::rect(Rect::new(x, y, x + self.pitch, y + self.pitch), 0.0).contours);
                }
            }
        }
        Ok(out)
    }
    /// Whether a point of the pattern plane is dark.
    pub fn is_dark(&self, p: Point) -> bool {
        if let Some(r) = self.disc_radius() {
            let n = |v: f64, m: u32| (v / self.pitch).round().clamp(0.0, (m - 1) as f64) * self.pitch;
            return p.distance(Point::new(n(p.x, self.cols), n(p.y, self.rows))) <= r;
        }
        let (c, r) = ((p.x / self.pitch).floor() + 1.0, (p.y / self.pitch).floor() + 1.0);
        c >= 0.0 && r >= 0.0 && c <= self.cols as f64 && r <= self.rows as f64 && (c as i64 + r as i64) % 2 == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn artwork_matches_the_darkness_function() {
        for kind in [PatternKind::Chessboard, PatternKind::CircleGrid] {
            let s = PatternSpec { kind, cols: 5, rows: 4, pitch: 10.0 };
            let art = s.artwork().unwrap();
            let b = art.bounds().unwrap();
            assert!((b.width() - s.bounds().width()).abs() < 1e-6 && (b.height() - s.bounds().height()).abs() < 1e-6);
            for i in 0..400 {
                let p = Point::new(-14.3 + (i % 20) as f64 * 3.7, -13.1 + (i / 20) as f64 * 3.1);
                assert_eq!(art.contains(p, 0.01), s.is_dark(p), "{kind:?} {p:?}");
            }
            assert_eq!(s.points().len(), 20);
        }
        assert!(PatternSpec { cols: 2, ..Default::default() }.artwork().is_err());
    }
}
