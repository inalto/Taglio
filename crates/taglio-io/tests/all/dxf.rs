use crate::*;
use taglio_io::DxfCurves;

fn lines(p: &Project) -> Vec<(String, PathData)> {
    let r = Resolver::new(&NoOutlines, p, "");
    let mut v = vec![];
    for s in &p.shapes {
        r.visit(s, Affine::IDENTITY, &r.vars, &mut |l| {
            if let ShapeKind::Path { path } = &l.shape.kind {
                v.push((p.operation(l.shape.operation.unwrap()).unwrap().name.clone(), path.transformed(l.transform)));
            }
        });
    }
    v
}
#[test]
fn fixture_covers_the_entities() {
    // Unit is centimetres.
    let i = import("drawing.dxf", &fixture("drawing.dxf"));
    let p = &i.project;
    let v = lines(p);
    let find = |b: (f64, f64, f64, f64)| {
        v.iter()
            .find(|(_, p)| {
                p.bounds().is_some_and(|r| (r.x0 - b.0).abs() + (r.y0 - b.1).abs() + (r.x1 - b.2).abs() + (r.y1 - b.3).abs() < 1e-3)
            })
            .unwrap_or_else(|| panic!("{b:?} not in {:#?}", v.iter().map(|x| (&x.0, x.1.bounds())).collect::<Vec<_>>()))
    };
    // Three loose lines became one closed triangle.
    let closed = |x: &&(String, PathData)| x.1.contours[0].closed && x.1.bounds().is_some_and(|r| (r.x1, r.y1) == (10., 10.));
    let t = v.iter().find(closed).unwrap();
    assert_eq!((t.0.as_str(), t.1.contours[0].closed, t.1.node_count()), ("CUT", true, 3));
    // Half circle from 270 to 90 degrees.
    let arc = find((50., 30., 70., 70.));
    near(arc.1.length(), std::f64::consts::PI * 20., 1e-9);
    assert_eq!(arc.0, "ENGRAVE");
    let c = find((170., 20., 230., 80.));
    assert_eq!(c.0, "CUT #102030");
    // Mirrored extrusion turns x = -30 into 30.
    find((290., 40., 310., 60.));
    let e = find((60., 80., 140., 120.));
    near(e.1.contours[0].signed_area().abs(), std::f64::consts::PI * 40. * 20., 1.5); // measured on a polygon
    // Two bulges of 1 make a full circle.
    near(find((0., 90., 20., 110.)).1.length(), std::f64::consts::TAU * 10., 1e-9);
    find((0., 195., 20., 200.));
    let s = v.iter().find(|(_, p)| p.contours[0].start() == Some(Point::new(0., 300.))).unwrap();
    assert_eq!(s.1.contours[0].nodes[0].seg, Segment::Cubic { c1: (10., 320.).into(), c2: (30., 280.).into() });
    // The rational quadratic is an exact quarter circle around (10, 30).
    let q = v.iter().find(|(_, p)| p.contours[0].start().unwrap().distance(Point::new(110., 300.)) < 1e-9).unwrap();
    for (a, s, b) in q.1.contours[0].segments() {
        (0..=10).for_each(|k| near(s.eval(a, b, k as f64 / 10.).distance(Point::new(100., 300.)), 10., 0.011));
    }
    // NEST at (40, 0) scaled by 2, BIT inside at (5, 0) turned by 90 degrees.
    find((500., 0., 500., 20.));
    find((470., -10., 490., 10.));
    // Array of 3 x 2; the line has the colour of the reference, the circle that of its layer.
    let blue = v.iter().filter(|x| x.0 == "CUT #0000ff").count();
    assert_eq!(blue, 6);
    find((95., 445., 105., 455.));
    find((0., 500., 10., 510.));
    for w in [
        "contains itself",
        "a dimension was imported",
        "hatch",
        "a point",
        "3D object",
        "'OFF' is switched off",
        "'ICE' is frozen",
        "paper layout",
        "several layers use the same colour",
    ] {
        assert!(has(&i.report.warnings, w), "{w}: {:#?}", i.report.warnings);
    }
    // Same colour on two layers stays apart.
    let op = |n: &str| p.operations.iter().find(|o| o.name == n).unwrap();
    assert_eq!(op("CUT").color, [255, 0, 0]);
    assert_ne!(op("ENGRAVE").color, op("CUT").color);
}
#[test]
fn texts_stay_editable() {
    let i = import("drawing.dxf", &fixture("drawing.dxf"));
    let mut t = vec![];
    i.project.shapes.iter().for_each(|s| {
        s.walk(&mut |s| {
            if let ShapeKind::Text(x) = &s.kind {
                t.push((x.clone(), s.transform))
            }
        })
    });
    assert_eq!(t.len(), 3);
    let at = |i: usize| t.iter().map(|x| x.0.text.as_str()).position(|s| s == ["P-1", "Ø20 hole", "Two\nlines"][i]).unwrap();
    let (tag, m) = &t[at(0)];
    near(tag.height, 5., 1e-9);
    assert!((*m * Point::ZERO).distance(Point::new(600., 450.)) < 1e-6);
    let (note, m) = &t[at(1)];
    assert_eq!((note.font.as_str(), note.h_align, note.v_align), ("arial", HAlign::Center, VAlign::Middle));
    near(note.height, 7., 1e-9);
    assert!((*m * Point::ZERO).distance(Point::new(50., 60.)) < 1e-6);
    let x = *m * Point::new(1., 0.) - *m * Point::ZERO;
    near(x.atan2().to_degrees(), 30., 1e-9);
    near(x.hypot(), 1., 1e-9);
    let (para, _) = &t[at(2)];
    assert_eq!((para.h_align, para.v_align), (HAlign::Center, VAlign::Middle));
}
#[test]
fn round_trip_with_both_curve_styles() {
    let p = sample(false);
    let e = export("dxf", &p);
    let i = import("x.dxf", &e.bytes);
    assert_round_trip(&p, &i, false, 1e-3);
    assert!(!has(&i.report.warnings, "damaged") && has(&e.report.warnings, "fill operations"));
    let names: BTreeSet<_> = i.project.operations.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, BTreeSet::from(["Cut_ outside", "Operation 4"]));
    let r = Resolver::new(&Boxes, &p, "");
    let o = ExportOptions { dxf_curves: DxfCurves::Polylines, ..Default::default() };
    let e = translator("dxf").unwrap().export(&p, &r, &o, &mut go).unwrap();
    assert!(!String::from_utf8_lossy(&e.bytes).contains("SPLINE"));
    assert_round_trip(&p, &import("x.dxf", &e.bytes), false, 0.0105);
}
#[test]
fn an_independent_reader_agrees() {
    let p = sample(false);
    let e = export("dxf", &p);
    let d = ::dxf::Drawing::load(&mut Cursor::new(&e.bytes)).unwrap();
    assert_eq!(d.header.version, ::dxf::enums::AcadVersion::R2004);
    assert_eq!(d.header.default_drawing_units, ::dxf::enums::Units::Millimeters);
    let layer = |n: &str| d.layers().find(|l| l.name == n).unwrap_or_else(|| panic!("layer {n}"));
    // That crate reads only the indexed colour of a layer; the true colour is looked up in the text.
    let aci = layer("Cut_ outside").color.index().unwrap();
    assert!(matches!(aci, 1 | 10..=19 | 240..=249), "{aci} is not a red");
    let tags: Vec<_> = std::str::from_utf8(&e.bytes).unwrap().lines().map(str::trim).collect();
    assert!(tags.windows(2).any(|w| w == ["420", "14037041"]));
    let mut got: Vec<PathData> = vec![];
    for e in d.entities() {
        assert!(e.common.layer == "Cut_ outside" || e.common.layer == "Operation 4");
        let mut c = Contour::default();
        match &e.specific {
            ::dxf::entities::EntityType::LwPolyline(l) => {
                c.closed = l.flags & 1 != 0;
                for v in &l.vertices {
                    let seg = if v.bulge == 0. { Segment::Line } else { Segment::Arc { bulge: v.bulge } };
                    c.push((v.x, v.y).into(), seg);
                }
            }
            ::dxf::entities::EntityType::Spline(s) => {
                assert_eq!((s.degree_of_curve, s.knot_values.len()), (3, s.control_points.len() + 4));
                let q: Vec<Point> = s.control_points.iter().map(|p| (p.x, p.y).into()).collect();
                q[..q.len() - 1].chunks(3).for_each(|k| c.push(k[0], Segment::Cubic { c1: k[1], c2: k[2] }));
                c.push(q[q.len() - 1], Segment::Line);
            }
            t => panic!("unexpected {t:?}"),
        }
        got.push(PathData { contours: vec![c] });
    }
    let all = PathData { contours: got.into_iter().flat_map(|p| p.contours).collect() };
    let d = deviation(&merged(&expected(&p), |_| true), &all);
    assert!(d < 1e-3, "{d} {all:?}");
}
#[test]
fn binary_and_old_files_from_another_writer() {
    use ::dxf::entities::*;
    let mut d = ::dxf::Drawing::new();
    d.header.version = ::dxf::enums::AcadVersion::R2000;
    d.header.default_drawing_units = ::dxf::enums::Units::Inches;
    d.add_entity(Entity::new(EntityType::Line(Line::new(::dxf::Point::new(1., 1., 0.), ::dxf::Point::new(2., 3., 0.)))));
    d.add_entity(Entity::new(EntityType::Circle(Circle::new(::dxf::Point::new(5., 5., 0.), 1.5))));
    let (mut text, mut binary) = (vec![], vec![]);
    d.save(&mut text).unwrap();
    d.save_binary(&mut binary).unwrap();
    for b in [text, binary] {
        let i = import("x.dxf", &b);
        assert!(!has(&i.report.warnings, "damaged"), "{:?}", i.report.warnings);
        near_rect(merged(&leaves(&i.project), |_| true).bounds(), (25.4, 25.4, 165.1, 165.1), 1e-6);
    }
}
#[test]
fn unitless_drawings_use_the_option() {
    let s = b"0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n2\n21\n1\n0\nENDSEC\n0\nEOF\n";
    let o = ImportOptions { unit_mm: 25.4, ..options("x.dxf") };
    let i = taglio_io::import_bytes(s, &o, &mut go).unwrap();
    near_rect(leaves(&i.project)[0].2.bounds(), (0., 0., 50.8, 25.4), 1e-9);
    assert!(has(&i.report.warnings, "states no unit"));
    let e = taglio_io::import_bytes(b"AC1032\0\0\0\0", &options("x.dwg"), &mut go).unwrap_err();
    assert!(e.to_string().contains("Save it as DXF"));
}
#[test]
fn many_loose_lines_join_quickly() {
    let mut s = String::from("0\nSECTION\n2\nENTITIES\n");
    let n = 40_000;
    for k in 0..n {
        // Scattered order, one long chain.
        let i = (k * 7919) % n;
        s += &format!("0\nLINE\n8\n0\n10\n{}\n20\n{}\n11\n{}\n21\n{}\n", i, i % 7, i + 1, (i + 1) % 7);
    }
    s += "0\nENDSEC\n0\nEOF\n";
    let t = std::time::Instant::now();
    let i = import("x.dxf", s.as_bytes());
    assert_eq!(leaves(&i.project)[0].2.node_count(), n + 1);
    assert!(t.elapsed().as_secs() < 20);
}
