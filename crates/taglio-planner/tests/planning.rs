use taglio_document::device::{Capability, DeviceProfile, OriginCorner};
use taglio_document::geometry::units::{Degrees, Mm, MmPerSec, Percent};
use taglio_document::geometry::{Affine, Contour, PathData, Point, Rect};
use taglio_document::plan::*;
use taglio_document::resolve::{NoOutlines, Resolver};
use taglio_document::*;
use taglio_planner::*;

fn device() -> DeviceProfile {
    let caps = [Capability::Arcs, Capability::VariablePower, Capability::GrayscaleRaster, Capability::AirAssist];
    DeviceProfile { id: DeviceId::from_name("d"), adapter: "simulator".into(), capabilities: caps.into(), ..Default::default() }
}
fn project(mode: ProcessMode) -> Project {
    Project::new(400., 400.).with(|p| p.operations[0].layers = vec![ProcessSettings::with_mode(mode)])
}
trait With: Sized {
    fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}
impl With for Project {}
impl With for ProcessSettings {}
fn add(p: &mut Project, path: PathData) -> ShapeId {
    let s = Shape::path(path, Some(p.operations[0].id));
    let id = s.id;
    p.shapes.push(s.into());
    id
}
fn sq(x: f64, y: f64, s: f64) -> PathData {
    PathData::rect(Rect::new(x, y, x + s, y + s), 0.)
}
fn run_with(p: &Project, d: &DeviceProfile, sel: &Selection) -> ToolpathPlan {
    let r = Resolver::new(&NoOutlines, p, "2026-01-01T00:00:00");
    plan(
        &PlanInput { project: p, resolver: &r, device: d, selection: sel, alignment: Affine::IDENTITY, origin_position: None },
        &mut |_, _| true,
    )
    .unwrap()
}
fn run(p: &Project) -> ToolpathPlan {
    run_with(p, &device(), &Selection::new())
}
fn codes(p: &ToolpathPlan) -> Vec<&str> {
    p.diagnostics.iter().map(|d| d.code.as_str()).collect()
}
fn order_of(p: &ToolpathPlan) -> Vec<ShapeId> {
    let mut v: Vec<ShapeId> = p.moves.iter().filter(|m| matches!(m.kind, MoveKind::Cut { .. })).filter_map(|m| m.shape).collect();
    v.dedup();
    v
}
#[test]
fn square_is_cut_once_and_planning_is_deterministic() {
    let p = project(ProcessMode::Line).with(|p| {
        add(p, sq(10., 10., 20.));
    });
    let a = run(&p);
    assert!((a.stats.cut_mm - 80.).abs() < 1e-6, "{:?}", a.stats);
    assert_eq!(a.bounds, Some(Rect::new(10., 10., 30., 30.)));
    assert!(!a.has_errors(), "{:?}", a.diagnostics);
    assert_eq!(a, run(&p));
    assert_eq!(a.moves.len(), a.times.len());
    assert!(a.times.windows(2).all(|w| w[1] >= w[0]));
}
#[test]
fn inner_contours_come_first() {
    let mut ids = vec![];
    let p = project(ProcessMode::Line).with(|p| {
        ids = vec![add(p, sq(0., 0., 100.)), add(p, sq(10., 10., 50.)), add(p, sq(20., 20., 10.)), add(p, sq(200., 0., 10.))];
    });
    let o = order_of(&run(&p));
    let at = |i: usize| o.iter().position(|x| *x == ids[i]).unwrap();
    assert!(at(2) < at(1) && at(1) < at(0));
    let q = p.clone().with(|p| {
        p.optimization.inner_first = false;
        p.optimization.reduce_travel = false;
    });
    assert_eq!(order_of(&run(&q)), ids);
}
#[test]
fn cut_last_priority_and_travel() {
    let mut ids = vec![];
    let p = project(ProcessMode::Line).with(|p| {
        ids = (0..5).map(|i| add(p, sq([0., 80., 20., 60., 40.][i], 0., 5.))).collect();
    });
    assert_eq!(order_of(&run(&p)), [0, 2, 4, 3, 1].map(|i: usize| ids[i]));
    let q = p.with(|p| {
        p.optimization.order = vec![OrderRule::Priority];
        std::sync::Arc::make_mut(&mut p.shapes[3]).priority = 5;
        std::sync::Arc::make_mut(&mut p.shapes[0]).cut_last = true;
    });
    let o = order_of(&run(&q));
    assert_eq!((o[0], o[4]), (ids[3], ids[0]));
}
#[test]
fn kerf_grows_outside_and_shrinks_holes() {
    let mut path = sq(10., 10., 40.);
    path.contours.extend(sq(20., 20., 10.).contours);
    let p = project(ProcessMode::Line).with(|p| {
        add(p, path);
        p.operations[0].layers[0].kerf = Mm(0.5);
    });
    let r = run(&p);
    let b = r.bounds.unwrap();
    assert!((b.x0 - 9.5).abs() < 0.01 && (b.x1 - 50.5).abs() < 0.01);
    // The hole is cut first, up to the second rapid.
    let first: Vec<Point> = r.moves.iter().skip(1).take_while(|m| m.kind != MoveKind::Rapid).map(|m| m.to).collect();
    let (lo, hi) = first.iter().fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p.x), a.1.max(p.x)));
    assert!((lo - 20.5).abs() < 0.01 && (hi - 29.5).abs() < 0.01, "{lo} {hi}");
}
#[test]
fn tabs_lead_overcut_and_passes() {
    let p = project(ProcessMode::Line).with(|p| {
        add(p, sq(50., 50., 40.));
        let l = &mut p.operations[0].layers[0];
        l.passes = 3;
        l.z_step = Mm(1.);
        l.overcut = Mm(2.);
        l.lead_in = LeadSettings { enabled: true, length: Mm(3.), ..Default::default() };
        l.lead_out = LeadSettings { enabled: true, kind: LeadKind::Arc, length: Mm(3.), angle: Degrees(90.) };
        l.tabs = TabSettings { enabled: true, width: Mm(1.), placement: TabPlacement::Count(4), ..Default::default() };
    });
    let r = run(&p);
    assert_eq!(r.blocks.len(), 3);
    assert_eq!(r.blocks[2].z, -2.);
    // Per pass: 160 around, minus 4 tabs, plus 2 overcut, plus both leads.
    assert!((r.stats.cut_mm - 3. * (160. - 4. + 2. + 6.)).abs() < 1e-3, "{}", r.stats.cut_mm);
    let coast: f64 = r.moves.iter().enumerate().filter(|m| m.1.kind == MoveKind::Coast).map(|(i, m)| r.from(i).distance(m.to)).sum();
    assert!((coast - 12.).abs() < 1e-6);
    // The lead lies outside the part.
    let start = r.moves[0].to;
    assert!(!Rect::new(50., 50., 90., 90.).contains(start), "{start:?}");
}
#[test]
fn hole_leads_lie_inside_the_hole() {
    let mut path = sq(50., 50., 40.);
    path.contours.extend(sq(60., 60., 20.).contours);
    let p = project(ProcessMode::Line).with(|p| {
        add(p, path);
        p.operations[0].layers[0].lead_in = LeadSettings { enabled: true, length: Mm(3.), ..Default::default() };
    });
    let q = run(&p).moves[0].to;
    assert!(q.x > 60. && q.x < 80. && q.y > 60. && q.y < 80., "{q:?}");
}
#[test]
fn leads_in_small_holes_never_cut_the_part() {
    for kind in [LeadKind::Line, LeadKind::Arc] {
        for shape in [sq(60., 60., 2.), PathData::ellipse(Point::new(61., 61.), 1., 1.)] {
            let mut path = sq(50., 50., 40.);
            path.contours.extend(shape.contours.clone());
            let lead = LeadSettings { enabled: true, kind, length: Mm(5.), ..Default::default() };
            let p = project(ProcessMode::Line).with(|p| {
                add(p, path);
                let l = &mut p.operations[0].layers[0];
                (l.lead_in, l.lead_out) = (lead.clone(), lead);
            });
            let r = run(&p);
            let hole: Vec<Point> =
                r.moves.iter().enumerate().take_while(|(i, m)| *i == 0 || m.kind != MoveKind::Rapid).map(|(_, m)| m.to).collect();
            let b = Rect::new(60., 60., 62., 62.).inflate(1e-6, 1e-6);
            assert!(hole.iter().all(|q| b.contains(*q)), "{kind:?} {hole:?}");
        }
    }
}
#[test]
fn perforated_tabs_alternate() {
    let p = project(ProcessMode::Line).with(|p| {
        add(p, PathData::line(Point::new(0., 0.), Point::new(100., 0.)));
        p.operations[0].layers[0].tabs =
            TabSettings { enabled: true, width: Mm(10.), placement: TabPlacement::Count(1), power: Percent(5.), perforation: Some(Mm(1.)) };
    });
    let r = run(&p);
    let low: usize = r.moves.iter().filter(|m| matches!(m.kind, MoveKind::Cut { power: 500, .. })).count();
    assert_eq!(low, 5);
    assert!((r.stats.cut_mm - 100.).abs() < 1e-6);
}
#[test]
fn explicit_start_and_manual_tabs_are_respected() {
    let mut path = sq(10., 10., 20.);
    let id = path.contours[0].nodes[2].id;
    path.contours[0].set_start(id).unwrap();
    let p = project(ProcessMode::Line).with(|p| {
        add(p, path);
        p.optimization.choose_start = true;
        let l = &mut p.operations[0].layers[0];
        l.tabs = TabSettings { enabled: true, width: Mm(2.), placement: TabPlacement::Manual, ..Default::default() };
        std::sync::Arc::make_mut(&mut p.shapes[0]).tabs = vec![TabPosition { contour: 0, at: 0.125 }];
    });
    let r = run(&p);
    assert_eq!(r.moves[0].to, Point::new(30., 30.));
    assert_eq!(r.moves.iter().filter(|m| m.kind == MoveKind::Coast).count(), 1);
    assert!(r.moves[1].to.distance(Point::new(21., 30.)) < 1e-9);
}
#[test]
fn choose_start_and_direction_reduce_travel() {
    let p = project(ProcessMode::Line).with(|p| {
        for i in 0..6 {
            let (a, b) = (Point::new(0., i as f64 * 10.), Point::new(100., i as f64 * 10.));
            add(p, PathData::line(a, b));
        }
        add(p, sq(100., 60., 20.));
    });
    let base = run(&p).stats.rapid_mm;
    let q = p.with(|p| {
        p.optimization.choose_direction = true;
        p.optimization.choose_start = true;
    });
    let better = run(&q).stats.rapid_mm;
    assert!(better < base / 3., "{better} {base}");
}
#[test]
fn directions() {
    let mut path = sq(10., 10., 40.);
    path.contours.extend(sq(20., 20., 10.).contours);
    for (dir, sign) in [(Direction::Conventional, 1.), (Direction::Climb, -1.)] {
        let p = project(ProcessMode::Line).with(|p| {
            add(p, path.clone());
            p.operations[0].layers[0].direction = dir;
        });
        let r = run(&p);
        let mut loops: Vec<Vec<Point>> = vec![];
        for m in &r.moves {
            if m.kind == MoveKind::Rapid { loops.push(vec![m.to]) } else { loops.last_mut().unwrap().push(m.to) }
        }
        let area = |v: &Vec<Point>| Contour::from_points(v[1..].iter().copied(), true).signed_area() * sign;
        assert!(area(&loops[0]) < 0. && area(&loops[1]) > 0.);
    }
}
#[test]
fn fill_covers_the_area_and_stays_inside() {
    let mut path = sq(10., 10., 20.);
    path.contours.extend(sq(15., 15., 10.).contours);
    let p = project(ProcessMode::Fill).with(|p| {
        add(p, path);
        p.operations[0].layers[0].fill.interval = Mm(0.2);
    });
    for (cross, flood, factor) in [(false, false, 1.), (true, false, 2.), (false, true, 1.)] {
        let q = p.clone().with(|p| {
            let f = &mut p.operations[0].layers[0].fill;
            f.cross_hatch = cross;
            f.flood = flood;
        });
        let r = run(&q);
        assert!((r.stats.cut_mm * 0.2 - 300. * factor).abs() < 3., "{} {flood}", r.stats.cut_mm);
        for (i, m) in r.moves.iter().enumerate() {
            if let MoveKind::Cut { .. } = m.kind {
                let c = r.from(i).midpoint(m.to);
                assert!((10. ..=30.).contains(&c.x) && (10. ..=30.).contains(&c.y));
                assert!(!Rect::new(15.01, 15.01, 24.99, 24.99).contains(c), "{c:?}");
            }
        }
    }
    let plain = run(&p);
    let flood = run(&p.with(|p| {
        p.operations[0].layers[0].fill.flood = true;
        p.operations[0].layers[0].fill.overscan = Mm(0.);
    }));
    assert!(flood.stats.rapid_mm < plain.stats.rapid_mm);
}
#[test]
fn fill_angle_increment_per_pass_and_open_paths() {
    let p = project(ProcessMode::Fill).with(|p| {
        add(p, sq(50., 50., 10.));
        add(p, PathData::line(Point::ZERO, Point::new(5., 5.)));
        let l = &mut p.operations[0].layers[0];
        l.passes = 2;
        l.fill.angle_increment = Degrees(90.);
    });
    let r = run(&p);
    assert!(codes(&r).contains(&"open_fill"));
    let dir = |b: u32| {
        r.moves
            .iter()
            .enumerate()
            .find(|(_, m)| m.block == b && matches!(m.kind, MoveKind::Cut { .. }))
            .map(|(i, m)| m.to - r.from(i))
            .unwrap()
    };
    assert!(dir(0).y.abs() < 1e-9 && dir(1).x.abs() < 1e-9);
}
#[test]
fn offset_fill() {
    let p = project(ProcessMode::OffsetFill).with(|p| {
        add(p, sq(10., 10., 20.));
        p.operations[0].layers[0].fill.interval = Mm(0.5);
    });
    let r = run(&p);
    assert!((r.stats.cut_mm * 0.5 - 400.).abs() < 25., "{}", r.stats.cut_mm);
    let q = p.with(|p| p.operations[0].layers[0].max_rings = Some(2));
    assert_eq!(run(&q).moves.iter().filter(|m| m.kind == MoveKind::Rapid).count(), 2);
}
#[test]
fn overlaps_are_removed_when_enabled() {
    let p = project(ProcessMode::Line).with(|p| {
        add(p, sq(0., 0., 10.));
        add(p, sq(10., 0., 10.));
        p.optimization.remove_overlaps = true;
    });
    assert!((run(&p).stats.cut_mm - 70.).abs() < 1e-6);
}
#[test]
fn arcs_only_where_supported() {
    let p = project(ProcessMode::Line).with(|p| {
        add(p, PathData::ellipse(Point::new(50., 50.), 20., 20.));
    });
    let has = |r: &ToolpathPlan| r.moves.iter().any(|m| matches!(m.kind, MoveKind::Cut { bulge, .. } if bulge != 0.));
    let r = run(&p);
    assert!(has(&r) && (r.stats.cut_mm - 125.6637).abs() < 0.01);
    let mut d = device();
    d.capabilities.remove(&Capability::Arcs);
    let s = run_with(&p, &d, &Selection::new());
    assert!(!has(&s) && (s.stats.cut_mm - 125.66).abs() < 0.2);
    // A mirrored machine keeps the same circle.
    d = device();
    d.origin = OriginCorner::TopLeft;
    let t = run_with(&p, &d, &Selection::new());
    let b = t.bounds.unwrap();
    assert!((b.y0 - 330.).abs() < 1e-6 && (b.y1 - 370.).abs() < 1e-6 && (b.x0 - 30.).abs() < 1e-6, "{b:?}");
}
#[test]
fn selection_only_and_origins() {
    let mut ids = vec![];
    let p = project(ProcessMode::Line).with(|p| {
        ids = vec![add(p, sq(100., 100., 10.)), add(p, sq(200., 200., 20.))];
        p.job = JobSettings { start: StartMode::CurrentPosition, origin: Anchor::default(), selection_only: true, selection_origin: true };
    });
    let sel: Selection = [ids[1]].into();
    let r = run_with(&p, &device(), &sel);
    assert!(r.relative && codes(&r).contains(&"origin_unknown"));
    assert_eq!(r.bounds, Some(Rect::new(0., 0., 20., 20.)));
    let q = p.clone().with(|p| p.job.selection_origin = false);
    assert_eq!(run_with(&q, &device(), &sel).bounds, Some(Rect::new(100., 100., 120., 120.)));
    assert!(run_with(&p, &device(), &Selection::new()).has_errors());
    let res = Resolver::new(&NoOutlines, &p, "");
    let near_edge = plan(
        &PlanInput {
            project: &p,
            resolver: &res,
            device: &device(),
            selection: &sel,
            alignment: Affine::IDENTITY,
            origin_position: Some(Point::new(390., 0.)),
        },
        &mut |_, _| true,
    )
    .unwrap();
    assert!(codes(&near_edge).contains(&"out_of_bounds"));
}
#[test]
fn diagnostics() {
    let p = project(ProcessMode::Line).with(|p| {
        add(p, sq(390., 0., 20.));
        p.shapes.push(Shape::path(sq(0., 0., 5.), None).into());
        p.shapes.push(Shape::new(ShapeKind::Text(TextShape::default()), Some(p.operations[0].id)).into());
        p.operations[0].layers[0].speed = MmPerSec(5000.);
        p.operations[0].layers[0].source.q_pulse_ns = Some(10.);
    });
    let r = run(&p);
    for c in ["out_of_bounds", "unassigned", "unresolved", "speed_limit", "unsupported_setting"] {
        assert!(codes(&r).contains(&c), "{c}: {:?}", codes(&r));
    }
    assert_eq!(r.diagnostics[0].severity, Severity::Error);
    let bad = project(ProcessMode::Line).with(|p| {
        add(p, sq(0., 0., 5.));
        p.operations[0].layers[0].max_power = Percent(120.);
    });
    assert!(codes(&run(&bad)).contains(&"invalid_settings"));
    assert!(codes(&run(&project(ProcessMode::Line))).contains(&"empty"));
    let edge = project(ProcessMode::Fill).with(|p| {
        add(p, sq(0., 0., 5.));
    });
    assert!(codes(&run(&edge)).contains(&"travel_out_of_bounds"));
}
#[test]
fn cancellation_and_memory_guard() {
    let p = project(ProcessMode::Fill).with(|p| {
        add(p, sq(10., 10., 300.));
    });
    let r = Resolver::new(&NoOutlines, &p, "");
    let (d, s) = (device(), Selection::new());
    let input = PlanInput { project: &p, resolver: &r, device: &d, selection: &s, alignment: Affine::IDENTITY, origin_position: None };
    let mut n = 0;
    assert_eq!(
        plan(&input, &mut |_, _| {
            n += 1;
            n < 5
        }),
        Err(PlanError::Cancelled)
    );
    let mut huge = project(ProcessMode::Image);
    let id = huge.add_resource(Resource::new("x", None, vec![1, 2, 3]));
    let op = huge.operations[0].id;
    huge.operations[0].layers[0].fill.interval = Mm(0.005);
    huge.shapes.push(
        Shape::new(
            ShapeKind::Bitmap(BitmapShape { image: id, width: 390., height: 390., settings: Default::default(), mask: None, crop: None }),
            Some(op),
        )
        .at(200., 200.)
        .into(),
    );
    let r = Resolver::new(&NoOutlines, &huge, "");
    let e = plan(&PlanInput { project: &huge, resolver: &r, ..input }, &mut |_, _| true).unwrap_err();
    assert!(e.to_string().contains("Image"), "{e}");
}
fn image_project(s: ImageSettings) -> Project {
    // 4 x 2 pixels: left half black, right half white; bottom-right pixel black.
    let mut bmp = Shade4x2::png();
    let mut p = project(ProcessMode::Image);
    let id = p.add_resource(Resource::new("i.png", None, std::mem::take(&mut bmp)));
    let op = p.operations[0].id;
    p.operations[0].layers[0].fill.interval = Mm(1.);
    p.operations[0].layers[0].max_power = Percent(50.);
    p.shapes.push(
        Shape::new(ShapeKind::Bitmap(BitmapShape { image: id, width: 4., height: 2., settings: s, mask: None, crop: None }), Some(op))
            .at(100., 100.)
            .into(),
    );
    p
}
struct Shade4x2;
impl Shade4x2 {
    fn png() -> Vec<u8> {
        taglio_raster::encode_png(&taglio_raster::Shade { width: 4, height: 2, data: vec![255, 255, 0, 255, 255, 255, 0, 0] }).unwrap()
    }
}
#[test]
fn images_become_raster_moves() {
    let p = image_project(ImageSettings { dither: Dither::Threshold, ..Default::default() });
    let r = run(&p);
    let runs: Vec<(Point, Point, Vec<Power>)> = r
        .moves
        .iter()
        .enumerate()
        .filter_map(|(i, m)| if let MoveKind::Raster { powers } = &m.kind { Some((r.from(i), m.to, powers.clone())) } else { None })
        .collect();
    assert_eq!(runs[0], (Point::new(98., 99.5), Point::new(102., 99.5), vec![5000, 5000, 0, 5000]));
    assert_eq!(runs[1], (Point::new(100., 100.5), Point::new(98., 100.5), vec![5000, 5000]));
    let mut m = p.clone();
    if let ShapeKind::Bitmap(b) = &mut std::sync::Arc::make_mut(&mut m.shapes[0]).kind {
        b.crop = Some(Rect::new(-1., -1., 2., 0.))
    }
    let r = run(&m);
    let b = r.bounds.unwrap();
    assert!((b.x0 - 99.).abs() < 1e-9 && (b.x1 - 102.).abs() < 1e-9 && b.y1 < 100., "{b:?}");
}
#[test]
fn rotated_scan_burns_the_same_amount() {
    let p = image_project(ImageSettings { dither: Dither::Grayscale, ..Default::default() })
        .with(|p| p.operations[0].layers[0].fill.interval = Mm(0.05));
    let burn = |r: &ToolpathPlan| {
        r.moves
            .iter()
            .enumerate()
            .map(|(i, m)| {
                if let MoveKind::Raster { powers } = &m.kind {
                    powers.iter().map(|p| *p as f64).sum::<f64>() * r.from(i).distance(m.to) / powers.len() as f64
                } else {
                    0.
                }
            })
            .sum::<f64>()
    };
    let a = burn(&run(&p));
    let b = burn(&run(&p.clone().with(|p| p.operations[0].layers[0].fill.angle = Degrees(30.))));
    assert!((a - b).abs() / a < 0.05, "{a} {b}");
    let mut d = device();
    d.capabilities.remove(&Capability::GrayscaleRaster);
    assert!(codes(&run_with(&p, &d, &Selection::new())).contains(&"grayscale_unsupported"));
}
#[test]
fn preview_timeline() {
    let p = project(ProcessMode::Line).with(|p| {
        add(p, sq(10., 10., 20.));
        p.operations[0].layers[0].passes = 2;
    });
    let r = run(&p);
    let total = *r.times.last().unwrap();
    assert_eq!(preview::at_time(&r, 0.).position, r.start);
    let end = preview::at_time(&r, total);
    assert!(end.position.distance(r.moves.last().unwrap().to) < 1e-9 && end.remaining == 0.);
    let mut t = 0.;
    let mut n = 0;
    while t < total {
        t = preview::step(&r, t, true, false);
        n += 1;
    }
    assert!(n <= r.moves.len() && n > 5);
    let half = preview::step(&r, 0., true, true);
    assert!(half > 0. && half < total && preview::step(&r, total, false, true) == half);
    let s = preview::per_operation(&r);
    assert_eq!((s.len(), s[0].passes), (1, 2));
    assert!((s[0].cut_mm - 160.).abs() < 1e-6 && (s[0].seconds - total).abs() < 1e-9);
}
#[test]
fn time_model_matches_hand_calculation() {
    let p = project(ProcessMode::Line).with(|p| {
        add(p, PathData::line(Point::ZERO, Point::new(100., 0.)));
    });
    let mut d = device();
    d.limits.acceleration = 100.;
    // 20 mm/s, 100 mm/s2: 2 mm ramps in 0.2 s each, 96 mm cruise.
    let r = run_with(&p, &d, &Selection::new());
    assert!((r.times.last().unwrap() - (0.4 + 96. / 20.)).abs() < 1e-6, "{:?}", r.times);
}
#[test]
fn ten_thousand_contours_plan_quickly() {
    let p = project(ProcessMode::Line).with(|p| {
        let mut all = PathData::default();
        for i in 0..100 {
            for j in 0..100 {
                all.contours.extend(sq(i as f64 * 3.9, j as f64 * 3.9, 2.).contours);
            }
        }
        add(p, all);
    });
    let t = std::time::Instant::now();
    let r = run(&p);
    assert!((r.stats.cut_mm - 80_000.).abs() < 1e-3);
    assert!(r.stats.rapid_mm < 60_000., "{}", r.stats.rapid_mm);
    assert!(t.elapsed().as_secs_f64() < 5., "{:?}", t.elapsed());
}
