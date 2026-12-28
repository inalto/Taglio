//! Pixel containers.
use crate::{CameraError, Result};

/// Refuse pictures beyond this many pixels: they are damaged or hostile, not camera frames.
pub const MAX_PIXELS: u64 = 200_000_000;

/// One captured picture, 8-bit RGB, row 0 at the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}
/// Straight-alpha RGBA picture, row 0 at the top. Alpha 0 marks areas the camera does not see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}
impl Frame {
    pub fn new(width: u32, height: u32, rgb: Vec<u8>) -> Result<Self> {
        if width == 0 || height == 0 || width as u64 * height as u64 > MAX_PIXELS || rgb.len() as u64 != width as u64 * height as u64 * 3 {
            return Err(CameraError::Decode(format!("{} bytes do not make a {width} x {height} RGB picture", rgb.len())));
        }
        Ok(Self { width, height, rgb })
    }
    pub fn filled(width: u32, height: u32, c: [u8; 3]) -> Result<Self> {
        if width as u64 * height as u64 > MAX_PIXELS {
            return Err(CameraError::Invalid(format!("{width} x {height} pixels is too large")));
        }
        Self::new(width, height, c.repeat(width as usize * height as usize))
    }
    /// Decode an encoded still picture (JPEG, PNG, BMP, TIFF, ...).
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let err = |e: &dyn std::fmt::Display| CameraError::Decode(e.to_string());
        let mut r = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| err(&e))?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(30_000);
        limits.max_image_height = Some(30_000);
        r.limits(limits);
        let img = r.decode().map_err(|e| err(&e))?.into_rgb8();
        Self::new(img.width(), img.height(), img.into_raw())
    }
    pub fn encode_png(&self) -> Result<Vec<u8>> {
        encode(&self.rgb, self.width, self.height, image::ExtendedColorType::Rgb8)
    }
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let i = (y as usize * self.width as usize + x as usize) * 3;
        [self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]
    }
    /// Bilinear sample; `None` outside the picture.
    pub fn sample(&self, x: f64, y: f64) -> Option<[f64; 3]> {
        let (xm, ym) = ((self.width - 1) as f64, (self.height - 1) as f64);
        // The negated form also refuses NaN.
        if !(x >= -0.5 && y >= -0.5 && x <= xm + 0.5 && y <= ym + 0.5) {
            return None;
        }
        let (x, y) = (x.clamp(0.0, xm), y.clamp(0.0, ym));
        let (x0, y0) = (x as usize, y as usize);
        let (fx, fy) = (x - x0 as f64, y - y0 as f64);
        let w = self.width as usize;
        let dx = if x0 + 1 < w { 3 } else { 0 };
        let dy = if y0 + 1 < self.height as usize { w * 3 } else { 0 };
        let i = (y0 * w + x0) * 3;
        Some(std::array::from_fn(|c| {
            let p = |o: usize| self.rgb[i + c + o] as f64;
            (p(0) * (1.0 - fx) + p(dx) * fx) * (1.0 - fy) + (p(dy) * (1.0 - fx) + p(dx + dy) * fx) * fy
        }))
    }
    pub(crate) fn gray(&self) -> Gray {
        let data = self.rgb.as_chunks::<3>().0.iter().map(|c| 0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32).collect();
        Gray { w: self.width as usize, h: self.height as usize, data }
    }
}
impl Rgba {
    pub fn encode_png(&self) -> Result<Vec<u8>> {
        encode(&self.data, self.width, self.height, image::ExtendedColorType::Rgba8)
    }
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        std::array::from_fn(|c| self.data[i + c])
    }
}
fn encode(data: &[u8], w: u32, h: u32, c: image::ExtendedColorType) -> Result<Vec<u8>> {
    use image::ImageEncoder;
    let mut out = vec![];
    image::codecs::png::PngEncoder::new(&mut out).write_image(data, w, h, c).map_err(|e| CameraError::Io(e.to_string()))?;
    Ok(out)
}
/// Pixel grid for an area of the workspace.
pub(crate) fn raster_size(w_mm: f64, h_mm: f64, px_per_mm: f64) -> Result<(u32, u32)> {
    if !(w_mm > 0.0 && h_mm > 0.0 && px_per_mm > 0.0 && w_mm.is_finite() && h_mm.is_finite() && px_per_mm.is_finite()) {
        return Err(CameraError::Invalid("the area and the resolution must be greater than zero".into()));
    }
    let (w, h) = ((w_mm * px_per_mm).round().max(1.0), (h_mm * px_per_mm).round().max(1.0));
    if w * h > MAX_PIXELS as f64 {
        return Err(CameraError::Invalid(format!("{w} x {h} pixels is too large; lower the resolution")));
    }
    Ok((w as u32, h as u32))
}

