mod common;
use common::*;
use taglio_device::adapters::{self, AdapterError};
use taglio_device::clock::VirtualClock;
use taglio_device::document::device::{Capability, OriginCorner};
use taglio_device::document::plan::*;
use taglio_device::gcode::*;
use taglio_device::sim::*;

fn text(j: &ControllerJob) -> String {
    String::from_utf8(j.payload.clone()).unwrap()
}
/// Commands without comments.
fn body(j: &ControllerJob) -> String {
    text(j).lines().filter(|l| !l.starts_with([';', '('])).collect::<Vec<_>>().join("\n")
}
fn simulate(adapter: &str, d: &taglio_device::document::device::DeviceProfile, job: &ControllerJob) -> Simulator {
    let mut cfg = SimConfig::for_device(d, sim_dialect(adapter).1);
    cfg.start = [d.machine_bounds().center().x, d.machine_bounds().center().y, 0.0];
    // Answers take no time, so every moment with the beam on comes from the program itself.
    cfg.latency = std::time::Duration::ZERO;
    if adapter == "linuxcnc" {
        cfg.dialect = SimDialect::Generic;
    }
    cfg.max_line = cfg.max_line.min(120);
    let mut sim = Simulator::new_virtual(cfg, FaultPlan::default(), VirtualClock::new());
    let bad = run_program(&mut sim, &text(job)).unwrap();
    assert!(bad.is_empty() && sim.problems().is_empty(), "{adapter}: {bad:?} {:?}\n{}", sim.problems(), text(job));
    assert!(!sim.beam_on() && sim.idle_beam_time().is_zero(), "{adapter}: beam left on for {:?}", sim.idle_beam_time());
    sim
}

