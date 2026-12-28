//! The seven end-to-end scenarios of the specification. Machines and cameras are simulated.
mod rig;
use rig::*;
use std::collections::BTreeSet;
use std::sync::Arc;
use taglio_device::adapters::{self, SupportLevel};
use taglio_device::gcode::{EncodeOptions, ProfileSet};
use taglio_device::session::*;
use taglio_device::sim::FaultPlan;
use taglio_document::geometry::nest::{NestParams, nest};
use taglio_document::geometry::units::{Degrees, Mm, Percent};
use taglio_document::geometry::{Affine, PathData, Point, Rect, edit};
use taglio_document::plan::MoveKind;
use taglio_document::resolve::{Resolver, VariableContext};
use taglio_document::*;
use taglio_io::native;
use taglio_text::TextEngine;

fn go(_: f64) -> bool {
    true
}
fn op(p: &mut Project, mode: ProcessMode, f: impl FnOnce(&mut ProcessSettings)) -> OperationId {
    let mut o = Operation::new(p.operations.len(), mode);
    f(&mut o.layers[0]);
    p.operations.push(o);
    p.operations.last().unwrap().id
}
/// A picture with a soft gradient and a dark disc.
fn photo(w: u32, h: u32) -> Vec<u8> {
    let rgb = (0..h)
        .flat_map(|y| {
            (0..w).flat_map(move |x| {
                let r = (f64::from(x) - f64::from(w) * 0.5).hypot(f64::from(y) - f64::from(h) * 0.5);
                let v = if r < f64::from(h) * 0.3 { 20 } else { (150 + x * 100 / w) as u8 };
                [v; 3]
            })
        })
        .collect();
    taglio_camera::Frame::new(w, h, rgb).unwrap().encode_png().unwrap()
}
const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="120mm" height="80mm" viewBox="0 0 120 80">
<rect x="5" y="5" width="110" height="70" fill="none" stroke="#d63031"/>
<circle cx="30" cy="40" r="12" fill="none" stroke="#d63031"/></svg>"##;

