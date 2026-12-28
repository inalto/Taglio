mod common;
use common::*;
use proptest::prelude::*;
use std::f64::consts::PI;
use taglio_geometry::{PathData, Point, Rect, Segment};
use taglio_raster::*;

/// Black shape on white, 10 pixels per millimetre.
fn picture(p: &PathData, aa: bool) -> (Gray, Rect) {
    let mut q = p.clone();
    // Far specks give a margin; they are below the speckle size.
    let b = p.bounds().unwrap().inflate(1.0, 1.0);
    q.contours.extend(PathData::rect(Rect::new(b.x0, b.y0, b.x0 + 0.1, b.y0 + 0.1), 0.0).contours);
    q.contours.extend(PathData::rect(Rect::new(b.x1 - 0.1, b.y1 - 0.1, b.x1, b.y1), 0.0).contours);
    let (s, f) = rasterize_path(&q, 254.0, aa, &mut yes).unwrap();
    (Gray { width: s.width, height: s.height, data: s.data.chunks(s.width).rev().flatten().map(|v| 255 - v).collect() }, f)
}
fn run(p: &PathData, aa: bool, s: &TraceSettings) -> PathData {
    let (g, f) = picture(p, aa);
    trace(&g, s, f.width(), f.height(), &mut yes).unwrap()
}
fn area(p: &PathData) -> f64 {
    p.contours.iter().map(|c| c.signed_area()).sum()
}

