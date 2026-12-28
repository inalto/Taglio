use crate::*;
use taglio_io::IoError;

#[test]
fn fixture_geometry_units_and_colors() {
    let i = import("shapes.svg", &fixture("shapes.svg"));
    let p = &i.project;
    near(p.workspace.0, 100., 1e-4);
    near(p.workspace.1, 60., 1e-4);
    // Half a millimetre per unit, Y up.
    near_rect(Some(named(p, "frame").1), (10., 40., 30., 50.), 1e-3);
    let (hole, b) = named(p, "hole");
    near_rect(Some(b), (40., 10., 80., 50.), 1e-3);
    let ShapeKind::Path { path } = &hole.kind else { panic!() };
    assert!(
        path.contours[0].closed && path.contours[0].nodes.iter().all(|n| matches!(n.seg, Segment::Arc { .. })),
        "circles come back as arcs"
    );
    near(path.length(), std::f64::consts::TAU * 20., 1e-3);
    let op = |n: &str| p.operation(named(p, n).0.operation.unwrap()).unwrap();
    assert_eq!((op("frame").color, op("frame").layers[0].mode), (RED, ProcessMode::Line));
    assert_eq!((op("wave").color, op("wave").layers[0].mode), (GREEN, ProcessMode::Fill));
    assert_eq!(op("frame").id, op("hole").id);
    let (wave, _) = named(p, "wave");
    let ShapeKind::Path { path } = &wave.kind else { panic!() };
    assert!(path.contours[0].nodes.iter().filter(|n| matches!(n.seg, Segment::Cubic { .. })).count() == 2, "curves stay curves");
    let ShapeKind::Group { children } = &named(p, "pair").0.kind else { panic!("groups are kept") };
    assert_eq!(children.len(), 2);
    let ShapeKind::Group { children } = &named(p, "both").0.kind else { panic!() };
    let modes: Vec<_> = children.iter().map(|c| p.operation(c.operation.unwrap()).unwrap()).map(|o| (o.color, o.layers[0].mode)).collect();
    assert_eq!(modes, [([0, 0, 255], ProcessMode::Fill), ([0, 255, 0], ProcessMode::Line)]);
    assert_eq!(op("same").layers.iter().map(|l| l.mode).collect::<Vec<_>>(), [ProcessMode::Fill, ProcessMode::Line]);
    assert_eq!(op("soft").color, [0x11, 0x22, 0x33]);
    for w in ["gradient", "clipping path", "dashed", "image was not imported"] {
        assert!(has(&i.report.warnings, w), "{w}: {:?}", i.report.warnings);
    }
    assert_eq!(i.report.count("operations"), p.operations.len());
}
#[test]
fn round_trip() {
    let p = sample(true);
    let e = export("svg", &p);
    let i = import("x.svg", &e.bytes);
    assert_round_trip(&p, &i, true, 1e-3);
    assert!(has(&e.report.warnings, "text was flattened"));
    assert_eq!((e.report.count("images"), e.report.count("texts")), (1, 1));
    near(i.project.workspace.0, 300., 1e-3);
    // Arcs are written as arcs and return as arcs.
    assert!(String::from_utf8_lossy(&e.bytes).contains(" A90 90 0 0 "));
    let ShapeKind::Path { path } = &named(&i.project, "free").0.kind else { panic!() };
    assert!(
        path.contours[0].nodes.iter().any(|n| matches!(n.seg, Segment::Arc { .. }))
            && path.contours[0].nodes.iter().any(|n| matches!(n.seg, Segment::Cubic { .. }))
    );
    assert!(i.project.shapes.len() == p.shapes.len(), "no extra group around everything");
    let ShapeKind::Group { children } = &named(&i.project, "parts").0.kind else { panic!() };
    assert_eq!(children.len(), 2);
    // Image: same pixels, size, position and rotation.
    let s = i.project.shapes.iter().find(|s| s.is_raster()).unwrap_or_else(|| panic!("{:?} {:?}", i.report, i.project.shapes));
    let ShapeKind::Bitmap(b) = &s.kind else { panic!() };
    near(b.width, 30., 1e-3);
    near(b.height, 20., 1e-3);
    let (o, n) = (p.shapes.last().unwrap(), s);
    for c in [(-15., -10.), (15., -10.), (15., 10.)] {
        assert!((o.transform * Point::from(c)).distance(n.transform * Point::from(c)) < 1e-3);
    }
    assert_eq!(*i.project.resources[&b.image].bytes, png(6, 4));
}
#[test]
fn drawings_outside_the_workspace_extend_the_page() {
    let mut p = Project::new(50., 50.);
    let op = p.operations[0].id;
    p.shapes = vec![Arc::new(Shape::new(ShapeKind::Rect { width: 20., height: 20., radius: 0. }, Some(op)).at(0., 60.))];
    let e = export("svg", &p);
    assert!(has(&e.report.warnings, "page was extended"));
    let i = import("x.svg", &e.bytes);
    near(i.project.workspace.0, 60., 1e-3);
    near_rect(leaves(&i.project)[0].2.bounds(), (0., 50., 20., 70.), 1e-3);
}
#[test]
fn text_without_fonts_is_reported_and_svgz_is_read() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="1in" height="96"><text y="20">Hello</text><rect width="96" height="48" fill="#fff"/></svg>"##;
    let i = import("t.svg", svg);
    assert!(has(&i.report.warnings, "no suitable font") && has(&i.report.warnings, "white filled"), "{:?}", i.report.warnings);
    near_rect(leaves(&i.project)[0].2.bounds(), (0., 12.7, 25.4, 25.4), 1e-3);
    let mut z = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
    std::io::Write::write_all(&mut z, svg).unwrap();
    assert_eq!(import("t.svgz", &z.finish().unwrap()).report, i.report);
}
#[test]
fn installed_fonts_give_outlines() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="50"><text x="5" y="40" font-size="30" font-family="Arial, DejaVu Sans, sans-serif">HO</text></svg>"#;
    let o = ImportOptions { system_fonts: true, ..options("t.svg") };
    let i = taglio_io::import_bytes(svg, &o, &mut go).unwrap();
    // Machines without fonts get the warning instead.
    assert!(i.report.count("texts") == 1 || has(&i.report.warnings, "no suitable font"), "{:?}", i.report);
}
#[test]
fn target_width_and_bad_options() {
    let o = ImportOptions { target_width: Some(200.), ..options("shapes.svg") };
    let a = taglio_io::import_bytes(&fixture("shapes.svg"), &o, &mut go).unwrap();
    let b = import("shapes.svg", &fixture("shapes.svg"));
    let w = |p: &Project| merged(&leaves(p), |_| true).bounds().unwrap();
    near(w(&a.project).width(), 200., 1e-6);
    near(w(&a.project).height() / w(&a.project).width(), w(&b.project).height() / w(&b.project).width(), 1e-9);
    let o = ImportOptions { tolerance: 0., ..options("shapes.svg") };
    assert!(matches!(taglio_io::import_bytes(&fixture("shapes.svg"), &o, &mut go), Err(IoError::Invalid(_))));
}
#[test]
fn linked_images_only_from_the_own_folder() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("art")).unwrap();
    std::fs::write(d.path().join("secret.png"), png(2, 2)).unwrap();
    std::fs::write(d.path().join("art/ok.png"), png(2, 2)).unwrap();
    let f = d.path().join("art/a.svg");
    let secret = d.path().join("secret.png");
    std::fs::write(&f, format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10"><image width="5" height="5" xlink:href="ok.png"/><image width="5" height="5" xlink:href="../secret.png"/><image width="5" height="5" xlink:href="{}"/></svg>"#, secret.display())).unwrap();
    let i = taglio_io::import(&f, &options("a.svg"), &mut go).unwrap();
    assert_eq!(i.report.count("images"), 1);
    assert!(has(&i.report.warnings, "(2 times)"), "{:?}", i.report.warnings);
}