/// The seven scenarios are listed in `docs/requirements-matrix.md`.
#[test]
fn s1_from_svg_and_photo_to_the_simulator() {
    let text = TextEngine::empty();
    let dir = tempfile::tempdir().unwrap();
    let svg = dir.path().join("plate.svg");
    std::fs::write(&svg, SVG).unwrap();
    let got = taglio_io::import(&svg, &Default::default(), &mut go).unwrap();
    let mut e = Editor::new(got.project);
    assert_eq!(
        e.project()
            .shapes
            .iter()
            .map(|s| {
                let mut n = 0;
                s.walk(&mut |s| n += usize::from(!s.is_container()));
                n
            })
            .sum::<usize>(),
        2
    );

    // Edit a node of the imported outline.
    e.select_all();
    let _ = e.ungroup();
    let now = NOW;
    let r = Resolver::new(&text, e.project(), now);
    e.convert_to_paths(&r).unwrap();
    let id = e.project().shapes[0].id;
    let before = r.bounds(e.project().find(id).unwrap()).unwrap();
    e.edit("Move node", |p, _| {
        let ShapeKind::Path { path } = &mut p.find_mut(id)?.kind else { panic!() };
        let c = &mut Arc::make_mut(path).contours[0];
        let n = edit::insert_node(c, 0, 0.5)?;
        let at = c.nodes.iter().find(|x| x.id == n).unwrap().p;
        edit::move_node(c, n, at + taglio_document::geometry::Vec2::new(0.0, 8.0))?;
        edit::make_smooth(c, n)?;
        assert!(c.nodes.iter().any(|x| x.id == n && x.smooth));
        Ok(())
    })
    .unwrap();
    assert_ne!(r.bounds(e.project().find(id).unwrap()).unwrap(), before);

    // Picture, tracing, bent text and QR code.
    let png = photo(120, 80);
    let gray = taglio_raster::decode(&png).unwrap().to_gray(&ImageSettings::default()).unwrap();
    let traced = taglio_raster::trace(&gray, &Default::default(), 30.0, 20.0, &mut go).unwrap();
    let disc = traced.bounds().unwrap();
    assert!((disc.width() - 12.0).abs() < 0.5 && (disc.center() - Point::ZERO).hypot() < 0.3, "{disc:?}");
    e.edit("Add artwork", |p, _| {
        let fill = op(p, ProcessMode::Fill, |l| l.fill.interval = Mm(0.2));
        let image = op(p, ProcessMode::Image, |l| (l.fill.interval, l.max_power) = (Mm(0.2), Percent(35.0)));
        let line = p.operations[0].id;
        let res = p.add_resource(Resource::new("photo.png", None, png.clone()));
        let bitmap = BitmapShape { image: res, width: 30.0, height: 20.0, settings: Default::default(), mask: None, crop: None };
        let label = TextShape { text: "TAGLIO".into(), font: "Taglio Stroke".into(), height: 6.0, bend_radius: 30.0, ..Default::default() };
        let code = BarcodeShape { content: "https://example.org".into(), width: 20.0, height: 20.0, ..Default::default() };
        for s in [
            Shape::new(ShapeKind::Bitmap(bitmap), Some(image)).at(60.0, 45.0),
            Shape::path(traced.clone(), Some(line)).at(60.0, 20.0),
            Shape::new(ShapeKind::Text(label), Some(line)).at(60.0, 15.0),
            Shape::new(ShapeKind::Barcode(code), Some(fill)).at(90.0, 15.0),
        ] {
            p.shapes.push(Arc::new(s));
        }
        Ok(())
    })
    .unwrap();
    let d = device();
    let plan = plan(&e, &d, &text);
    assert!(
        plan.moves.iter().any(|m| matches!(m.kind, MoveKind::Raster { .. }))
            && plan.moves.iter().any(|m| matches!(m.kind, MoveKind::Cut { .. }))
    );
    // The preview runs from the first to the last move.
    let end = taglio_planner::preview::at_time(&plan, f64::MAX);
    assert_eq!(end.position, plan.moves.last().unwrap().to);
    let file = dir.path().join("job.gcode");
    let job = encode(&plan, &d);
    std::fs::write(&file, &job.payload).unwrap();
    assert_eq!(encode(&plan, &d).payload, std::fs::read(&file).unwrap());
    let mut m = Rig::new(d, FaultPlan::default());
    m.complete(&plan, e.project());
    m.check_trace(&plan);
}
#[test]
fn s2_array_with_variable_text_nests_and_survives_saving() {
    let text = TextEngine::empty();
    let mut p = Project::new(400.0, 400.0);
    let o = op(&mut p, ProcessMode::Line, |_| {});
    p.variables.csv =
        Some(taglio_text::variables::load_csv("names.csv", b"name;size\nAnna;S\nBruno;M\nCarla;L\nDario;S\n", true, None).unwrap());
    let label = TextShape { text: "{csv:name} {serial:03}".into(), font: "Taglio Stroke".into(), height: 5.0, ..Default::default() };
    let frame = ShapeKind::Rect { width: 50.0, height: 15.0, radius: 2.0 };
    let children = vec![Arc::new(Shape::new(frame, Some(o))), Arc::new(Shape::new(ShapeKind::Text(label), Some(o)).at(-21.0, -2.5))];
    let source = vec![Arc::new(Shape::new(ShapeKind::Group { children }, None))];
    let layout = ArrayLayout::Grid(GridLayout { columns: 2, rows: 2, ..Default::default() });
    p.shapes.push(Arc::new(
        Shape::new(ShapeKind::Array(ArrayShape { source, layout, removed: vec![], variable_step: 1 }), None).at(10.0, 10.0),
    ));
    let texts = |p: &Project| -> Vec<String> {
        let mut v = vec![];
        for s in &p.shapes {
            let vars = VariableContext { sources: p.variables.clone(), offset: 0, now: NOW.into() };
            Resolver::new(&text, p, NOW).visit(s, Affine::IDENTITY, &vars, &mut |l| {
                if let ShapeKind::Text(t) = &l.shape.kind {
                    v.push(taglio_text::variables::resolve(&t.text, &l.vars, t.variable_offset).unwrap());
                }
            });
        }
        v.sort();
        v
    };
    let want = ["Anna 001", "Bruno 002", "Carla 003", "Dario 004"];
    assert_eq!(texts(&p), want);

    // Separate the parts and nest them; every part keeps its own text.
    let mut e = Editor::new(p);
    e.select_all();
    let r = Resolver::new(&text, e.project(), NOW);
    e.flatten_arrays(&r).unwrap();
    assert_eq!(texts(e.project()), want);
    e.select_all();
    if e.project().shapes.len() == 1 {
        e.ungroup().unwrap();
    }
    let r = Resolver::new(&text, e.project(), NOW);
    let parts: Vec<PathData> = e.project().shapes.iter().map(|s| arrange::world_path(&r, s).unwrap()).collect();
    assert_eq!(parts.len(), 4);
    let np = NestParams { sheet: Rect::new(0.0, 0.0, 120.0, 60.0), spacing: 2.0, rotations: vec![0.0, 90.0], attempts: 20, seed: 7 };
    let a = nest(&parts, &np, &mut go).unwrap();
    assert_eq!(a, nest(&parts, &np, &mut go).unwrap());
    assert!(a.placements.iter().all(Option::is_some));
    e.edit("Nest", |p, _| {
        for (s, m) in p.shapes.iter_mut().zip(&a.placements) {
            let s = Arc::make_mut(s);
            s.transform = m.unwrap() * s.transform;
        }
        Ok(())
    })
    .unwrap();
    let boxes: Vec<Rect> = {
        let r = Resolver::new(&text, e.project(), NOW);
        e.project().shapes.iter().map(|s| r.bounds(s).unwrap()).collect()
    };
    for (i, a) in boxes.iter().enumerate() {
        assert!(boxes[i + 1..].iter().all(|b| a.intersect(*b).is_zero_area()), "{boxes:?}");
    }

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("series.taglio");
    native::save(&file, e.project()).unwrap();
    let back = native::load(&file).unwrap().project;
    let d = device();
    let none = Selection::default();
    let (x, y) = (plan_of(e.project(), &none, &d, &text), plan_of(&back, &none, &d, &text));
    assert_eq!((texts(&back), y.plan_hash, y.moves.len()), (texts(e.project()), x.plan_hash, x.moves.len()));
    assert_eq!(texts(&back), want);
}
#[test]
fn s3_multi_pass_cut_from_a_selection() {
    let text = TextEngine::empty();
    let mut p = Project::new(400.0, 400.0);
    let o = op(&mut p, ProcessMode::Line, |l| {
        (l.passes, l.air_assist, l.kerf, l.overcut) = (3, true, Mm(0.2), Mm(1.0));
        l.lead_in = LeadSettings { enabled: true, length: Mm(2.0), ..Default::default() };
        l.lead_out = LeadSettings { enabled: true, kind: LeadKind::Arc, length: Mm(2.0), angle: Degrees(60.0) };
        l.tabs = TabSettings { enabled: true, width: Mm(1.0), placement: TabPlacement::Count(4), ..Default::default() };
    });
    let mut part = PathData::rect(Rect::new(100.0, 100.0, 160.0, 140.0), 0.0);
    part.contours.extend(PathData::ellipse(Point::new(130.0, 120.0), 8.0, 8.0).contours);
    let keep = Shape::path(part, Some(o));
    let id = keep.id;
    p.shapes.push(Arc::new(keep));
    p.shapes.push(Arc::new(Shape::path(PathData::rect(Rect::new(300.0, 300.0, 350.0, 350.0), 0.0), Some(o))));
    (p.job.selection_only, p.job.selection_origin) = (true, true);
    let mut e = Editor::new(p);
    e.select(BTreeSet::from([id]));
    let d = device();
    let plan = plan(&e, &d, &text);
    assert_eq!(plan.blocks.len(), 3);
    assert!(plan.blocks.iter().all(|b| b.air_assist));
    assert!(plan.moves.iter().all(|m| m.shape.is_none_or(|s| s == id)));
    // In every pass the hole comes before the outline.
    for pass in 0..3 {
        let cuts: Vec<Point> =
            plan.moves.iter().filter(|m| m.block == pass && matches!(m.kind, MoveKind::Cut { .. })).map(|m| m.to).collect();
        let c = plan.placement * Point::new(130.0, 120.0);
        let near = |q: &Point| q.distance(c) < 9.0;
        let first_far = cuts.iter().position(|q| !near(q)).unwrap();
        assert!(first_far > 0 && cuts[first_far..].iter().all(|q| !near(q)), "pass {pass}");
        assert_eq!(plan.moves.iter().filter(|m| m.block == pass && m.kind == MoveKind::Rapid).count(), 2);
    }
    let mut m = Rig::new(d, FaultPlan::default());
    m.complete(&plan, e.project());
    m.check_trace(&plan);
    assert!(m.sim.trace().iter().filter(|t| t.power > 0.0).all(|t| t.air));
}
fn raster_project() -> Project {
    let mut p = Project::new(400.0, 400.0);
    let o = op(&mut p, ProcessMode::Image, |l| l.fill.interval = Mm(0.25));
    let res = p.add_resource(Resource::new("photo.png", None, photo(160, 120)));
    p.shapes.push(Arc::new(
        Shape::new(
            ShapeKind::Bitmap(BitmapShape { image: res, width: 40.0, height: 30.0, settings: Default::default(), mask: None, crop: None }),
            Some(o),
        )
        .at(50.0, 50.0),
    ));
    p
}
#[test]
fn s4_alarm_and_lost_connection_during_a_raster() {
    let text = TextEngine::empty();
    let p = raster_project();
    let d = device();
    let plan = plan_of(&p, &Selection::default(), &d, &text);
    for (faults, want) in [
        (FaultPlan { alarm_at: Some(300), ..Default::default() }, State::Alarm),
        (FaultPlan { disconnect_after: Some(300), ..Default::default() }, State::Uncertain),
    ] {
        let mut m = Rig::new(d.clone(), faults);
        m.start(&plan, &p);
        m.until("the failure", |r| r.outcome().is_some());
        assert!(matches!(m.outcome(), Some(JobOutcome::Failed(t)) if !t.is_empty()), "{:?}", m.outcome());
        let done = m.sim.trace().len();
        for _ in 0..2000 {
            m.poll();
        }
        // Nothing starts again by itself, and a new start is refused.
        assert_eq!(m.events.iter().filter(|e| matches!(e, Event::JobFinished(_))).count(), 1);
        assert!(m.sim.trace().len() <= done + 200 && !m.sim.beam_on(), "{want:?}: {done} {} {}", m.sim.trace().len(), m.sim.beam_on());
        assert!(m.e.snapshot().needs_reconcile || m.e.state() == want, "{:?}", m.e.snapshot());
        let job = encode(&plan, &d);
        let s = m.e.snapshot();
        assert!(
            confirm_start(&StartRequest {
                job: &job,
                plan: &plan,
                current_project_hash: &p.plan_hash(),
                device: &d,
                session: &s,
                checklist_done: true
            })
            .is_err()
        );
        let log: Vec<&str> = m.e.audit().iter().map(|a| a.detail.as_str()).collect();
        let word = if want == State::Alarm { "alarm" } else { "connection" };
        assert!(log.iter().any(|t| t.to_lowercase().contains(word)), "{log:#?}");
    }
}
#[test]
fn s5_camera_overlay_and_print_and_cut() {
    use taglio_camera::*;
    let lens = Intrinsics { ..Intrinsics::ideal(800, 600, 700.0) };
    let spec = PatternSpec { cols: 9, rows: 6, pitch: 15.0, ..Default::default() };
    let middle = Point::new(60.0, 37.5);
    let mut views = vec![];
    let mut camera = String::new();
    for (i, (tx, ty, spin)) in
        [(0.0, 0.0, 0.0), (25.0, 0.0, 5.0), (-25.0, 5.0, 0.0), (5.0, 25.0, 0.0), (0.0, -25.0, 10.0), (18.0, 18.0, 0.0)]
            .into_iter()
            .enumerate()
    {
        let mut c = SyntheticCamera::new(
            "overhead",
            800,
            600,
            lens,
            Pose::looking_at(middle, 220.0, tx, ty, spin),
            source::pattern_scene(spec, Point::ZERO),
        )
        .unwrap();
        camera = c.list().unwrap()[0].id.clone();
        c.open(&camera).unwrap();
        views.push(View::detect(format!("view {i}"), &c.grab().unwrap(), &spec).unwrap());
    }
    let cal = calibrate(&camera, 800, 600, "2026-03-14", &views, &Default::default()).unwrap();
    assert!(cal.rms_px < 0.5, "{}", cal.rms_px);

    // Camera over the machine: find the marks and place artwork on a spot seen in the picture.
    let marks = MarkerLayout::grid(Rect::new(50.0, 50.0, 250.0, 200.0), 3, 3, 10.0).unwrap();
    let scene = marks.clone();
    let mut c = SyntheticCamera::new(
        "overhead",
        800,
        600,
        lens,
        Pose::looking_at(Point::new(150.0, 125.0), 260.0, 4.0, -3.0, 1.0),
        Arc::new(move |p| if scene.is_dark(p) { [20; 3] } else { [235; 3] }),
    )
    .unwrap();
    c.open(&camera).unwrap();
    let shot = c.grab().unwrap();
    let px = detect_markers(&shot, &marks, &cal.intrinsics, 0).unwrap();
    let al = Alignment::fit(&cal, &px, &marks.points, "2026-03-14", &Default::default()).unwrap();
    assert!(al.rms_mm < 0.5, "{}", al.rms_mm);
    assert!(rectify(&shot, &cal, &al, Rect::new(40.0, 40.0, 260.0, 210.0), 2.0).is_ok());
    let spot = Point::new(200.0, 90.0);
    let seen = al.pixel_to_workspace(&cal.intrinsics, al.workspace_to_pixel(&cal.intrinsics, spot).unwrap()).unwrap();
    assert!(seen.distance(spot) < 0.1);
    let text = TextEngine::empty();
    let mut p = Project::new(400.0, 400.0);
    let o = op(&mut p, ProcessMode::Line, |_| {});
    p.shapes.push(Arc::new(Shape::new(ShapeKind::Ellipse { rx: 5.0, ry: 5.0 }, Some(o)).at(seen.x, seen.y)));

    // The print lies turned by 10 degrees and is 1 % too large.
    let truth = Affine::translate((30.0, -10.0)) * Affine::rotate(10f64.to_radians()) * Affine::scale(1.01);
    let targets = [Point::new(100.0, 60.0), Point::new(300.0, 160.0)];
    p.print_and_cut = PrintAndCut {
        enabled: true,
        design_targets: targets.map(Some),
        machine_targets: targets.map(|t| Some(truth * t)),
        allow_scaling: true,
    };
    let fit = print_and_cut(&p.print_and_cut, &Default::default()).unwrap();
    assert!((fit.rotation_deg - 10.0).abs() < 1e-6 && (fit.scale - 1.01).abs() < 1e-6 && fit.residual_mm < 1e-6);
    let d = device();
    let plan = plan_of(&p, &Selection::default(), &d, &text);
    let center = plan.bounds.unwrap().center();
    assert!(center.distance(truth * seen) < 0.05, "{center:?}");
    p.print_and_cut.allow_scaling = false;
    let fit = print_and_cut(&p.print_and_cut, &Default::default()).unwrap();
    assert!((fit.scale - 1.0).abs() < 1e-9 && (fit.measured_scale - 1.01).abs() < 1e-6 && fit.residual_mm > 0.5, "{fit:?}");
    p.print_and_cut.design_targets[1] = Some(Point::new(100.5, 60.0));
    p.print_and_cut.machine_targets[1] = p.print_and_cut.machine_targets[0].map(|q| q + taglio_document::geometry::Vec2::new(0.5, 0.0));
    assert!(print_and_cut(&p.print_and_cut, &Default::default()).is_err());
    let err = taglio_app::app::make_plan(&p, &Selection::default(), &d, &text, NOW, None, &mut |_, _| true).unwrap_err();
    assert!(!err.is_empty());
}
#[test]
fn s6_rotary_and_a_cancelled_serial_batch() {
    use taglio_production::{Action, BatchRunner, BatchState, Decision, Event as Step};
    let text = TextEngine::empty();
    let mut p = Project::new(400.0, 400.0);
    let o = op(&mut p, ProcessMode::Line, |_| {});
    let label = TextShape { text: "No {serial:04}".into(), font: "Taglio Stroke".into(), height: 8.0, ..Default::default() };
    p.shapes.push(Arc::new(Shape::new(ShapeKind::Text(label), Some(o)).at(50.0, 50.0)));
    let d = device();
    let flat = plan_of(&p, &Selection::default(), &d, &text);
    p.rotary = RotarySettings { enabled: true, object_diameter: 80.0, units_per_turn: 100.0, ..Default::default() };
    let round = plan_of(&p, &Selection::default(), &d, &text);
    let k = 100.0 / (80.0 * std::f64::consts::PI);
    let (a, b) = (flat.bounds.unwrap(), round.bounds.unwrap());
    assert!((b.height() - a.height() * k).abs() < 1e-3 && (b.width() - a.width()).abs() < 1e-3, "{a:?} {b:?}");
    // A cone needs a warped drawing.
    let outline = PathData::rect(Rect::new(0.0, 0.0, 60.0, 40.0), 0.0);
    let cone = RotarySettings { taper_diameter: Some(60.0), ..p.rotary.clone() };
    assert_ne!(taglio_production::rotary::taper_path(&outline, Rect::new(0.0, 0.0, 60.0, 40.0), &cone, 1.0).unwrap(), outline);

    let mut m = Rig::new(d.clone(), FaultPlan::default());
    let repeat = RepeatSettings { enabled: true, count: 5, counter: 0, stop_at: None, trigger: Trigger::Immediate };
    let mut run = BatchRunner::new(&repeat, &FeederSettings::default(), Default::default()).unwrap();
    let mut marked = vec![];
    let mut mark = |m: &mut Rig, serial_offset: u32| {
        let mut q = p.clone();
        q.variables.current = q.variables.start + i64::from(serial_offset);
        let plan = plan_of(&q, &Selection::default(), &d, &text);
        m.until("ready", |r| r.e.state() == State::Ready);
        m.complete(&plan, &q);
        marked.push(q.variables.current);
    };
    let mut todo = run.handle(Step::Start).unwrap();
    for _ in 0..2 {
        let Some(Action::StartItem { index, serial_offset }) = todo.iter().find(|a| matches!(a, Action::StartItem { .. })).cloned() else {
            panic!("{todo:?}")
        };
        mark(&mut m, serial_offset);
        todo = run.handle(Step::ItemCompleted { index }).unwrap();
    }
    // The third part is under way when the operator cancels; the program is then restarted.
    let Some(Action::StartItem { .. }) = todo.iter().find(|a| matches!(a, Action::StartItem { .. })) else { panic!() };
    assert!(run.handle(Step::Cancel).unwrap().contains(&Action::Stop));
    let (mut run, first) = BatchRunner::recover(&run.to_json().unwrap()).unwrap();
    assert!(first.contains(&Action::WriteCounter { value: 2 }));
    assert_eq!((run.completed(), run.counter()), (2, 2));
    assert_ne!(run.state(), BatchState::Running);
    // The part was not finished, so it is marked again with the same number.
    let mut todo = if run.pending_decision().is_some() {
        run.handle(Step::Decide(Decision::Retry)).unwrap()
    } else {
        run.handle(Step::Start).unwrap()
    };
    while let Some(Action::StartItem { index, serial_offset }) = todo.iter().find(|a| matches!(a, Action::StartItem { .. })).cloned() {
        mark(&mut m, serial_offset);
        todo = run.handle(Step::ItemCompleted { index }).unwrap();
    }
    assert_eq!(run.state(), BatchState::Done);
    assert_eq!(marked, [1, 2, 3, 4, 5]);
}
#[test]
fn s7_unsupported_devices_and_formats_say_so() {
    let text = TextEngine::empty();
    let p = raster_project();
    let mut d = device();
    let plan = plan_of(&p, &Selection::default(), &d, &text);
    let mut n = 0;
    for a in adapters::registry().iter().filter(|a| !a.descriptor().is_supported() && a.descriptor().id != "offline") {
        n += 1;
        d.adapter = a.descriptor().id.clone();
        let e = adapters::encode(&plan, &d, &ProfileSet::builtin(), &EncodeOptions::default()).unwrap_err().to_string();
        assert!(e.contains(&a.descriptor().name), "{e}");
        assert!(adapters::session(&d, &ProfileSet::builtin(), Default::default()).is_err());
        assert!(
            !a.descriptor().support.is_empty()
                && a.descriptor().support.values().all(|l| matches!(l, SupportLevel::Unsupported(r) if !r.is_empty()))
        );
    }
    assert!(n >= 12);
    // Proprietary files: a clear refusal and no file.
    let dir = tempfile::tempdir().unwrap();
    let r = Resolver::new(&text, &p, NOW);
    for ext in ["lbrn2", "rd", "ezd"] {
        let f = dir.path().join(format!("job.{ext}"));
        let e = taglio_io::export(&f, &p, &r, &Default::default(), &mut go).unwrap_err().to_string();
        assert!(!e.is_empty() && !f.exists(), "{ext}: {e}");
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
