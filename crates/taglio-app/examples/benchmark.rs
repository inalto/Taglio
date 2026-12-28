//! Measures a drawing of 100 000 path segments: `cargo run --release -p taglio-app --example benchmark`.
//! The result depends on the computer; `docs/benchmarks.md` records measured values.
use std::sync::Arc;
use std::time::Instant;
use taglio_app::scene::Scene;
use taglio_document::geometry::units::Mm;
use taglio_document::geometry::{Contour, PathData, Point, Rect, Segment, Vec2};
use taglio_document::resolve::Resolver;
use taglio_document::*;

const SHAPES: usize = 10_000;
const SEGMENTS: usize = 10;

fn timed<T>(what: &str, limit_ms: Option<f64>, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let r = f();
    let ms = t.elapsed().as_secs_f64() * 1e3;
    println!(
        "| {what} | {ms:.1} |{}",
        limit_ms.map_or(String::new(), |l| if ms <= l { format!(" within {l} |") } else { format!(" ABOVE {l} |") })
    );
    r
}
fn flower(at: Point, r: f64) -> PathData {
    let mut c = Contour { closed: true, ..Default::default() };
    for i in 0..SEGMENTS {
        let a = |k: f64| std::f64::consts::TAU * (i as f64 + k) / SEGMENTS as f64;
        let p = |k: f64, s: f64| at + Vec2::from_angle(a(k)) * r * s;
        let seg = if i % 2 == 0 { Segment::Cubic { c1: p(0.3, 1.25), c2: p(0.7, 1.25) } } else { Segment::Line };
        c.push(p(0.0, 1.0), seg);
    }
    PathData { contours: vec![c] }
}
fn main() {
    let mut p = Project::new(1000.0, 1000.0);
    let op = p.operations.first().map(|o| o.id).unwrap_or_else(|| {
        p.operations.push(Operation::new(0, ProcessMode::Line));
        p.operations[0].id
    });
    p.operations[0].layers[0].kerf = Mm(0.0);
    for i in 0..SHAPES {
        let at = Point::new(10.0 + 9.8 * (i % 100) as f64, 10.0 + 9.8 * (i / 100) as f64);
        p.shapes.push(Arc::new(Shape::path(flower(at, 3.8), Some(op))));
    }
    let threads = std::thread::available_parallelism().map_or(0, usize::from);
    println!(
        "{SHAPES} shapes, {} segments, {} {}, {threads} threads\n\n| Step | ms | Target |\n| --- | ---: | --- |",
        SHAPES * SEGMENTS,
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let text = taglio_text::TextEngine::empty();
    let now = "2026-01-01T12:00:00";
    let mut scene = Scene::default();
    timed("First display (outlines and bounds)", Some(1000.0), || scene.update(&p, 1, 0, &Resolver::new(&text, &p, now)));
    let mut e = Editor::new(p);
    let one = e.project().shapes[SHAPES / 2].id;
    e.select([one].into());
    timed("Move one shape (edit and undo step)", Some(16.0), || {
        e.transform_selection(geometry::Affine::translate((1.0, 0.0)), "Move", None).unwrap()
    });
    timed("Update the display after it", Some(16.0), || scene.update(e.project(), 2, 0, &Resolver::new(&text, e.project(), now)));
    timed("1000 hit tests", Some(1000.0), || {
        (0..1000).filter(|i| scene.hit(e.project(), Point::new(f64::from(*i), 500.0), 0.5, |_| false).is_some()).count()
    });
    timed("Rubber-band selection of a quarter", Some(100.0), || scene.in_rect(e.project(), Rect::new(0.0, 0.0, 500.0, 500.0), true).len());
    e.select_all();
    timed("Move everything", Some(100.0), || e.transform_selection(geometry::Affine::translate((1.0, 0.0)), "Move", None).unwrap());
    timed("Update the display after it", Some(1000.0), || scene.update(e.project(), 3, 0, &Resolver::new(&text, e.project(), now)));
    timed("Undo", Some(16.0), || e.undo());
    let dir = std::env::temp_dir().join(format!("taglio-benchmark-{}.taglio", std::process::id()));
    timed("Save", None, || taglio_io::native::save(&dir, e.project()).unwrap());
    println!("| (file size, MB) | {:.1} |", std::fs::metadata(&dir).map_or(0.0, |m| m.len() as f64 / 1e6));
    let back = timed("Load", None, || taglio_io::native::load(&dir).unwrap().project);
    let _ = std::fs::remove_file(&dir);
    let mut dev = taglio_device::adapters::new_profile("grbl").unwrap();
    (dev.width, dev.height) = (1000.0, 1000.0);
    let plan = timed("Plan the job (runs in the background)", None, || {
        taglio_app::app::make_plan(&back, &Selection::default(), &dev, &text, now, None, &mut |_, _| true).unwrap()
    });
    let job = timed("Encode G-code", None, || {
        taglio_device::adapters::encode(&plan, &dev, &taglio_device::gcode::ProfileSet::builtin(), &Default::default()).unwrap()
    });
    println!("\n{} moves, {:.1} MB of G-code", plan.moves.len(), job.payload.len() as f64 / 1e6);
}