/// Brightness picture used by the detectors.
#[derive(Debug, Clone)]
pub(crate) struct Gray {
    pub w: usize,
    pub h: usize,
    pub data: Vec<f32>,
}
impl Gray {
    pub fn at(&self, x: usize, y: usize) -> f32 {
        self.data[y * self.w + x]
    }
    /// Bilinear sample with the border repeated.
    pub fn sample(&self, x: f64, y: f64) -> f64 {
        let (x, y) = (x.clamp(0.0, (self.w - 1) as f64), y.clamp(0.0, (self.h - 1) as f64));
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f64, y - y0 as f64);
        let p = |x, y| self.at(x, y) as f64;
        (p(x0, y0) * (1.0 - fx) + p(x1, y0) * fx) * (1.0 - fy) + (p(x0, y1) * (1.0 - fx) + p(x1, y1) * fx) * fy
    }
    pub fn inside(&self, x: f64, y: f64, margin: f64) -> bool {
        x >= margin && y >= margin && x <= self.w as f64 - 1.0 - margin && y <= self.h as f64 - 1.0 - margin
    }
    /// Separable convolution with a symmetric kernel given from its centre outwards.
    fn convolve(&self, k: &[f32]) -> Self {
        let (w, h) = (self.w, self.h);
        let mut tmp = vec![0.0; w * h];
        for (src, dst) in self.data.chunks_exact(w).zip(tmp.chunks_exact_mut(w)) {
            for (x, d) in dst.iter_mut().enumerate() {
                let mut s = src[x] * k[0];
                for (i, k) in k.iter().enumerate().skip(1) {
                    s += k * (src[x.saturating_sub(i)] + src[(x + i).min(w - 1)]);
                }
                *d = s;
            }
        }
        let mut data = vec![0.0; w * h];
        for (y, dst) in data.chunks_exact_mut(w).enumerate() {
            for (i, k) in k.iter().enumerate() {
                let (a, b) = (y.saturating_sub(i) * w, (y + i).min(h - 1) * w);
                let k = if i == 0 { *k * 0.5 } else { *k };
                for ((d, p), q) in dst.iter_mut().zip(&tmp[a..a + w]).zip(&tmp[b..b + w]) {
                    *d += k * (p + q);
                }
            }
        }
        Self { w, h, data }
    }
    pub fn blur(&self, sigma: f64) -> Self {
        if sigma < 0.2 {
            return self.clone();
        }
        let n = (sigma * 3.0).ceil() as usize;
        let mut k: Vec<f32> = (0..=n).map(|i| (-0.5 * (i as f64 / sigma).powi(2)).exp() as f32).collect();
        let sum = k[0] + 2.0 * k[1..].iter().sum::<f32>();
        k.iter_mut().for_each(|v| *v /= sum);
        self.convolve(&k)
    }
    /// Half size; output pixel (x, y) covers input pixels 2x..=2x+1.
    pub fn half(&self) -> Self {
        let (w, h) = ((self.w / 2).max(1), (self.h / 2).max(1));
        let at = |x: usize, y: usize| self.at(x.min(self.w - 1), y.min(self.h - 1));
        let data = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w * 2, i / w * 2);
                (at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1)) * 0.25
            })
            .collect();
        Self { w, h, data }
    }
    /// Local mean over a square window, from an integral image.
    pub fn local_mean(&self, r: usize) -> Self {
        let (w, h) = (self.w, self.h);
        let mut sum = vec![0.0f64; (w + 1) * (h + 1)];
        for y in 0..h {
            let mut row = 0.0;
            for x in 0..w {
                row += self.at(x, y) as f64;
                sum[(y + 1) * (w + 1) + x + 1] = sum[y * (w + 1) + x + 1] + row;
            }
        }
        let mut data = Vec::with_capacity(w * h);
        for y in 0..h {
            let (y0, y1) = (y.saturating_sub(r), (y + r + 1).min(h));
            for x in 0..w {
                let (x0, x1) = (x.saturating_sub(r), (x + r + 1).min(w));
                let s = sum[y1 * (w + 1) + x1] - sum[y0 * (w + 1) + x1] - sum[y1 * (w + 1) + x0] + sum[y0 * (w + 1) + x0];
                data.push((s / ((x1 - x0) * (y1 - y0)) as f64) as f32);
            }
        }
        Self { w, h, data }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn png_round_trip_and_sampling() {
        let mut f = Frame::filled(4, 3, [10, 20, 30]).unwrap();
        f.rgb[3] = 110;
        assert_eq!(Frame::decode(&f.encode_png().unwrap()).unwrap(), f);
        assert_eq!(f.sample(0.5, 0.0).unwrap()[0], 60.0);
        assert!(f.sample(3.6, 0.0).is_none() && f.sample(f64::NAN, 0.0).is_none());
        assert!(Frame::decode(b"no picture").is_err() && Frame::new(2, 2, vec![0; 11]).is_err());
    }
    #[test]
    fn filters_keep_a_flat_picture_flat() {
        let g = Frame::filled(20, 10, [100; 3]).unwrap().gray();
        for v in [g.blur(1.5), g.local_mean(3), g.half()] {
            assert!(v.data.iter().all(|v| (v - 100.0).abs() < 0.01));
        }
    }
}
