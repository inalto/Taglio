//! Image decoding to luma + alpha, metadata and a bounded cache.
use crate::render::burn_plane;
use crate::{RasterError, Result};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use taglio_document::ImageSettings;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecodeLimits {
    pub max_megapixels: f64,
}
impl Default for DecodeLimits {
    fn default() -> Self {
        Self { max_megapixels: 400.0 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImageInfo {
    /// Size after applying the stored orientation.
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub bits_per_channel: u8,
    pub has_alpha: bool,
    /// Horizontal and vertical resolution, when the file states a physical one.
    pub dpi: Option<(f64, f64)>,
    /// Frames or pages in the file; only the first is used.
    pub frames: u32,
    pub notes: Vec<String>,
}
impl ImageInfo {
    /// Physical size from the file's resolution, or from `fallback_dpi`.
    pub fn size_mm(&self, fallback_dpi: f64) -> (f64, f64) {
        let (x, y) = self.dpi.unwrap_or((fallback_dpi, fallback_dpi));
        (f64::from(self.width) * 25.4 / x, f64::from(self.height) * 25.4 / y)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Samples {
    U8(Vec<u8>),
    U16(Vec<u16>),
}
/// Decoded luma and alpha, top row first.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedImage {
    pub info: ImageInfo,
    pub(crate) luma: Samples,
    pub(crate) alpha: Option<Vec<u8>>,
}
impl DecodedImage {
    pub fn width(&self) -> usize {
        self.info.width as usize
    }
    pub fn height(&self) -> usize {
        self.info.height as usize
    }
    /// Memory held by the pixels.
    pub fn byte_size(&self) -> usize {
        self.alpha.as_ref().map_or(0, Vec::len)
            + match &self.luma {
                Samples::U8(v) => v.len(),
                Samples::U16(v) => v.len() * 2,
            }
    }
    /// 8-bit gray for tracing, after tone and sharpening. Transparent pixels become white.
    pub fn to_gray(&self, s: &ImageSettings) -> Result<Gray> {
        let burn = burn_plane(self, s, &mut crate::par::Progress::new(&mut |_| true))?;
        Ok(Gray {
            width: self.width(),
            height: self.height(),
            data: burn.iter().map(|b| 255 - ((u32::from(*b) + 128) / 257) as u8).collect(),
        })
    }
}
/// 8-bit luma, 0 = black, top row first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gray {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

pub fn decode(bytes: &[u8]) -> Result<DecodedImage> {
    decode_with(bytes, &DecodeLimits::default())
}
pub fn decode_with(bytes: &[u8], limits: &DecodeLimits) -> Result<DecodedImage> {
    let (img, mut info) = decode_dynamic(bytes, limits)?;
    let (luma, alpha) = split_luma(img);
    // A fully opaque alpha channel only costs memory.
    let alpha = alpha.filter(|a| a.iter().any(|v| *v != 255));
    info.has_alpha = alpha.is_some();
    Ok(DecodedImage { info, luma, alpha })
}
/// Metadata without decoding the pixels. `has_alpha` tells whether the format carries an alpha channel.
pub fn inspect(bytes: &[u8]) -> Result<ImageInfo> {
    Ok(open(bytes, &DecodeLimits::default())?.1)
}

fn dec(e: image::ImageError) -> RasterError {
    RasterError::Decode(e.to_string())
}
pub(crate) fn image_format(bytes: &[u8]) -> Option<ImageFormat> {
    image::guess_format(bytes).ok().or_else(|| looks_like_tga(bytes).then_some(ImageFormat::Tga))
}
/// TGA has no signature, so the header has to be plausible.
fn looks_like_tga(b: &[u8]) -> bool {
    b.len() > 18
        && b[1] <= 1
        && matches!(b[2], 1 | 2 | 3 | 9 | 10 | 11)
        && matches!(b[16], 8 | 15 | 16 | 24 | 32)
        && (b[12] | b[13]) != 0
        && (b[14] | b[15]) != 0
        && b[17] & 0xC0 == 0
}

fn open<'a>(bytes: &'a [u8], limits: &DecodeLimits) -> Result<(Box<dyn ImageDecoder + 'a>, ImageInfo, Orientation)> {
    let format = image_format(bytes).ok_or(RasterError::UnknownFormat)?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let max_px = (limits.max_megapixels * 1e6).max(0.0);
    let mut l = image::Limits::no_limits();
    l.max_alloc = Some((max_px * 16.0) as u64 + (64 << 20));
    reader.limits(l);
    let mut d = reader.into_decoder().map_err(dec)?;
    let (w, h) = d.dimensions();
    if w == 0 || h == 0 {
        return Err(RasterError::Decode("it has no pixels".into()));
    }
    if f64::from(w) * f64::from(h) > max_px {
        return Err(RasterError::TooLarge { width: w, height: h, limit_megapixels: limits.max_megapixels });
    }
    let mut notes = vec![];
    let orientation = d.orientation().unwrap_or_else(|e| {
        notes.push(format!("The orientation stored in the file could not be read ({e}); the image is used as stored."));
        Orientation::NoTransforms
    });
    let color = d.color_type();
    let swap =
        matches!(orientation, Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH);
    let (mut dpi, frames) = container_info(bytes, format);
    if frames > 1 {
        let what = if format == ImageFormat::Tiff { "pages" } else { "animation frames" };
        notes.push(format!("The file has {frames} {what}; only the first one is used."));
    }
    if swap {
        dpi = dpi.map(|(x, y)| (y, x));
    }
    let info = ImageInfo {
        width: if swap { h } else { w },
        height: if swap { w } else { h },
        format: format!("{format:?}").to_uppercase(),
        bits_per_channel: (u16::from(color.bytes_per_pixel()) * 8 / u16::from(color.channel_count().max(1))) as u8,
        has_alpha: color.has_alpha(),
        dpi,
        frames,
        notes,
    };
    Ok((Box::new(d), info, orientation))
}
pub(crate) fn decode_dynamic(bytes: &[u8], limits: &DecodeLimits) -> Result<(DynamicImage, ImageInfo)> {
    let (d, info, orientation) = open(bytes, limits)?;
    let total = usize::try_from(d.total_bytes()).unwrap_or(usize::MAX);
    // Probe first: the decoder's own allocation would abort the process.
    Vec::<u8>::new().try_reserve_exact(total).map_err(|_| RasterError::OutOfMemory(total))?;
    // Third-party decoders see hostile files; a bug there must not take the application down.
    let mut img = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| DynamicImage::from_decoder(d)))
        .map_err(|_| RasterError::Decode("the file is damaged".into()))?
        .map_err(dec)?;
    img.apply_orientation(orientation);
    Ok((img, info))
}

fn luma8(p: &[u8]) -> u8 {
    ((2126 * u32::from(p[0]) + 7152 * u32::from(p[1]) + 722 * u32::from(p[2]) + 5000) / 10000) as u8
}
fn luma16(p: &[u16]) -> u16 {
    ((2126 * u64::from(p[0]) + 7152 * u64::from(p[1]) + 722 * u64::from(p[2]) + 5000) / 10000) as u16
}
fn hi(v: u16) -> u8 {
    ((u32::from(v) + 128) / 257) as u8
}
fn split_luma(img: DynamicImage) -> (Samples, Option<Vec<u8>>) {
    use Samples::{U8, U16};
    match img {
        DynamicImage::ImageLuma8(b) => (U8(b.into_raw()), None),
        DynamicImage::ImageLumaA8(b) => (
            U8(b.as_raw().as_chunks::<2>().0.iter().map(|p| p[0]).collect()),
            Some(b.as_raw().as_chunks::<2>().0.iter().map(|p| p[1]).collect()),
        ),
        DynamicImage::ImageRgb8(b) => (U8(b.as_raw().as_chunks::<3>().0.iter().map(|p| luma8(p)).collect()), None),
        DynamicImage::ImageRgba8(b) => (
            U8(b.as_raw().as_chunks::<4>().0.iter().map(|p| luma8(p)).collect()),
            Some(b.as_raw().as_chunks::<4>().0.iter().map(|p| p[3]).collect()),
        ),
        DynamicImage::ImageLuma16(b) => (U16(b.into_raw()), None),
        DynamicImage::ImageLumaA16(b) => (
            U16(b.as_raw().as_chunks::<2>().0.iter().map(|p| p[0]).collect()),
            Some(b.as_raw().as_chunks::<2>().0.iter().map(|p| hi(p[1])).collect()),
        ),
        DynamicImage::ImageRgb16(b) => (U16(b.as_raw().as_chunks::<3>().0.iter().map(|p| luma16(p)).collect()), None),
        other => {
            let b = other.into_rgba16();
            (
                U16(b.as_raw().as_chunks::<4>().0.iter().map(|p| luma16(p)).collect()),
                Some(b.as_raw().as_chunks::<4>().0.iter().map(|p| hi(p[3])).collect()),
            )
        }
    }
}

// ---- container metadata -------------------------------------------------------------------------

fn int(b: &[u8], at: usize, n: usize, le: bool) -> Option<u32> {
    let s = b.get(at..at.checked_add(n)?)?;
    let f = |a: u32, v: &u8| a << 8 | u32::from(*v);
    Some(if le { s.iter().rev().fold(0, f) } else { s.iter().fold(0, f) })
}
fn sane(x: f64, y: f64) -> Option<(f64, f64)> {
    let ok = |v: f64| (1.0..=100_000.0).contains(&v);
    (ok(x) && ok(y)).then_some((x, y))
}
/// Resolution and number of frames, read straight from the container.
fn container_info(b: &[u8], f: ImageFormat) -> (Option<(f64, f64)>, u32) {
    match f {
        ImageFormat::Png => png_info(b),
        ImageFormat::Jpeg => (jpeg_dpi(b), 1),
        ImageFormat::Gif => (None, gif_frames(b).max(1)),
        ImageFormat::WebP => (None, webp_frames(b).max(1)),
        ImageFormat::Tiff => tiff_info(b),
        ImageFormat::Bmp => {
            let ppm = |at| int(b, at, 4, true).map(|v| f64::from(v) * 0.0254);
            let v3 = int(b, 14, 4, true).is_some_and(|n| n >= 40);
            (ppm(38).zip(ppm(42)).filter(|_| v3).and_then(|(x, y)| sane(x, y)), 1)
        }
        _ => (None, 1),
    }
}
fn png_info(b: &[u8]) -> (Option<(f64, f64)>, u32) {
    let (mut at, mut dpi, mut frames) = (8usize, None, 1);
    while let (Some(len), Some(kind)) = (int(b, at, 4, false), b.get(at.saturating_add(4)..at.saturating_add(8))) {
        let body = at + 8;
        match kind {
            b"pHYs" if b.get(body + 8) == Some(&1) => {
                dpi = int(b, body, 4, false)
                    .zip(int(b, body + 4, 4, false))
                    .and_then(|(x, y)| sane(f64::from(x) * 0.0254, f64::from(y) * 0.0254));
            }
            b"acTL" => frames = int(b, body, 4, false).unwrap_or(1).max(1),
            b"IDAT" | b"IEND" => break,
            _ => {}
        }
        at = match body.checked_add(len as usize + 4) {
            Some(n) => n,
            None => break,
        };
    }
    (dpi, frames)
}
fn jpeg_dpi(b: &[u8]) -> Option<(f64, f64)> {
    let mut at = 2usize;
    let mut exif = None;
    while b.get(at) == Some(&0xFF) {
        let marker = *b.get(at + 1)?;
        if marker == 0xFF {
            at += 1;
            continue;
        }
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let len = int(b, at + 2, 2, false)? as usize;
        let body = b.get(at + 4..(at + 2 + len).min(b.len())).unwrap_or(&[]);
        if marker == 0xE0 && body.starts_with(b"JFIF\0") && body.len() >= 12 {
            let (x, y) = (f64::from(int(body, 8, 2, false)?), f64::from(int(body, 10, 2, false)?));
            match body[7] {
                1 => return sane(x, y).or(exif),
                2 => return sane(x * 2.54, y * 2.54).or(exif),
                _ => {}
            }
        } else if marker == 0xE1 && body.starts_with(b"Exif\0\0") {
            exif = tiff_info(&body[6..]).0;
        }
        at += 2 + len.max(2);
    }
    exif
}
/// First IFD resolution and number of chained IFDs.
fn tiff_info(b: &[u8]) -> (Option<(f64, f64)>, u32) {
    let le = b.starts_with(b"II");
    let (mut pages, mut dpi) = (0u32, None);
    let mut at = int(b, 4, 4, le).unwrap_or(0) as usize;
    if int(b, 2, 2, le) != Some(42) {
        return (None, 1);
    }
    // The bound protects against chains that loop.
    while at != 0 && pages < 10_000 {
        let Some(n) = int(b, at, 2, le) else { break };
        if pages == 0 {
            let (mut x, mut y, mut unit) = (None, None, 2);
            for e in (0..n as usize).map(|i| at + 2 + i * 12) {
                let ratio = || {
                    let o = int(b, e + 8, 4, le)? as usize;
                    let (p, q) = (int(b, o, 4, le)?, int(b, o.checked_add(4)?, 4, le)?);
                    (q != 0).then(|| f64::from(p) / f64::from(q))
                };
                match int(b, e, 2, le) {
                    Some(282) => x = ratio(),
                    Some(283) => y = ratio(),
                    Some(296) => unit = int(b, e + 8, 2, le).unwrap_or(2),
                    _ => {}
                }
            }
            let k = if unit == 3 { 2.54 } else { 1.0 };
            dpi = x.zip(y).filter(|_| unit == 2 || unit == 3).and_then(|(x, y)| sane(x * k, y * k));
        }
        pages += 1;
        at = int(b, at + 2 + n as usize * 12, 4, le).unwrap_or(0) as usize;
    }
    (dpi, pages.max(1))
}
fn gif_frames(b: &[u8]) -> u32 {
    let table = |flags: u8| if flags & 0x80 != 0 { 3usize << ((flags & 7) + 1) } else { 0 };
    let mut at = 13 + b.get(10).map_or(0, |f| table(*f));
    let mut n = 0;
    loop {
        match b.get(at) {
            Some(0x21) => at += 2,
            Some(0x2C) => {
                n += 1;
                at += 11 + b.get(at + 9).map_or(0, |f| table(*f));
            }
            _ => return n,
        }
        while let Some(&len) = b.get(at) {
            at += 1 + len as usize;
            if len == 0 {
                break;
            }
        }
    }
}
fn webp_frames(b: &[u8]) -> u32 {
    let (mut at, mut n) = (12usize, 0);
    while let (Some(k), Some(len)) = (b.get(at..at.saturating_add(4)), int(b, at.saturating_add(4), 4, true)) {
        n += u32::from(k == b"ANMF");
        at = at.saturating_add(8 + len as usize + (len & 1) as usize);
    }
    n
}

// ---- cache --------------------------------------------------------------------------------------

/// Decoded images by content hash, least recently used first out.
#[derive(Debug)]
pub struct ImageCache {
    max_bytes: usize,
    limits: DecodeLimits,
    state: Mutex<CacheState>,
}
#[derive(Debug, Default)]
struct CacheState {
    items: BTreeMap<String, (Arc<DecodedImage>, u64)>,
    used: usize,
    clock: u64,
}
impl Default for ImageCache {
    fn default() -> Self {
        Self::new(1 << 30)
    }
}
impl ImageCache {
    pub fn new(max_bytes: usize) -> Self {
        Self::with_limits(max_bytes, DecodeLimits::default())
    }
    pub fn with_limits(max_bytes: usize, limits: DecodeLimits) -> Self {
        Self { max_bytes, limits, state: Mutex::default() }
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, CacheState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// `sha256` identifies `bytes`; images larger than the whole cache are returned but not kept.
    pub fn get_or_decode(&self, sha256: &str, bytes: &[u8]) -> Result<Arc<DecodedImage>> {
        {
            let mut s = self.lock();
            s.clock += 1;
            let now = s.clock;
            if let Some(e) = s.items.get_mut(sha256) {
                e.1 = now;
                return Ok(e.0.clone());
            }
        }
        // Not under the lock: decoding is slow. Two threads may decode the same image once each.
        let img = Arc::new(decode_with(bytes, &self.limits)?);
        let size = img.byte_size();
        if size <= self.max_bytes {
            let mut s = self.lock();
            s.clock += 1;
            let now = s.clock;
            if let Some((old, _)) = s.items.insert(sha256.to_owned(), (img.clone(), now)) {
                s.used -= old.byte_size();
            }
            s.used += size;
            while s.used > self.max_bytes {
                let Some(k) = s.items.iter().min_by_key(|(_, e)| e.1).map(|(k, _)| k.clone()) else { break };
                if let Some((old, _)) = s.items.remove(&k) {
                    s.used -= old.byte_size();
                }
            }
        }
        Ok(img)
    }
    pub fn used_bytes(&self) -> usize {
        self.lock().used
    }
    pub fn clear(&self) {
        *self.lock() = CacheState::default();
    }
}