#[test]
fn template_diagnostics_have_positions() {
    let e = Template::parse("G1 X{x}\nG1 {speeed} Y{y\nM3 }").unwrap_err();
    let at: Vec<_> = e.iter().map(|d| (d.line, d.column)).collect();
    assert_eq!(at, [(2, 4), (2, 14), (3, 4)]);
    assert!(e[0].message.contains("speeed") && e[1].message.contains("never closed"));
    assert_eq!(Template::parse("a{x{y}").unwrap_err()[0].column, 2);
}
#[test]
fn template_rendering() {
    let t = Template::parse("M117 {{{operation}}}  end\nG1 X{x?} Y{y?} F{feed}").unwrap();
    let f = |v| match v {
        Var::Operation => Value::Set("A".into()),
        Var::X => Value::Unchanged("1".into()),
        Var::Y => Value::Set("2".into()),
        Var::Feed => Value::Unchanged("9".into()),
        _ => Value::Missing,
    };
    assert_eq!(t.render(&f).unwrap(), ["M117 {A}  end", "G1 Y2 F9"]);
    let e = Template::parse("\n G1 Z{z}").unwrap().render(&f).unwrap_err();
    assert_eq!((e.line, e.column), (2, 6));
}
#[test]
fn builtin_profiles_are_valid() {
    let s = ProfileSet::builtin();
    assert_eq!(s.names().count(), 6);
    for n in s.names() {
        let p = s.resolve(n).unwrap();
        assert!(p.inherits.is_none());
        assert_eq!(GcodeProfile::import(&p.export()).unwrap(), p);
    }
}
#[test]
fn inheritance_overrides_and_cycles() {
    let mut s = ProfileSet::builtin();
    let mut a = GcodeProfile::new("A", Some(GRBL_DYNAMIC));
    a.settings.decimals = Some(2);
    a.blocks.insert(Slot::AirOn, "M7".into());
    s.insert(a).unwrap();
    let mut b = GcodeProfile::new("B", Some("A"));
    b.blocks.insert(Slot::AirOff, "".into());
    s.insert(b).unwrap();
    let r = s.resolve("B").unwrap();
    assert_eq!((r.block(Slot::AirOn), r.block(Slot::AirOff), r.block(Slot::Home)), ("M7", "", "$H"));
    assert_eq!((r.settings.effective().decimals, r.settings.effective().power_mode), (2, PowerMode::Dynamic));
    assert_eq!(s.insert(GcodeProfile::new("A", Some("B"))), Err(ProfileError::Cycle(vec!["A".into(), "B".into(), "A".into()])));
    assert!(matches!(s.insert(GcodeProfile::new(MARLIN, None)), Err(ProfileError::BuiltIn(_))));
    assert!(matches!(s.insert(GcodeProfile::new("C", Some("nope"))), Err(ProfileError::Unknown(_))));
}
#[test]
fn dangerous_blocks_are_refused() {
    let s = ProfileSet::builtin();
    for (slot, src, line, column) in [
        (Slot::RapidMove, "G0 X{x} Y{y} S{power}", 1, 1),
        (Slot::RapidMove, "G0 X{x} Y{y} S500", 1, 1),
        (Slot::CutMove, "G1 X{x} Y{y}", 1, 1),
        (Slot::ToolOff, "", 1, 1),
        (Slot::AirOn, "M3", 1, 1),
        (Slot::UserStart, "G4 P0\nM117 Hi!", 2, 8),
        (Slot::UserStart, "M117 {foo}", 1, 6),
    ] {
        let mut p = GcodeProfile::new("X", Some(GRBL_DYNAMIC));
        p.blocks.insert(slot, src.into());
        let Err(ProfileError::Invalid { problems, .. }) = s.resolve_profile(&p) else { panic!("{slot:?} {src}") };
        assert!(problems.iter().any(|d| (d.slot, d.line, d.column) == (Some(slot), line, column)), "{problems:?}");
    }
    assert!(matches!(GcodeProfile::import(r#"{"version":9,"name":"x"}"#), Err(ProfileError::Version(9))));
    assert!(matches!(GcodeProfile::import(r#"{"version":1,"name":"x","blocks":{"nonsense":""}}"#), Err(ProfileError::Format(_))));
}
#[test]
fn golden_vector_grbl() {
    let d = device("grbl");
    let p = plan(
        &d,
        vec![rapid(10.0, 20.0), cut(5000, 30.0, 20.0), cut(5000, 30.0, 40.0), cut(2500, 10.0, 40.0), rapid(0.0, 0.0)],
        vec![block(20.0, true)],
        false,
    );
    let j = adapters::encode(&p, &d, &ProfileSet::builtin(), &EncodeOptions::default()).unwrap();
    assert_eq!(
        body(&j),
        "G21\nG90\nG17 G94\nG54\nM5 S0\nG0 X10 Y20 S0\nM4 S0\nG1 X30 S500 F1200\nY40\nX10 S250\nG0 X0 Y0 S0\nM5 S0\nM9\nG90\nG54\nM2"
    );
    let t = text(&j);
    assert!(t.contains(&format!("; Plan: {}", p.plan_hash)) && t.contains("Estimated time, not measured: 12.3 s"));
    assert_eq!(JobSnapshot::of(&j).unwrap().profile.name, GRBL_DYNAMIC);
    assert_eq!(j, adapters::encode(&p, &d, &ProfileSet::builtin(), &EncodeOptions::default()).unwrap());
}
#[test]
fn golden_raster_merges_equal_cells() {
    let d = device("grbl-m3");
    let m = vec![
        rapid(0.0, 1.0),
        mv(MoveKind::Coast, 2.0, 1.0, 0),
        mv(MoveKind::Raster { powers: vec![1000, 1000, 0, 5000] }, 10.0, 1.0, 0),
        mv(MoveKind::Coast, 12.0, 1.0, 0),
    ];
    let j = encode(&plan(&d, m, vec![block(100.0, true)], false), &d, &ProfileSet::builtin().resolve(GRBL_CONSTANT).unwrap()).unwrap();
    assert!(body(&j).contains("G0 X0 Y1 S0\nM3 S0\nG1 X2 F6000\nX6 S100\nX8 S0\nX10 S500\nX12 S0\nM5 S0"), "{}", body(&j));
}
#[test]
fn golden_arc_and_arc_fallback() {
    let mut d = device("grbl");
    let m = vec![rapid(10.0, 0.0), mv(MoveKind::Cut { power: 1000, bulge: 1.0 }, -0.0, 0.0, 0)];
    let p = plan(&d, m.clone(), vec![block(10.0, true)], false);
    let j = adapters::encode(&p, &d, &ProfileSet::builtin(), &EncodeOptions::default());
    // The half circle above y = 0 from x = 10 to 0.
    let b = body(&j.unwrap());
    assert!(b.contains("G3 X5 Y5 I-5 J0 S100 F600\nX0 Y0 I0 J-5") || b.contains("G3 X0 Y0 I-5 J0"), "{b}");
    d.capabilities.remove(&Capability::Arcs);
    let p = plan(&d, m, vec![block(10.0, true)], false);
    let j = adapters::encode(&p, &d, &ProfileSet::builtin(), &EncodeOptions::default()).unwrap();
    assert!(!body(&j).contains("G3") && j.notes.iter().any(|n| n.contains("arcs")));
    trace_matches_plan(&simulate("grbl", &d, &j).trace(), &p, 0.02).unwrap();
}
#[test]
fn every_dialect_reproduces_the_plan() {
    for a in ["grbl", "grbl-m3", "fluidnc", "marlin", "smoothieware", "linuxcnc", "custom-gcode", "simulator"] {
        for z in [false, true] {
            let d = device(a);
            let (m, mut b) = rich_moves();
            if z {
                b[1].z = -1.5;
                b[2].z = 2.0;
            }
            let p = plan(&d, m, b, false);
            let j = adapters::encode(&p, &d, &ProfileSet::builtin(), &EncodeOptions::default()).unwrap();
            let sim = simulate(a, &d, &j);
            trace_matches_plan(&sim.trace(), &p, 0.01).unwrap_or_else(|e| panic!("{a}: {e}\n{}", body(&j)));
            assert!(sim.trace_json().contains("SIMULATOR") && sim.log().starts_with("SIMULATOR"));
        }
    }
}
#[test]
fn settings_variants_reproduce_the_plan() {
    type Change = fn(&mut SettingsOverride);
    let variants: [(&str, Change); 6] = [
        ("inch", |s| (s.units, s.decimals) = (Some(Units::Inch), Some(5))),
        ("incremental", |s| s.relative = Some(true)),
        ("verbose", |s| (s.modal_suppression, s.modal_motion) = (Some(false), Some(false))),
        ("crlf", |s| (s.line_ending, s.comments) = (Some(LineEnding::CrLf), Some(CommentStyle::None))),
        ("inch incremental", |s| (s.units, s.decimals, s.relative) = (Some(Units::Inch), Some(4), Some(true))),
        ("brackets", |s| s.comments = Some(CommentStyle::Parentheses)),
    ];
    let d = device("grbl");
    let (m, mut b) = rich_moves();
    b[2].z = 1.0;
    let p = plan(&d, m, b, false);
    for (n, f) in variants {
        let mut g = GcodeProfile::new(n, Some(GRBL_DYNAMIC));
        f(&mut g.settings);
        let j = encode(&p, &d, &g).unwrap();
        trace_matches_plan(&simulate("grbl", &d, &j).trace(), &p, 0.01).unwrap_or_else(|e| panic!("{n}: {e}\n{}", body(&j)));
    }
}
#[test]
fn checksums_are_accepted_by_the_simulator() {
    let d = device("marlin");
    let mut g = GcodeProfile::new("numbered", Some(MARLIN));
    g.settings.line_numbers = Some(true);
    let (m, b) = rich_moves();
    let p = plan(&d, m, b, false);
    let j = encode(&p, &d, &g).unwrap();
    assert!(body(&j).starts_with("N0 M110 N0*125\nN1 G21*"), "{}", body(&j));
    trace_matches_plan(&simulate("marlin", &d, &j).trace(), &p, 0.01).unwrap();
}
#[test]
fn relative_plans() {
    let d = device("grbl");
    let (m, b) = rich_moves();
    let p = plan(&d, m, b, true);
    let set = ProfileSet::builtin();
    let user = adapters::encode(&p, &d, &set, &EncodeOptions::default()).unwrap();
    assert!(body(&user).contains("G55\n"));
    trace_matches_plan(&simulate("grbl", &d, &user).trace(), &p, 0.01).unwrap();
    let here = adapters::encode(&p, &d, &set, &EncodeOptions { origin: Some(JobOrigin::CurrentPosition), ..Default::default() }).unwrap();
    assert!(body(&here).contains("G91\nG0 X10 Y10 S0"));
    let sim = simulate("grbl", &d, &here);
    trace_matches_plan(&sim.trace(), &p, 0.01).unwrap();
    // Started in the middle of the machine.
    assert!((sim.trace()[1].from.x - 210.0).abs() < 1e-6);
    let bad = adapters::encode(&p, &d, &set, &EncodeOptions { origin: Some(JobOrigin::Machine), ..Default::default() });
    assert!(matches!(bad, Err(AdapterError::Encode(EncodeError::InvalidPlan(_)))));
}
#[test]
fn unusable_plans_are_refused() {
    let d = device("grbl");
    let g = ProfileSet::builtin().resolve(GRBL_DYNAMIC).unwrap();
    let one = |m: Vec<Move>, b: Block| encode(&plan(&d, m, vec![b], false), &d, &g);
    let ok = || vec![rapid(1.0, 1.0), cut(1000, 5.0, 5.0)];
    assert!(one(ok(), block(10.0, true)).is_ok());
    assert_eq!(one(vec![], block(10.0, true)), Err(EncodeError::Empty));
    assert!(matches!(one(vec![rapid(1.0, 1.0), cut(1, 401.0, 5.0)], block(10.0, true)), Err(EncodeError::OutOfBounds { .. })));
    // The arc bulges out of the area although both ends are inside.
    assert!(matches!(
        one(vec![rapid(100.0, 1.0), mv(MoveKind::Cut { power: 1, bulge: 1.0 }, 200.0, 1.0, 0)], block(10.0, true)),
        Err(EncodeError::OutOfBounds { .. })
    ));
    for m in [
        cut(1, f64::NAN, 5.0),
        cut(1, f64::INFINITY, 5.0),
        cut(10_001, 5.0, 5.0),
        mv(MoveKind::Raster { powers: vec![] }, 5.0, 5.0, 0),
        mv(MoveKind::Coast, 5.0, 5.0, 7),
        mv(MoveKind::Dwell { power: 1, millis: f64::NAN }, 1.0, 1.0, 0),
    ] {
        assert!(matches!(one(vec![rapid(1.0, 1.0), m.clone()], block(10.0, true)), Err(EncodeError::InvalidPlan(_))), "{m:?}");
    }
    assert!(matches!(one(ok(), block(0.0, true)), Err(EncodeError::InvalidPlan(_))));
    type Change = fn(&mut Block);
    for f in [
        (|b| b.source.frequency_khz = Some(20.0)) as Change,
        |b| b.source.q_pulse_ns = Some(9.0),
        |b| b.source.laser_on_delay_us = Some(1.0),
    ] {
        let mut b = block(10.0, true);
        f(&mut b);
        assert!(matches!(one(ok(), b), Err(EncodeError::Unsupported { .. })));
    }
    let mut p = plan(&d, ok(), vec![block(10.0, true)], false);
    p.diagnostics.push(Diagnostic {
        severity: Severity::Error,
        code: "x".into(),
        message: "boom".into(),
        remedy: "".into(),
        shape: None,
        operation: None,
    });
    assert_eq!(encode(&p, &d, &g), Err(EncodeError::PlanHasErrors("boom".into())));
    p.diagnostics.clear();
    let mut other = d.clone();
    other.power_scale = 255.0;
    assert_eq!(encode(&p, &other, &g), Err(EncodeError::DeviceChanged));
}
#[test]
fn large_rasters_stream_and_can_be_cancelled() {
    let d = device("grbl");
    let g = ProfileSet::builtin().resolve(GRBL_DYNAMIC).unwrap();
    let rows = (0..100)
        .flat_map(|r| {
            [rapid(0.0, r as f64), mv(MoveKind::Raster { powers: (0..1000).map(|i| (i % 7 * 1000) as u16).collect() }, 100.0, r as f64, 0)]
        })
        .collect();
    let p = plan(&d, rows, vec![block(100.0, true)], false);
    let mut calls = vec![];
    let r = encode_with(&p, &d, &g, &EncodeOptions::default(), &mut |f| {
        calls.push(f);
        calls.len() < 3
    });
    assert_eq!(r, Err(EncodeError::Cancelled));
    assert!(calls.len() == 3 && calls.is_sorted() && calls[2] < 0.2);
    // The iterator yields the same lines as the finished job.
    let job = encode(&p, &d, &g).unwrap();
    let mut streamed = String::new();
    for l in GcodeLines::new(&p, &d, &g, &EncodeOptions::default()).unwrap() {
        streamed.push_str(&l.unwrap());
        streamed.push('\n');
    }
    assert_eq!(streamed, text(&job));
}
#[test]
fn frequency_is_sent_where_supported() {
    let mut d = device("grbl");
    d.capabilities.insert(Capability::Frequency);
    let mut g = GcodeProfile::new("mopa", Some(GRBL_DYNAMIC));
    g.blocks.insert(Slot::LayerStart, "M117 F{frequency}".into());
    let mut b = block(10.0, true);
    b.source.frequency_khz = Some(27.5);
    let j = encode(&plan(&d, vec![rapid(1.0, 1.0), cut(1000, 5.0, 5.0)], vec![b], false), &d, &g).unwrap();
    assert!(body(&j).contains("M117 F27.5"));
}
#[test]
fn galvo_delays_need_the_capability_and_a_command() {
    let mut d = device("grbl");
    let mut g = GcodeProfile::new("scanner", Some(GRBL_DYNAMIC));
    g.blocks.insert(Slot::LayerStart, "M117 A{laser_on_delay?} B{laser_off_delay?} C{mark_end_delay?}".into());
    let mut b = block(10.0, true);
    (b.source.laser_on_delay_us, b.source.laser_off_delay_us) = (Some(-20.0), Some(120.5));
    let job = |d: &taglio_document::device::DeviceProfile, b: &Block| {
        encode(&plan(d, vec![rapid(1.0, 1.0), cut(1000, 5.0, 5.0)], vec![b.clone()], false), d, &g)
    };
    assert!(matches!(job(&d, &b), Err(EncodeError::Unsupported { .. })));
    d.capabilities.insert(Capability::GalvoTiming);
    assert!(body(&job(&d, &b).unwrap()).contains("M117 A-20 B120.5\n"));
    // The profile has no command for the corner delay, so it must not vanish silently.
    b.source.polygon_delay_us = Some(5.0);
    assert!(matches!(job(&d, &b), Err(EncodeError::Unsupported { .. })));
}
#[test]
fn names_cannot_inject_commands() {
    let d = device("grbl");
    let mut g = GcodeProfile::new("named", Some(GRBL_DYNAMIC));
    g.blocks.insert(Slot::LayerStart, "M117 {operation}".into());
    let j = encode(&plan(&d, vec![rapid(1.0, 1.0), cut(1000, 5.0, 5.0)], vec![block(9.0, true)], false), &d, &g).unwrap();
    assert!(body(&j).contains("M117 Cut__M3_S1000__\n"), "{}", body(&j));
}
#[test]
fn other_origin_corners_stay_in_bounds() {
    let mut d = device("grbl");
    d.origin = OriginCorner::Center;
    let p = plan(&d, vec![rapid(-190.0, -190.0), cut(1000, 190.0, 190.0)], vec![block(90.0, true)], false);
    let j = adapters::encode(&p, &d, &ProfileSet::builtin(), &EncodeOptions::default()).unwrap();
    trace_matches_plan(&simulate("grbl", &d, &j).trace(), &p, 0.01).unwrap();
}
#[test]
fn comparison_notices_differences() {
    let d = device("grbl");
    let (m, b) = rich_moves();
    let p = plan(&d, m, b, false);
    let j = adapters::encode(&p, &d, &ProfileSet::builtin(), &EncodeOptions::default()).unwrap();
    let good = simulate("grbl", &d, &j).trace();
    let i = good.iter().position(|m| m.power > 0.0).unwrap();
    let mut t = good.clone();
    t[i].power += 1.0;
    assert!(trace_matches_plan(&t, &p, 0.01).unwrap_err().contains("power"));
    let mut t = good.clone();
    t[i].speed *= 2.0;
    assert!(trace_matches_plan(&t, &p, 0.01).unwrap_err().contains("speed"));
    let mut t = good.clone();
    t.pop();
    assert!(trace_matches_plan(&t, &p, 0.01).is_err());
    let mut t = good.clone();
    t[i].to.y += 0.5;
    assert!(trace_matches_plan(&t, &p, 0.01).is_err());
    let mut t = good;
    t[0].power = 1.0;
    assert!(trace_matches_plan(&t, &p, 0.01).unwrap_err().contains("rapid"));
}
proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]
    #[test]
    fn random_plans_survive(v in proptest::collection::vec((0u8..5, 0.0f64..400.0, 0.0f64..400.0, 0u16..=10_000, -1.0f64..1.0), 1..30), which in 0usize..5) {
        let a = ["grbl", "marlin", "smoothieware", "linuxcnc", "grbl-m3"][which];
        let d = device(a);
        let mut inside = taglio_device::document::geometry::Point::ZERO;
        let mut m = vec![];
        for (k, x, y, p, b) in v {
            // Arcs only where they cannot leave the area.
            let (kind, to) = match k {
                0 => (MoveKind::Rapid, (x, y)),
                1 => (MoveKind::Coast, (x, y)),
                2 if inside.x > 20.0 && inside.y > 20.0 && inside.x < 380.0 && inside.y < 380.0 => (MoveKind::Cut { power: p, bulge: b }, (inside.x + x / 40.0, inside.y - y / 40.0)),
                3 => (MoveKind::Raster { powers: (0..40).map(|i| if i % 3 == 0 { p } else { i * 100 }).collect() }, (x, y)),
                _ => (MoveKind::Cut { power: p, bulge: 0.0 }, (x, y)),
            };
            inside = to.into();
            m.push(mv(kind, to.0, to.1, 0));
        }
        let p = plan(&d, m, vec![block(77.0, which % 2 == 0)], false);
        let j = adapters::encode(&p, &d, &ProfileSet::builtin(), &EncodeOptions::default()).unwrap();
        proptest::prop_assert!(!text(&j).contains("NaN") && !text(&j).contains("inf"));
        let r = trace_matches_plan(&simulate(a, &d, &j).trace(), &p, 0.02);
        proptest::prop_assert!(r.is_ok(), "{a}: {r:?}\n{}", body(&j));
    }
}
