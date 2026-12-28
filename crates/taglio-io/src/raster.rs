//! Raster images as engraving bitmaps, and pixel preparation for the vector exporters.
use crate::build::{Builder, OpKind};
use crate::*;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, metadata::Orientation};
use std::io::Cursor;
use taglio_document::PALETTE;
use taglio_geometry::{Affine, PathData, Rect};

/// Largest image that is decoded, in pixels per side.
const MAX_SIDE: u32 = 60_000;
/// Memory the decoder may use.
const MAX_ALLOC: u64 = 2 << 30;

pub(crate) struct Facts {
    pub format: ImageFormat,
    /// Size after applying the EXIF orientation.
    pub width: u32,
    pub height: u32,
    pub orientation: Orientation,
}
fn sniff(b: &[u8]) -> Option<ImageFormat> {
    image::guess_format(b).ok().or_else(|| looks_like_tga(b).then_some(ImageFormat::Tga)).filter(|f| f.reading_enabled())
}
/// TGA has no signature at its start; check the header fields for plausibility.
fn looks_like_tga(b: &[u8]) -> bool {
    b.len() > 18
        && b[1] <= 1
        && matches!(b[2], 1 | 2 | 3 | 9 | 10 | 11)
        && matches!(b[16], 8 | 15 | 16 | 24 | 32)
        && (b[1] == 1) == (b[2] & 7 == 1)
        && b[12..16] != [0; 4]
        && b[17] & 0xC0 == 0
}
fn reader(b: &[u8], format: ImageFormat) -> ImageReader<Cursor<&[u8]>> {
    let mut r = ImageReader::with_format(Cursor::new(b), format);
    let mut l = image::Limits::default();
    l.max_image_width = Some(MAX_SIDE);
    l.max_image_height = Some(MAX_SIDE);
    l.max_alloc = Some(MAX_ALLOC);
    r.limits(l);
    r
}
pub(crate) fn facts(b: &[u8]) -> std::result::Result<Facts, String> {
    let format = sniff(b).ok_or("it is not a PNG, JPEG, BMP, TIFF, TGA, GIF or WebP image")?;
    let mut d = reader(b, format).into_decoder().map_err(|e| e.to_string())?;
    let (w, h) = d.dimensions();
    if w == 0 || h == 0 {
        return Err("it has no pixels".into());
    }
    let orientation = d.orientation().unwrap_or(Orientation::NoTransforms);
    let (width, height) = if orientation.to_exif() >= 5 { (h, w) } else { (w, h) };
    Ok(Facts { format, width, height, orientation })
}
/// Decode without applying the EXIF orientation.
pub(crate) fn decode_raw(b: &[u8]) -> std::result::Result<DynamicImage, String> {
    let format = sniff(b).ok_or("it is not a supported image")?;
    reader(b, format).decode().map_err(|e| e.to_string())
}
pub(crate) fn png(i: &DynamicImage) -> std::result::Result<Vec<u8>, String> {
    let mut v = vec![];
    i.write_to(&mut Cursor::new(&mut v), ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(v)
}

/// Resolution in dots per inch stated by the file, horizontally and vertically.
pub(crate) fn dpi(b: &[u8], format: ImageFormat) -> Option<(f64, f64)> {
    let ok = |x: f64, y: f64| {
        (x.is_finite() && y.is_finite() && (1.0..=100_000.0).contains(&x) && (1.0..=100_000.0).contains(&y)).then_some((x, y))
    };
    let be16 = |i: usize| Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?) as f64);
    let be32 = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let le32 = |i: usize| Some(i32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as f64);
    match format {
        ImageFormat::Png => {
            let mut at = 8usize;
            loop {
                let (len, kind) = (be32(at)? as usize, b.get(at + 4..at + 8)?);
                match kind {
                    // Unit 1 is pixels per metre; 0 only gives the aspect ratio.
                    b"pHYs" if *b.get(at + 16)? == 1 => return ok(be32(at + 8)? as f64 * 0.0254, be32(at + 12)? as f64 * 0.0254),
                    b"pHYs" | b"IDAT" | b"IEND" => return None,
                    _ => at = at.checked_add(12)?.checked_add(len)?,
                }
            }
        }
        ImageFormat::Jpeg => {
            let mut at = 2usize;
            let mut exif = None;
            while *b.get(at)? == 0xFF {
                let marker = *b.get(at + 1)?;
                if marker == 0xFF {
                    at += 1;
                    continue;
                }
                if matches!(marker, 0xD9 | 0xDA) {
                    break;
                }
                let len = be16(at + 2)? as usize;
                let body = b.get(at + 4..at + 2 + len.max(2))?;
                if marker == 0xE0 && body.starts_with(b"JFIF\0") && body.len() >= 12 {
                    let k = match body[7] {
                        1 => 1.0,
                        2 => 2.54,
                        _ => 0.0,
                    };
                    if let Some(r) = ok(be16(at + 12)? * k, be16(at + 14)? * k) {
                        return Some(r);
                    }
                } else if marker == 0xE1 && body.starts_with(b"Exif\0\0") {
                    exif = tiff_dpi(&body[6..]).and_then(|(x, y)| ok(x, y));
                }
                at += 2 + len.max(2);
            }
            exif
        }
        ImageFormat::Bmp => ok(le32(38)? * 0.0254, le32(42)? * 0.0254),
        ImageFormat::Tiff => tiff_dpi(b).and_then(|(x, y)| ok(x, y)),
        _ => None,
    }
}
/// Resolution tags of the first directory of a TIFF structure.
fn tiff_dpi(b: &[u8]) -> Option<(f64, f64)> {
    let le = match b.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_ =
        |i: usize| b.get(i..i.checked_add(2)?)?.try_into().ok().map(|a| if le { u16::from_le_bytes(a) } else { u16::from_be_bytes(a) });
    let u32_ =
        |i: usize| b.get(i..i.checked_add(4)?)?.try_into().ok().map(|a| if le { u32::from_le_bytes(a) } else { u32::from_be_bytes(a) });
    let dir = u32_(4)? as usize;
    let (mut x, mut y, mut unit) = (None, None, 2);
    for i in 0..u16_(dir)? as usize {
        let e = dir.checked_add(2 + 12 * i)?;
        let ratio = || {
            let at = u32_(e.checked_add(8)?)? as usize;
            let (n, d) = (u32_(at)? as f64, u32_(at.checked_add(4)?)? as f64);
            (d > 0.0).then_some(n / d)
        };
        match u16_(e)? {
            282 => x = ratio(),
            283 => y = ratio(),
            296 => unit = u16_(e + 8)?,
            _ => {}
        }
    }
    let k = match unit {
        2 => 1.0,
        3 => 2.54,
        _ => return None,
    };
    Some((x? * k, y.or(x)? * k))
}

