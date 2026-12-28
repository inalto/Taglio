//! Even-odd scan conversion of vector paths: filled bitmaps, masks and crops.
use crate::decode::decode_dynamic;
use crate::error::{alloc, in_range};
use crate::par::{Progress, par_rows};
use crate::render::check_target;
use crate::{DecodeLimits, RasterError, Result, Shade};
use taglio_geometry::{PathData, Rect};

/// Edges in cell units, `y0 < y1`, sorted by `y0`.
struct Scanner(Vec<[f64; 4]>);
impl Scanner {
    fn new(path: &PathData, frame: Rect, cols: usize, rows: usize) -> Result<Self> {
        let open = path.contours.iter().filter(|c| !c.closed && c.nodes.len() > 1).count();
        if open > 0 {
            return Err(RasterError::OpenPaths(open));
        }
        let (kx, ky) = (cols as f64 / frame.width(), rows as f64 / frame.height());
        let mut e = vec![];
        for poly in path.flatten(0.05 / kx.max(ky)) {
            for (a, b) in poly.edges() {
                let (a, b) = if a.y <= b.y { (a, b) } else { (b, a) };
                let v = [(a.x - frame.x0) * kx, (a.y - frame.y0) * ky, (b.x - frame.x0) * kx, (b.y - frame.y0) * ky];
                if v.iter().any(|v| !v.is_finite()) {
                    return Err(RasterError::InvalidSetting("the path has invalid coordinates".into()));
                }
                if v[1] < v[3] {
                    e.push(v);
                }
            }
        }
        e.sort_by(|a, b| a[1].total_cmp(&b[1]));
        Ok(Self(e))
    }
    /// Calls `f(row, spans)` for `sub` evenly spaced scan lines in each row, inside spans being `[x0, x1)`.
    fn scan(&self, first: usize, rows: usize, sub: usize, f: &mut dyn FnMut(usize, &[f64])) {
        let mut next = self.0.partition_point(|e| e[1] <= first as f64);
        let mut active: Vec<&[f64; 4]> = self.0[..next].iter().filter(|e| e[3] > first as f64).collect();
        let mut xs = vec![];
        for row in first..first + rows {
            for s in 0..sub {
                let y = row as f64 + (s as f64 + 0.5) / sub as f64;
                while let Some(e) = self.0.get(next).filter(|e| e[1] <= y) {
                    active.push(e);
                    next += 1;
                }
                active.retain(|e| e[3] > y);
                xs.clear();
                xs.extend(active.iter().map(|e| e[0] + (e[2] - e[0]) * (y - e[1]) / (e[3] - e[1])));
                xs.sort_by(f64::total_cmp);
                f(row, &xs);
            }
        }
    }
}
/// Cells whose centre lies in `[a, b)`.
fn cells(a: f64, b: f64, cols: usize) -> std::ops::Range<usize> {
    let c = |v: f64| (v - 0.5).ceil().clamp(0.0, cols as f64) as usize;
    c(a)..c(b).max(c(a))
}

/// Clears every cell whose centre is outside the closed `mask` paths (even-odd) or outside `crop`.
/// `frame` is the area the shade covers, in the same millimetre coordinates as the mask.
pub fn apply_mask(shade: &mut Shade, frame: Rect, mask: Option<&PathData>, crop: Option<&Rect>) -> Result<()> {
    let (w, h) = (shade.width, shade.height);
    check_target(w, h, frame.width(), frame.height())?;
    if let Some(c) = crop {
        let c = c.abs();
        let xs = cells((c.x0 - frame.x0) / frame.width() * w as f64, (c.x1 - frame.x0) / frame.width() * w as f64, w);
        let ys = cells((c.y0 - frame.y0) / frame.height() * h as f64, (c.y1 - frame.y0) / frame.height() * h as f64, h);
        for (y, row) in shade.data.chunks_exact_mut(w).enumerate() {
            if ys.contains(&y) {
                row[..xs.start].fill(0);
                row[xs.end..].fill(0);
            } else {
                row.fill(0);
            }
        }
    }
    if let Some(m) = mask {
        let sc = Scanner::new(m, frame, w, h)?;
        par_rows(&mut shade.data, w, 32, &mut Progress::new(&mut |_| true), |y0, out, _| {
            sc.scan(y0, out.len() / w, 1, &mut |y, xs| {
                let row = &mut out[(y - y0) * w..][..w];
                let mut at = 0;
                for s in xs.as_chunks::<2>().0 {
                    let r = cells(s[0], s[1], w);
                    row[at..r.start.max(at)].fill(0);
                    at = at.max(r.end);
                }
                row[at..].fill(0);
            });
        })?;
    }
    Ok(())
}

