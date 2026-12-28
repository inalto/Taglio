mod common;
use common::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use taglio_device::adapters::*;
use taglio_device::clock::SystemClock;
use taglio_device::document::device::{Capability, Connection, Macro, TransferMode};
use taglio_device::document::geometry::Point;
use taglio_device::document::plan::*;
use taglio_device::gcode::{JobOrigin, ProfileSet};
use taglio_device::session::*;
use taglio_device::sim::*;

#[test]
fn buffered_job_completes_and_never_overflows() {
    for a in ["grbl", "marlin", "smoothieware", "custom-gcode"] {
        for mode in [TransferMode::Buffered, TransferMode::PingPong] {
            let mut d = device(a);
            d.transfer = mode;
            let mut r = Rig::new(d, FaultPlan::default());
            r.connect();
            let p = raster_plan(&r.device);
            r.start(&p);
            assert_eq!(r.e.state(), State::Running);
            r.until(300, "end of job", |r| r.outcome().is_some());
            assert_eq!(r.outcome(), Some(&JobOutcome::Completed), "{a}");
            assert_eq!(r.e.state(), State::Ready);
            assert!(!r.sim.is_moving() && !r.sim.beam_on() && r.sim.problems().is_empty(), "{a} {:?}", r.sim.problems());
            assert!(r.sim.max_buffer_used() <= r.device.buffer_size);
            if mode == TransferMode::Buffered {
                assert!(r.sim.max_buffer_used() > r.device.buffer_size / 2, "{a}: the buffer is not used");
            } else {
                assert!(r.sim.max_buffer_used() < 60, "{a}: more than one line at a time");
            }
            trace_matches_plan(&r.sim.trace(), &p, 0.01).unwrap_or_else(|e| panic!("{a}: {e}"));
            assert!(r.audited("Completed") && r.e.audit().iter().all(|a| a.detail.starts_with("SIMULATOR")));
        }
    }
}
#[test]
fn completion_waits_for_the_machine_to_stand_still() {
    let mut r = Rig::new(grbl(), FaultPlan::default());
    r.connect();
    let p = plan(&r.device, vec![rapid(1.0, 1.0), cut(1000, 11.0, 1.0)], vec![block(1.0, true)], false);
    r.start(&p);
    let t0 = r.clock.clone();
    r.until(60, "end", |r| {
        assert!(r.outcome().is_none() || !r.sim.is_moving());
        r.outcome().is_some()
    });
    assert!(taglio_device::clock::Clock::elapsed(&t0) > Duration::from_secs(10));
}
#[test]
fn pause_resume_keeps_the_path() {
    for a in ["grbl", "marlin", "smoothieware"] {
        let mut r = Rig::new(device(a), FaultPlan::default());
        r.connect();
        let p = raster_plan(&r.device);
        r.start(&p);
        r.until(60, "half", |r| r.sim.trace().len() > 500);
        r.e.handle(Command::Pause).unwrap();
        assert_eq!(r.e.state(), State::Paused);
        for _ in 0..1000 {
            r.poll();
        }
        assert!(!r.sim.beam_on(), "{a}: beam on while paused");
        let n = r.sim.trace().len();
        for _ in 0..1000 {
            r.poll();
        }
        assert_eq!(n, r.sim.trace().len());
        assert_eq!((r.e.state(), r.outcome()), (State::Paused, None));
        r.e.handle(Command::Resume).unwrap();
        r.until(300, "end", |r| r.outcome().is_some());
        assert_eq!(r.outcome(), Some(&JobOutcome::Completed));
        trace_matches_plan(&r.sim.trace(), &p, 0.01).unwrap_or_else(|e| panic!("{a}: {e}"));
    }
}
#[test]
fn stop_keeps_position_and_is_fast() {
    let mut r = Rig::new(grbl(), FaultPlan::default());
    r.connect();
    let p = raster_plan(&r.device);
    r.start(&p);
    r.until(60, "some", |r| r.sim.trace().len() > 300);
    r.e.handle(Command::Stop).unwrap();
    assert!(!r.sim.beam_on(), "the beam must be off at once");
    assert_eq!(r.outcome(), None);
    r.state(State::Ready);
    assert_eq!(r.outcome(), Some(&JobOutcome::Stopped));
    let n = r.sim.lines_received();
    for _ in 0..500 {
        r.poll();
    }
    assert_eq!(n, r.sim.lines_received(), "nothing may be sent after a stop");
    assert!(!r.sim.is_moving());
    // The next job works.
    let p = raster_plan(&r.device);
    r.start(&p);
    r.until(300, "end", |r| matches!(r.outcome(), Some(JobOutcome::Completed)));
}
#[test]
fn stop_works_while_paused_and_emergency_stop_locks() {
    let mut r = Rig::new(grbl(), FaultPlan::default());
    r.connect();
    let p = raster_plan(&r.device);
    r.start(&p);
    r.until(60, "some", |r| r.sim.trace().len() > 100);
    r.e.handle(Command::Pause).unwrap();
    r.poll();
    r.e.handle(Command::Stop).unwrap();
    r.state(State::Ready);
    r.start(&p);
    r.until(60, "moving", |r| r.sim.beam_on());
    r.e.handle(Command::EmergencyStop).unwrap();
    assert!(!r.sim.is_moving() && !r.sim.beam_on());
    r.state(State::Alarm);
    assert!(r.e.snapshot().needs_reconcile);
    r.e.handle(Command::Reconcile(Reconcile::Status)).unwrap_err();
    r.e.handle(Command::Unlock).unwrap();
    r.state(State::Uncertain);
    r.e.handle(Command::Reconcile(Reconcile::Home)).unwrap();
    r.state(State::Ready);
    assert!(!r.e.snapshot().needs_reconcile);
}
#[test]
fn marlin_stop_needs_the_operator() {
    let mut r = Rig::new(device("marlin"), FaultPlan::default());
    r.connect();
    let p = raster_plan(&r.device);
    r.start(&p);
    r.until(60, "moving", |r| r.sim.beam_on());
    r.e.handle(Command::Stop).unwrap();
    assert!(!r.sim.is_moving() && !r.sim.beam_on());
    r.state(State::Uncertain);
    assert!(matches!(r.e.handle(Command::Reconcile(Reconcile::Status)), Err(SessionError::Unsupported(_))));
    r.e.handle(Command::Reconcile(Reconcile::OperatorConfirm)).unwrap();
    r.state(State::Ready);
}
#[test]
fn alarm_in_a_raster() {
    let mut r = Rig::new(grbl(), FaultPlan { alarm_at: Some(300), ..Default::default() });
    r.connect();
    let p = raster_plan(&r.device);
    r.start(&p);
    r.state(State::Alarm);
    assert!(matches!(r.outcome(), Some(JobOutcome::Failed(m)) if m.contains("ALARM:1")));
    assert!(r.events.iter().any(|e| matches!(e, Event::Alarm { code: Some(1), .. })));
    assert!(!r.sim.beam_on() && r.audited("alarm"));
    let job = r.encode(&p);
    assert!(r.token(&p, &job).unwrap_err().0.iter().any(|f| f.code == "not_ready"));
    r.e.handle(Command::Home).unwrap();
    r.state(State::Ready);
    r.quiet();
    assert!(r.e.snapshot().position.unwrap().homed);
}
#[test]
fn refused_line_stops_the_job() {
    let mut r = Rig::new(grbl(), FaultPlan { error_at: Some(200), ..Default::default() });
    r.connect();
    let p = raster_plan(&r.device);
    r.start(&p);
    r.state(State::Error);
    assert!(matches!(r.outcome(), Some(JobOutcome::Failed(m)) if m.contains("error:20")));
    assert!(!r.sim.is_moving() && !r.sim.beam_on());
    r.e.handle(Command::Reconcile(Reconcile::Status)).unwrap();
    r.state(State::Ready);
}
#[test]
fn disconnect_in_a_raster_is_uncertain() {
    let mut r = Rig::new(grbl(), FaultPlan { disconnect_after: Some(250), ..Default::default() });
    r.connect();
    let p = raster_plan(&r.device);
    r.start(&p);
    r.state(State::Uncertain);
    assert!(matches!(r.outcome(), Some(JobOutcome::Failed(_))));
    assert!(!r.events.iter().any(|e| matches!(e, Event::JobFinished(JobOutcome::Completed))));
    assert!(r.audited("connection was lost") && r.audited("-> Uncertain") && r.audited("Failed"));
    assert!(matches!(r.e.handle(Command::Reconcile(Reconcile::Status)), Err(SessionError::NotConnected)));
    r.e.handle(Command::Connect).unwrap();
    r.state(State::Connecting);
    r.state(State::Uncertain);
    // Nothing resumes and nothing can be started.
    let n = r.sim.trace().len();
    for _ in 0..2000 {
        r.poll();
    }
    assert_eq!((r.e.state(), r.sim.trace().len()), (State::Uncertain, n));
    let job = r.encode(&p);
    assert!(r.token(&p, &job).is_err());
    assert!(matches!(r.e.handle(Command::Jog { delta: [1.0, 0.0, 0.0], speed: 10.0 }), Err(SessionError::WrongState(State::Uncertain))));
    // The link was cut, not the controller: its position is still good.
    r.e.handle(Command::Reconcile(Reconcile::Status)).unwrap();
    r.state(State::Ready);
}
#[test]
fn restart_after_disconnect_needs_more_than_the_status() {
    let mut r = Rig::with(grbl(), FaultPlan { disconnect_after: Some(100), ..Default::default() }, |c| c.reset_on_open = true, |_| {});
    r.connect();
    let p = raster_plan(&r.device);
    r.start(&p);
    r.state(State::Uncertain);
    r.sim.advance(Duration::from_secs(60));
    r.e.handle(Command::Connect).unwrap();
    r.state(State::Connecting);
    r.state(State::Uncertain);
    assert!(r.e.handle(Command::Reconcile(Reconcile::Status)).is_err());
    r.e.handle(Command::Reconcile(Reconcile::OperatorConfirm)).unwrap();
    r.state(State::Ready);
}
#[test]
fn lost_and_garbled_acknowledgements_never_complete() {
    for a in ["grbl", "marlin"] {
        for f in [FaultPlan { drop_ok_at: Some(200), ..Default::default() }, FaultPlan { malformed_at: Some(200), ..Default::default() }] {
            let mut r = Rig::new(device(a), f);
            r.connect();
            let p = raster_plan(&r.device);
            r.start(&p);
            r.until(120, "failure", |r| r.outcome().is_some());
            assert!(matches!(r.outcome(), Some(JobOutcome::Failed(_))), "{a}");
            assert_eq!(r.e.state(), State::Uncertain);
            assert!(!r.sim.beam_on());
            for _ in 0..500 {
                r.poll();
            }
            assert_eq!(r.e.state(), State::Uncertain);
        }
    }
}
#[test]
fn lost_ok_of_the_last_line_is_not_completion() {
    let probe = {
        let mut r = Rig::new(grbl(), FaultPlan::default());
        r.connect();
        let p = plan(&r.device, vec![rapid(1.0, 1.0), cut(1000, 5.0, 1.0)], vec![block(20.0, true)], false);
        r.start(&p);
        r.until(60, "end", |r| r.outcome().is_some());
        r.sim.lines_received()
    };
    let mut r = Rig::new(grbl(), FaultPlan { drop_ok_at: Some(probe), ..Default::default() });
    r.connect();
    let p = plan(&r.device, vec![rapid(1.0, 1.0), cut(1000, 5.0, 1.0)], vec![block(20.0, true)], false);
    r.start(&p);
    r.state(State::Uncertain);
    assert!(matches!(r.outcome(), Some(JobOutcome::Failed(_))));
}
#[test]
fn queries_are_repeated_but_only_queries() {
    // Lines 1 to 3 are $I, $$ and $#.
    let mut r = Rig::new(grbl(), FaultPlan { drop_ok_at: Some(2), ..Default::default() });
    r.connect();
    assert!(r.audited("asking again") && r.e.snapshot().settings.is_some());
}
#[test]
fn long_dwell_is_not_a_lost_answer() {
    let mut r = Rig::new(grbl(), FaultPlan::default());
    r.connect();
    let p = plan(
        &r.device,
        vec![rapid(1.0, 1.0), mv(MoveKind::Dwell { power: 500, millis: 9000.0 }, 1.0, 1.0, 0), cut(1000, 5.0, 1.0)],
        vec![block(20.0, true)],
        false,
    );
    r.start(&p);
    r.until(60, "end", |r| r.outcome().is_some());
    assert_eq!(r.outcome(), Some(&JobOutcome::Completed));
    trace_matches_plan(&r.sim.trace(), &p, 0.01).unwrap();
}
#[test]
fn stale_or_foreign_jobs_are_refused() {
    let mut r = Rig::new(grbl(), FaultPlan::default());
    r.connect();
    let p = raster_plan(&r.device);
    let job = r.encode(&p);
    let s = r.e.snapshot();
    let codes = |req: StartRequest| confirm_start(&req).err().map(|e| e.0.iter().map(|f| f.code).collect::<Vec<_>>()).unwrap_or_default();
    let base =
        |current| StartRequest { job: &job, plan: &p, current_project_hash: current, device: &r.device, session: &s, checklist_done: true };
    assert!(codes(base(PROJECT)).is_empty());
    assert_eq!(codes(base("edited since")), ["stale_plan"]);
    assert_eq!(codes(StartRequest { checklist_done: false, ..base(PROJECT) }), ["checklist"]);
    let mut other = r.device.clone();
    other.width = 300.0;
    assert_eq!(codes(StartRequest { device: &other, ..base(PROJECT) }), ["other_device", "session_device"]);
    let mut broken = job.clone();
    broken.payload[100] ^= 1;
    assert_eq!(codes(StartRequest { job: &broken, ..base(PROJECT) }), ["damaged"]);
    let mut foreign = p.clone();
    foreign.plan_hash = "x".into();
    assert_eq!(codes(StartRequest { plan: &foreign, ..base(PROJECT) }), ["other_plan"]);
    // A token is void once anything happened, and only good for its own job.
    let old = r.token(&p, &job).unwrap();
    r.e.handle(Command::Jog { delta: [5.0, 0.0, 0.0], speed: 50.0 }).unwrap();
    r.quiet();
    assert_eq!(r.e.handle(Command::StartJob(Box::new(job.clone()), old)), Err(SessionError::TokenExpired));
    let q = plan(&r.device, vec![rapid(1.0, 1.0), cut(1, 2.0, 2.0)], vec![block(9.0, true)], false);
    let t = r.token(&p, &job).unwrap();
    let wrong = r.encode(&q);
    assert_eq!(r.e.handle(Command::StartJob(Box::new(wrong), t)), Err(SessionError::TokenExpired));
    let t = r.token(&p, &job).unwrap();
    r.clock.advance(Duration::from_secs(61));
    assert_eq!(r.e.handle(Command::StartJob(Box::new(job), t)), Err(SessionError::TokenExpired));
    assert!(r.sim.trace().iter().all(|m| m.power == 0.0));
}
#[test]
fn controller_settings_are_part_of_the_checks() {
    let mut r = Rig::with(grbl(), FaultPlan::default(), |c| (c.power_scale, c.laser_mode) = (255.0, false), |_| {});
    r.connect();
    let p = raster_plan(&r.device);
    let job = r.encode(&p);
    let e = r.token(&p, &job).unwrap_err();
    assert_eq!(e.0.iter().map(|f| f.code).collect::<Vec<_>>(), ["power_scale", "laser_mode_off"]);
}
#[test]
fn test_fire_is_limited_and_ends_itself() {
    for a in ["grbl", "marlin", "smoothieware"] {
        let mut r = Rig::with(device(a), FaultPlan::default(), |_| {}, |o| (o.test_fire_power, o.test_fire_ms) = (90.0, 60_000.0));
        r.connect();
        let fire = |power, millis| Command::TestFire { power, millis };
        assert_eq!(r.e.handle(fire(20.1, 100.0)), Err(SessionError::Limit { what: "test fire power in percent", max: 20.0 }));
        assert!(matches!(r.e.handle(fire(5.0, 1001.0)), Err(SessionError::Limit { .. })));
        for (p, ms) in [(0.0, 10.0), (-1.0, 10.0), (f64::NAN, 10.0), (5.0, f64::NAN), (5.0, 0.0)] {
            assert_eq!(r.e.handle(fire(p, ms)), Err(SessionError::Invalid("the power or duration")));
        }
        assert!(r.sim.trace().is_empty() && !r.sim.beam_on());
        r.e.handle(fire(10.0, 500.0)).unwrap();
        r.until(5, "beam", |r| r.sim.beam_on());
        r.quiet();
        assert!(!r.sim.beam_on());
        let t = r.sim.trace();
        assert_eq!((t.len(), t[0].dwell_ms), (1, Some(500.0)), "{a}");
        assert!((t[0].power - 10.0).abs() < 0.3);
        // Even if this program dies right after sending, the controller ends the pulse.
        r.e.handle(fire(10.0, 500.0)).unwrap();
        r.until(5, "beam", |r| r.sim.beam_on());
        r.sim.advance(Duration::from_secs(5));
        assert!(!r.sim.beam_on() && r.sim.idle_beam_time() < Duration::from_millis(20), "{a}");
    }
}
#[test]
fn pointer_needs_the_capability_and_low_power() {
    let mut r = Rig::new(device("grbl"), FaultPlan::default());
    r.connect();
    assert_eq!(r.e.handle(Command::PointerOn { power: 1.0 }), Err(SessionError::Unsupported("a pointer")));
    let mut r = Rig::with(grbl(), FaultPlan::default(), |_| {}, |o| o.pointer_timeout = Duration::from_secs(5));
    r.connect();
    assert!(matches!(r.e.handle(Command::PointerOn { power: 2.5 }), Err(SessionError::Limit { .. })));
    r.e.handle(Command::PointerOn { power: 1.0 }).unwrap();
    r.until(5, "pointer", |r| r.sim.beam_on());
    assert_eq!(r.e.handle(Command::Jog { delta: [1.0, 0.0, 0.0], speed: 1.0 }), Err(SessionError::Busy(Activity::Pointer)));
    r.until(10, "automatic off", |r| !r.sim.beam_on());
    r.quiet();
    r.e.handle(Command::PointerOn { power: 1.0 }).unwrap();
    r.until(5, "pointer", |r| r.sim.beam_on());
    r.e.handle(Command::PointerOff).unwrap();
    r.quiet();
    assert!(!r.sim.beam_on());
}
#[test]
fn frame_is_dark_and_bounded() {
    for a in ["grbl", "marlin", "smoothieware"] {
        let mut r = Rig::new(device(a), FaultPlan::default());
        r.connect();
        let f = |pts: &[(f64, f64)], origin| {
            Command::Frame(FrameRequest { points: pts.iter().map(|p| Point::new(p.0, p.1)).collect(), origin, speed: 100.0, repeats: 2 })
        };
        let hull = [(10.0, 10.0), (60.0, 10.0), (35.0, 50.0)];
        assert_eq!(r.e.handle(f(&[(1.0, 1.0), (500.0, 1.0)], JobOrigin::Machine)), Err(SessionError::OutOfBounds));
        assert_eq!(r.e.handle(f(&hull, JobOrigin::UserOrigin)), Err(SessionError::NoOrigin));
        r.e.handle(f(&hull, JobOrigin::Machine)).unwrap();
        r.quiet();
        let t = r.sim.trace();
        assert_eq!(t.len(), 7, "{a}");
        assert!(t.iter().all(|m| m.power == 0.0 && m.rapid));
        assert_eq!(t[2].to, Point::new(35.0, 50.0));
        // Relative to a stored origin.
        r.e.handle(Command::GoTo { x: 100.0, y: 100.0, speed: 100.0 }).unwrap();
        r.quiet();
        r.until(3, "position", |r| r.e.snapshot().position.is_some_and(|p| p.machine[0] == 100.0));
        r.e.handle(Command::SetUserOrigin).unwrap();
        r.quiet();
        r.e.handle(f(&hull, JobOrigin::UserOrigin)).unwrap();
        r.quiet();
        assert_eq!(r.sim.trace()[8].to, Point::new(110.0, 110.0), "{a}\n{}", r.sim.log());
        r.e.handle(Command::GoToOrigin { user: true }).unwrap();
        r.quiet();
        assert_eq!(r.sim.position()[..2], [100.0, 100.0]);
        r.e.handle(Command::GoToOrigin { user: false }).unwrap();
        r.quiet();
        assert_eq!(r.sim.position()[..2], [0.0, 0.0], "{a}");
        r.e.handle(Command::ClearUserOrigin).unwrap();
        r.quiet();
        r.e.handle(Command::GoTo { x: 7.0, y: 8.0, speed: 100.0 }).unwrap();
        r.quiet();
        assert_eq!(r.sim.position()[..2], [7.0, 8.0], "{a}");
        assert!(!r.e.snapshot().origin_shifted);
    }
}
#[test]
fn jobs_from_user_origin_and_current_position() {
    for a in ["grbl", "marlin"] {
        for origin in [JobOrigin::UserOrigin, JobOrigin::CurrentPosition] {
            let mut r = Rig::new(device(a), FaultPlan::default());
            r.connect();
            let p = plan(&r.device, vec![rapid(1.0, 1.0), cut(1000, 5.0, 1.0)], vec![block(20.0, true)], true);
            let job = encode(
                &p,
                &r.device,
                &ProfileSet::builtin(),
                &taglio_device::gcode::EncodeOptions { origin: Some(origin), ..Default::default() },
            )
            .unwrap();
            if origin == JobOrigin::UserOrigin {
                assert_eq!(r.token(&p, &job).unwrap_err().0[0].code, "no_origin");
            }
            r.e.handle(Command::GoTo { x: 398.0, y: 50.0, speed: 100.0 }).unwrap();
            r.quiet();
            r.until(3, "position", |r| r.e.snapshot().position.is_some_and(|p| p.machine[0] == 398.0));
            if origin == JobOrigin::UserOrigin {
                r.e.handle(Command::SetUserOrigin).unwrap();
                r.quiet();
            }
            assert_eq!(r.token(&p, &job).unwrap_err().0[0].code, "out_of_bounds");
            r.e.handle(Command::GoTo { x: 200.0, y: 50.0, speed: 100.0 }).unwrap();
            r.quiet();
            r.until(3, "position", |r| r.e.snapshot().position.is_some_and(|p| p.machine[0] == 200.0));
            if origin == JobOrigin::UserOrigin {
                r.e.handle(Command::SetUserOrigin).unwrap();
                r.quiet();
            }
            let t = r.token(&p, &job).unwrap();
            r.e.handle(Command::StartJob(Box::new(job), t)).unwrap();
            r.until(60, "end", |r| r.outcome().is_some());
            assert_eq!(r.sim.position()[..2], [205.0, 51.0], "{a} {origin:?}");
            r.until(3, "position", |r| r.e.snapshot().position.is_some_and(|p| (p.machine[0] - 205.0).abs() < 0.01));
            // Machine coordinates after G92 are only safe once the shift is gone.
            let q = plan(&r.device, vec![rapid(1.0, 1.0), cut(1000, 5.0, 1.0)], vec![block(20.0, true)], false);
            let j = r.encode(&q);
            assert_eq!(r.token(&q, &j).is_err(), a == "marlin" && origin == JobOrigin::UserOrigin);
        }
    }
}
#[test]
fn jogging() {
    let mut r = Rig::new(grbl(), FaultPlan::default());
    r.connect();
    for d in [[f64::NAN, 0.0, 0.0], [0.0; 3], [401.0, 0.0, 0.0]] {
        assert!(matches!(r.e.handle(Command::Jog { delta: d, speed: 10.0 }), Err(SessionError::Invalid(_))));
    }
    r.e.handle(Command::Home).unwrap();
    r.quiet();
    r.until(3, "homed", |r| r.e.snapshot().position.is_some_and(|p| p.homed));
    assert_eq!(r.e.handle(Command::Jog { delta: [-1.0, 0.0, 0.0], speed: 10.0 }), Err(SessionError::OutOfBounds));
    // Released button.
    r.e.handle(Command::JogStart { direction: [2.0, 0.0], speed: 20.0 }).unwrap();
    for _ in 0..100 {
        r.poll();
    }
    r.e.handle(Command::JogCancel).unwrap();
    r.quiet();
    let x = r.sim.position()[0];
    assert!((8.0..13.0).contains(&x), "{x}");
    // Lost button: stops by itself.
    r.e.handle(Command::JogStart { direction: [0.0, 1.0], speed: 20.0 }).unwrap();
    r.quiet();
    assert!((15.0..30.0).contains(&r.sim.position()[1]), "{:?}", r.sim.position());
    // Kept alive up to the edge.
    r.e.handle(Command::JogStart { direction: [1.0, 0.0], speed: 200.0 }).unwrap();
    for _ in 0..2000 {
        if r.e.snapshot().activity.is_some() {
            let _ = r.e.handle(Command::JogStart { direction: [1.0, 0.0], speed: 200.0 });
        }
        r.poll();
    }
    r.quiet();
    assert!(r.sim.position()[0] <= 400.0 && r.sim.position()[0] > 250.0 && r.e.state() == State::Ready, "{:?}", r.sim.position());
    assert!(r.sim.problems().is_empty());
}
#[test]
fn console_and_macros_are_guarded() {
    let mut d = grbl();
    d.macros = vec![
        Macro { name: "park".into(), body: "G0 X5 Y6\nG91\nG55".into() },
        Macro { name: "burn".into(), body: "G0 X50\nM3 S100".into() },
    ];
    let mut r = Rig::new(d, FaultPlan::default());
    r.connect();
    for l in ["M3 S100", "G1 X5 S10", "$N0=M3S5", "G92 X0", "G0 X1\nM3 S5", "G0 X1 ~", "bogus\u{18}", "what is this"] {
        assert!(matches!(r.e.handle(Command::Console(l.into())), Err(SessionError::ConsoleBlocked { .. })), "{l}");
    }
    assert!(matches!(r.e.handle(Command::Macro("burn".into())), Err(SessionError::ConsoleBlocked { .. })));
    assert_eq!(r.e.handle(Command::Macro("none".into())), Err(SessionError::NoMacro("none".into())));
    r.e.handle(Command::Macro("park".into())).unwrap();
    r.quiet();
    assert_eq!(r.sim.position()[..2], [5.0, 6.0]);
    // The macro's G91 and G55 are undone.
    r.e.handle(Command::GoTo { x: 1.0, y: 1.0, speed: 50.0 }).unwrap();
    r.quiet();
    r.e.handle(Command::Console("$G".into())).unwrap();
    r.quiet();
    assert!(r.events.iter().any(|e| matches!(e, Event::Response(l) if l.contains("G54 G17 G21 G90"))));
    let p = raster_plan(&r.device);
    let before = r.sim.trace().len();
    r.start(&p);
    for l in ["G0 X1", "M3 S1", "M5", "$$", "$H", "$X"] {
        assert!(matches!(r.e.handle(Command::Console(l.into())), Err(SessionError::ConsoleBlocked { .. })), "{l}");
    }
    r.e.handle(Command::Console("$G".into())).unwrap();
    assert_eq!(r.e.handle(Command::TestFire { power: 1.0, millis: 1.0 }), Err(SessionError::WrongState(State::Running)));
    r.until(300, "end", |r| r.outcome().is_some());
    assert_eq!(r.outcome(), Some(&JobOutcome::Completed));
    trace_matches_plan(&r.sim.trace()[before..], &p, 0.01).unwrap();
}
#[test]
fn settings_backup_and_restore() {
    let mut r = Rig::new(grbl(), FaultPlan::default());
    r.connect();
    let backup = r.e.snapshot().settings.unwrap();
    assert_eq!((backup.number(30), backup.number(32), backup.simulator), (Some(1000.0), Some(1.0), true));
    assert_eq!(MachineSettings::import(&backup.export()), Ok(backup.clone()));
    assert!(backup.values.keys().all(|k| setting_info(*k).is_some()));
    r.e.handle(Command::Console("$30=255".into())).unwrap();
    r.quiet();
    let now = r.e.snapshot().settings.unwrap();
    assert_eq!(
        now.diff(&backup),
        [SettingChange { id: 30, name: "Maximum spindle speed (power at 100 %)".into(), from: Some("255".into()), to: "1000".into() }]
    );
    let mut other = backup.clone();
    other.controller = "1.1f".into();
    assert!(matches!(r.e.handle(Command::RestoreSettings(other)), Err(SessionError::Settings(SettingsError::OtherController { .. }))));
    let mut bad = backup.clone();
    bad.values.insert(32, "1\nM3S1000".into());
    assert!(matches!(r.e.handle(Command::RestoreSettings(bad)), Err(SessionError::Settings(SettingsError::Value { id: 32, .. }))));
    r.e.handle(Command::RestoreSettings(backup.clone())).unwrap();
    r.quiet();
    assert_eq!(r.e.snapshot().settings.unwrap().values, backup.values);
    assert!(r.events.contains(&Event::SettingsRestored(1)));
}
#[test]
fn files_on_the_controller() {
    let mut r = Rig::new(device("simulator"), FaultPlan::default());
    r.connect();
    let p = raster_plan(&r.device);
    let job = r.encode(&p);
    let up = |name: &str| Command::Upload { name: name.into(), job: Box::new(job.clone()) };
    assert!(matches!(r.e.handle(up("../x")), Err(SessionError::File(_))));
    r.e.handle(up("a.gcode")).unwrap();
    r.e.handle(Command::ListFiles).unwrap();
    r.poll();
    assert!(r.events.iter().any(|e| matches!(e, Event::Files(f) if f.len() == 1 && f[0].sha256.as_ref() == Some(&job.sha256))));
    let t = r.token(&p, &job).unwrap();
    assert!(r.e.handle(Command::RunFile { name: "b".into(), job: Box::new(job.clone()), token: t }).is_err());
    let t = r.token(&p, &job).unwrap();
    r.e.handle(Command::RunFile { name: "a.gcode".into(), job: Box::new(job.clone()), token: t }).unwrap();
    assert_eq!(r.e.state(), State::Running);
    r.until(300, "end", |r| r.outcome().is_some());
    assert_eq!(r.outcome(), Some(&JobOutcome::Completed));
    trace_matches_plan(&r.sim.trace(), &p, 0.01).unwrap();
    r.e.handle(Command::DownloadFile("a.gcode".into())).unwrap();
    r.poll();
    assert!(r.events.iter().any(|e| matches!(e, Event::FileData { data, .. } if *data == job.payload)));
    r.e.handle(Command::DeleteFile("a.gcode".into())).unwrap();
    assert!(r.e.handle(Command::DeleteFile("a.gcode".into())).is_err());
}
/// A connected Marlin board with the raster job on its card as JOB.GCO.
fn with_card() -> (Rig, ToolpathPlan, ControllerJob) {
    let mut r = Rig::new(device("marlin"), FaultPlan::default());
    r.connect();
    r.quiet();
    let p = raster_plan(&r.device);
    let job = r.encode(&p);
    r.e.handle(Command::Upload { name: "job".into(), job: Box::new(job.clone()) }).unwrap();
    r.until(600, "upload", |r| r.e.snapshot().activity.is_none());
    (r, p, job)
}
fn run_card(r: &mut Rig, p: &ToolpathPlan, job: &ControllerJob) -> Result<(), SessionError> {
    let t = r.token(p, job).unwrap();
    r.e.handle(Command::RunFile { name: "JOB.GCO".into(), job: Box::new(job.clone()), token: t })
}
#[test]
fn marlin_runs_a_job_from_the_card() {
    let (mut r, p, job) = with_card();
    assert!(r.sim.trace().is_empty(), "nothing may move while the file is written");
    assert!(r.events.iter().any(|e| matches!(e, Event::Files(f) if f.len() == 1 && f[0].sha256.as_ref() == Some(&job.sha256))));
    run_card(&mut r, &p, &job).unwrap();
    r.state(State::Running);
    assert!(r.e.handle(Command::Pause).is_err());
    r.until(600, "end", |r| r.outcome().is_some());
    assert_eq!(r.outcome(), Some(&JobOutcome::Completed));
    assert!(!r.sim.is_moving() && !r.sim.beam_on());
    trace_matches_plan(&r.sim.trace(), &p, 0.01).unwrap();
    assert!(r.events.iter().any(|e| matches!(e, Event::Progress(p) if p.from_file && p.fraction > 0.1 && p.fraction < 0.95)));
    r.e.handle(Command::DeleteFile("JOB.GCO".into())).unwrap();
    r.until(60, "delete", |r| r.e.snapshot().activity.is_none());
    assert!(matches!(r.events.iter().rev().find(|e| matches!(e, Event::Files(_))), Some(Event::Files(f)) if f.is_empty()));
    assert!(run_card(&mut r, &p, &job).is_err());
}
#[test]
fn a_card_job_stops_and_a_changed_file_never_starts() {
    let (mut r, p, job) = with_card();
    run_card(&mut r, &p, &job).unwrap();
    r.until(60, "half", |r| r.sim.trace().len() > 300);
    r.e.handle(Command::Stop).unwrap();
    for _ in 0..50 {
        r.poll();
    }
    assert_eq!((r.e.state(), r.outcome()), (State::Uncertain, Some(&JobOutcome::Stopped)));
    let n = r.sim.trace().len();
    r.sim.advance(Duration::from_secs(20));
    assert!(!r.sim.beam_on() && !r.sim.is_moving() && r.sim.trace().len() == n);
    r.e.handle(Command::Reconcile(Reconcile::OperatorConfirm)).unwrap();
    r.state(State::Ready);
    r.quiet();
    r.sim.tamper("JOB.GCO", Some(b"M3 S255\r\n".to_vec()));
    let trace = r.sim.trace().len();
    run_card(&mut r, &p, &job).unwrap();
    r.until(60, "refusal", |r| r.e.snapshot().activity.is_none());
    for _ in 0..50 {
        r.poll();
    }
    assert!(r.e.state() == State::Ready && r.sim.trace().len() == trace);
}
#[test]
fn a_lost_connection_leaves_the_card_job_stoppable() {
    let (mut r, p, job) = with_card();
    run_card(&mut r, &p, &job).unwrap();
    r.until(60, "some", |r| r.sim.trace().len() > 100);
    r.sim.set_faults(FaultPlan { disconnect_after: Some(r.sim.lines_received() + 1), ..Default::default() });
    r.state(State::Uncertain);
    r.sim.set_faults(FaultPlan::default());
    r.e.handle(Command::Connect).unwrap();
    r.until(60, "connection", |r| r.e.is_open() && r.e.state() == State::Uncertain);
    assert_eq!(r.e.handle(Command::Reconcile(Reconcile::OperatorConfirm)), Err(SessionError::CardRunning));
    assert!(r.sim.is_moving());
    r.e.handle(Command::Stop).unwrap();
    for _ in 0..50 {
        r.poll();
    }
    assert!(!r.sim.is_moving() && !r.sim.beam_on());
    r.e.handle(Command::Reconcile(Reconcile::OperatorConfirm)).unwrap();
    r.state(State::Ready);
}
#[test]
fn nothing_is_executed_if_the_card_does_not_open() {
    let mut r = Rig::new(device("marlin"), FaultPlan::default());
    r.connect();
    r.quiet();
    let p = raster_plan(&r.device);
    let job = r.encode(&p);
    let up = |name: &str| Command::Upload { name: name.into(), job: Box::new(job.clone()) };
    for bad in ["../x", "much-too-long", "a b", "x.txt", ""] {
        assert!(matches!(r.e.handle(up(bad)), Err(SessionError::File(_))), "{bad}");
    }
    // The board refuses the command that opens the file.
    r.sim.set_faults(FaultPlan { error_at: Some(r.sim.lines_received() + 2), ..Default::default() });
    r.e.handle(up("job")).unwrap();
    r.until(60, "refusal", |r| r.e.snapshot().activity.is_none());
    for _ in 0..200 {
        r.poll();
    }
    assert!(r.sim.trace().is_empty() && r.e.state() == State::Ready);
    // Stopping while the file is written closes it and leaves the machine usable.
    r.e.handle(up("job")).unwrap();
    for _ in 0..200 {
        r.poll();
    }
    assert!(r.e.snapshot().transfer.is_some_and(|t| t.0 == "JOB.GCO" && t.1 > 0.0 && t.1 < 1.0));
    r.e.handle(Command::Stop).unwrap();
    r.quiet();
    assert_eq!(r.e.state(), State::Ready);
    assert!(r.sim.trace().is_empty());
    assert!(run_card(&mut r, &p, &job).is_err());
}
#[test]
fn locked_controller_and_silent_device() {
    let mut r = Rig::with(grbl(), FaultPlan::default(), |c| c.locked = true, |_| {});
    r.e.handle(Command::Connect).unwrap();
    r.state(State::Alarm);
    assert!(r.e.handle(Command::Jog { delta: [1.0, 0.0, 0.0], speed: 1.0 }).is_err());
    r.e.handle(Command::Unlock).unwrap();
    r.state(State::Ready);
    // A GRBL session on a controller that only speaks Marlin gets no status.
    let mut r = Rig::with(grbl(), FaultPlan::default(), |c| c.dialect = SimDialect::Marlin, |_| {});
    r.e.handle(Command::Connect).unwrap();
    r.state(State::Disconnected);
    assert!(r.events.iter().any(|e| matches!(e, Event::Warning(w) if w.contains("does not answer"))));
}
#[test]
fn connecting_and_idling_moves_nothing() {
    for a in ["grbl", "marlin", "smoothieware", "custom-gcode"] {
        let mut d = device(a);
        // Belongs to a controller that is shared by all.
        d.home_on_connect = false;
        let mut r = Rig::new(d, FaultPlan::default());
        r.connect();
        for _ in 0..4000 {
            r.poll();
        }
        assert!(r.sim.trace().is_empty() && !r.sim.log().contains("M3") && r.e.state() == State::Ready, "{a}");
        r.e.handle(Command::Disconnect).unwrap();
        assert_eq!(r.e.state(), State::Disconnected);
    }
}
#[test]
fn session_thread_with_test_device() {
    let d = new_profile("fake").unwrap();
    let a = adapter("fake").unwrap();
    let set = ProfileSet::builtin();
    let (s, rx) = a.session(&d, &set, SessionOptions::default(), Arc::new(SystemClock::new())).unwrap();
    s.connect().unwrap();
    wait(&s, State::Ready);
    s.jog([5.0, 0.0, 0.0], 10.0).unwrap();
    while s.snapshot().activity.is_some() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let p = plan(&d, vec![rapid(1.0, 1.0), cut(1000, 5.0, 2.0)], vec![block(20.0, true)], false);
    let job = a.encode(&p, &d, &set, &Default::default()).unwrap();
    run(&s, &p, &d, job);
    let e = finish(&rx);
    assert_eq!(e, JobOutcome::Completed);
    let x = s.snapshot().position.unwrap().machine;
    assert_eq!(x[..2], [5.0, 2.0]);
    assert!(s.audit().unwrap().iter().all(|a| a.detail.starts_with("SIMULATOR")));
}
fn wait(s: &Session, want: State) {
    for _ in 0..4000 {
        if s.state() == want {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("still {:?}: {:#?}", s.state(), s.audit());
}
fn run(s: &Session, p: &ToolpathPlan, d: &taglio_device::document::device::DeviceProfile, job: ControllerJob) {
    let snap = s.snapshot();
    let t =
        confirm_start(&StartRequest { job: &job, plan: p, current_project_hash: PROJECT, device: d, session: &snap, checklist_done: true })
            .unwrap();
    s.start_job(job, t).unwrap();
}
fn finish(rx: &std::sync::mpsc::Receiver<Event>) -> JobOutcome {
    loop {
        if let Event::JobFinished(o) = rx.recv_timeout(Duration::from_secs(30)).unwrap() {
            return o;
        }
    }
}
#[test]
fn tcp_session_against_the_server() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let mut d = grbl();
    d.connection = Connection::Tcp { host: "127.0.0.1".into(), port };
    d.limits.rapid_speed = 2000.0;
    let sim = Simulator::new_real_time(SimConfig::for_device(&d, SimDialect::Grbl), FaultPlan::default());
    let stop = Arc::new(AtomicBool::new(false));
    let server = std::thread::spawn({
        let (sim, stop) = (sim.clone(), stop.clone());
        move || serve(l, sim, &stop)
    });
    let set = ProfileSet::builtin();
    let (s, rx) = session(&d, &set, SessionOptions { banner_wait: Duration::from_millis(100), ..Default::default() }).unwrap();
    s.connect().unwrap();
    wait(&s, State::Ready);
    let moves = (0..40)
        .flat_map(|i| {
            [rapid(1.0, i as f64), mv(MoveKind::Raster { powers: (0..20).map(|c| (c * 500) as u16).collect() }, 41.0, i as f64, 0)]
        })
        .collect();
    let p = plan(&d, moves, vec![block(2000.0, true)], false);
    run(&s, &p, &d, encode(&p, &d, &set, &Default::default()).unwrap());
    assert_eq!(finish(&rx), JobOutcome::Completed);
    trace_matches_plan(&sim.trace(), &p, 0.01).unwrap();
    assert!(sim.problems().is_empty());
    wait(&s, State::Ready);
    // Ending the session while a job runs stops the machine.
    let slow = plan(&d, vec![rapid(1.0, 1.0), cut(1000, 300.0, 1.0)], vec![block(5.0, true)], false);
    run(&s, &slow, &d, encode(&slow, &d, &set, &Default::default()).unwrap());
    while !sim.beam_on() {
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(s);
    std::thread::sleep(Duration::from_millis(100));
    assert!(!sim.beam_on() && !sim.is_moving());
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap().unwrap();
}
/// The real serial driver against a pseudo-terminal with the simulated machine at its other end.
/// Not on macOS, whose pseudo-terminals fail when a speed is set.
#[cfg(target_os = "linux")]
#[test]
fn serial_session_over_a_pseudo_terminal() {
    use serialport::SerialPort;
    let (mut far, near) = serialport::TTYPort::pair().unwrap();
    far.set_timeout(Duration::from_millis(1)).unwrap();
    let mut d = grbl();
    let port = near.name().unwrap();
    d.connection = Connection::Serial { port, baud: 115_200, dtr: false, flow_control: false };
    d.limits.rapid_speed = 2000.0;
    // Kept open as a plain file without a lock, so that the terminal survives until the session has opened it.
    let mut near = near;
    near.set_exclusive(false).unwrap();
    let _kept = std::fs::File::open(near.name().unwrap()).unwrap();
    drop(near);
    let sim = Simulator::new_real_time(SimConfig::for_device(&d, SimDialect::Grbl), FaultPlan::default());
    let stop = Arc::new(AtomicBool::new(false));
    let machine = std::thread::spawn({
        let (mut sim, stop) = (sim.clone(), stop.clone());
        move || {
            use taglio_device::transport::Transport;
            sim.open().unwrap();
            attend(&mut far, sim, &stop)
        }
    });
    let set = ProfileSet::builtin();
    let (s, rx) = session(&d, &set, SessionOptions { banner_wait: Duration::from_millis(100), ..Default::default() }).unwrap();
    s.connect().unwrap();
    wait(&s, State::Ready);
    let moves = (0..20)
        .flat_map(|i| {
            [rapid(1.0, i as f64), mv(MoveKind::Raster { powers: (0..20).map(|c| (c * 500) as u16).collect() }, 41.0, i as f64, 0)]
        })
        .collect();
    let p = plan(&d, moves, vec![block(2000.0, true)], false);
    run(&s, &p, &d, encode(&p, &d, &set, &Default::default()).unwrap());
    assert_eq!(finish(&rx), JobOutcome::Completed);
    trace_matches_plan(&sim.trace(), &p, 0.01).unwrap();
    assert!(sim.problems().is_empty());
    drop(s);
    stop.store(true, Ordering::SeqCst);
    machine.join().unwrap();
}
#[test]
fn registry_is_honest() {
    let all = registry();
    let ids: Vec<_> = all.iter().map(|a| a.descriptor().id.clone()).collect();
    for id in [
        "grbl",
        "grbl-m3",
        "marlin",
        "smoothieware",
        "linuxcnc",
        "custom-gcode",
        "simulator",
        "offline",
        "fake",
        "ruida",
        "trocen",
        "topwisdom",
        "jcz-ezcad",
        "bsl-galvo",
        "xtool",
        "emblaser",
        "fabkit",
        "cubiio",
        "cancam",
        "ilaser",
        "gerbil-stm",
    ] {
        assert!(ids.contains(&id.to_string()), "{id}");
    }
    let set = ProfileSet::builtin();
    for a in &all {
        let d = a.descriptor();
        assert!(d.support.values().all(|s| *s != SupportLevel::HardwareVerified));
        let mut p = taglio_device::document::device::DeviceProfile { adapter: d.id.clone(), ..Default::default() };
        if d.is_supported() {
            p = a.new_profile().unwrap();
            assert!(p.connection == Connection::Offline || d.id == "simulator");
            check_profile(&p).unwrap();
            assert!(!p.home_on_connect);
            continue;
        }
        p.connection = Connection::Tcp { host: "127.0.0.1".into(), port: 9 };
        let q = plan(&p, vec![rapid(1.0, 1.0)], vec![block(1.0, true)], false);
        assert!(matches!(encode(&q, &p, &set, &Default::default()), Err(AdapterError::Unsupported { .. })), "{}", d.id);
        assert!(matches!(session(&p, &set, SessionOptions::default()), Err(AdapterError::Unsupported { .. })), "{}", d.id);
    }
    let mut lc = new_profile("linuxcnc").unwrap();
    lc.connection = Connection::Tcp { host: "127.0.0.1".into(), port: 9 };
    assert!(matches!(session(&lc, &set, SessionOptions::default()), Err(AdapterError::Unsupported { .. })));
    assert!(matches!(session(&new_profile("grbl").unwrap(), &set, SessionOptions::default()), Err(AdapterError::Connection { .. })));
    let m = support_matrix_markdown();
    assert!(m.contains("| Ruida (`ruida`) |") && m.contains("GRBL 1.1") && !m.contains("| hardware |"));
}
#[test]
fn device_profiles_round_trip() {
    let mut d = grbl();
    d.connection = Connection::Serial { port: "COM9".into(), baud: 115200, dtr: true, flow_control: false };
    d.home_on_connect = true;
    d.capabilities.remove(&Capability::Jog);
    let text = export_profile(&d).unwrap();
    let i = import_profile(&text).unwrap();
    assert_eq!((i.connection.clone(), i.home_on_connect, i.capabilities.clone()), (Connection::Offline, false, d.capabilities.clone()));
    assert_ne!(i.id, d.id);
    assert!(import_profile(&text.replace("\"version\": 1", "\"version\": 2")).is_err());
    assert!(import_profile(&text.replace("\"grbl\"", "\"acme\"")).is_err());
    assert!(import_profile("{}").is_err());
}
#[test]
fn identifying_moves_nothing() {
    for (dialect, id) in [(SimDialect::Grbl, "grbl"), (SimDialect::Marlin, "marlin"), (SimDialect::Smoothie, "smoothieware")] {
        let mut s = Simulator::new_virtual(SimConfig { dialect, ..Default::default() }, FaultPlan::default(), Default::default());
        assert_eq!(identify(&mut s, Duration::from_secs(2)).unwrap().unwrap().0, id);
        // Without a start-up message the status request finds GRBL.
        if id == "grbl" {
            assert_eq!(identify(&mut s, Duration::from_secs(2)).unwrap().unwrap().0, id);
        }
        assert!(s.trace().is_empty() && s.lines_received() == 0);
    }
}