/// Image bytes that every SVG and PDF reader understands.
pub(crate) struct Encoded {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}
/// Prepare an image for embedding: apply orientation, crop and mask, and convert rare formats to
/// PNG. Returns the rectangle covered by the pixels in the local coordinates of the shape.
pub(crate) fn for_export(
    bytes: &[u8],
    full: Rect,
    crop: Option<Rect>,
    mask: Option<&PathData>,
) -> std::result::Result<(Encoded, Rect), String> {
    let f = facts(bytes)?;
    let mime = match f.format {
        ImageFormat::Png => Some("image/png"),
        ImageFormat::Jpeg => Some("image/jpeg"),
        ImageFormat::Gif => Some("image/gif"),
        ImageFormat::WebP => Some("image/webp"),
        _ => None,
    };
    if let (Some(mime), Orientation::NoTransforms, None, None) = (mime, f.orientation, crop, mask) {
        return Ok((Encoded { bytes: bytes.to_vec(), mime }, full));
    }
    let mut img = decode_raw(bytes)?;
    img.apply_orientation(f.orientation);
    let mut rect = full;
    if let Some(c) = crop {
        let c = c.abs().intersect(full);
        if c.width() <= 0.0 || c.height() <= 0.0 {
            return Err("its crop rectangle is empty".into());
        }
        let (w, h) = (img.width() as f64, img.height() as f64);
        let px = |v: f64, max: f64| v.round().clamp(0.0, max);
        // Whole pixels; the placed rectangle follows so that nothing shifts.
        let (x0, x1) = (px((c.x0 - full.x0) / full.width() * w, w - 1.0), px((c.x1 - full.x0) / full.width() * w, w));
        let (y0, y1) = (px((full.y1 - c.y1) / full.height() * h, h - 1.0), px((full.y1 - c.y0) / full.height() * h, h));
        let (x1, y1) = (x1.max(x0 + 1.0), y1.max(y0 + 1.0));
        img = img.crop_imm(x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32);
        let (sx, sy) = (full.width() / w, full.height() / h);
        rect = Rect::new(full.x0 + x0 * sx, full.y1 - y1 * sy, full.x0 + x1 * sx, full.y1 - y0 * sy);
    }
    if let Some(m) = mask {
        let mut rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        let to_px = Affine::new([
            w as f64 / rect.width(),
            0.0,
            0.0,
            -(h as f64) / rect.height(),
            -rect.x0 * w as f64 / rect.width(),
            rect.y1 * h as f64 / rect.height(),
        ]);
        let polys = m.transformed(to_px).flatten(0.1);
        for y in 0..h {
            let cy = y as f64 + 0.5;
            let mut xs: Vec<f64> = vec![];
            for p in polys.iter().filter(|p| p.closed) {
                xs.extend(p.edges().filter(|(a, b)| (a.y > cy) != (b.y > cy)).map(|(a, b)| (b.x - a.x) * (cy - a.y) / (b.y - a.y) + a.x));
            }
            xs.sort_by(f64::total_cmp);
            let mut k = 0;
            for x in 0..w {
                while k < xs.len() && xs[k] <= x as f64 + 0.5 {
                    k += 1;
                }
                if k % 2 == 0 {
                    rgba.get_pixel_mut(x, y)[3] = 0;
                }
            }
        }
        img = rgba.into();
    }
    Ok((Encoded { bytes: png(&img)?, mime: "image/png" }, rect))
}

