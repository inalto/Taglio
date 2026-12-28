//! Conversion of continuous burn values to on/off cells.
use crate::error::in_range;
use crate::par::{Progress, par_rows};
use crate::{Result, Shade};
use std::f64::consts::PI;
use taglio_document::{Dither, ImageSettings};

/// Applies `s.dither` to continuous burn values covering `width_mm` x `height_mm`.
pub fn dither(shade: &Shade, s: &ImageSettings, width_mm: f64, height_mm: f64, progress: &mut dyn FnMut(f64) -> bool) -> Result<Shade> {
    crate::render::check_target(shade.width, shade.height, width_mm, height_mm)?;
    let mut out = shade.clone();
    dither_with(&mut out, s, width_mm, height_mm, &mut Progress::new(progress))?;
    Ok(out)
}
pub(crate) fn dither_with(shade: &mut Shade, s: &ImageSettings, width_mm: f64, height_mm: f64, p: &mut Progress<'_>) -> Result<()> {
    match s.dither {
        Dither::Grayscale | Dither::DepthSlices => Ok(()),
        Dither::Threshold => {
            // Burn where luma < threshold, so 0 burns nothing.
            let t = s.threshold;
            par_rows(&mut shade.data, shade.width, 64, p, |_, c, _| c.iter_mut().for_each(|v| *v = if 255 - *v < t { 255 } else { 0 }))
        }
        Dither::Ordered => {
            let m = bayer();
            par_rows(&mut shade.data, shade.width, 64, p, |y, c, _| {
                for (i, row) in c.chunks_exact_mut(shade.width).enumerate() {
                    let m = &m[(y + i) % 8];
                    row.iter_mut().enumerate().for_each(|(x, v)| *v = if f32::from(*v) > m[x % 8] { 255 } else { 0 });
                }
            })
        }
        Dither::Halftone => halftone(shade, s, width_mm, height_mm, p),
        Dither::FloydSteinberg => diffuse(shade, &FLOYD, p),
        Dither::Jarvis => diffuse(shade, &JARVIS, p),
        Dither::Stucki => diffuse(shade, &STUCKI, p),
        Dither::Atkinson => diffuse(shade, &ATKINSON, p),
    }
}

/// 8x8 thresholds, evenly spread over 0..255.
fn bayer() -> [[f32; 8]; 8] {
    std::array::from_fn(|y| {
        std::array::from_fn(|x| {
            // Interleaved bits of x^y and y, most significant pair from the lowest bits.
            let rank = (0..3).fold(0, |r, b| r << 2 | (((x ^ y) >> b) & 1) << 1 | ((y >> b) & 1));
            (rank as f32 + 0.5) / 64.0 * 255.0
        })
    })
}

/// Fraction of a unit cell closer than `d` to its centre.
fn dot_area(d: f64) -> f64 {
    if d <= 0.5 {
        PI * d * d
    } else if d < std::f64::consts::FRAC_1_SQRT_2 {
        PI * d * d - 4.0 * (d * d * (0.5 / d).acos() - 0.5 * (d * d - 0.25).sqrt())
    } else {
        1.0
    }
}
fn halftone(shade: &mut Shade, s: &ImageSettings, width_mm: f64, height_mm: f64, p: &mut Progress<'_>) -> Result<()> {
    in_range("halftone lpi", s.halftone_lpi, 1.0, 2000.0)?;
    in_range("halftone angle", s.halftone_angle, -360.0, 360.0)?;
    let (w, h) = (shade.width, shade.height);
    let per_mm = s.halftone_lpi / 25.4;
    let (sin, cos) = s.halftone_angle.to_radians().sin_cos();
    let (dx, dy) = (width_mm / w as f64 * per_mm, height_mm / h as f64 * per_mm);
    // Threshold by distance from the dot centre, looked up on a fine grid of squared distances.
    let lut: Vec<f32> = (0..=2048).map(|i| (dot_area((f64::from(i) / 4096.0).sqrt()) * 255.0) as f32).collect();
    par_rows(&mut shade.data, w, 32, p, |y0, c, _| {
        for (i, row) in c.chunks_exact_mut(w).enumerate() {
            let y = ((y0 + i) as f64 + 0.5) * dy;
            for (x, v) in row.iter_mut().enumerate() {
                let x = (x as f64 + 0.5) * dx;
                let (u, t) = (x * cos + y * sin, y * cos - x * sin);
                let (u, t) = (u - u.floor() - 0.5, t - t.floor() - 0.5);
                let limit = lut[(((u * u + t * t) * 4096.0) as usize).min(2048)];
                *v = if *v == 255 || f32::from(*v) > limit { 255 } else { 0 };
            }
        }
    })
}

