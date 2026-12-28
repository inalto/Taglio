//! Joining pictures of a head-mounted camera into one map of the material.
use crate::frame::{Gray, raster_size};
use crate::linalg::solve_dense;
use crate::{CameraError, Frame, HeadAlignment, Result, Rgba};
use taglio_geometry::{Point, Rect, Vec2, union_bounds};

/// One picture and the workspace position of the laser spot when it was taken. Remove lens
/// distortion first (see [`crate::UndistortMap`]).
#[derive(Debug, Clone)]
pub struct Tile {
    pub frame: Frame,
    pub head: Point,
}
#[derive(Debug, Clone, PartialEq)]
pub struct StitchOptions {
    pub px_per_mm: f64,
    /// Area to cover; the outline of all pictures if `None`.
    pub region: Option<Rect>,
    /// Correct positions by comparing the overlaps.
    pub refine: bool,
    /// Largest position error the refinement may correct.
    pub search_mm: f64,
    /// Overlaps with a lower correlation (-1..1) are considered featureless and ignored.
    pub min_score: f64,
    /// Every picture must share at least this fraction of its area with another one.
    pub min_overlap: f64,
    /// Leave uncovered areas transparent instead of failing.
    pub allow_gaps: bool,
}
impl Default for StitchOptions {
    fn default() -> Self {
        Self { px_per_mm: 5.0, region: None, refine: true, search_mm: 1.0, min_score: 0.6, min_overlap: 0.08, allow_gaps: false }
    }
}
/// Measured position difference between two overlapping pictures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PairReport {
    pub a: usize,
    pub b: usize,
    pub score: f64,
    /// Correction of `b` relative to `a` in millimetres.
    pub shift: Vec2,
    pub used: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Stitched {
    /// Row 0 is the top edge of `region`.
    pub image: Rgba,
    pub region: Rect,
    /// Correction applied to every picture in millimetres.
    pub corrections: Vec<Vec2>,
    pub pairs: Vec<PairReport>,
    pub warnings: Vec<String>,
}

fn corners(h: &HeadAlignment, at: Point) -> [Point; 4] {
    let (w, e) = (h.width as f64 - 0.5, h.height as f64 - 0.5);
    [(-0.5, -0.5), (w, -0.5), (w, e), (-0.5, e)].map(|p| h.to_workspace(at, p.into()))
}
fn bounds(c: &[Point; 4]) -> Rect {
    Rect::from_points(c[0], c[2]).union(Rect::from_points(c[1], c[3]))
}
/// Normalised cross-correlation of two equally long samples; `None` without contrast.
fn ncc(a: &[f64], b: &[f64]) -> Option<f64> {
    let n = a.len() as f64;
    let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        let (x, y) = (x - ma, y - mb);
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    // Below one grey level of variation there is only noise.
    (aa / n > 1.0 && bb / n > 1.0).then(|| ab / (aa * bb).sqrt())
}
/// Shift of `b` that makes it agree best with `a`, searched from coarse to fine.
fn register(h: &HeadAlignment, a: (&Gray, Point), b: (&Gray, Point), area: Rect, search: f64) -> Option<(f64, Vec2)> {
    const SIDE: usize = 44;
    let area = area.inset(-search);
    if area.width() < 4.0 * h.mm_per_px || area.height() < 4.0 * h.mm_per_px {
        return None;
    }
    let points: Vec<Point> = (0..SIDE * SIDE)
        .map(|i| {
            Point::new(
                area.x0 + area.width() * ((i % SIDE) as f64 + 0.5) / SIDE as f64,
                area.y0 + area.height() * ((i / SIDE) as f64 + 0.5) / SIDE as f64,
            )
        })
        .collect();
    let mut step = search / 8.0;
    let mut reach = 8;
    let mut at = Vec2::ZERO;
    loop {
        // Features smaller than the step would be jumped over, so blur them away first.
        let sigma = step / h.mm_per_px * 0.6;
        let (ga, gb) = (a.0.blur(sigma), b.0.blur(sigma));
        // The samples of a point must lie inside both pictures for every shift tried.
        let limit = reach as f64 * step + at.hypot();
        let inside = |g: &Gray, head: Point, p: Point, m: f64| {
            let q = h.to_pixel(head, p);
            g.inside(q.x, q.y, m / h.mm_per_px)
        };
        let pts: Vec<Point> = points.iter().copied().filter(|p| inside(&ga, a.1, *p, 0.0) && inside(&gb, b.1, *p, limit)).collect();
        if pts.len() < 100 {
            return None;
        }
        let take = |g: &Gray, head: Point, s: Vec2| {
            pts.iter()
                .map(|p| {
                    let q = h.to_pixel(head, *p - s);
                    g.sample(q.x, q.y)
                })
                .collect::<Vec<f64>>()
        };
        let ta = take(&ga, a.1, Vec2::ZERO);
        let score = |s: Vec2| ncc(&ta, &take(&gb, b.1, s));
        let mut best: Option<(f64, i32, i32)> = None;
        for j in -reach..=reach {
            for i in -reach..=reach {
                let s = score(at + Vec2::new(i as f64, j as f64) * step)?;
                if best.is_none_or(|b| s > b.0) {
                    best = Some((s, i, j));
                }
            }
        }
        let (s, i, j) = best?;
        let centre = at + Vec2::new(i as f64, j as f64) * step;
        if step <= h.mm_per_px * 0.5 {
            // Vertex of a parabola through the neighbours.
            let peak = |d: Vec2| {
                let (l, r) = (score(centre - d)?, score(centre + d)?);
                let k = l + r - 2.0 * s;
                Some(if k < -1e-9 { (0.5 * (l - r) / k).clamp(-0.5, 0.5) } else { 0.0 })
            };
            let fine = Vec2::new(peak(Vec2::new(step, 0.0))?, peak(Vec2::new(0.0, step))?) * step;
            return Some((s, centre + fine));
        }
        at = centre;
        step = (step / 4.0).max(h.mm_per_px * 0.5);
        reach = 5;
    }
}

