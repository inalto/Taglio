//! Tone, sharpening and resampling of a decoded image into a grid of burn values.
use crate::decode::Samples;
use crate::dither::dither_with;
use crate::error::{alloc, in_range};
use crate::par::{Progress, par_rows};
use crate::{DecodedImage, RasterError, Result, Shade};
use taglio_document::{Dither, ImageSettings};

const MAX_CELLS: usize = 1 << 32;

pub(crate) fn check_target(cols: usize, rows: usize, width_mm: f64, height_mm: f64) -> Result<()> {
    let ok = |v: f64| v.is_finite() && v > 0.0;
    if cols == 0 || rows == 0 || !ok(width_mm) || !ok(height_mm) {
        return Err(RasterError::EmptyTarget { cols, rows, width_mm, height_mm });
    }
    match cols.checked_mul(rows) {
        Some(n) if n <= MAX_CELLS => Ok(()),
        _ => Err(RasterError::TargetTooLarge { cols, rows }),
    }
}
/// Checks every value of the settings against its documented range.
pub fn validate_settings(s: &ImageSettings) -> Result<()> {
    in_range("brightness", s.brightness, -100.0, 100.0)?;
    in_range("contrast", s.contrast, -100.0, 100.0)?;
    in_range("gamma", s.gamma, 0.1, 10.0)?;
    in_range("sharpen amount", s.sharpen, 0.0, 1000.0)?;
    in_range("sharpen radius", s.sharpen_radius, 0.0, 100.0)?;
    in_range("sharpen threshold", s.sharpen_threshold, 0.0, 255.0)?;
    in_range("halftone angle", s.halftone_angle, -360.0, 360.0)?;
    in_range("halftone lpi", s.halftone_lpi, 1.0, 2000.0)
}
/// Settings that work but will not give what the user probably expects.
pub fn render_warnings(img: &crate::ImageInfo, s: &ImageSettings, width_mm: f64, height_mm: f64, cols: usize, rows: usize) -> Vec<String> {
    let mut w = vec![];
    if s.dither == Dither::Halftone && s.halftone_lpi > 0.0 {
        let cell = 25.4 / s.halftone_lpi;
        let dots = (cell * cols as f64 / width_mm).min(cell * rows as f64 / height_mm);
        if dots < 4.0 {
            w.push(format!("The halftone screen has only {dots:.1} raster cells per dot. Lower the lpi or use a finer line interval."));
        }
    }
    if s.pass_through && (img.width as usize, img.height as usize) != (cols, rows) {
        w.push(format!(
            "Pass-through needs one raster cell per pixel, but the image is {} x {} and the raster {cols} x {rows}. Pixels will be repeated or dropped.",
            img.width, img.height
        ));
    }
    w
}

/// Renders an already decoded image; see [`crate::render_bitmap`].
pub fn render_decoded(
    img: &DecodedImage,
    s: &ImageSettings,
    width_mm: f64,
    height_mm: f64,
    cols: usize,
    rows: usize,
    progress: &mut dyn FnMut(f64) -> bool,
) -> Result<Shade> {
    render_with(img, s, (width_mm, height_mm), cols, rows, &mut Progress::new(progress))
}
pub(crate) fn render_with(
    img: &DecodedImage,
    s: &ImageSettings,
    mm: (f64, f64),
    cols: usize,
    rows: usize,
    p: &mut Progress<'_>,
) -> Result<Shade> {
    check_target(cols, rows, mm.0, mm.1)?;
    let plane = burn_plane(img, s, &mut p.stage(0.0, 0.4))?;
    let mut shade = resample(&plane, img.width(), img.height(), cols, rows, s.pass_through, &mut p.stage(0.4, 0.7))?;
    drop(plane);
    dither_with(&mut shade, s, mm.0, mm.1, &mut p.stage(0.7, 1.0))?;
    p.tick(1.0)?;
    Ok(shade)
}

