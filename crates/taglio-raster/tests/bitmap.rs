mod common;
use common::*;
use image::{DynamicImage, ImageFormat};
use proptest::prelude::*;
use taglio_document::{Dither, ImageSettings};
use taglio_geometry::{PathData, Point, Rect};
use taglio_raster::*;

fn bits(s: &Shade) -> Vec<String> {
    s.data
        .chunks(s.width)
        .rev()
        .map(|r| {
            r.iter()
                .map(|v| {
                    if *v == 255 {
                        '#'
                    } else {
                        assert_eq!(*v, 0);
                        '.'
                    }
                })
                .collect()
        })
        .collect()
}
fn render(b: &[u8], s: &ImageSettings, c: usize, r: usize) -> Shade {
    render_bitmap(b, s, c as f64 * 0.1, r as f64 * 0.1, c, r, &mut yes).unwrap()
}

#[test]
fn all_formats_decode_with_bottom_row_first() {
    let img = DynamicImage::ImageRgb8(image::RgbImage::from_fn(16, 8, |_, y| image::Rgb([if y < 4 { 0 } else { 255 }; 3])));
    use ImageFormat::*;
    for f in [Png, Jpeg, Bmp, Tiff, Tga, Gif, WebP] {
        let b = encode(&img, f);
        let i = inspect(&b).unwrap();
        assert_eq!((i.width, i.height, i.frames), (16, 8, 1), "{f:?}");
        let s = render(&b, &with(Dither::Grayscale), 16, 8);
        assert!(s.get(3, 7) > 250 && s.get(3, 0) < 5, "{f:?}: {} {}", s.get(3, 7), s.get(3, 0));
    }
}
#[test]
fn sixteen_bit_and_alpha() {
    let img = DynamicImage::ImageLuma16(image::ImageBuffer::from_fn(4, 1, |x, _| image::Luma([(x * 21845) as u16])));
    let b = encode(&img, ImageFormat::Png);
    assert_eq!(inspect(&b).unwrap().bits_per_channel, 16);
    assert_eq!(render(&b, &with(Dither::Grayscale), 4, 1).data, [255, 170, 85, 0]);
    let img = DynamicImage::ImageRgba8(image::RgbaImage::from_fn(3, 1, |x, _| image::Rgba([0, 0, 0, [255, 128, 0][x as usize]])));
    let b = encode(&img, ImageFormat::Png);
    assert_eq!(render(&b, &with(Dither::Grayscale), 3, 1).data, [255, 128, 0]);
    let inv = ImageSettings { invert: true, threshold: 255, ..with(Dither::Threshold) };
    let clear = encode(&DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(3, 3, image::Rgba([255, 255, 255, 0]))), ImageFormat::Png);
    assert_eq!(render(&clear, &inv, 3, 3).density(), 0.0, "transparent never burns, even inverted");
}
#[test]
fn metadata_frames_and_orientation() {
    let mut png = gray(2, 3, |_, _| 0);
    let mut chunk = b"pHYs".to_vec();
    chunk.extend(11811u32.to_be_bytes());
    chunk.extend(5906u32.to_be_bytes());
    chunk.push(1);
    let crc =
        chunk.iter().fold(!0u32, |c, b| (0..8).fold(c ^ u32::from(*b), |c, _| if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 }));
    let mut full = 9u32.to_be_bytes().to_vec();
    full.extend(chunk);
    full.extend((!crc).to_be_bytes());
    png.splice(33..33, full);
    let i = inspect(&png).unwrap();
    let (x, y) = i.dpi.unwrap();
    assert!((x - 300.0).abs() < 0.01 && (y - 150.0).abs() < 0.02);
    assert!((i.size_mm(96.0).0 - 2.0 * 25.4 / x).abs() < 1e-9);

    // JPEG: JFIF density patched in, then an Exif segment asking for a quarter turn.
    let img = DynamicImage::ImageLuma8(image::GrayImage::from_fn(32, 16, |x, _| image::Luma([if x < 16 { 0 } else { 255 }])));
    let mut jpg = encode(&img, ImageFormat::Jpeg);
    assert_eq!(&jpg[6..10], b"JFIF");
    jpg[13] = 2;
    jpg[14..18].copy_from_slice(&[0, 100, 0, 50]);
    let mut exif = b"\xFF\xE1\0\x22Exif\0\0MM\0\x2A\0\0\0\x08\0\x01".to_vec();
    exif.extend(b"\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0");
    jpg.splice(2..2, exif);
    let i = inspect(&jpg).unwrap();
    assert_eq!((i.width, i.height), (16, 32));
    let (x, y) = i.dpi.unwrap();
    assert!((x - 127.0).abs() < 1e-9 && (y - 254.0).abs() < 1e-9, "{x} {y}");
    let s = render(&jpg, &with(Dither::Grayscale), 16, 32);
    assert!(s.get(8, 31) > 250 && s.get(8, 0) < 5, "left became top");

    let mut gif = vec![];
    {
        let mut e = image::codecs::gif::GifEncoder::new(&mut gif);
        for v in [0, 255, 0] {
            e.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(8, 8, image::Rgba([v, v, v, 255])))).unwrap();
        }
    }
    let i = decode(&gif).unwrap().info;
    assert_eq!(i.frames, 3);
    assert!(i.notes[0].contains("3 animation frames"));
    assert!(render(&gif, &with(Dither::Grayscale), 8, 8).density() > 0.99);
}
#[test]
fn limits_are_checked_before_decoding() {
    // A BMP header declaring 60000 x 60000 pixels and nothing else.
    let mut b = b"BM".to_vec();
    b.extend([0; 8]);
    b.extend(54u32.to_le_bytes());
    b.extend(40u32.to_le_bytes());
    b.extend(60000u32.to_le_bytes());
    b.extend(60000u32.to_le_bytes());
    b.extend([1, 0, 24, 0]);
    b.extend([0; 24]);
    assert!(matches!(decode(&b), Err(RasterError::TooLarge { width: 60000, .. })));
    let small = gray(100, 100, |_, _| 0);
    assert!(matches!(decode_with(&small, &DecodeLimits { max_megapixels: 0.005 }), Err(RasterError::TooLarge { .. })));
    let s = ImageSettings::default();
    assert!(matches!(render_bitmap(&small, &s, 1.0, 1.0, 0, 5, &mut yes), Err(RasterError::EmptyTarget { .. })));
    assert!(matches!(render_bitmap(&small, &s, 1.0, 1.0, 1 << 40, 1 << 40, &mut yes), Err(RasterError::TargetTooLarge { .. })));
    assert!(matches!(
        render_bitmap(&small, &ImageSettings { gamma: f64::NAN, ..s }, 1.0, 1.0, 5, 5, &mut yes),
        Err(RasterError::InvalidSetting(_))
    ));
}
#[test]
fn cache_is_bounded_and_shared() {
    let c = ImageCache::new(25_000);
    let img: Vec<_> = (0..3).map(|i| gray(100, 100, move |_, _| i)).collect();
    let a = c.get_or_decode("a", &img[0]).unwrap();
    assert!(std::sync::Arc::ptr_eq(&a, &c.get_or_decode("a", b"not read").unwrap()));
    c.get_or_decode("b", &img[1]).unwrap();
    c.get_or_decode("a", b"").unwrap();
    c.get_or_decode("c", &img[2]).unwrap();
    assert_eq!(c.used_bytes(), 20_000);
    assert!(c.get_or_decode("a", b"").is_ok() && c.get_or_decode("b", b"").is_err());
    let big = gray(200, 200, |_, _| 0);
    c.get_or_decode("big", &big).unwrap();
    assert_eq!(c.used_bytes(), 20_000);
    fn shared<T: Send + Sync>() {}
    shared::<ImageCache>();
}
#[test]
fn tone_adjustments() {
    let b = gray(3, 1, |x, _| [0, 128, 255][x as usize]);
    let g = |s: ImageSettings| render(&b, &ImageSettings { dither: Dither::Grayscale, ..s }, 3, 1).data;
    let d = ImageSettings::default;
    assert_eq!(g(d()), [255, 127, 0]);
    assert_eq!(g(ImageSettings { invert: true, ..d() }), [0, 128, 255]);
    assert_eq!(g(ImageSettings { brightness: 20.0, ..d() }), [204, 76, 0]);
    assert_eq!(g(ImageSettings { contrast: -100.0, ..d() }), [128, 128, 128]);
    assert_eq!(g(ImageSettings { contrast: 100.0, ..d() }), [255, 0, 0]);
    assert_eq!(g(ImageSettings { gamma: 2.0, ..d() })[1], 74);
}
#[test]
fn sharpening_raises_edge_contrast_only() {
    let b = gray(40, 5, |x, _| if x < 20 { 100 } else { 150 });
    let s = ImageSettings { sharpen: 100.0, sharpen_radius: 1.5, ..with(Dither::Grayscale) };
    let r = render(&b, &s, 40, 5);
    assert_eq!((r.get(2, 2), r.get(37, 2)), (155, 105));
    assert!(r.get(19, 2) > 165 && r.get(20, 2) < 95);
    let r = render(&b, &ImageSettings { sharpen_threshold: 60.0, ..s }, 40, 5);
    assert_eq!(r.get(19, 2), 155);
}
#[test]
fn resampling() {
    let b = gray(4, 4, |x, y| if (x + y) % 2 == 0 { 0 } else { 255 });
    assert_eq!(render(&b, &with(Dither::Grayscale), 2, 2).data, [128; 4]);
    let b = gray(2, 1, |x, _| if x == 0 { 0 } else { 255 });
    assert_eq!(render(&b, &with(Dither::Grayscale), 4, 1).data, [255, 191, 64, 0]);
    assert_eq!(render(&b, &ImageSettings { pass_through: true, ..with(Dither::Grayscale) }, 4, 1).data, [255, 255, 0, 0]);
    // Non-integer shrink keeps the mean.
    let b = gray(97, 61, |x, y| ((x * 7 + y * 13) % 256) as u8);
    let (a, c) = (render(&b, &with(Dither::Grayscale), 97, 61).density(), render(&b, &with(Dither::Grayscale), 31, 17).density());
    assert!((a - c).abs() < 0.002, "{a} {c}");
}
#[test]
fn golden_dither_patterns() {
    let ramp = gray(12, 4, |x, _| (x * 23) as u8);
    let show = |d| bits(&render(&ramp, &with(d), 12, 4));
    assert_eq!(show(Dither::Threshold), ["######......"; 4]);
    for (d, want) in [
        (Dither::Ordered, include_str!("golden/ordered.txt")),
        (Dither::FloydSteinberg, include_str!("golden/floyd.txt")),
        (Dither::Jarvis, include_str!("golden/jarvis.txt")),
        (Dither::Stucki, include_str!("golden/stucki.txt")),
        (Dither::Atkinson, include_str!("golden/atkinson.txt")),
    ] {
        let got = show(d).join("\n");
        if std::env::var_os("BLESS").is_some() {
            let n = format!("{d:?}").to_lowercase().replace("floydsteinberg", "floyd");
            std::fs::write(format!("tests/golden/{n}.txt"), got).unwrap();
        } else {
            assert_eq!(got, want.replace('\r', "").trim_end(), "{d:?}");
        }
    }
}
#[test]
fn halftone_is_physical_and_keeps_tone() {
    for v in [30u8, 100, 160, 230] {
        let b = gray(4, 4, |_, _| v);
        for angle in [0.0, 45.0, 15.0] {
            let s = ImageSettings { halftone_lpi: 25.4, halftone_angle: angle, ..with(Dither::Halftone) };
            // 20 x 10 mm, 20 cells per 1 mm dot in both axes although cells are 0.05 mm.
            let r = render_bitmap(&b, &s, 20.0, 10.0, 400, 200, &mut yes).unwrap();
            let want = 1.0 - f64::from(v) / 255.0;
            assert!((r.density() - want).abs() < 0.02, "{v} {angle}: {} {want}", r.density());
        }
    }
    let s = ImageSettings { halftone_lpi: 25.4, halftone_angle: 0.0, ..with(Dither::Halftone) };
    let r = render_bitmap(&gray(1, 1, |_, _| 200), &s, 3.0, 1.0, 60, 20, &mut yes).unwrap();
    let starts = (1..60).filter(|x| r.get(*x, 10) == 255 && r.get(x - 1, 10) == 0).count();
    assert_eq!(starts, 3, "one dot per millimetre");
    let info = inspect(&gray(4, 4, |_, _| 0)).unwrap();
    assert_eq!(render_warnings(&info, &ImageSettings { halftone_lpi: 300.0, ..s }, 10.0, 10.0, 100, 100).len(), 1);
}
#[test]
fn slices_nest_and_reconstruct() {
    let d = Shade { width: 256, height: 1, data: (0..=255).collect() };
    for n in [1u32, 2, 5, 10, 255] {
        let mut sum = vec![0u32; 256];
        let mut before = vec![255u8; 256];
        for p in 0..n {
            let s = slice_pass(&d, p, n);
            assert!(s.data.iter().zip(&before).all(|(a, b)| a <= b));
            sum.iter_mut().zip(&s.data).for_each(|(a, b)| *a += u32::from(*b));
            before = s.data;
        }
        for (depth, s) in sum.iter().enumerate() {
            let got = f64::from(*s) / f64::from(n);
            assert!((got - depth as f64).abs() <= 127.5 / f64::from(n) + 1e-9, "{n} {depth} {got}");
        }
    }
    assert_eq!(slice_pass(&d, 3, 3).density(), 0.0);
    assert_eq!(slice_pass(&d, 0, 0).density(), 0.0);
}
#[test]
fn masks_and_crop() {
    let full = Shade { width: 100, height: 50, data: vec![255; 5000] };
    let frame = Rect::new(-10.0, -5.0, 10.0, 5.0);
    let mut ring = PathData::rect(Rect::new(-6.0, -4.0, 6.0, 4.0), 0.0);
    ring.contours.extend(PathData::rect(Rect::new(-2.0, -2.0, 2.0, 2.0), 0.0).contours);
    let mut s = full.clone();
    apply_mask(&mut s, frame, Some(&ring), None).unwrap();
    assert_eq!(s.data.iter().filter(|v| **v != 0).count(), 60 * 40 - 20 * 20);
    apply_mask(&mut s, frame, None, Some(&Rect::new(0.0, 0.0, 30.0, 30.0))).unwrap();
    assert_eq!(s.data.iter().filter(|v| **v != 0).count(), 30 * 20 - 100);
    assert!(s.get(65, 40) == 255 && s.get(65, 10) == 0);
    let open = PathData::line(Point::new(0.0, 0.0), Point::new(1.0, 1.0));
    assert_eq!(apply_mask(&mut s, frame, Some(&open), None), Err(RasterError::OpenPaths(1)));

    let src = encode(&DynamicImage::ImageRgb8(image::RgbImage::from_pixel(20, 10, image::Rgb([200, 10, 10]))), ImageFormat::Png);
    let out = image::load_from_memory(&flatten_mask(&src, 20.0, 10.0, None, Some(&Rect::new(-10.0, 0.0, 0.0, 5.0))).unwrap())
        .unwrap()
        .into_rgba8();
    assert_eq!(out.dimensions(), (20, 10));
    assert_eq!(out.get_pixel(2, 2).0, [200, 10, 10, 255]);
    assert_eq!((out.get_pixel(2, 8).0, out.get_pixel(12, 2).0), ([255, 255, 255, 0], [255, 255, 255, 0]));
}
#[test]
fn export_roundtrip_and_previews() {
    let b = gray(30, 20, |x, y| (x * 8 + y) as u8);
    let s = render(&b, &with(Dither::Grayscale), 30, 20);
    assert_eq!(render(&encode_png(&s).unwrap(), &with(Dither::Grayscale), 30, 20), s);
    let p = preview_rgba(&s, 15, [1, 2, 3]);
    assert_eq!((p.width, p.height, p.rgba.len()), (15, 10, 600));
    assert_eq!(p.rgba[..3], [1, 2, 3]);
    assert!(p.rgba[3] > 240, "dark at the top left");
    let p = preview_rgba(&s, 1000, [0; 3]);
    assert_eq!((p.width, p.height), (30, 20));
    let t = thumbnail_rgba(&b, 10).unwrap();
    assert_eq!((t.width, t.height, t.rgba.len()), (10, 7, 280));
    assert!(encode_png(&Shade::default()).is_err());
}
#[test]
fn rasterizes_vectors() {
    let c = PathData::ellipse(Point::new(5.0, 7.0), 10.0, 10.0);
    let want = std::f64::consts::PI * 100.0;
    for aa in [false, true] {
        let (s, f) = rasterize_path(&c, 254.0, aa, &mut yes).unwrap();
        assert_eq!((s.width, s.height), (200, 200));
        assert!((f.center() - Point::new(5.0, 7.0)).hypot() < 1e-9);
        let area = s.density() * f.area();
        assert!((area / want - 1.0).abs() < if aa { 0.001 } else { 0.005 }, "{area} {want}");
        assert_eq!(aa, s.data.iter().any(|v| *v != 0 && *v != 255));
    }
    let (s, _) = rasterize_path(&PathData::rect(Rect::new(0.0, 0.0, 1.0, 0.5), 0.0), 254.0, true, &mut yes).unwrap();
    assert_eq!((s.width, s.height, s.density()), (10, 5, 1.0));
    assert_eq!(rasterize_path(&PathData::default(), 100.0, true, &mut yes), Err(RasterError::EmptyPath));
}
#[test]
fn cancel_and_progress() {
    let b = gray(300, 300, |x, _| x as u8);
    let s = ImageSettings { sharpen: 50.0, ..Default::default() };
    let mut last = 0.0;
    render_bitmap(&b, &s, 30.0, 30.0, 500, 500, &mut |p| {
        assert!((last..=1.0).contains(&p), "{last} {p}");
        last = p;
        true
    })
    .unwrap();
    assert_eq!(last, 1.0);
    for at in [0.0, 0.35, 0.6, 0.9] {
        assert_eq!(render_bitmap(&b, &s, 30.0, 30.0, 500, 500, &mut |p| p < at), Err(RasterError::Cancelled));
    }
}
#[test]
fn presets() {
    let p = vec![ImagePreset { name: "Wood".into(), settings: ImageSettings { gamma: 1.5, dither: Dither::Stucki, ..Default::default() } }];
    let j = export_presets(&p).unwrap();
    assert_eq!(import_presets(&j).unwrap(), p);
    let e = |s: &str| import_presets(s).unwrap_err().to_string();
    assert!(e(&j.replace("\"version\": 1", "\"version\": 9")).contains("version 9"));
    assert!(e(&j.replace("taglio-image", "other")).contains("not image presets"));
    assert!(e(&j.replace("1.5", "99")).contains("gamma"));
    assert!(e("{").contains("could not be read"));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn error_diffusion_keeps_density(v in 0u8..=255, w in 60u32..120, h in 60u32..120) {
        let b = gray(w, h, |_, _| v);
        for d in [Dither::FloydSteinberg, Dither::Jarvis, Dither::Stucki, Dither::Ordered] {
            let r = render(&b, &with(d), w as usize, h as usize).density();
            prop_assert!((r - (1.0 - f64::from(v) / 255.0)).abs() < 0.03, "{:?} {} {}", d, v, r);
        }
    }
    #[test]
    fn damaged_files_never_panic(seed in any::<u32>(), kind in 0usize..7, cut in 0usize..400) {
        use ImageFormat::*;
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_fn(20, 15, |x, y| image::Rgb([x as u8 * 9, y as u8 * 7, 99])));
        let mut b = encode(&img, [Png, Jpeg, Bmp, Tiff, Tga, Gif, WebP][kind]);
        let mut r = noise(seed);
        for _ in 0..r() % 6 { let i = r() as usize % b.len(); b[i] = r() as u8; }
        b.truncate(b.len().saturating_sub(cut * (r() as usize % 2)));
        let lim = DecodeLimits { max_megapixels: 4.0 };
        let _ = inspect(&b);
        if let Ok(i) = decode_with(&b, &lim) {
            prop_assert!(render_decoded(&i, &ImageSettings::default(), 5.0, 5.0, 31, 17, &mut yes).is_ok());
        }
    }
    #[test]
    fn random_bytes_never_panic(b in proptest::collection::vec(any::<u8>(), 0..300)) {
        let _ = decode_with(&b, &DecodeLimits { max_megapixels: 4.0 });
        let _ = parse_stl(&b);
    }
}
