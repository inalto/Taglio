use proptest::prelude::*;
use taglio_geometry::{Affine, Contour, PathData, Point, Rect, Segment};
fn pt() -> impl Strategy<Value = Point> {
    (-1e3..1e3f64, -1e3..1e3f64).prop_map(Point::from)
}
fn seg() -> impl Strategy<Value = Segment> {
    prop_oneof![
        Just(Segment::Line),
        (-1.5..1.5f64).prop_map(|bulge| Segment::Arc { bulge }),
        (pt(), pt()).prop_map(|(c1, c2)| Segment::Cubic { c1, c2 })
    ]
}
fn path() -> impl Strategy<Value = PathData> {
    (prop::collection::vec((pt(), seg()), 2..12), any::<bool>()).prop_map(|(v, closed)| {
        let mut c = Contour { closed, ..Default::default() };
        v.into_iter().for_each(|(p, s)| c.push(p, s));
        if !closed {
            c.nodes.last_mut().unwrap().seg = Segment::Line;
        }
        PathData { contours: vec![c] }
    })
}
proptest! {
    #[test]
    fn reversing_twice_is_identity(p in path()) {
        let mut q = p.clone();
        q.reverse();
        prop_assert!((q.length() - p.length()).abs() < 1e-3 * (1.0 + p.length()));
        q.reverse();
        prop_assert_eq!(q, p);
    }
    #[test]
    fn inverse_transform_restores(p in path(), a in 0.0..6.0f64, s in 0.1..5.0f64, t in pt()) {
        let m = Affine::translate(t.to_vec2()) * Affine::rotate(a) * Affine::scale_non_uniform(s, -s);
        let q = p.transformed(m).transformed(m.inverse());
        for (x, y) in p.contours[0].nodes.iter().zip(&q.contours[0].nodes) {
            prop_assert!(x.p.distance(y.p) < 1e-6);
        }
    }
    #[test]
    fn bounds_contain_flattened_points(p in path()) {
        // Flattening may leave the true curve by its tolerance.
        let b = p.bounds().unwrap().inflate(0.051, 0.051);
        for q in p.flatten(0.05).iter().flat_map(|l| l.pts.iter()) { prop_assert!(b.contains(*q), "{q:?} {b:?}"); }
    }
    #[test]
    fn non_uniform_scaling_matches_pointwise(p in path(), sx in 0.2..3.0f64, sy in 0.2..3.0f64) {
        let q = p.transformed(Affine::scale_non_uniform(sx, sy));
        let l: f64 = p.flatten(0.001).iter().flat_map(|l| l.edges().map(|(a, b)| b - a).collect::<Vec<_>>()).map(|v| (v.x * sx).hypot(v.y * sy)).sum();
        prop_assert!((q.length() - l).abs() < 0.01 * (1.0 + l), "{} {}", q.length(), l);
    }
    #[test]
    fn serde_round_trip(p in path()) {
        let s = serde_json::to_string(&p).unwrap();
        let q: PathData = serde_json::from_str(&s).unwrap();
        for (x, y) in p.contours[0].nodes.iter().zip(&q.contours[0].nodes) { prop_assert!(x.p.distance(y.p) < 1e-9); }
    }
    #[test]
    fn offset_area_is_monotonic(w in 5.0..100.0f64, h in 5.0..100.0f64, d in 0.1..2.0f64) {
        use taglio_geometry::boolean::{offset, Join};
        let r = PathData::rect(Rect::new(0., 0., w, h), 0.0);
        let g = offset(&r, d, Join::Round, 0.005).unwrap();
        let want = w * h + 2.0 * (w + h) * d + std::f64::consts::PI * d * d;
        prop_assert!((g.contours[0].signed_area() - want).abs() < 0.02 * (w + h), "{} {want}", g.contours[0].signed_area());
    }
}
#[test]
fn degenerate_inputs_do_not_panic() {
    let dot = PathData {
        contours: vec![
            Contour::from_points([Point::ZERO, Point::ZERO], true),
            Contour::from_points([Point::ZERO], false),
            Contour::default(),
        ],
    };
    let _ = (dot.bounds(), dot.length(), dot.flatten(0.1), dot.to_bez(), dot.nearest(Point::ZERO));
    let huge = PathData::rect(Rect::new(-1e6, -1e6, 1e6, 1e6), 1e5);
    assert!(huge.contours[0].signed_area() > 3.9e12);
}

#[test]
fn flattening_an_inflected_curve_stays_finite() {
    let (a, b) = (Point::new(-15.0, 1.0), Point::new(-14.0, -1.0));
    let s = Segment::Cubic { c1: Point::new(-13.861928812542303, 1.0), c2: Point::new(-15.138071187457697, -1.0) };
    for tol in [0.001, 0.01, 0.1] {
        let mut v = vec![];
        s.flatten_into(a, b, tol, &mut v);
        assert!(v.iter().all(|p| p.is_finite()) && *v.last().unwrap() == b);
    }
}
#[test]
fn nearest_point_on_a_straight_arc() {
    let mut c = Contour::default();
    c.push(Point::ZERO, Segment::Arc { bulge: 0.0 });
    c.push(Point::new(10.0, 0.0), Segment::Line);
    let n = c.nearest(Point::new(7.0, 1.0)).unwrap();
    assert!(n.2.distance(Point::new(7.0, 0.0)) < 1e-9);
}
#[test]
fn many_loose_lines_join_quickly() {
    let n = 100_000;
    let at = |i: usize| Point::new((i % 1000) as f64, (i / 1000) as f64 * 2.0 + if i % 1000 == 0 { 0.5 } else { 0.0 });
    let mut p =
        PathData {
            contours: (0..n)
                .map(|i| {
                    if i % 3 == 0 {
                        Contour::from_points([at(i + 1), at(i)], false)
                    } else {
                        Contour::from_points([at(i), at(i + 1)], false)
                    }
                })
                .collect(),
        };
    let t = std::time::Instant::now();
    assert_eq!(taglio_geometry::hygiene::auto_join(&mut p, 0.01), n - 1);
    assert!(p.contours.len() == 1 && p.contours[0].nodes.len() == n + 1);
    assert!(t.elapsed().as_secs() < 10, "{:?}", t.elapsed());
}
proptest! {
    #[test]
    fn flattened_curves_stay_within_the_tolerance(a in pt(), b in pt(), c1 in pt(), c2 in pt(), tol in 0.01..1.0f64) {
        let s = Segment::Cubic { c1, c2 };
        let mut v = vec![a];
        s.flatten_into(a, b, tol, &mut v);
        let n = v.len() - 1;
        for i in 0..n {
            let t = (i as f64 + 0.5) / n as f64;
            prop_assert!(s.eval(a, b, t).distance(v[i].lerp(v[i + 1], 0.5)) <= tol * 1.0001);
        }
    }
}