/// Burn amount (0..=65535) for a luma value in 0..=1.
fn tone(v: f64, s: &ImageSettings) -> u16 {
    let mut v = if s.invert { 1.0 - v } else { v };
    v += s.brightness / 100.0;
    v = (v - 0.5) * ((s.contrast / 100.0 + 1.0) * std::f64::consts::FRAC_PI_4).tan() + 0.5;
    v = v.clamp(0.0, 1.0).powf(1.0 / s.gamma);
    ((1.0 - v) * 65535.0).round() as u16
}
/// Tone-mapped and sharpened burn values at source resolution, top row first.
pub(crate) fn burn_plane(img: &DecodedImage, s: &ImageSettings, p: &mut Progress<'_>) -> Result<Vec<u16>> {
    validate_settings(s)?;
    let w = img.width();
    let mut out = alloc::<u16>(w * img.height())?;
    let steps = if matches!(img.luma, Samples::U8(_)) { 255 } else { 65535 };
    let lut: Vec<u16> = (0..=steps).map(|i| tone(f64::from(i) / f64::from(steps), s)).collect();
    let sharpen = s.sharpen > 0.0 && s.sharpen_radius > 0.0;
    let mut stage = p.stage(0.0, if sharpen { 0.2 } else { 1.0 });
    par_rows(&mut out, w, 64, &mut stage, |y, rows, _| {
        let from = y * w;
        match &img.luma {
            Samples::U8(l) => rows.iter_mut().zip(&l[from..]).for_each(|(o, v)| *o = lut[*v as usize]),
            Samples::U16(l) => rows.iter_mut().zip(&l[from..]).for_each(|(o, v)| *o = lut[*v as usize]),
        }
        if let Some(a) = &img.alpha {
            rows.iter_mut().zip(&a[from..]).for_each(|(o, a)| *o = (u32::from(*o) * u32::from(*a) / 255) as u16);
        }
    })?;
    if sharpen { unsharp(out, w, s, &mut p.stage(0.2, 1.0)) } else { Ok(out) }
}

/// Unsharp mask with a Gaussian of standard deviation `sharpen_radius`.
fn unsharp(src: Vec<u16>, w: usize, s: &ImageSettings, p: &mut Progress<'_>) -> Result<Vec<u16>> {
    let h = src.len() / w;
    let r = (s.sharpen_radius * 3.0).ceil() as usize;
    let mut k: Vec<f32> = (0..=2 * r).map(|i| (-0.5 * ((i as f64 - r as f64) / s.sharpen_radius).powi(2)).exp() as f32).collect();
    let sum: f32 = k.iter().sum();
    k.iter_mut().for_each(|v| *v /= sum);
    let mut tmp = alloc::<u16>(src.len())?;
    par_rows(&mut tmp, w, 16, &mut p.stage(0.0, 0.5), |y, rows, _| {
        let mut pad = vec![0f32; w + 2 * r];
        for (i, out) in rows.chunks_exact_mut(w).enumerate() {
            let line = &src[(y + i) * w..(y + i + 1) * w];
            for (x, v) in pad.iter_mut().enumerate() {
                *v = f32::from(line[x.saturating_sub(r).min(w - 1)]);
            }
            for (x, o) in out.iter_mut().enumerate() {
                *o = k.iter().zip(&pad[x..]).map(|(a, b)| a * b).sum::<f32>().round() as u16;
            }
        }
    })?;
    let mut res = alloc::<u16>(src.len())?;
    let (amount, limit) = ((s.sharpen / 100.0) as f32, (s.sharpen_threshold * 257.0) as f32);
    par_rows(&mut res, w, 16, &mut p.stage(0.5, 1.0), |y, rows, _| {
        let mut acc = vec![0f32; w];
        for (i, out) in rows.chunks_exact_mut(w).enumerate() {
            acc.fill(0.0);
            for (j, kv) in k.iter().enumerate() {
                let sy = (y + i + j).saturating_sub(r).min(h - 1);
                acc.iter_mut().zip(&tmp[sy * w..]).for_each(|(a, b)| *a += kv * f32::from(*b));
            }
            for ((o, blur), v) in out.iter_mut().zip(&acc).zip(&src[(y + i) * w..]) {
                let d = f32::from(*v) - blur;
                *o = if d.abs() < limit { *v } else { (f32::from(*v) + d * amount).round().clamp(0.0, 65535.0) as u16 };
            }
        }
    })?;
    Ok(res)
}

