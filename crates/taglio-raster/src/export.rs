//! Bitmaps for files and for the screen.
use crate::decode::decode_dynamic;
use crate::error::alloc;
use crate::{DecodeLimits, RasterError, Result, Shade};
use image::{DynamicImage, ExtendedColorType, ImageEncoder};
use std::io::Cursor;

/// RGBA pixels, top row first, not premultiplied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

pub(crate) fn png(img: &DynamicImage) -> Result<Vec<u8>> {
    let mut out = Cursor::new(vec![]);
    img.write_to(&mut out, image::ImageFormat::Png).map_err(|e| RasterError::Encode(e.to_string()))?;
    Ok(out.into_inner())
}
/// Grayscale PNG as the material will look: black is full burn, top row first.
pub fn encode_png(s: &Shade) -> Result<Vec<u8>> {
    if s.width == 0 || s.width.checked_mul(s.height) != Some(s.data.len()) {
        return Err(RasterError::Encode("the bitmap is empty or its size does not match its data".into()));
    }
    let size = |v: usize| u32::try_from(v).map_err(|_| RasterError::Encode(format!("{v} pixels is too long a side for PNG")));
    let mut px = alloc::<u8>(s.data.len())?;
    for (o, i) in px.chunks_exact_mut(s.width).zip(s.data.chunks_exact(s.width).rev()) {
        o.iter_mut().zip(i).for_each(|(o, i)| *o = 255 - i);
    }
    let mut out = vec![];
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&px, size(s.width)?, size(s.height)?, ExtendedColorType::L8)
        .map_err(|e| RasterError::Encode(e.to_string()))?;
    Ok(out)
}
/// Size with the longest side at most `max_side`, same proportions, never enlarged.
fn fit(w: usize, h: usize, max_side: usize) -> (usize, usize) {
    let k = (max_side.max(1) as f64 / w.max(h).max(1) as f64).min(1.0);
    let f = |v: usize| ((v as f64 * k).round() as usize).max(1);
    (f(w), f(h))
}
/// Burn as an overlay: every pixel has `color` and its opacity is the mean burn of the cells it covers.
pub fn preview_rgba(s: &Shade, max_side: usize, color: [u8; 3]) -> Preview {
    if s.data.is_empty() {
        return Preview { width: 0, height: 0, rgba: vec![] };
    }
    let (w, h) = (fit(s.width, s.height, max_side).0, fit(s.width, s.height, max_side).1);
    let mut rgba = Vec::with_capacity(w * h * 4);
    let range = |i: usize, n: usize, of: usize| i * of / n..((i + 1) * of).div_ceil(n);
    let mut sums = vec![0u64; s.width];
    for y in 0..h {
        let ys = range(h - 1 - y, h, s.height);
        sums.fill(0);
        for row in s.data.chunks_exact(s.width).skip(ys.start).take(ys.len()) {
            sums.iter_mut().zip(row).for_each(|(a, b)| *a += u64::from(*b));
        }
        for x in 0..w {
            let xs = range(x, w, s.width);
            let n = (xs.len() * ys.len()) as u64;
            rgba.extend([color[0], color[1], color[2], ((sums[xs].iter().sum::<u64>() + n / 2) / n) as u8]);
        }
    }
    Preview { width: w, height: h, rgba }
}
/// The source image in its own colours, reduced to `max_side`.
pub fn thumbnail_rgba(bytes: &[u8], max_side: usize) -> Result<Preview> {
    let (img, _) = decode_dynamic(bytes, &DecodeLimits::default())?;
    let (w, h) = fit(img.width() as usize, img.height() as usize, max_side);
    let t = if (w, h) == (img.width() as usize, img.height() as usize) { img } else { img.thumbnail_exact(w as u32, h as u32) };
    Ok(Preview { width: w, height: h, rgba: t.into_rgba8().into_raw() })
}
