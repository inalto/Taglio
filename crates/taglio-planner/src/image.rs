//! Raster engraving of bitmaps and reliefs.
use crate::collect::Item;
use crate::fill::{scan_spans, unit};
use crate::{Builder, PlanError, power};
use std::result::Result;
use taglio_document::device::{Capability, DeviceProfile};
use taglio_document::geometry::{Affine, PathData, Point, Vec2};
use taglio_document::plan::*;
use taglio_document::*;
use taglio_raster::{RasterError, Shade};

/// Scan grid: cell (c, r) has its centre at origin + u * (c + 0.5) + v * (r + 0.5).
struct Grid {
    origin: Point,
    u: Vec2,
    v: Vec2,
    cols: usize,
    rows: usize,
}
pub fn raster(
    b: &mut Builder,
    p: &Project,
    dev: &DeviceProfile,
    op: &Operation,
    l: &ProcessSettings,
    items: &[&Item],
    block: &dyn Fn(u32) -> Block,
) -> Result<(), PlanError> {
    let mut prepared = vec![];
    for it in items.iter().filter(|i| i.shape.is_raster()) {
        let id = it.shape.id;
        let label = it.shape.label().to_owned();
        let (res, w, h, settings, mask) = match &it.shape.kind {
            ShapeKind::Bitmap(x) => {
                let mut m = x.mask.clone().unwrap_or_default();
                if let Some(c) = x.crop {
                    m = if m.is_empty() {
                        PathData::rect(c, 0.0)
                    } else {
                        taglio_document::geometry::boolean::boolean(
                            &m,
                            &PathData::rect(c, 0.0),
                            taglio_document::geometry::boolean::BoolOp::Intersect,
                            0.01,
                        )
                        .unwrap_or_default()
                    };
                    if m.is_empty() {
                        continue;
                    }
                }
                (x.image, x.width, x.height, &x.settings, m)
            }
            ShapeKind::Model(m) => (m.source, m.width, m.height, &m.settings, PathData::default()),
            _ => continue,
        };
        let continuous = matches!(settings.dither, Dither::Grayscale | Dither::DepthSlices);
        if settings.dither == Dither::Grayscale && dev.adapter != "offline" && !dev.can(Capability::GrayscaleRaster) {
            b.diag(
                Severity::Error,
                "grayscale_unsupported",
                format!("'{label}': {} cannot change power within a line", dev.name),
                "Choose a dithering method",
                Some(id),
                Some(op.id),
            );
            continue;
        }
        let Some(r) = p.resources.get(&res).filter(|r| !r.is_missing()) else {
            b.diag(
                Severity::Error,
                "missing_image",
                format!("The file for '{label}' is missing"),
                "Relink the image",
                Some(id),
                Some(op.id),
            );
            continue;
        };
        let g = grid(it, w, h, l.fill.interval.0, l.fill.angle.0);
        b.reserve(&format!("The image '{label}'"), (g.cols as u64).saturating_mul(g.rows as u64))?;
        b.tick(&format!("Processing image {label}"), 0.2)?;
        let progress = &mut *b.progress;
        let mut tick = |f: f64| progress("Processing image", 0.2 + 0.5 * f);
        match shade(it, &r.bytes, w, h, settings, &g, l.fill.angle.0, &mut tick) {
            Ok(mut s) => {
                if !mask.is_empty() {
                    apply_mask(&mut s, &mask.transformed(it.transform), &g);
                }
                prepared.push((s, g, continuous, settings.dither, id));
            }
            Err(RasterError::Cancelled) => return Err(PlanError::Cancelled),
            Err(e) => b.diag(
                Severity::Error,
                "image_failed",
                format!("'{label}' in '{}': {e}", op.name),
                "Reduce the resolution or replace the image",
                Some(id),
                Some(op.id),
            ),
        }
    }
    if prepared.is_empty() {
        return Ok(());
    }
    let (lo, hi) = (power(l.min_power), power(l.max_power));
    for pass in 0..l.passes {
        b.blocks.push(block(pass));
        for (s, g, continuous, dither, id) in &prepared {
            let sliced;
            let s = if *dither == Dither::DepthSlices {
                sliced = taglio_raster::slice_pass(s, pass, l.passes);
                &sliced
            } else {
                s
            };
            let map = |v: u8| -> Power {
                match (v, *continuous) {
                    (0, _) => 0,
                    (v, true) => (lo as f64 + (hi - lo) as f64 * v as f64 / 255.0).round() as Power,
                    (v, false) => {
                        if v >= 128 {
                            hi
                        } else {
                            0
                        }
                    }
                }
            };
            scan(b, l, s, g, &map, *id)?;
        }
    }
    Ok(())
}
fn is_plain(it: &Item, angle: f64) -> bool {
    let c = it.transform.as_coeffs();
    let ortho = (c[0] * c[2] + c[1] * c[3]).abs() < 1e-9 * (c[0].hypot(c[1]) * c[2].hypot(c[3])).max(1e-12);
    ortho && angle.rem_euclid(360.0) < 1e-9
}
fn grid(it: &Item, w: f64, h: f64, step: f64, angle: f64) -> Grid {
    let c = it.transform.as_coeffs();
    if is_plain(it, angle) {
        // Scan along the image's own rows, so nothing is resampled twice.
        let (sx, sy) = (c[0].hypot(c[1]), c[2].hypot(c[3]));
        let (cols, rows) = (((w * sx / step).round() as usize).max(1), ((h * sy / step).round() as usize).max(1));
        let origin = it.transform * Point::new(-w / 2.0, -h / 2.0);
        let (u, v) = (Vec2::new(c[0], c[1]) * w / cols as f64, Vec2::new(c[2], c[3]) * h / rows as f64);
        return Grid { origin, u, v, cols, rows };
    }
    let u = unit(angle);
    let v = Vec2::new(-u.y, u.x);
    let corners = [(-w, -h), (w, -h), (w, h), (-w, h)].map(|(x, y)| (it.transform * Point::new(x / 2.0, y / 2.0)).to_vec2());
    let ext = |d: Vec2| corners.iter().map(|q| q.dot(d)).fold((f64::MAX, f64::MIN), |a, x| (a.0.min(x), a.1.max(x)));
    let ((u0, u1), (v0, v1)) = (ext(u), ext(v));
    let (cols, rows) = ((((u1 - u0) / step).ceil() as usize).max(1), (((v1 - v0) / step).ceil() as usize).max(1));
    Grid { origin: (u * u0 + v * v0).to_point(), u: u * step, v: v * step, cols, rows }
}
#[allow(clippy::too_many_arguments)]
fn shade(
    it: &Item,
    bytes: &[u8],
    w: f64,
    h: f64,
    s: &ImageSettings,
    g: &Grid,
    angle: f64,
    tick: &mut dyn FnMut(f64) -> bool,
) -> Result<Shade, RasterError> {
    let render = |s: &ImageSettings, cols, rows, tick: &mut dyn FnMut(f64) -> bool| match &it.shape.kind {
        ShapeKind::Model(m) => taglio_raster::render_model(bytes, &ModelShape { settings: s.clone(), ..m.clone() }, cols, rows, tick),
        _ => taglio_raster::render_bitmap(bytes, s, w, h, cols, rows, tick),
    };
    if is_plain(it, angle) {
        return render(s, g.cols, g.rows, tick);
    }
    // Rotated scan: tone first, resample to the scan grid, dither there. Dithering before the
    // rotation would destroy the dot pattern.
    let step = g.u.hypot();
    let c = it.transform.as_coeffs();
    let (cols, rows) = (((w * c[0].hypot(c[1]) / step).ceil() as usize).max(1), ((h * c[2].hypot(c[3]) / step).ceil() as usize).max(1));
    let tone = render(&ImageSettings { dither: Dither::Grayscale, ..s.clone() }, cols, rows, tick)?;
    let inv = it.transform.inverse();
    let mut data = vec![0u8; g.cols * g.rows];
    for r in 0..g.rows {
        for k in 0..g.cols {
            let q = inv * (g.origin + g.u * (k as f64 + 0.5) + g.v * (r as f64 + 0.5));
            let (x, y) = ((q.x / w + 0.5) * cols as f64 - 0.5, (q.y / h + 0.5) * rows as f64 - 0.5);
            if x < -0.5 || y < -0.5 || x > cols as f64 - 0.5 || y > rows as f64 - 0.5 {
                continue;
            }
            let (x0, y0) = (x.floor(), y.floor());
            let (fx, fy) = (x - x0, y - y0);
            let get = |i: f64, j: f64| {
                tone.data[(j.clamp(0.0, rows as f64 - 1.0) as usize) * cols + i.clamp(0.0, cols as f64 - 1.0) as usize] as f64
            };
            let v = (get(x0, y0) * (1.0 - fx) + get(x0 + 1.0, y0) * fx) * (1.0 - fy)
                + (get(x0, y0 + 1.0) * (1.0 - fx) + get(x0 + 1.0, y0 + 1.0) * fx) * fy;
            data[r * g.cols + k] = v.round() as u8;
        }
    }
    let turned = Shade { width: g.cols, height: g.rows, data };
    if matches!(s.dither, Dither::Grayscale | Dither::DepthSlices) {
        return Ok(turned);
    }
    let png = taglio_raster::encode_png(&turned)?;
    let neutral = ImageSettings {
        dither: s.dither,
        threshold: s.threshold,
        halftone_lpi: s.halftone_lpi,
        halftone_angle: s.halftone_angle,
        ..Default::default()
    };
    taglio_raster::render_bitmap(&png, &neutral, g.cols as f64 * step, g.rows as f64 * step, g.cols, g.rows, tick)
}
/// Clear every cell whose centre lies outside the mask.
fn apply_mask(s: &mut Shade, mask: &PathData, g: &Grid) {
    // Work in cell coordinates, where scan lines are at r + 0.5.
    let m = Affine::new([g.u.x, g.u.y, g.v.x, g.v.y, g.origin.x, g.origin.y]).inverse();
    let polys: Vec<Vec<Point>> = mask.transformed(m).contours.iter().filter(|c| c.closed).map(|c| c.flatten(0.1).pts).collect();
    let (k0, rows) = scan_spans(&polys, 1.0);
    for r in 0..s.height {
        let line = &mut s.data[r * s.width..(r + 1) * s.width];
        let spans = usize::try_from(r as i64 - k0).ok().and_then(|i| rows.get(i));
        let mut keep = vec![false; line.len()];
        for (a, b) in spans.into_iter().flatten() {
            let (a, b) = ((a - 0.5).ceil().max(0.0) as usize, (b - 0.5).ceil().max(0.0) as usize);
            let n = keep.len();
            keep[a.min(n)..b.min(n)].fill(true);
        }
        line.iter_mut().zip(keep).filter(|x| !x.1).for_each(|x| *x.0 = 0);
    }
}
fn scan(b: &mut Builder, l: &ProcessSettings, s: &Shade, g: &Grid, map: &dyn Fn(u8) -> Power, id: ShapeId) -> Result<(), PlanError> {
    let id = Some(id);
    let cell = g.u.hypot();
    let over = l.fill.overscan.0;
    // Gaps longer than this are crossed with a rapid move.
    let gap = ((2.0 * over + 10.0) / cell).ceil() as usize;
    let dir = g.u / cell;
    let mut right = true;
    for r in 0..s.height {
        if r % 128 == 0 {
            b.tick("Engraving image", r as f64 / s.height as f64)?;
        }
        let row: Vec<Power> = s.data[r * s.width..(r + 1) * s.width].iter().map(|v| map(*v)).collect();
        let mut runs: Vec<(usize, usize)> = vec![];
        for (i, _) in row.iter().enumerate().filter(|x| *x.1 > 0) {
            match runs.last_mut() {
                Some(q) if i - q.1 <= gap => q.1 = i + 1,
                _ => runs.push((i, i + 1)),
            }
        }
        if runs.is_empty() {
            continue;
        }
        if !right {
            runs.reverse();
        }
        let line = g.origin + g.v * (r as f64 + 0.5);
        for (a, z) in runs {
            let (mut p0, mut p1) = (line + g.u * a as f64, line + g.u * z as f64);
            let mut powers = row[a..z].to_vec();
            let mut d = dir * over;
            if !right {
                std::mem::swap(&mut p0, &mut p1);
                powers.reverse();
                d = -d;
            }
            b.rapid(p0 - d, id);
            if over > 0.0 {
                b.go(MoveKind::Coast, p0, id);
            }
            b.go(MoveKind::Raster { powers }, p1, id);
            if over > 0.0 {
                b.go(MoveKind::Coast, p1 + d, id);
            }
        }
        if l.fill.bidirectional {
            right = !right;
        }
    }
    Ok(())
}
