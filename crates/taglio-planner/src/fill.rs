//! Scan-line and offset fills.
use crate::collect::Item;
use crate::vector::{Job, emit};
use crate::{Builder, PlanError, power};
use std::result::Result;
use taglio_document::device::DeviceProfile;
use taglio_document::geometry::boolean::{Join, Region, offset_regions, regions, regions_to_path};
use taglio_document::geometry::{Affine, Point, Polyline, Rect, Vec2, hygiene, union_bounds};
use taglio_document::plan::*;
use taglio_document::*;

/// Even-odd spans of closed polygons on horizontal lines y = (k + 0.5) * step.
pub fn scan_spans(polys: &[Vec<Point>], step: f64) -> (i64, Vec<Vec<(f64, f64)>>) {
    let Some(b) = union_bounds(polys.iter().map(|p| Polyline::new(p.clone(), true).bounds())) else { return (0, vec![]) };
    let k0 = (b.y0 / step - 0.5).ceil() as i64;
    let k1 = (b.y1 / step - 0.5).floor() as i64;
    if k1 < k0 {
        return (k0, vec![]);
    }
    let mut rows: Vec<Vec<f64>> = vec![vec![]; (k1 - k0 + 1) as usize];
    for p in polys {
        let n = p.len();
        for i in 0..n {
            let (a, c) = (p[i], p[(i + 1) % n]);
            let (lo, hi) = if a.y < c.y { (a, c) } else { (c, a) };
            // Half-open in y so that a shared vertex counts exactly once.
            let from = ((lo.y / step - 0.5).ceil() as i64).max(k0);
            let to = ((hi.y / step - 0.5).ceil() as i64 - 1).min(k1);
            for k in from..=to {
                let y = (k as f64 + 0.5) * step;
                rows[(k - k0) as usize].push(lo.x + (y - lo.y) / (hi.y - lo.y) * (hi.x - lo.x));
            }
        }
    }
    let rows = rows
        .into_iter()
        .map(|mut r| {
            r.sort_by(f64::total_cmp);
            r.as_chunks::<2>().0.iter().map(|c| (c[0], c[1])).filter(|s| s.1 - s.0 > 1e-6).collect()
        })
        .collect();
    (k0, rows)
}
fn polys(items: &[&Item]) -> Vec<Vec<Point>> {
    let v: Vec<Polyline> = items
        .iter()
        .filter(|i| !i.shape.is_raster())
        .flat_map(|i| i.path.contours.iter().filter(|c| c.closed))
        .map(|c| c.flatten(0.01))
        .collect();
    regions(&v).into_iter().flatten().collect()
}
/// Direction of the longest side of the smallest enclosing rectangle, in degrees.
fn long_side(p: &[Vec<Point>]) -> f64 {
    let mut best = (f64::MAX, 0.0);
    let pts: Vec<Point> = p.iter().flatten().copied().collect();
    for d in 0..180 {
        let m = Affine::rotate(-(d as f64).to_radians());
        let Some(b) = Polyline::new(pts.iter().map(|q| m * *q).collect(), true).bounds() else { return 0.0 };
        if b.width() >= b.height() && b.area() < best.0 - 1e-9 {
            best = (b.area(), d as f64);
        }
    }
    best.1
}
pub fn scan(b: &mut Builder, op: &Operation, l: &ProcessSettings, items: &[&Item], block: &dyn Fn(u32) -> Block) -> Result<(), PlanError> {
    let f = &l.fill;
    let sets: Vec<Vec<&Item>> = if f.group_all && !f.auto_rotate { vec![items.to_vec()] } else { items.iter().map(|i| vec![*i]).collect() };
    let areas: Vec<(Vec<Vec<Point>>, Option<ShapeId>)> =
        sets.iter().map(|s| (polys(s), (s.len() == 1).then(|| s[0].shape.id))).filter(|s| !s.0.is_empty()).collect();
    if areas.is_empty() {
        return Ok(());
    }
    let pw = power(l.max_power);
    for pass in 0..l.passes {
        b.blocks.push(block(pass));
        for (ai, (area, shape)) in areas.iter().enumerate() {
            let base = if f.auto_rotate { long_side(area) } else { 0.0 } + f.angle.0 + f.angle_increment.0 * pass as f64;
            for cross in 0..=u8::from(f.cross_hatch) {
                b.tick(&format!("Filling {}", op.name), ai as f64 / areas.len() as f64)?;
                let ang = (base + 90.0 * cross as f64).to_radians();
                let (inv, m) = (Affine::rotate(-ang), Affine::rotate(ang));
                let r: Vec<Vec<Point>> = area.iter().map(|c| c.iter().map(|p| inv * *p).collect()).collect();
                let bounds = union_bounds(r.iter().map(|c| Polyline::new(c.clone(), true).bounds())).unwrap_or(Rect::ZERO);
                b.reserve(&format!("The fill of '{}'", op.name), (bounds.height() / f.interval.0) as u64)?;
                let (k0, rows) = scan_spans(&r, f.interval.0);
                b.reserve(&format!("The fill of '{}'", op.name), rows.iter().map(|r| r.len() as u64).sum())?;
                let at = |k: usize, x: f64| m * Point::new(x, (k0 as f64 + k as f64 + 0.5) * f.interval.0);
                if f.flood {
                    flood(b, l, &rows, &at, pw, *shape)?;
                    continue;
                }
                let mut right = true;
                for (k, spans) in rows.iter().enumerate().filter(|r| !r.1.is_empty()) {
                    if k % 512 == 0 {
                        b.tick(&format!("Filling {}", op.name), k as f64 / rows.len() as f64)?;
                    }
                    let mut s: Vec<(f64, f64)> = spans.clone();
                    if !right {
                        s.reverse();
                        s.iter_mut().for_each(|x| *x = (x.1, x.0));
                    }
                    let d = if right { f.overscan.0 } else { -f.overscan.0 };
                    let (first, last) = (s[0].0, s[s.len() - 1].1);
                    b.rapid(at(k, first - d), *shape);
                    if d != 0.0 {
                        b.go(MoveKind::Coast, at(k, first), *shape);
                    }
                    for (i, x) in s.iter().enumerate() {
                        if i > 0 {
                            b.go(MoveKind::Coast, at(k, x.0), *shape);
                        }
                        b.go(MoveKind::Cut { power: pw, bulge: 0.0 }, at(k, x.1), *shape);
                    }
                    if d != 0.0 {
                        b.go(MoveKind::Coast, at(k, last + d), *shape);
                    }
                    if f.bidirectional {
                        right = !right;
                    }
                }
            }
        }
    }
    Ok(())
}
/// Snake fill: follow vertically connected spans down one lobe before moving to the next, so gaps
/// are not crossed on every line. Neighbouring spans are joined inside the filled area.
fn flood(
    b: &mut Builder,
    l: &ProcessSettings,
    rows: &[Vec<(f64, f64)>],
    at: &dyn Fn(usize, f64) -> Point,
    pw: Power,
    shape: Option<ShapeId>,
) -> Result<(), PlanError> {
    let mut used: Vec<Vec<bool>> = rows.iter().map(|r| vec![false; r.len()]).collect();
    let cut = MoveKind::Cut { power: pw, bulge: 0.0 };
    for r0 in 0..rows.len() {
        if r0 % 512 == 0 {
            b.tick("Flood fill", r0 as f64 / rows.len() as f64)?;
        }
        for s0 in 0..rows[r0].len() {
            if used[r0][s0] {
                continue;
            }
            let (mut r, mut s, mut right) = (r0, s0, true);
            let d = l.fill.overscan.0;
            b.rapid(at(r, rows[r][s].0 - d), shape);
            if d > 0.0 {
                b.go(MoveKind::Coast, at(r, rows[r][s].0), shape);
            }
            loop {
                used[r][s] = true;
                let (x0, x1) = rows[r][s];
                let end = if right { x1 } else { x0 };
                b.go(cut.clone(), at(r, end), shape);
                // Continue only where the next span overlaps this end, so the link stays inside.
                let next = rows
                    .get(r + 1)
                    .and_then(|n| n.iter().enumerate().find(|(i, q)| !used[r + 1][*i] && q.0 < x1 && q.1 > x0).map(|(i, q)| (i, *q)));
                let Some((i, q)) = next else { break };
                right = !right;
                let entry = if right { q.0 } else { q.1 };
                // The link is dark: it may leave the area where the outline is concave.
                b.go(MoveKind::Coast, at(r + 1, entry), shape);
                r += 1;
                s = i;
            }
        }
    }
    Ok(())
}
pub fn rings(
    b: &mut Builder,
    p: &Project,
    dev: &DeviceProfile,
    op: &Operation,
    l: &ProcessSettings,
    items: &[&Item],
    block: &dyn Fn(u32) -> Block,
) -> Result<(), PlanError> {
    let step = l.fill.interval.0;
    let sets: Vec<Vec<&Item>> = if l.fill.group_all { vec![items.to_vec()] } else { items.iter().map(|i| vec![*i]).collect() };
    let mut jobs = vec![];
    for s in &sets {
        let v: Vec<Polyline> = s
            .iter()
            .filter(|i| !i.shape.is_raster())
            .flat_map(|i| i.path.contours.iter().filter(|c| c.closed))
            .map(|c| c.flatten(0.01))
            .collect();
        // Half a step inside, so the burnt width ends at the outline.
        let mut cur: Vec<Region> = offset_regions(&regions(&v), -step / 2.0, Join::Round, 0.005);
        let shape = s.first().map(|i| i.shape.id).unwrap_or_else(|| ShapeId::from_name("empty"));
        let mut ring = 0u32;
        while !cur.is_empty() && l.max_rings.is_none_or(|m| ring < m) {
            if ring.is_multiple_of(16) {
                b.tick(&format!("Offset fill of {}", op.name), 0.3)?;
            }
            let mut path = regions_to_path(&cur);
            hygiene::simplify(&mut path, 0.004);
            b.reserve(&format!("The offset fill of '{}'", op.name), path.node_count() as u64)?;
            jobs.extend(path.contours.into_iter().map(|contour| Job { contour, shape, manual_tabs: vec![] }));
            cur = offset_regions(&cur, -step, Join::Round, 0.005);
            ring += 1;
        }
    }
    let plain = ProcessSettings {
        tabs: Default::default(),
        lead_in: Default::default(),
        lead_out: Default::default(),
        overcut: units::Mm(0.0),
        direction: Direction::AsDrawn,
        ..l.clone()
    };
    emit(b, p, dev, &plain, &jobs, block, true)
}
use taglio_document::geometry::units;
/// Direction helper used by raster scans.
pub fn unit(deg: f64) -> Vec2 {
    Vec2::from_angle(deg.to_radians())
}