pub struct Raster;
impl Translator for Raster {
    fn info(&self) -> FormatInfo {
        FormatInfo {
            id: "image",
            name: "Raster image",
            extensions: &["png", "jpg", "jpeg", "jpe", "bmp", "dib", "tif", "tiff", "tga", "gif", "webp"],
            read: Support::Partial("only the first frame or page of animated and multi-page files is used"),
            write: Support::Unsupported("save processed images from the image adjustment window"),
            geometry: "none; use tracing to obtain paths",
            text: "none",
            images: "the original file is kept unchanged",
            colors: "converted to shades when engraving",
            units: "size from the stated resolution, otherwise the default resolution",
        }
    }
    fn detect(&self, b: &[u8]) -> Match {
        match image::guess_format(b) {
            Ok(f) if f.reading_enabled() => Match::Sure,
            _ if looks_like_tga(b) => Match::Maybe,
            _ => Match::No,
        }
    }
    fn import(&self, bytes: &[u8], o: &ImportOptions, progress: &mut Progress<'_>) -> Result<Imported> {
        tick(progress, 0.0)?;
        let bad = |e: String| malformed("image", e);
        let f = facts(bytes).map_err(bad)?;
        tick(progress, 0.2)?;
        // Damaged pixels should be found now, not when the job is planned.
        decode_raw(bytes).map_err(bad)?;
        tick(progress, 0.9)?;
        let mut b = Builder::new();
        let (dx, dy) = match dpi(bytes, f.format) {
            Some((x, y)) if f.orientation.to_exif() >= 5 => (y, x),
            Some(d) => d,
            None => {
                b.warn.add(format!("the image states no resolution; {} dpi was assumed", o.default_dpi));
                (o.default_dpi, o.default_dpi)
            }
        };
        let (w, h) = (f.width as f64 / dx * 25.4, f.height as f64 / dy * 25.4);
        let name = o.file_name.clone().unwrap_or_else(|| "image".into());
        let source = o.source_path.as_ref().map(|p| p.to_string_lossy().into_owned());
        let res = b.resource(name.clone(), source, bytes.to_vec());
        let op = b.op(PALETTE[0], OpKind::Image, "Image");
        let s = b.bitmap(res, Affine::scale_non_uniform(w, h), op, &name);
        b.add(s);
        Ok(b.finish("image"))
    }
    fn export(&self, _: &Project, _: &Resolver<'_>, _: &ExportOptions, _: &mut Progress<'_>) -> Result<Exported> {
        Err(unsupported::refuse_write(&self.info()))
    }
}