/// Weights of the source samples that make up each destination sample.
struct Axis {
    /// First source index, offset into `w`, count.
    spans: Vec<(usize, usize, usize)>,
    w: Vec<f32>,
}
impl Axis {
    fn new(src: usize, dst: usize, nearest: bool) -> Self {
        let scale = src as f64 / dst as f64;
        let mut a = Self { spans: Vec::with_capacity(dst), w: vec![] };
        for i in 0..dst {
            let off = a.w.len();
            let first = if nearest {
                a.w.push(1.0);
                (((i as f64 + 0.5) * scale) as usize).min(src - 1)
            } else if scale > 1.0 {
                let (lo, hi) = (i as f64 * scale, ((i + 1) as f64 * scale).min(src as f64));
                let first = (lo as usize).min(src - 1);
                let mut j = first;
                while j < src && ((j as f64) < hi - 1e-9 || j == first) {
                    a.w.push((((j + 1) as f64).min(hi) - (j as f64).max(lo)) as f32);
                    j += 1;
                }
                first
            } else {
                let x = ((i as f64 + 0.5) * scale - 0.5).clamp(0.0, (src - 1) as f64);
                let f = x.fract() as f32;
                a.w.push(1.0 - f);
                if f > 0.0 {
                    a.w.push(f);
                }
                x as usize
            };
            let sum: f32 = a.w[off..].iter().sum();
            a.w[off..].iter_mut().for_each(|v| *v /= sum);
            a.spans.push((first, off, a.w.len() - off));
        }
        a
    }
    fn get(&self, i: usize) -> (usize, &[f32]) {
        let (first, off, n) = self.spans[i];
        (first, &self.w[off..off + n])
    }
}
/// Area average when shrinking, bilinear when enlarging, independently per axis. Flips to bottom row first.
fn resample(src: &[u16], w: usize, h: usize, cols: usize, rows: usize, nearest: bool, p: &mut Progress<'_>) -> Result<Shade> {
    let (ax, ay) = (Axis::new(w, cols, nearest), Axis::new(h, rows, nearest));
    let mut data = alloc::<u8>(cols * rows)?;
    par_rows(&mut data, cols, 16, p, |r0, out, _| {
        // Neighbouring destination rows share source rows, so the last two are kept.
        let mut lines = [(usize::MAX, vec![0f32; cols]), (usize::MAX, vec![0f32; cols])];
        let mut acc = vec![0f32; cols];
        for (i, row) in out.chunks_exact_mut(cols).enumerate() {
            let (first, weights) = ay.get(rows - 1 - (r0 + i));
            acc.fill(0.0);
            for (j, wy) in weights.iter().enumerate() {
                let y = first + j;
                let (tag, line) = &mut lines[y % 2];
                if *tag != y {
                    *tag = y;
                    let from = &src[y * w..(y + 1) * w];
                    for (x, o) in line.iter_mut().enumerate() {
                        let (f, wx) = ax.get(x);
                        *o = wx.iter().zip(&from[f..]).map(|(a, b)| a * f32::from(*b)).sum();
                    }
                }
                acc.iter_mut().zip(line.iter()).for_each(|(a, v)| *a += v * wy);
            }
            row.iter_mut().zip(&acc).for_each(|(o, v)| *o = (v / 257.0).round().clamp(0.0, 255.0) as u8);
        }
    })?;
    Ok(Shade { width: cols, height: rows, data })
}
