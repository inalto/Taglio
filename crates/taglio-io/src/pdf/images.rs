//! Image XObjects and inline images to PNG or JPEG files.
use super::color::Space;
use crate::raster;
use image::{DynamicImage, RgbaImage};
use lopdf::{Dictionary, Document, Object, Stream};

const MAX_PIXELS: u64 = 400_000_000;

pub(super) struct Picture {
    pub bytes: Vec<u8>,
    pub ext: &'static str,
    pub rough: bool,
}
fn int(d: &Dictionary, k: &[u8], doc: &Document) -> Option<i64> {
    d.get_deref(k, doc).ok()?.as_float_f64().ok().map(|v| v as i64)
}
/// Number of colour components in the frame header of a JPEG file.
pub(super) fn jpeg_components(b: &[u8]) -> Option<u8> {
    let mut at = 2;
    loop {
        let marker = *b.get(at + 1)?;
        if *b.get(at)? != 0xFF {
            return None;
        }
        match marker {
            0xFF => at += 1,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return b.get(at + 9).copied(),
            0xDA => return None,
            _ => at += 2 + u16::from_be_bytes([*b.get(at + 2)?, *b.get(at + 3)?]) as usize,
        }
    }
}
/// Stream data with every filter applied except a final DCTDecode. True when that one is left.
fn unpack(s: &Stream, doc: &Document) -> Result<(Vec<u8>, bool), String> {
    let mut filters: Vec<Vec<u8>> = match s.dict.get_deref(b"Filter", doc) {
        Ok(Object::Name(n)) => vec![n.clone()],
        Ok(Object::Array(a)) => a.iter().filter_map(|o| doc.dereference(o).ok()?.1.as_name().ok().map(<[u8]>::to_vec)).collect(),
        _ => vec![],
    };
    if let Some(f) = filters.iter().find(|f| matches!(&f[..], b"JPXDecode" | b"JBIG2Decode" | b"CCITTFaxDecode" | b"CCF" | b"Crypt")) {
        return Err(format!("its compression {} is not supported", String::from_utf8_lossy(f)));
    }
    let jpeg = filters.last().is_some_and(|f| f == b"DCTDecode" || f == b"DCT");
    if jpeg {
        filters.pop();
    }
    if filters.is_empty() {
        return Ok((s.content.clone(), jpeg));
    }
    let mut d = s.dict.clone();
    d.set("Filter", Object::Array(filters.into_iter().map(Object::Name).collect()));
    if let Ok(p) = s.dict.get_deref(b"DecodeParms", doc) {
        d.set("DecodeParms", p.clone());
    }
    let data = Stream::new(d, s.content.clone()).get_plain_content_with_limit(super::MAX_STREAM).map_err(|e| e.to_string())?;
    Ok((data, jpeg))
}
/// `fill` colours stencil masks.
pub(super) fn decode(s: &Stream, resources: &[&Dictionary], doc: &Document, fill: [u8; 3], depth: u32) -> Result<Picture, String> {
    let d = &s.dict;
    let (w, h) = (int(d, b"Width", doc).unwrap_or(0), int(d, b"Height", doc).unwrap_or(0));
    if w <= 0 || h <= 0 || w > u32::MAX as i64 || h > u32::MAX as i64 || (w as u64).saturating_mul(h as u64) > MAX_PIXELS {
        return Err(format!("its size {w} x {h} is not usable"));
    }
    let (w, h) = (w as u32, h as u32);
    let (data, jpeg) = unpack(s, doc)?;
    let ranges: Option<Vec<f64>> = d
        .get_deref(b"Decode", doc)
        .ok()
        .and_then(|o| o.as_array().ok())
        .map(|a| a.iter().filter_map(|o| doc.dereference(o).ok()?.1.as_float_f64().ok()).collect());
    let stencil = matches!(d.get_deref(b"ImageMask", doc), Ok(Object::Boolean(true)));
    let soft = d.get_deref(b"SMask", doc).ok().and_then(|o| o.as_stream().ok()).filter(|_| depth == 0);
    let mask = d.get_deref(b"Mask", doc).ok().filter(|_| depth == 0);
    let mut rough = false;
    let mut img: RgbaImage;
    if jpeg {
        let n = jpeg_components(&data).ok_or("its JPEG data is damaged")?;
        let facts = raster::facts(&data)?;
        let plain = ranges.is_none() && soft.is_none() && mask.is_none() && facts.orientation == image::metadata::Orientation::NoTransforms;
        if plain && matches!(n, 1 | 3) {
            // Keep the original file; still make sure that it can be decoded.
            raster::decode_raw(&data)?;
            return Ok(Picture { bytes: data, ext: "jpg", rough: false });
        }
        rough = n == 4 || ranges.is_some();
        img = raster::decode_raw(&data)?.to_rgba8();
    } else {
        let bits = if stencil { 1 } else { int(d, b"BitsPerComponent", doc).unwrap_or(8) };
        if !matches!(bits, 1 | 2 | 4 | 8 | 16) {
            return Err(format!("{bits} bits per component are not supported"));
        }
        let bits = bits as u32;
        let space = if stencil {
            Space::Gray
        } else {
            let o = d.get(b"ColorSpace").map_err(|_| "it has no colour space")?;
            Space::parse(o, resources, doc, 0).ok_or("its colour space is not supported")?
        };
        rough |= space.is_rough();
        let n = space.components();
        if n == 0 {
            return Err("its colour space is not supported".into());
        }
        let row = (w as u64 * n as u64 * bits as u64).div_ceil(8) as usize;
        if (data.len() as u64) < row as u64 * h as u64 {
            return Err("its data is incomplete".into());
        }
        let max = ((1u64 << bits) - 1) as f64;
        let range: Vec<(f64, f64)> = (0..n)
            .map(|k| match &ranges {
                Some(r) if r.len() >= 2 * n => (r[2 * k], r[2 * k + 1]),
                _ => space.decode(k, bits),
            })
            .collect();
        let sample = |line: &[u8], i: usize| match bits {
            8 => line[i] as u32,
            16 => (line[2 * i] as u32) << 8 | line[2 * i + 1] as u32,
            _ => {
                let bit = i * bits as usize;
                (line[bit / 8] as u32 >> (8 - bits as usize - bit % 8)) & ((1 << bits) - 1)
            }
        };
        // Few different values: convert each once.
        let table: Option<Vec<[u8; 3]>> = (n == 1 && bits <= 8)
            .then(|| (0..1u32 << bits).map(|v| space.rgb(&[range[0].0 + v as f64 / max * (range[0].1 - range[0].0)])).collect());
        let mut v = vec![0.0; n];
        img = RgbaImage::new(w, h);
        for (y, line) in data.chunks_exact(row).take(h as usize).enumerate() {
            for x in 0..w as usize {
                let rgb = match &table {
                    Some(t) => t[sample(line, x) as usize],
                    None => {
                        for (k, v) in v.iter_mut().enumerate() {
                            *v = range[k].0 + sample(line, x * n + k) as f64 / max * (range[k].1 - range[k].0);
                        }
                        space.rgb(&v)
                    }
                };
                let px =
                    if stencil { [fill[0], fill[1], fill[2], if rgb[0] < 128 { 255 } else { 0 }] } else { [rgb[0], rgb[1], rgb[2], 255] };
                img.put_pixel(x as u32, y as u32, px.into());
            }
        }
        if let Some(Object::Array(key)) = mask {
            // Colour key: samples inside all ranges are transparent.
            let key: Vec<u32> = key.iter().filter_map(|o| o.as_float_f64().ok()).map(|v| v as u32).collect();
            if key.len() == 2 * n {
                for (y, line) in data.chunks_exact(row).take(h as usize).enumerate() {
                    for x in 0..w as usize {
                        if (0..n).all(|k| (key[2 * k]..=key[2 * k + 1]).contains(&sample(line, x * n + k))) {
                            img.get_pixel_mut(x as u32, y as u32)[3] = 0;
                        }
                    }
                }
            }
        }
    }
    // A mask is itself an image: opaque where its gray is light, or where a stencil paints.
    let alpha = match (soft, mask) {
        (Some(m), _) => Some((decode(m, resources, doc, [0; 3], depth + 1)?, false)),
        (None, Some(Object::Stream(m))) => Some((decode(m, resources, doc, [0; 3], depth + 1)?, true)),
        _ => None,
    };
    if let Some((m, hard)) = alpha {
        let m = raster::decode_raw(&m.bytes)?.to_rgba8();
        let (mw, mh) = m.dimensions();
        let (iw, ih) = img.dimensions();
        for (x, y, p) in img.enumerate_pixels_mut() {
            let q = m.get_pixel((x as u64 * mw as u64 / iw as u64) as u32, (y as u64 * mh as u64 / ih as u64) as u32);
            p[3] = if hard { q[3] } else { q[0] };
        }
    }
    let out =
        if img.pixels().all(|p| p[3] == 255) { DynamicImage::from(DynamicImage::from(img).to_rgb8()) } else { DynamicImage::from(img) };
    Ok(Picture { bytes: raster::png(&out)?, ext: "png", rough })
}
