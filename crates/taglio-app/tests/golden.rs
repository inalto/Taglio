//! Golden projects: `samples/traces` holds a small project, its G-code and what the simulator did
//! with it. The test makes the last two again and compares them.
//!
//! After an intended change: `TAGLIO_WRITE_GOLDEN=1 cargo test -p taglio-app --test golden`, then
//! read the difference before you commit it.
use std::path::PathBuf;
use std::sync::Arc;
use taglio_device::adapters;
use taglio_device::clock::VirtualClock;
use taglio_device::sim::{FaultPlan, SimConfig, SimDialect, Simulator, run_program, trace_matches_plan};
use taglio_document::geometry::units::{Mm, MmPerSec, Percent};
use taglio_document::*;

const NAMES: [&str; 6] = ["vector", "fill", "raster", "multi-pass", "rotary", "selection-only"];

fn project(name: &str) -> Project {
    let mut p = Project::new(200.0, 150.0);
    p.name = name.into();
    p.operations.clear();
    let mode = match name {
        "fill" | "rotary" => ProcessMode::Fill,
        "raster" => ProcessMode::Image,
        _ => ProcessMode::Line,
    };
    let mut o = Operation::new(0, mode);
    let l = &mut o.layers[0];
    (l.speed, l.max_power) = (MmPerSec(40.0), Percent(50.0));
    l.fill.interval = Mm(0.5);
    if name == "multi-pass" {
        (l.passes, l.kerf) = (3, Mm(0.2));
    }
    let id = o.id;
    p.operations.push(o);
    let rect = ShapeKind::Rect { width: 20.0, height: 12.0, radius: 3.0 };
    let shape = if name == "raster" {
        let rgb = (0..12u8).flat_map(|y| (0..20u8).flat_map(move |x| [x * 13, x * 13, 255 - y * 20])).collect();
        let png = taglio_camera::Frame::new(20, 12, rgb).and_then(|f| f.encode_png()).unwrap();
        let image = p.add_resource(Resource::new("steps.png", None, png));
        ShapeKind::Bitmap(BitmapShape { image, width: 20.0, height: 12.0, settings: Default::default(), mask: None, crop: None })
    } else {
        rect
    };
    p.shapes.push(Arc::new(Shape::new(shape, Some(id)).at(50.0, 40.0)));
    if matches!(name, "vector" | "selection-only") {
        p.shapes.push(Arc::new(Shape::new(ShapeKind::Ellipse { rx: 6.0, ry: 6.0 }, Some(id)).at(90.0, 40.0)));
    }
    if name == "rotary" {
        p.rotary = RotarySettings { enabled: true, object_diameter: 60.0, units_per_turn: 100.0, ..Default::default() };
    }
    p
}
#[test]
fn golden_projects_give_the_same_output_and_trace() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/traces");
    let write = std::env::var_os("TAGLIO_WRITE_GOLDEN").is_some();
    let mut dev = adapters::new_profile("grbl").unwrap();
    (dev.width, dev.height) = (200.0, 150.0);
    let engine = taglio_text::TextEngine::empty();
    for name in NAMES {
        let file = dir.join(format!("{name}.taglio"));
        if write {
            std::fs::create_dir_all(&dir).unwrap();
            if !file.exists() {
                taglio_io::native::save(&file, &project(name)).unwrap();
            }
        }
        let mut p = taglio_io::native::load(&file).unwrap().project;
        let mut selection = Selection::default();
        if name == "selection-only" {
            p.job.selection_only = true;
            selection.insert(p.shapes[1].id);
        }
        let plan = taglio_app::app::make_plan(&p, &selection, &dev, &engine, "2026-01-01T12:00:00", None, &mut |_, _| true).unwrap();
        assert!(!plan.has_errors(), "{name}: {:#?}", plan.diagnostics);
        let job = adapters::encode(&plan, &dev, &taglio_device::gcode::ProfileSet::builtin(), &Default::default()).unwrap();
        let code = String::from_utf8(job.payload.to_vec()).unwrap();
        let mut sim = Simulator::new_virtual(SimConfig::for_device(&dev, SimDialect::Grbl), FaultPlan::default(), VirtualClock::new());
        assert_eq!(run_program(&mut sim, &code).unwrap(), Vec::<String>::new(), "{name}");
        assert_eq!(sim.problems(), Vec::<String>::new(), "{name}");
        trace_matches_plan(&sim.trace(), &plan, 0.01).unwrap_or_else(|e| panic!("{name}: {e}"));
        for (ending, now) in [("gcode", code), ("trace.json", sim.trace_json())] {
            let f = dir.join(format!("{name}.{ending}"));
            if write {
                std::fs::write(&f, &now).unwrap();
            } else {
                // The plan's hash covers the last bit of every sine, which differs between processors.
                let lines = |t: &str| t.lines().filter(|l| !l.starts_with("; Plan:")).map(str::to_owned).collect::<Vec<_>>();
                let (old, now) = (lines(&std::fs::read_to_string(&f).unwrap()), lines(&now));
                let first = old.iter().zip(&now).position(|(a, b)| a != b);
                assert!(old == now, "{name}.{ending} changed, first at line {:?}", first.map(|l| l + 1));
            }
        }
    }
}