#[test]
fn circles_are_round_with_few_nodes() {
    for r in [1.0, 5.0, 20.0] {
        for aa in [false, true] {
            let t = run(&PathData::ellipse(Point::ORIGIN, r, r), aa, &TraceSettings::default());
            assert_eq!(t.contours.len(), 1);
            let a = area(&t);
            assert!((a / (PI * r * r) - 1.0).abs() < 0.02, "r {r} aa {aa}: {a}");
            let c = &t.contours[0];
            println!("r {r} aa {aa}: {} nodes", c.nodes.len());
            assert!(c.closed && c.nodes.len() <= 16 && c.nodes.iter().all(|n| n.smooth), "{r} {aa} {}", c.nodes.len());
            for p in c.flatten(0.01).pts {
                assert!((p.to_vec2().hypot() - r).abs() < 0.08, "r {r} aa {aa}: {}", p.to_vec2().hypot());
            }
        }
    }
}
#[test]
fn rectangles_keep_exact_corners() {
    let t = run(&PathData::rect(Rect::new(-6.0, -3.0, 6.0, 3.0), 0.0), false, &TraceSettings::default());
    let c = &t.contours[0];
    assert_eq!(c.nodes.len(), 4);
    for n in &c.nodes {
        assert!(n.seg == Segment::Line && !n.smooth);
        assert!((n.p.x.abs() - 6.0).abs() < 1e-9 && (n.p.y.abs() - 3.0).abs() < 1e-9, "{:?}", n.p);
    }
}
#[test]
fn position_and_orientation() {
    // An L: its corner sits bottom left.
    let l = PathData::from_svg("M0 0 L10 0 L10 2 L2 2 L2 15 L0 15 Z").unwrap();
    let t = run(&l, true, &TraceSettings::default());
    assert_eq!(t.contours[0].nodes.len(), 6);
    let b = t.bounds().unwrap();
    assert!((b.x0 + 5.0).abs() < 0.02 && (b.y1 - 7.5).abs() < 0.02, "{b:?}");
    assert!(t.contains(Point::new(4.0, -6.5), 0.01) && !t.contains(Point::new(4.0, 6.5), 0.01));
}
#[test]
fn holes_islands_and_specks() {
    let mut p = PathData::ellipse(Point::ORIGIN, 10.0, 10.0);
    p.contours.extend(PathData::ellipse(Point::ORIGIN, 6.0, 6.0).contours);
    p.contours.extend(PathData::ellipse(Point::ORIGIN, 2.0, 2.0).contours);
    let t = run(&p, true, &TraceSettings::default());
    assert_eq!(t.contours.len(), 3);
    assert_eq!(t.contours.iter().filter(|c| c.signed_area() < 0.0).count(), 1, "the hole runs clockwise");
    assert!((area(&t) / (PI * (100.0 - 36.0 + 4.0)) - 1.0).abs() < 0.02);
    let t = run(&p, true, &TraceSettings { speckle_px: 2000.0, ..Default::default() });
    assert_eq!(t.contours.len(), 2, "the island has about 1257 pixels");
    let t = run(&p, true, &TraceSettings { speckle_px: 0.0, ..Default::default() });
    assert_eq!(t.contours.len(), 5);
}
#[test]
fn hairlines_survive() {
    for w in 1..4 {
        let data = (0..60 * 9).map(|i| if (3..57).contains(&(i % 60)) && (3..3 + w).contains(&(i / 60)) { 0 } else { 255 }).collect();
        let t = trace(&Gray { width: 60, height: 9, data }, &TraceSettings::default(), 60.0, 9.0, &mut yes).unwrap();
        assert!((area(&t) / (54 * w) as f64 - 1.0).abs() < 0.05, "{w}: {}", area(&t));
    }
}
#[test]
fn threshold_band() {
    let g = Gray { width: 90, height: 30, data: (0..2700).map(|i| [20, 120, 220][i % 90 / 30]).collect() };
    let s = TraceSettings { low: 100, high: 150, ..Default::default() };
    let t = trace(&g, &s, 90.0, 30.0, &mut yes).unwrap();
    let b = t.bounds().unwrap();
    assert_eq!(t.contours.len(), 1);
    assert!((b.x0 + 15.0).abs() < 0.5 && (b.x1 - 15.0).abs() < 0.5);
    assert!(trace(&g, &TraceSettings { low: 9, high: 3, ..s.clone() }, 1.0, 1.0, &mut yes).is_err());
    assert_eq!(trace(&g, &s, 90.0, 30.0, &mut |_| false), Err(RasterError::Cancelled));
    let blank = Gray { width: 5, height: 5, data: vec![255; 25] };
    assert!(trace(&blank, &TraceSettings::default(), 1.0, 1.0, &mut yes).unwrap().contours.is_empty());
}
#[test]
fn gray_input_uses_tone_and_alpha() {
    let img = image::DynamicImage::ImageLumaA8(image::ImageBuffer::from_fn(3, 1, |x, _| {
        image::LumaA([[0, 0, 100][x as usize], [255, 0, 255][x as usize]])
    }));
    let d = decode(&encode(&img, image::ImageFormat::Png)).unwrap();
    assert_eq!(d.to_gray(&Default::default()).unwrap().data, [0, 255, 100]);
}
#[test]
fn center_lines() {
    let plus = PathData::from_svg("M-10 -0.5 L10 -0.5 L10 0.5 L-10 0.5 Z").unwrap();
    let (g, f) = picture(&plus, false);
    let t = trace_centerline(&g, &TraceSettings::default(), f.width(), f.height(), &mut yes).unwrap();
    assert_eq!(t.contours.len(), 1);
    assert!(!t.contours[0].closed);
    assert!((t.length() - 20.0).abs() < 1.5, "{}", t.length());
    assert!(t.contours[0].flatten(0.01).pts.iter().all(|p| p.y.abs() < 0.15));

    let mut ring = PathData::ellipse(Point::ORIGIN, 8.5, 8.5);
    ring.contours.extend(PathData::ellipse(Point::ORIGIN, 7.5, 7.5).contours);
    let (g, f) = picture(&ring, false);
    let t = trace_centerline(&g, &TraceSettings::default(), f.width(), f.height(), &mut yes).unwrap();
    assert_eq!(t.contours.len(), 1);
    assert!(t.contours[0].closed);
    assert!((t.length() / (16.0 * PI) - 1.0).abs() < 0.02, "{}", t.length());

    let cross = PathData::from_svg(
        "M-10 -0.5 L-0.5 -0.5 L-0.5 -10 L0.5 -10 L0.5 -0.5 L10 -0.5 L10 0.5 L0.5 0.5 L0.5 10 L-0.5 10 L-0.5 0.5 L-10 0.5 Z",
    )
    .unwrap();
    let (g, f) = picture(&cross, false);
    let t = trace_centerline(&g, &TraceSettings::default(), f.width(), f.height(), &mut yes).unwrap();
    assert!((4..=5).contains(&t.contours.len()), "{}", t.contours.len());
    assert!((t.length() - 40.0).abs() < 3.0, "{}", t.length());
}
proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn noise_traces_safely(seed in any::<u32>(), w in 1usize..40, h in 1usize..40) {
        let mut r = noise(seed);
        let data: Vec<u8> = (0..w * h).map(|_| if r().is_multiple_of(2) { 0 } else { 255 }).collect();
        let ink = data.iter().filter(|v| **v == 0).count() as f64;
        let g = Gray { width: w, height: h, data };
        let s = TraceSettings { speckle_px: 0.0, smoothness: 0.0, ..Default::default() };
        let t = trace(&g, &s, w as f64, h as f64, &mut yes).unwrap();
        prop_assert!(t.contours.iter().all(|c| c.closed));
        prop_assert!(t.contours.iter().flat_map(|c| &c.nodes).all(|n| n.p.is_finite()));
        for (a, seg, b) in t.contours.iter().flat_map(|c| c.segments()) {
            let mut v = vec![];
            seg.flatten_into(a, b, 0.01, &mut v);
            prop_assert!(v.iter().all(|p| p.is_finite()), "{a:?} {seg:?} {b:?}");
        }
        prop_assert!((area(&t) - ink).abs() <= 0.35 * (w * h) as f64 + 3.0, "{} {}", area(&t), ink);
        prop_assert_eq!(&t, &trace(&g, &s, w as f64, h as f64, &mut yes).unwrap());
        trace_centerline(&g, &s, w as f64, h as f64, &mut yes).unwrap();
    }
}
