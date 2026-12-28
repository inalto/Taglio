//! Writes the sample projects in `samples/`: `cargo run -p taglio-app --example samples -- samples`.
//! All artwork is made by this program, so it is free of other people's rights.
use std::path::Path;
use std::sync::Arc;
use taglio_document::geometry::units::{Mm, MmPerSec, Percent};
use taglio_document::geometry::{Affine, Rect};
use taglio_document::*;
use taglio_production::shapes;

fn project(w: f64, h: f64, notes: &str, ops: &[(&str, ProcessMode, f64, f64)]) -> (Project, Vec<OperationId>) {
    let mut p = Project::new(w, h);
    p.operations.clear();
    p.notes = notes.into();
    for (i, (name, mode, speed, power)) in ops.iter().enumerate() {
        let mut o = Operation::new(i, *mode);
        o.name = (*name).into();
        (o.layers[0].speed, o.layers[0].max_power) = (MmPerSec(*speed), Percent(*power));
        p.operations.push(o);
    }
    let ids = p.operations.iter().map(|o| o.id).collect();
    (p, ids)
}
fn add(p: &mut Project, k: ShapeKind, op: OperationId, x: f64, y: f64) {
    p.shapes.push(Arc::new(Shape::new(k, Some(op)).at(x, y)));
}
fn text(t: &str, height: f64) -> ShapeKind {
    ShapeKind::Text(TextShape { text: t.into(), font: "Taglio Stroke".into(), height, h_align: HAlign::Center, ..Default::default() })
}
fn landscape(w: u32, h: u32) -> Vec<u8> {
    let rgb = (0..h)
        .flat_map(|y| {
            (0..w).flat_map(move |x| {
                let (u, v) = (f64::from(x) / f64::from(w), f64::from(y) / f64::from(h));
                let ridge = |base: f64, a: f64, f: f64, s: f64| base + a * (u * f + s).sin() + a * 0.4 * (u * f * 2.7 + s * 3.0).sin();
                let sun = ((u - 0.72) * f64::from(w) / f64::from(h)).hypot(v - 0.27);
                let g = if v > ridge(0.78, 0.05, 7.0, 1.0) {
                    40.0
                } else if v > ridge(0.62, 0.07, 9.0, 4.0) {
                    95.0
                } else if v > ridge(0.48, 0.09, 6.0, 2.2) {
                    150.0
                } else if sun < 0.12 {
                    250.0
                } else {
                    225.0 - 40.0 * v
                };
                [g as u8; 3]
            })
        })
        .collect();
    taglio_camera::Frame::new(w, h, rgb).and_then(|f| f.encode_png()).expect("a picture")
}
fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args().nth(1).unwrap_or_else(|| "samples".into());
    let dir = Path::new(&dir);
    std::fs::create_dir_all(dir)?;
    let save = |name: &str, p: &Project| taglio_io::native::save(&dir.join(name), p);

    let (mut p, o) = project(
        400.0,
        300.0,
        "A sign with a photo, bent text and a QR code. Speeds and powers are examples: test them on your material first.",
        &[
            ("Photo", ProcessMode::Image, 150.0, 35.0),
            ("Code", ProcessMode::Fill, 150.0, 40.0),
            ("Lines", ProcessMode::Line, 40.0, 20.0),
            ("Cut", ProcessMode::Line, 8.0, 80.0),
        ],
    );
    p.operations[3].layers[0].kerf = Mm(0.15);
    let image = p.add_resource(Resource::new("landscape.png", None, landscape(720, 480)));
    add(
        &mut p,
        ShapeKind::Bitmap(BitmapShape { image, width: 120.0, height: 80.0, settings: Default::default(), mask: None, crop: None }),
        o[0],
        200.0,
        160.0,
    );
    add(
        &mut p,
        ShapeKind::Barcode(BarcodeShape { content: "https://example.org/taglio".into(), width: 24.0, height: 24.0, ..Default::default() }),
        o[1],
        245.0,
        104.0,
    );
    add(
        &mut p,
        ShapeKind::Text(TextShape {
            text: "ABOVE THE CLOUDS".into(),
            font: "Taglio Stroke".into(),
            height: 9.0,
            bend_radius: 160.0,
            h_align: HAlign::Center,
            ..Default::default()
        }),
        o[2],
        200.0,
        217.0,
    );
    add(&mut p, text("2 962 m", 10.0), o[2], 180.0, 100.0);
    add(&mut p, ShapeKind::Rect { width: 160.0, height: 150.0, radius: 8.0 }, o[3], 200.0, 156.0);
    for x in [128.0, 272.0] {
        add(&mut p, ShapeKind::Ellipse { rx: 2.5, ry: 2.5 }, o[3], x, 223.0);
    }
    save("sign.taglio", &p)?;

    let (mut p, o) = project(
        400.0,
        300.0,
        "Twelve name tags. The names come from the table in the panel Variable text; every copy uses the next row.",
        &[("Name", ProcessMode::Line, 60.0, 25.0), ("Cut", ProcessMode::Line, 10.0, 75.0)],
    );
    let names = "name;team\nAda;Design\nBruno;Workshop\nChiara;Workshop\nDavid;Design\nElif;Sales\nFrida;Design\nGiulio;Workshop\nHana;Sales\nIvan;Workshop\nJoão;Design\nKaya;Sales\nLuca;Workshop\n";
    p.variables.csv = Some(taglio_text::variables::load_csv("names.csv", names.as_bytes(), true, None)?);
    let source = vec![
        Arc::new(Shape::path(shapes::tag(70.0, 28.0, 4.0, 4.0, 3.0)?, Some(o[1]))),
        Arc::new(Shape::new(text("{csv:name}", 8.0), Some(o[0])).at(4.0, 0.0)),
        Arc::new(Shape::new(text("{csv:team} · {serial:03}", 4.0), Some(o[0])).at(4.0, -9.0)),
    ];
    let layout = ArrayLayout::Grid(GridLayout { columns: 3, rows: 4, spacing_x: 4.0, spacing_y: 4.0, ..Default::default() });
    p.shapes.push(Arc::new(
        Shape::new(ShapeKind::Array(ArrayShape { source, layout, removed: vec![], variable_step: 1 }), None).at(90.0, 70.0),
    ));
    save("name-tags.taglio", &p)?;

    let (mut p, o) = project(
        400.0,
        300.0,
        "A box with finger joints for 3 mm material. The width of the cut is already part of the outlines.",
        &[("Cut", ProcessMode::Line, 10.0, 80.0)],
    );
    let panels = shapes::box_panels(&shapes::BoxSpec::default())?;
    for (q, at) in panels.iter().zip(shapes::lay_out(&panels, 6.0, 340.0)) {
        p.shapes.push(Arc::new(Shape::path(
            q.path.transformed(Affine::translate(at + taglio_document::geometry::Vec2::new(20.0, 20.0))),
            Some(o[0]),
        )));
    }
    save("box.taglio", &p)?;

    save(
        "material-test.taglio",
        &taglio_production::generators::MaterialGrid { speed: taglio_production::Range::new(40.0, 200.0, 5), ..Default::default() }
            .generate()?,
    )?;

    let (mut p, o) = project(
        400.0,
        300.0,
        "Engraving for a cup of 82 mm diameter on rollers. Turn the object once by hand before you start and do not home the machine with the rotary connected.",
        &[("Engrave", ProcessMode::Fill, 100.0, 45.0)],
    );
    p.operations[0].layers[0].fill.interval = Mm(0.1);
    add(&mut p, ShapeKind::Path { path: Arc::new(shapes::heart(30.0, 28.0)?) }, o[0], 120.0, 120.0);
    add(
        &mut p,
        ShapeKind::Path { path: Arc::new(shapes::gear(&shapes::Gear { module: 2.0, teeth: 18, ..Default::default() })?) },
        o[0],
        180.0,
        120.0,
    );
    p.rotary = RotarySettings { enabled: true, kind: RotaryKind::Roller, object_diameter: 82.0, ..Default::default() };
    save("cup.taglio", &p)?;

    // Everything must make a job without errors.
    let engine = taglio_text::TextEngine::empty();
    let mut device = taglio_device::adapters::new_profile("grbl")?;
    (device.width, device.height) = (400.0, 300.0);
    for name in ["sign", "name-tags", "box", "material-test", "cup"] {
        let p = taglio_io::native::load(&dir.join(format!("{name}.taglio")))?.project;
        let plan = taglio_app::app::make_plan(&p, &Selection::default(), &device, &engine, "2026-01-01T12:00:00", None, &mut |_, _| true)?;
        if plan.has_errors() {
            return Err(format!("{name}: {:#?}", plan.diagnostics).into());
        }
        let job = taglio_device::adapters::encode(&plan, &device, &taglio_device::gcode::ProfileSet::builtin(), &Default::default())?;
        assert!(!job.payload.is_empty());
        let area = plan.bounds.map_or(Rect::ZERO, |b| b);
        println!("{name}: {} moves, {:.0} x {:.0} mm, about {:.0} s", plan.moves.len(), area.width(), area.height(), plan.stats.total_s());
        for d in &plan.diagnostics {
            println!("  {}", d.message);
        }
    }
    Ok(())
}