/// Join pictures. `progress` receives 0..=1 and returns `false` to cancel.
pub fn stitch(tiles: &[Tile], h: &HeadAlignment, o: &StitchOptions, progress: &mut dyn FnMut(f64) -> bool) -> Result<Stitched> {
    let fail = |m: String| Err(CameraError::Stitch(m));
    if tiles.is_empty() {
        return fail("there are no pictures".into());
    }
    if tiles.len() > 900 {
        return fail("more than 900 pictures; use a smaller area or larger steps".into());
    }
    if let Some(i) = tiles.iter().position(|t| t.frame.size() != (h.width, h.height) || !t.head.is_finite()) {
        return Err(CameraError::Mismatch(format!("picture {} is not {} x {} pixels like the camera alignment", i + 1, h.width, h.height)));
    }
    if !(o.search_mm >= 0.0 && o.search_mm.is_finite()) {
        return Err(CameraError::Invalid("the search distance cannot be negative".into()));
    }
    let n = tiles.len();
    let area: Vec<Rect> = tiles.iter().map(|t| bounds(&corners(h, t.head))).collect();
    let mut links = vec![];
    let mut most = vec![0.0f64; n];
    for a in 0..n {
        for b in a + 1..n {
            let r = area[a].intersect(area[b]);
            let share = if r.width() > 0.0 && r.height() > 0.0 { r.area() / area[a].area() } else { 0.0 };
            most[a] = most[a].max(share);
            most[b] = most[b].max(share);
            if share >= o.min_overlap {
                links.push((a, b, r));
            }
        }
    }
    if n > 1
        && let Some(i) = most.iter().position(|m| *m < o.min_overlap)
    {
        return fail(format!(
            "picture {} overlaps its neighbours by only {:.0} % (needed: {:.0} %); take the pictures closer together",
            i + 1,
            most[i] * 100.0,
            o.min_overlap * 100.0
        ));
    }
    let mut warnings = vec![];
    let mut pairs = vec![];
    let mut corrections = vec![Vec2::ZERO; n];
    if o.refine && o.search_mm > 0.0 && n > 1 {
        let gray: Vec<Gray> = tiles.iter().map(|t| t.frame.gray()).collect();
        for (k, &(a, b, r)) in links.iter().enumerate() {
            if !progress(0.6 * k as f64 / links.len() as f64) {
                return Err(CameraError::Cancelled);
            }
            let m = register(h, (&gray[a], tiles[a].head), (&gray[b], tiles[b].head), r, o.search_mm);
            let (score, shift) = m.unwrap_or((0.0, Vec2::ZERO));
            // A best match at the rim of the search area is no match.
            let used = score >= o.min_score && shift.x.abs().max(shift.y.abs()) <= o.search_mm * 0.98;
            pairs.push(PairReport { a, b, score, shift, used });
        }
        // Least squares over all pairs; a weak pull towards the machine position keeps
        // unconnected pictures in place.
        const PULL: f64 = 1e-3;
        let mut m = vec![0.0; n * n];
        let (mut bx, mut by) = (vec![0.0; n], vec![0.0; n]);
        for i in 0..n {
            m[i * n + i] = PULL;
        }
        for p in pairs.iter().filter(|p| p.used) {
            m[p.a * n + p.a] += 1.0;
            m[p.b * n + p.b] += 1.0;
            m[p.a * n + p.b] -= 1.0;
            m[p.b * n + p.a] -= 1.0;
            bx[p.a] -= p.shift.x;
            bx[p.b] += p.shift.x;
            by[p.a] -= p.shift.y;
            by[p.b] += p.shift.y;
        }
        let solved = solve_dense(m.clone(), bx).zip(solve_dense(m, by));
        let Some((x, y)) = solved else { return fail("the picture positions could not be balanced".into()) };
        corrections = x.into_iter().zip(y).map(|(x, y)| Vec2::new(x, y)).collect();
        let weak = pairs.iter().filter(|p| !p.used).count();
        if weak > 0 {
            warnings.push(format!("{weak} of {} overlaps show too little detail; the machine positions were used there", pairs.len()));
        }
    }
    let Some(all) = union_bounds(area.iter().map(|r| Some(*r))) else { return fail("there are no pictures".into()) };
    let region = o.region.unwrap_or(all);
    let (w, hh) = raster_size(region.width(), region.height(), o.px_per_mm)?;
    let (sx, sy) = (region.width() / w as f64, region.height() / hh as f64);
    let count = w as usize * hh as usize;
    let mut sum = vec![[0.0f32; 4]; count];
    for (i, t) in tiles.iter().enumerate() {
        if !progress(0.6 + 0.35 * i as f64 / n as f64) {
            return Err(CameraError::Cancelled);
        }
        let head = t.head + corrections[i];
        let r = bounds(&corners(h, head));
        let px = |v: f64, m: u32| v.clamp(0.0, m as f64) as u32;
        let (x0, x1) = (px((r.x0 - region.x0) / sx, w), px((r.x1 - region.x0) / sx + 1.0, w));
        let (y0, y1) = (px((region.y1 - r.y1) / sy, hh), px((region.y1 - r.y0) / sy + 1.0, hh));
        for y in y0..y1 {
            for x in x0..x1 {
                let q = h.to_pixel(head, Point::new(region.x0 + (x as f64 + 0.5) * sx, region.y1 - (y as f64 + 0.5) * sy));
                let Some(c) = t.frame.sample(q.x, q.y) else { continue };
                // Weight falls towards the edges, which hides the seams.
                let edge = |v: f64, n: u32| ((v + 0.5).min(n as f64 - 0.5 - v) / n as f64 * 2.0).max(1e-4);
                let k = (edge(q.x, h.width) * edge(q.y, h.height)) as f32;
                let s = &mut sum[y as usize * w as usize + x as usize];
                for (s, c) in s.iter_mut().zip(c) {
                    *s += c as f32 * k;
                }
                s[3] += k;
            }
        }
    }
    let missing = sum.iter().filter(|s| s[3] == 0.0).count();
    if missing > 0 {
        let part = missing as f64 / count as f64 * 100.0;
        if !o.allow_gaps {
            let i = sum.iter().position(|s| s[3] == 0.0).unwrap_or(0);
            let (x, y) = (region.x0 + (i % w as usize) as f64 * sx, region.y1 - (i / w as usize) as f64 * sy);
            return fail(format!(
                "{part:.1} % of the area is not covered, for example near X {x:.0} Y {y:.0} mm; take more pictures there or reduce the area"
            ));
        }
        warnings.push(format!("{part:.1} % of the area is not covered and stays transparent"));
    }
    let data = sum
        .iter()
        .flat_map(|s| if s[3] > 0.0 { [s[0] / s[3], s[1] / s[3], s[2] / s[3], 255.0].map(|v| (v + 0.5) as u8) } else { [0; 4] })
        .collect();
    progress(1.0);
    Ok(Stitched { image: Rgba { width: w, height: hh, data }, region, corrections, pairs, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Smooth, non-repeating texture.
    fn tone(p: Point) -> f64 {
        let f = |a: f64, b: f64, c: f64| (a * p.x + b * p.y + c).sin();
        128.0 + 30.0 * f(1.3, 0.4, 0.0) + 28.0 * f(-0.5, 1.7, 1.0) + 25.0 * f(2.9, -2.1, 2.0) + 20.0 * f(0.31, 0.23, 0.5)
    }
    fn head() -> HeadAlignment {
        HeadAlignment {
            version: 1,
            camera_id: "h".into(),
            created: String::new(),
            width: 160,
            height: 120,
            offset: Vec2::new(30.0, 5.0),
            mm_per_px: 0.1,
            rotation_deg: 2.0,
            rms_mm: 0.0,
        }
    }
    fn shot(h: &HeadAlignment, said: Point, real: Point, f: impl Fn(Point) -> f64) -> Tile {
        let rgb = (0..160 * 120)
            .flat_map(|i| [f(h.to_workspace(real, Point::new((i % 160) as f64, (i / 160) as f64))).clamp(0.0, 255.0) as u8; 3])
            .collect();
        Tile { frame: Frame::new(160, 120, rgb).unwrap(), head: said }
    }
    fn tiles(h: &HeadAlignment, dx: f64, err: f64, f: impl Fn(Point) -> f64 + Copy) -> Vec<Tile> {
        (0..6)
            .map(|i| {
                let said = Point::new((i % 3) as f64 * dx, (i / 3) as f64 * 8.0);
                let e = [(0., 0.), (0.4, -0.3), (-0.35, 0.2), (0.25, 0.45), (-0.4, -0.4), (0.1, 0.3)][i];
                shot(h, said, said + Vec2::new(e.0, e.1) * err, f)
            })
            .collect()
    }
    fn opts() -> StitchOptions {
        StitchOptions { region: Some(Rect::new(24.0, 1.0, 58.0, 16.0)), px_per_mm: 8.0, ..Default::default() }
    }
    fn error(s: &Stitched) -> f64 {
        // A common shift of all pictures cannot be observed, so remove it.
        let real = [(0., 0.), (0.4, -0.3), (-0.35, 0.2), (0.25, 0.45), (-0.4, -0.4), (0.1, 0.3)].map(|(x, y)| Vec2::new(x, y));
        let mean = s.corrections.iter().zip(&real).fold(Vec2::ZERO, |a, (c, r)| a + (*c - *r)) / 6.0;
        s.corrections.iter().zip(&real).map(|(c, r)| (*c - *r - mean).hypot()).fold(0.0, f64::max)
    }
    #[test]
    fn overlaps_correct_wrong_positions() {
        let h = head();
        let t = tiles(&h, 11.0, 1.0, tone);
        let s = stitch(&t, &h, &opts(), &mut |_| true).unwrap();
        assert!(error(&s) < 0.05, "{} {:?}", error(&s), s.pairs);
        assert!(s.pairs.iter().filter(|p| p.used).count() >= 7);
        assert_eq!((s.image.width, s.image.height), (272, 120));
        assert!(s.image.data.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        // Compare with the scene, allowing for the unobservable common shift.
        let mean = s.corrections.iter().fold(Vec2::ZERO, |a, c| a + *c) / 6.0;
        let q = Point::new(24.0 + 100.5 / 8.0, 16.0 - 60.5 / 8.0);
        assert!((s.image.pixel(100, 60)[0] as f64 - tone(q - mean)).abs() < 14.0);
        let exact = stitch(&tiles(&h, 11.0, 0.0, tone), &h, &StitchOptions { refine: false, ..opts() }, &mut |_| true).unwrap();
        for (x, y) in [(5, 5), (100, 60), (260, 110)] {
            let q = Point::new(24.0 + (x as f64 + 0.5) / 8.0, 16.0 - (y as f64 + 0.5) / 8.0);
            assert!((exact.image.pixel(x, y)[0] as f64 - tone(q)).abs() < 4.0);
        }
    }
    #[test]
    fn featureless_material_keeps_machine_positions() {
        let h = head();
        let s = stitch(&tiles(&h, 11.0, 1.0, |_| 200.0), &h, &opts(), &mut |_| true).unwrap();
        assert!(s.corrections.iter().all(|c| c.hypot() < 1e-9) && s.warnings.len() == 1);
    }
    #[test]
    fn gaps_and_missing_overlap_are_errors() {
        let h = head();
        let mut p = |_: f64| true;
        let e = stitch(&tiles(&h, 15.8, 0.0, tone)[..3], &h, &StitchOptions::default(), &mut p).unwrap_err().to_string();
        assert!(e.contains("overlaps"), "{e}");
        let t = tiles(&h, 11.0, 0.0, tone);
        let wide = StitchOptions { region: Some(Rect::new(20.0, 0.0, 90.0, 16.0)), ..opts() };
        assert!(stitch(&t, &h, &wide, &mut p).unwrap_err().to_string().contains("not covered"));
        let s = stitch(&t, &h, &StitchOptions { allow_gaps: true, ..wide }, &mut p).unwrap();
        assert_eq!(s.image.pixel(s.image.width - 1, 5)[3], 0);
        assert_eq!(stitch(&t, &h, &opts(), &mut |_| false), Err(CameraError::Cancelled));
        assert!(stitch(&[], &h, &opts(), &mut p).is_err());
    }
}