/// Bakes mask and crop into a new PNG with the same pixel size, colours and placement: what was hidden becomes
/// transparent and its original colours are erased. The image covers `width_mm` x `height_mm` centred on the origin.
pub fn flatten_mask(bytes: &[u8], width_mm: f64, height_mm: f64, mask: Option<&PathData>, crop: Option<&Rect>) -> Result<Vec<u8>> {
    let (img, _) = decode_dynamic(bytes, &DecodeLimits::default())?;
    let (w, h) = (img.width() as usize, img.height() as usize);
    check_target(w, h, width_mm, height_mm)?;
    let mut keep = Shade { width: w, height: h, data: alloc(w * h)? };
    keep.data.fill(255);
    apply_mask(&mut keep, Rect::new(-width_mm / 2.0, -height_mm / 2.0, width_mm / 2.0, height_mm / 2.0), mask, crop)?;
    let visible = |x: u32, y: u32| keep.get(x as usize, h - 1 - y as usize) != 0;
    let deep = img.color().bytes_per_pixel() / img.color().channel_count() > 1;
    let out = if deep {
        let mut b = img.into_rgba16();
        b.enumerate_pixels_mut().filter(|(x, y, _)| !visible(*x, *y)).for_each(|(_, _, p)| p.0 = [65535, 65535, 65535, 0]);
        image::DynamicImage::ImageRgba16(b)
    } else {
        let mut b = img.into_rgba8();
        b.enumerate_pixels_mut().filter(|(x, y, _)| !visible(*x, *y)).for_each(|(_, _, p)| p.0 = [255, 255, 255, 0]);
        image::DynamicImage::ImageRgba8(b)
    };
    crate::export::png(&out)
}

/// Fills closed paths (even-odd) at `dpi`. Returns the bitmap and the area it covers, in path coordinates.
/// With `antialias` edge cells get their covered fraction, otherwise a cell burns when its centre is inside.
pub fn rasterize_path(path: &PathData, dpi: f64, antialias: bool, progress: &mut dyn FnMut(f64) -> bool) -> Result<(Shade, Rect)> {
    in_range("dpi", dpi, 1.0, 100_000.0)?;
    let b = path.bounds().filter(|b| b.is_finite() && b.width() > 0.0 && b.height() > 0.0).ok_or(RasterError::EmptyPath)?;
    let cell = 25.4 / dpi;
    // The tiny allowance keeps rounding noise from adding a row.
    let n = |len: f64| ((len / cell - 1e-6).ceil().max(1.0)) as usize;
    let (w, h) = (n(b.width()), n(b.height()));
    let (fw, fh) = (w as f64 * cell, h as f64 * cell);
    check_target(w, h, fw, fh)?;
    let c = b.center();
    let frame = Rect::new(c.x - fw / 2.0, c.y - fh / 2.0, c.x + fw / 2.0, c.y + fh / 2.0);
    let sc = Scanner::new(path, frame, w, h)?;
    let mut data = alloc::<u8>(w * h)?;
    par_rows(&mut data, w, 32, &mut Progress::new(progress), |y0, out, _| {
        let rows = out.len() / w;
        if !antialias {
            sc.scan(y0, rows, 1, &mut |y, xs| {
                xs.as_chunks::<2>().0.iter().for_each(|s| out[(y - y0) * w..][..w][cells(s[0], s[1], w)].fill(255))
            });
            return;
        }
        const SUB: usize = 16;
        // `step` holds changes of full coverage, `part` the partly covered span ends.
        let (mut step, mut part, mut line) = (vec![0f32; w + 1], vec![0f32; w + 1], 0);
        sc.scan(y0, rows, SUB, &mut |y, xs| {
            for s in xs.as_chunks::<2>().0 {
                let (a, b) = (s[0].clamp(0.0, w as f64), s[1].clamp(0.0, w as f64));
                let (i, j) = (a as usize, b as usize);
                if i == j {
                    part[i] += (b - a) as f32;
                } else {
                    part[i] += ((i + 1) as f64 - a) as f32;
                    part[j] += (b - j as f64) as f32;
                    step[i + 1] += 1.0;
                    step[j] -= 1.0;
                }
            }
            line += 1;
            if line == SUB {
                let mut full = 0.0;
                for ((o, s), p) in out[(y - y0) * w..][..w].iter_mut().zip(&step).zip(&part) {
                    full += s;
                    *o = ((full + p) * (255.0 / SUB as f32)).round().clamp(0.0, 255.0) as u8;
                }
                step.fill(0.0);
                part.fill(0.0);
                line = 0;
            }
        });
    })?;
    Ok((Shade { width: w, height: h, data }, frame))
}
