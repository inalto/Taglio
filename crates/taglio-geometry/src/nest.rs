//! Deterministic local nesting. Parts are rasterised to conservative occupancy masks and placed
//! bottom-left, several orderings are tried with a seeded generator and the best is kept.
use crate::boolean::{Join, offset_regions, regions, stroke};
use crate::{Affine, GeometryError, PathData, Point, Rect, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NestParams {
    pub sheet: Rect,
    /// Minimum distance between parts and to the sheet edge.
    pub spacing: f64,
    /// Allowed rotations in degrees.
    pub rotations: Vec<f64>,
    pub attempts: u32,
    pub seed: u64,
}
#[derive(Debug, Clone, PartialEq)]
pub struct NestResult {
    /// Transform per part, `None` if it did not fit.
    pub placements: Vec<Option<Affine>>,
    /// Used bounding area divided by sheet area.
    pub used_fraction: f64,
}
/// Small deterministic generator (SplitMix64), stable across platforms and releases.
#[derive(Debug, Clone)]
pub struct Rng(pub u64);
impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in 0..1.
    pub fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}
struct Mask {
    w: usize,
    h: usize,
    /// Per row, occupied spans [from, to).
    rows: Vec<Vec<(usize, usize)>>,
    /// Transform placing the part so that the mask's cell (0,0) is at the origin.
    m: Affine,
}
fn mask(p: &PathData, rot: f64, grow: f64, cell: f64) -> Option<Mask> {
    let m = Affine::rotate(rot.to_radians());
    let q = p.transformed(m);
    let mut closed: Vec<_> = q.flatten(cell / 4.0);
    let open: Vec<_> = closed.iter().filter(|c| !c.closed).cloned().collect();
    closed.retain(|c| c.closed);
    // Outer boundaries only: parts are not nested into holes of other parts.
    let mut regs = offset_regions(&regions(&closed), grow, Join::Round, cell / 4.0);
    if !open.is_empty()
        && let Ok(s) = stroke(&PathData::from_polylines(open), grow.max(cell / 4.0), Join::Round, cell / 4.0)
    {
        regs.extend(regions(&s.flatten(cell / 4.0)));
    }
    let outers: Vec<Vec<Point>> = regs.into_iter().filter_map(|r| r.into_iter().next()).collect();
    let b = crate::union_bounds(outers.iter().map(|o| crate::Polyline::new(o.clone(), true).bounds()))?;
    let (w, h) = ((b.width() / cell).ceil() as usize + 1, (b.height() / cell).ceil() as usize + 1);
    let mut rows = vec![vec![]; h];
    for o in &outers {
        let n = o.len();
        // Conservative: a cell row is covered by the x-extent of every inside span or edge touching it.
        for (r, row) in rows.iter_mut().enumerate() {
            let (y0, y1) = (b.y0 + r as f64 * cell, b.y0 + (r + 1) as f64 * cell);
            for y in [y0, (y0 + y1) / 2.0, y1] {
                let mut xs: Vec<f64> = (0..n)
                    .filter_map(|i| {
                        let (p, q) = (o[i], o[(i + 1) % n]);
                        ((p.y > y) != (q.y > y)).then(|| p.x + (y - p.y) / (q.y - p.y) * (q.x - p.x))
                    })
                    .collect();
                xs.sort_by(f64::total_cmp);
                row.extend(xs.as_chunks::<2>().0.iter().map(|c| (c[0], c[1])));
            }
            for i in 0..n {
                let (p, q) = (o[i], o[(i + 1) % n]);
                let (lo, hi) = if p.y < q.y { (p, q) } else { (q, p) };
                if hi.y < y0 || lo.y > y1 {
                    continue;
                }
                let at = |y: f64| if hi.y - lo.y < 1e-12 { lo.x } else { lo.x + (y - lo.y) / (hi.y - lo.y) * (hi.x - lo.x) };
                let (a, c) = if hi.y - lo.y < 1e-12 { (lo.x, hi.x) } else { (at(y0.max(lo.y)), at(y1.min(hi.y))) };
                row.push((a.min(c), a.max(c)));
            }
        }
    }
    let rows = rows
        .into_iter()
        .map(|r: Vec<(f64, f64)>| {
            let mut s: Vec<(usize, usize)> = r
                .into_iter()
                .map(|(a, c)| (((a - b.x0) / cell).floor().max(0.0) as usize, ((c - b.x0) / cell).floor() as usize + 1))
                .collect();
            s.sort_unstable();
            let mut o: Vec<(usize, usize)> = vec![];
            for (a, c) in s {
                match o.last_mut() {
                    Some(l) if a <= l.1 => l.1 = l.1.max(c),
                    _ => o.push((a, c)),
                }
            }
            o
        })
        .collect();
    Some(Mask { w, h, rows, m: Affine::translate((-b.x0, -b.y0)) * m })
}
/// Nest parts on a sheet. `progress` receives 0..1 and returns false to cancel.
pub fn nest(parts: &[PathData], np: &NestParams, progress: &mut dyn FnMut(f64) -> bool) -> Result<NestResult> {
    let (sw, sh) = (np.sheet.width(), np.sheet.height());
    if !(sw > 0.0 && sh > 0.0 && np.spacing >= 0.0) || np.rotations.is_empty() {
        return Err(GeometryError::Invalid("sheet size, spacing or rotations".into()));
    }
    let cell = (sw.max(sh) / 600.0).max(0.1);
    let inset = np.spacing / 2.0;
    let (cols, rows) = (((sw - np.spacing) / cell).floor() as usize, ((sh - np.spacing) / cell).floor() as usize);
    let mut masks: Vec<Vec<Mask>> = vec![];
    for (i, p) in parts.iter().enumerate() {
        if !progress(0.2 * i as f64 / parts.len().max(1) as f64) {
            return Err(GeometryError::Cancelled);
        }
        masks.push(np.rotations.iter().filter_map(|r| mask(p, *r, inset, cell)).collect());
    }
    let size = |i: usize| masks[i].first().map_or(0, |m| m.w * m.h);
    let mut order: Vec<usize> = (0..parts.len()).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(size(i)), i));
    let mut rng = Rng(np.seed);
    let mut best: Option<(usize, usize, Vec<Option<Affine>>)> = None;
    let attempts = np.attempts.max(1);
    for att in 0..attempts {
        let mut ord = order.clone();
        if att > 0 {
            for i in 0..ord.len().saturating_sub(1) {
                if rng.next_f64() < 0.4 {
                    let j = i + 1 + (rng.next_u64() as usize) % (ord.len() - i - 1).min(3);
                    ord.swap(i, j);
                }
            }
        }
        let mut occ = vec![false; cols * rows];
        let mut place = vec![None; parts.len()];
        let (mut missed, mut top) = (0, 0);
        for (k, &i) in ord.iter().enumerate() {
            if !progress(0.2 + 0.8 * (att as f64 + k as f64 / ord.len() as f64) / attempts as f64) {
                return Err(GeometryError::Cancelled);
            }
            let mut pick: Option<(usize, usize, usize, usize)> = None;
            for (mi, m) in masks[i].iter().enumerate() {
                if m.w > cols || m.h > rows {
                    continue;
                }
                'rows: for y in 0..=rows - m.h {
                    if pick.is_some_and(|b| y + m.h >= b.0) {
                        break;
                    }
                    let mut x = 0;
                    while x + m.w <= cols {
                        // On a collision, jump past the blocking cell.
                        let hit = m.rows.iter().enumerate().find_map(|(r, spans)| {
                            spans.iter().find_map(|&(a, b)| (a..b).rev().find(|c| occ[(y + r) * cols + x + c]).map(|c| c - a))
                        });
                        match hit {
                            None => {
                                pick = Some((y + m.h, x, y, mi));
                                break 'rows;
                            }
                            Some(j) => x += j + 1,
                        }
                    }
                }
            }
            match pick {
                None => missed += 1,
                Some((t, x, y, mi)) => {
                    let m = &masks[i][mi];
                    for (r, spans) in m.rows.iter().enumerate() {
                        for &(a, b) in spans {
                            occ[(y + r) * cols + x + a..(y + r) * cols + x + b].fill(true);
                        }
                    }
                    top = top.max(t);
                    let off = (np.sheet.x0 + inset + x as f64 * cell, np.sheet.y0 + inset + y as f64 * cell);
                    place[i] = Some(Affine::translate(off) * m.m);
                }
            }
        }
        if best.as_ref().is_none_or(|b| (missed, top) < (b.0, b.1)) {
            best = Some((missed, top, place));
        }
    }
    let (_, top, placements) = best.ok_or(GeometryError::Empty)?;
    Ok(NestResult { placements, used_fraction: top as f64 / rows.max(1) as f64 })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn params() -> NestParams {
        NestParams { sheet: Rect::new(0., 0., 100., 100.), spacing: 2., rotations: vec![0., 90.], attempts: 3, seed: 7 }
    }
    #[test]
    fn parts_do_not_touch_and_stay_inside() {
        let parts: Vec<PathData> = (0..12)
            .map(|i| if i % 2 == 0 { PathData::rect(Rect::new(0., 0., 30., 10.), 0.) } else { PathData::ellipse(Point::ZERO, 8., 8.) })
            .collect();
        let r = nest(&parts, &params(), &mut |_| true).unwrap();
        let placed: Vec<PathData> = parts.iter().zip(&r.placements).map(|(p, m)| p.transformed(m.expect("fits"))).collect();
        for (i, a) in placed.iter().enumerate() {
            let b = a.bounds().unwrap();
            assert!(b.x0 >= 0.99 && b.y0 >= 0.99 && b.x1 <= 99.01 && b.y1 <= 99.01, "{b:?}");
            for c in &placed[i + 1..] {
                let d = a.flatten(0.01)[0].pts.iter().filter_map(|p| c.nearest(*p)).map(|n| n.4).fold(f64::MAX, f64::min);
                assert!(d >= 1.9, "gap {d}");
            }
        }
        assert_eq!(r, nest(&parts, &params(), &mut |_| true).unwrap(), "same seed, same result");
    }
    #[test]
    fn too_big_is_reported_and_cancel_works() {
        let big = [PathData::rect(Rect::new(0., 0., 200., 10.), 0.)];
        assert_eq!(nest(&big, &params(), &mut |_| true).unwrap().placements, vec![None]);
        assert_eq!(nest(&big, &params(), &mut |_| false), Err(GeometryError::Cancelled));
    }
}