type Taps = [(isize, usize, f32)];
const FLOYD: [(isize, usize, f32); 4] = [(1, 0, 7.0 / 16.0), (-1, 1, 3.0 / 16.0), (0, 1, 5.0 / 16.0), (1, 1, 1.0 / 16.0)];
const fn wide(near: f32, mid: f32, far: f32, faint: f32, div: f32) -> [(isize, usize, f32); 12] {
    let (n, m, f, t) = (near / div, mid / div, far / div, faint / div);
    [(1, 0, n), (2, 0, m), (-2, 1, f), (-1, 1, m), (0, 1, n), (1, 1, m), (2, 1, f), (-2, 2, t), (-1, 2, f), (0, 2, m), (1, 2, f), (2, 2, t)]
}
const JARVIS: [(isize, usize, f32); 12] = wide(7.0, 5.0, 3.0, 1.0, 48.0);
const STUCKI: [(isize, usize, f32); 12] = wide(8.0, 4.0, 2.0, 1.0, 42.0);
/// Spreads only 6/8 of the error, which is what gives it its contrast.
const ATKINSON: [(isize, usize, f32); 6] = [(1, 0, 0.125), (2, 0, 0.125), (-1, 1, 0.125), (0, 1, 0.125), (1, 1, 0.125), (0, 2, 0.125)];

/// Serpentine error diffusion from the top row down.
fn diffuse(shade: &mut Shade, taps: &Taps, p: &mut Progress<'_>) -> Result<()> {
    let (w, h) = (shade.width, shade.height);
    // Two spare cells per side catch the error that leaves the image.
    let mut err = [vec![0f32; w + 4], vec![0f32; w + 4], vec![0f32; w + 4]];
    for (n, row) in shade.data.chunks_exact_mut(w).rev().enumerate() {
        if n % 64 == 0 {
            p.tick(n as f64 / h as f64)?;
        }
        let forward = n % 2 == 0;
        let sign = if forward { 1 } else { -1 };
        for i in 0..w {
            let x = if forward { i } else { w - 1 - i };
            let v = f32::from(row[x]);
            let t = v + err[0][x + 2];
            // Pure white never burns and pure black always does, whatever the rounding.
            let burn = v > 0.0 && (v >= 255.0 || t > 127.5);
            row[x] = if burn { 255 } else { 0 };
            let e = if burn { t - 255.0 } else { t };
            if e != 0.0 {
                for &(dx, dy, k) in taps {
                    err[dy][(x + 2).wrapping_add_signed(dx * sign)] += e * k;
                }
            }
        }
        err.rotate_left(1);
        err[2].fill(0.0);
    }
    Ok(())
}

/// Cells burned by pass `pass` (0-based) of `passes` equal slices. Slices are nested: the first covers everything
/// at least half a slice deep, the last only the deepest areas. The mean of all passes is the depth to within half a slice.
pub fn slice_pass(depth: &Shade, pass: u32, passes: u32) -> Shade {
    let lut: [u8; 256] = std::array::from_fn(|d| {
        let slices = (d as u64 * u64::from(passes) * 2 + 255) / 510;
        if u64::from(pass) < slices { 255 } else { 0 }
    });
    Shade { width: depth.width, height: depth.height, data: depth.data.iter().map(|d| lut[*d as usize]).collect() }
}
