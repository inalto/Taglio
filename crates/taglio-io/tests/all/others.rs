use crate::*;
use std::path::Path;
use taglio_io::{IoError, Match, Support, detect, registry};

#[test]
fn hpgl_fixture() {
    let i = import("plot.plt", &fixture("plot.plt"));
    let v = leaves(&i.project);
    near_rect(v[0].2.bounds(), (10., 10., 20., 20.), 1e-9);
    assert!(v[0].2.contours[0].closed && v[0].2.node_count() == 4);
    near_rect(v[1].2.bounds(), (40., 40., 60., 60.), 1e-9);
    near(v[1].2.length(), std::f64::consts::TAU * 10., 1e-9);
    // A line, then a quarter circle around (35, 15).
    near_rect(v[2].2.bounds(), (30., 10., 40., 15.), 1e-9);
    near(v[2].2.length(), 5. + std::f64::consts::FRAC_PI_2 * 5., 1e-9);
    near_rect(v[3].2.bounds(), (0., 0., 10., 5.), 1e-9);
    assert_eq!((v[4].0, v[4].2.contours.len()), (ProcessMode::Line, 2));
    assert_eq!((v[5].0, v.len()), (ProcessMode::Fill, 6));
    assert!(has(&i.report.warnings, "label"));
    let names: Vec<_> = i.project.operations.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["Pen 1", "Pen 2", "Pen 3", "Pen 3 (fill)"]);
}
#[test]
fn hpgl_scaling_and_encoded_lines() {
    let i = import("a.plt", b"IN;IP0,0,4000,2000;SC0,100,0,100;SP1;PU0,0;PD50,50;PU;");
    near_rect(leaves(&i.project)[0].2.bounds(), (0., 0., 50., 25.), 1e-9);
    // Encoded: pen up to (100, 200) absolute, then relative (40, -40), in base 64 and base 32.
    let enc = |v: i64, base: u32| {
        let mut n = (v.unsigned_abs() << 1) | u64::from(v < 0);
        let (mask, shift, last) = if base == 64 { (63, 6, 191) } else { (31, 5, 95) };
        let mut o = vec![];
        while n > mask {
            o.push((n & mask) as u8 + 63);
            n >>= shift;
        }
        o.push(n as u8 + last);
        o
    };
    for base in [64, 32] {
        let mut s = b"IN;SP1;PE".to_vec();
        if base == 32 {
            s.push(b'7');
        }
        s.extend(b"<=");
        for v in [100, 200, 40, -40] {
            s.extend(enc(v, base));
        }
        s.extend(b";PU;");
        near_rect(leaves(&import("a.plt", &s).project)[0].2.bounds(), (2.5, 4., 3.5, 5.), 1e-9);
    }
}
#[test]
fn hpgl_round_trip_on_its_grid() {
    let p = sample(false);
    let e = export("hpgl", &p);
    let i = import("x.plt", &e.bytes);
    let (a, b) = (merged(&expected(&p), |_| true), merged(&leaves(&i.project), |_| true));
    assert!(deviation(&a, &b) < 0.03);
    assert_eq!((a.contours.len(), a.open_count(), i.project.operations.len()), (b.contours.len(), b.open_count(), 2));
}
#[test]
fn gcode_fixture() {
    let i = import("program.nc", &fixture("program.nc"));
    let v = leaves(&i.project);
    assert_eq!(v.len(), 2);
    let c = &v[0].2.contours[0];
    assert!(c.closed && c.nodes.len() == 5, "{c:?}");
    near(c.length(), 20. + 10. + std::f64::consts::FRAC_PI_2 * 10. + 10. + 20., 1e-9);
    near_rect(v[0].2.bounds(), (10., 10., 30., 30.), 1e-9);
    near(v[1].2.length(), 10. + std::f64::consts::FRAC_PI_2 * 5., 1e-9);
    assert_eq!(v[1].2.contours[0].end(), Some(Point::new(65., 45.)));
    let s: Vec<_> = i.project.operations.iter().map(|o| (o.layers[0].max_power.0, o.layers[0].speed.0)).collect();
    assert_eq!(s, [(50., 20.), (25., 10.)]);
    for w in ["axis Z was ignored (line 16)", "M117", "constant power"] {
        assert!(has(&i.report.warnings, w), "{w}: {:?}", i.report.warnings);
    }
}
#[test]
fn gcode_inches_long_arcs_and_errors() {
    let run = |s: &str| taglio_io::import_bytes(s.as_bytes(), &options("a.nc"), &mut go);
    let i = run("G20 G90\nM3 S1000\nG1 X1 F60\nG2 X1 Y0 I0 J-1\nM5").unwrap();
    near(leaves(&i.project)[0].2.length(), 25.4 * (1. + std::f64::consts::TAU), 1e-9);
    near(i.project.operations[0].layers[0].speed.0, 25.4, 1e-9);
    // A negative radius takes the long way round.
    let i = run("M3 S10\nG0 X10\nG3 X0 Y10 R-10").unwrap();
    near(leaves(&i.project)[0].2.length(), 1.5 * std::f64::consts::PI * 10., 1e-6);
    assert!(has(&run("G1 X10\nG1 Y10").unwrap().report.warnings, "never switches a laser on"));
    assert!(run("M3 S1\nG2 X10 I1 J1").unwrap_err().to_string().contains("line 2"));
    assert!(run("M3 S1\nG2 X100 R1").unwrap_err().to_string().contains("no arc"));
    assert!(run("G18\nG1 X1").unwrap_err().to_string().contains("XY plane"));
}
#[test]
fn raster_sizes_follow_the_resolution() {
    use image::ImageFormat as F;
    let rgb = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(40, 20, image::Rgb([9, 99, 199])));
    let size = |name: &str, b: &[u8]| {
        let i = import(name, b);
        let ShapeKind::Bitmap(m) = &i.project.shapes[0].kind else { panic!() };
        assert_eq!(i.project.operations[0].layers[0].mode, ProcessMode::Image);
        assert_eq!(*i.project.resources[&m.image].bytes, b);
        near_rect(Resolver::new(&NoOutlines, &i.project, "").bounds(&i.project.shapes[0]), (0., 0., m.width, m.height), 1e-9);
        (m.width, m.height, has(&i.report.warnings, "states no resolution"))
    };
    for (name, f) in [
        ("a.png", F::Png),
        ("a.jpg", F::Jpeg),
        ("a.bmp", F::Bmp),
        ("a.tif", F::Tiff),
        ("a.tga", F::Tga),
        ("a.gif", F::Gif),
        ("a.webp", F::WebP),
    ] {
        let (w, h, assumed) = size(name, &encode(&rgb, f));
        near(w / h, 2., 1e-3);
        if assumed {
            near(w, 40. / 96. * 25.4, 1e-9);
        }
    }
    // PNG at 254 dpi: insert pHYs after the header chunk. The checksum must be right.
    let mut b = encode(&rgb, F::Png);
    let mut chunk = b"pHYs".to_vec();
    chunk.extend([10_000u32.to_be_bytes(), 5_000u32.to_be_bytes()].concat());
    chunk.push(1);
    let mut c = flate2::Crc::new();
    c.update(&chunk);
    let mut all = 9u32.to_be_bytes().to_vec();
    all.extend(&chunk);
    all.extend(c.sum().to_be_bytes());
    b.splice(33..33, all);
    let (w, h, assumed) = size("a.png", &b);
    near(w, 4., 1e-9);
    near(h, 4., 1e-9);
    assert!(!assumed);
    // JFIF density 100 per centimetre.
    let mut b = encode(&rgb, F::Jpeg);
    assert_eq!(&b[6..11], b"JFIF\0");
    b[13..18].copy_from_slice(&[2, 0, 100, 0, 100]);
    let (w, _, _) = size("a.jpg", &b);
    near(w, 4., 1e-9);
}
#[test]
fn detection_prefers_content_and_knows_every_format() {
    let id = |n: &str, b: &[u8]| detect(Some(Path::new(n)), b).map(|t| t.info().id);
    let p = sample(true);
    for (n, b) in [
        ("svg", export("svg", &p).bytes),
        ("dxf", export("dxf", &p).bytes),
        ("pdf", export("pdf", &p).bytes),
        ("taglio", export("taglio", &p).bytes),
        ("hpgl", export("hpgl", &p).bytes),
        ("image", png(3, 3)),
    ] {
        assert_eq!(id("noextension", &b), Some(n));
        assert_eq!(id("wrong.png", &b), Some(if n == "hpgl" { "image" } else { n }));
    }
    assert_eq!(id("a.nc", &fixture("program.nc")), Some("gcode"));
    assert_eq!(id("a", &fixture("program.nc")), Some("gcode"));
    assert_eq!(id("a.ai", &export("ai", &p).bytes), Some("ai"));
    assert_eq!(id("a.xyz", b"hello world"), None);
    assert!(Match::Sure > Match::Maybe);
    let i = import("photo.jpg", &png(3, 3));
    assert_eq!(i.report.format, "image");
    let i = import("photo.svg", &export("dxf", &p).bytes);
    assert!(has(&i.report.warnings, "the extension is .svg but the content is DXF"));
    let mut ids: Vec<_> = registry().iter().map(|t| t.info().id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), registry().len());
}
#[test]
fn unsupported_formats_say_why_and_write_nothing() {
    let d = tempfile::tempdir().unwrap();
    let p = sample(false);
    let r = Resolver::new(&Boxes, &p, "");
    for ext in ["lbrn", "lbrn2", "rd", "scpro", "eps", "nc", "png", "docx"] {
        let f = d.path().join(format!("a.{ext}"));
        let e = taglio_io::export(&f, &p, &r, &ExportOptions::default(), &mut go).unwrap_err();
        assert!(matches!(&e, IoError::Unsupported { reason, .. } if reason.len() > 20), "{e}");
        assert!(!f.exists());
    }
    for ext in ["lbrn", "lbrn2", "rd", "scpro"] {
        let t = translator(ext).unwrap();
        assert!(matches!((t.info().read, t.info().write), (Support::Unsupported(_), Support::Unsupported(_))));
        // Even when the content looks like something else.
        let e = taglio_io::import_bytes(&export("svg", &p).bytes, &options(&format!("a.{ext}")), &mut go).unwrap_err();
        assert!(matches!(e, IoError::Unsupported { .. }));
    }
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
}
#[test]
fn failed_and_cancelled_exports_leave_no_file() {
    let d = tempfile::tempdir().unwrap();
    for ext in ["svg", "dxf", "pdf", "ai", "plt", "taglio"] {
        let f = d.path().join(format!("a.{ext}"));
        let mut p = sample(true);
        let go_export = |p: &Project, stop: f64| {
            let r = Resolver::new(&Boxes, p, "");
            taglio_io::export(&f, p, &r, &ExportOptions::default(), &mut |x| x < stop)
        };
        for stop in [0., 0.5, 0.9, 1.] {
            assert!(matches!(go_export(&p, stop), Err(IoError::Cancelled)), "{ext} {stop}");
        }
        assert!(!f.exists());
        std::fs::write(&f, b"old").unwrap();
        if ext != "taglio" {
            let ShapeKind::Text(t) = &mut Arc::make_mut(&mut p.shapes[4]).kind else { panic!() };
            t.font = "missing".into();
            let e = go_export(&p, 2.).unwrap_err();
            assert!(matches!(&e, IoError::Outline { .. }) && e.to_string().contains("not installed"), "{e}");
            assert_eq!(std::fs::read(&f).unwrap(), b"old");
            assert!(go_export(&Project::new(1., 1.), 2.).unwrap_err().to_string().contains("nothing to export"));
        }
        let r = go_export(&sample(true), 2.).unwrap();
        assert!(std::fs::metadata(&f).unwrap().len() > 500, "{r:?}");
        std::fs::remove_file(&f).unwrap();
    }
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
}
#[test]
fn only_the_chosen_shapes_and_every_array_copy() {
    let mut p = sample(false);
    let op = p.shapes[0].operation;
    let part = Shape::new(ShapeKind::Rect { width: 4., height: 4., radius: 0. }, op).at(10., 10.);
    let a = ArrayShape {
        source: vec![Arc::new(part)],
        layout: ArrayLayout::Grid(GridLayout { columns: 3, rows: 2, ..Default::default() }),
        removed: vec![4],
        variable_step: 0,
    };
    let s = Shape::new(ShapeKind::Array(a), None);
    let id = s.id;
    p.shapes.push(Arc::new(s));
    let r = Resolver::new(&Boxes, &p, "");
    let o = ExportOptions { only: Some(vec![id]), ..Default::default() };
    let e = translator("svg").unwrap().export(&p, &r, &o, &mut go).unwrap();
    let v = leaves(&import("x.svg", &e.bytes).project);
    assert_eq!(v.len(), 5);
    assert!(
        deviation(
            &merged(&v, |_| true),
            &PathData {
                contours: {
                    let mut c = vec![];
                    r.visit(p.shapes.last().unwrap(), Affine::IDENTITY, &r.vars, &mut |l| {
                        c.extend(r.outline(l.shape, &l.vars).unwrap().transformed(l.transform).contours)
                    });
                    c
                }
            }
        ) < 1e-3
    );
}
#[test]
fn python_reads_the_exports_too() {
    let Some(python) = ["python", "python3"]
        .into_iter()
        .find(|p| std::process::Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success()))
    else {
        eprintln!("skipped: python is not installed");
        return;
    };
    let d = tempfile::tempdir().unwrap();
    let p = sample(true);
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/independent_check.py");
    for (ext, args) in [("svg", vec!["300", "200"]), ("taglio", vec!["6"])] {
        let f = d.path().join(format!("a.{ext}"));
        std::fs::write(&f, export(ext, &p).bytes).unwrap();
        let o = std::process::Command::new(python)
            .arg(&script)
            .arg(if ext == "svg" { "svg" } else { "native" })
            .arg(&f)
            .args(args)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }
}
