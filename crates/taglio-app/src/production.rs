//! Repeated jobs with triggers, feeder and crash-safe journal, and the game controller for jogging.
use crate::app::{App, Level};
use crate::i18n::tr;
use crate::theme;
use eframe::egui::{self, Ui};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use taglio_device::gcode::EncodeOptions;
use taglio_device::session::{Command, JobOutcome, StartRequest, State, confirm_start};
use taglio_document::plan::{ControllerJob, ToolpathPlan};
use taglio_document::{Axis, Project, VariableSources};
use taglio_production::batch::Prompt;
use taglio_production::feeder::FeedMove;
use taglio_production::jog::PadAction;
use taglio_production::{Action, BatchRunner, BatchState, Event, FeederLimits, JogIntent, JogMapping, PadState};

#[derive(Default)]
pub struct Production {
    run: Option<BatchRunner>,
    base: VariableSources,
    prompt: Option<Prompt>,
    item: Option<(u32, u32)>,
    waiting: Option<Instant>,
    feeding: Option<Instant>,
    watch: Option<u8>,
    turning: Option<(Instant, [f64; 3], f64)>,
    pad: Pad,
    pub mapping: JogMapping,
}
impl Production {
    pub fn active(&self) -> bool {
        self.run.as_ref().is_some_and(|r| !matches!(r.state(), BatchState::Idle | BatchState::Done | BatchState::Cancelled))
    }
}
fn journal(a: &App) -> PathBuf {
    a.dirs.data.join("batch.json")
}
fn send(a: &mut App, e: Event) {
    let Some(mut run) = a.production.run.take() else { return };
    let r = run.handle(e);
    let state = run.state();
    // The journal must be on disk before anything moves.
    let saved = run.to_json().map_err(|e| e.to_string()).and_then(|j| {
        taglio_library::store::write_atomic(&journal(a), j.as_bytes(), taglio_library::store::Previous::Keep).map_err(|e| e.to_string())
    });
    a.production.run = Some(run);
    let Some(actions) = a.report(r) else { return };
    if let Err(e) = saved {
        crate::machine::command(a, Command::Stop);
        a.production.run = None;
        return a.error(format!("{}: {e}", tr("batch-save-failed", "The state of the run could not be saved, so it was stopped")));
    }
    for x in actions {
        act(a, x);
    }
    if matches!(state, BatchState::Done | BatchState::Cancelled) {
        a.production.item = None;
        a.production.waiting = None;
        a.production.feeding = None;
    }
}
fn act(a: &mut App, x: Action) {
    match x {
        Action::StartItem { index, serial_offset } => {
            a.production.item = Some((index, serial_offset));
            item(a, index, serial_offset);
        }
        Action::PauseItem => {
            crate::machine::command(a, Command::Pause);
        }
        Action::ResumeItem => {
            crate::machine::command(a, Command::Resume);
        }
        Action::Stop => {
            crate::machine::command(a, Command::Stop);
        }
        Action::Feed { movement, .. } => feed(a, &movement),
        Action::Wait { millis } => {
            a.production.waiting = Some(Instant::now() + Duration::from_secs_f64((millis / 1000.0).clamp(0.0, 600.0)))
        }
        Action::WatchInput { number } => a.production.watch = Some(number),
        Action::PromptOperator(p) => a.production.prompt = Some(p),
        Action::WriteCounter { value } => {
            a.edit("Counter", |p, _| {
                p.repeat.counter = value;
                Ok(())
            });
        }
        Action::Finished { completed, skipped } => {
            let sim = a.machine.is_simulator();
            if a.editor.project().variables.auto_advance && !sim {
                let v = serial(&a.production.base, a.editor.project().repeat.counter);
                a.edit("Advance serial numbers", |p, _| {
                    p.variables = v;
                    Ok(())
                });
            }
            let label = if sim { format!("{}: ", taglio_device::SIMULATOR_LABEL) } else { String::new() };
            a.info(format!(
                "{label}{} {completed}, {} {skipped}",
                tr("batch-done", "Run finished. Parts:"),
                tr("batch-skipped", "skipped:")
            ));
        }
    }
}
/// Serial number state for part `offset`, counted from the start value.
pub fn serial(base: &VariableSources, offset: u32) -> VariableSources {
    taglio_text::variables::advance(&VariableSources { current: base.start, ..base.clone() }, offset)
}
fn variant(a: &App, offset: u32) -> Project {
    let mut p = (**a.editor.project()).clone();
    if p.variables.auto_advance {
        p.variables = serial(&a.production.base, offset);
    }
    p
}
fn item(a: &mut App, index: u32, offset: u32) {
    let p = variant(a, offset);
    let hash = p.plan_hash();
    let (sel, dev, text, now, set) = (a.editor.selection().clone(), a.device(), a.text.clone(), a.now(), crate::machine::profiles(a));
    let origin = a.machine.origin_for(p.job.start);
    a.spawn(&format!("{} {}", tr("batch-part", "Part"), index + 1), "plan", move |rep| {
        let r = (|| {
            let plan = crate::app::make_plan(&p, &sel, &dev, &text, &now, origin, &mut |s, f| rep.tick(s, f))?;
            if let Some(d) = plan.diagnostics.iter().find(|d| d.severity == taglio_document::plan::Severity::Error) {
                return Err(crate::messages::localize(&d.message));
            }
            let o = EncodeOptions { origin: Some(crate::machine::origin_of(p.job.start)), arc_tolerance: p.optimization.curve_tolerance };
            let job = taglio_device::adapters::encode(&plan, &dev, &set, &o).map_err(|e| e.to_string())?;
            Ok((plan, job))
        })();
        Box::new(move |a| {
            // Cancelled or replaced while planning.
            if a.production.item != Some((index, offset)) || !a.production.active() {
                return;
            }
            if a.production.run.as_ref().is_some_and(|r| r.state() == BatchState::Paused) {
                return send(a, Event::Fault(tr("batch-paused-plan", "paused before the part was started").into_owned()));
            }
            let r = r.and_then(|(plan, job)| begin(a, &hash, offset, &plan, job));
            if let Err(e) = r {
                send(a, Event::Fault(e));
            }
        })
    });
}
fn begin(a: &mut App, hash: &str, offset: u32, plan: &ToolpathPlan, job: ControllerJob) -> Result<(), String> {
    if variant(a, offset).plan_hash() != hash {
        return Err(tr("batch-changed", "the design changed while the part was prepared").into_owned());
    }
    let s = a.machine.session().ok_or_else(|| tr("why-connect", "Connect to a machine first").into_owned())?;
    // The operator confirmed the checklist for the whole run in the start dialog.
    let token = confirm_start(&StartRequest {
        job: &job,
        plan,
        current_project_hash: hash,
        device: &a.device(),
        session: &s.snapshot(),
        checklist_done: true,
    })
    .map_err(|e| e.0.iter().map(|f| crate::messages::localize(&f.message)).collect::<Vec<_>>().join("; "))?;
    s.start_job(job, token).map_err(|e| e.to_string())
}
fn feed(a: &mut App, m: &FeedMove) {
    let delta = match m.axis {
        Axis::X => [m.distance, 0.0, 0.0],
        Axis::Y => [0.0, m.distance, 0.0],
        Axis::Z => [0.0, 0.0, m.distance],
        Axis::A => {
            return send(
                a,
                Event::Fault(
                    tr("feeder-a", "this machine connection cannot move the A axis; choose another axis or load parts by hand")
                        .into_owned(),
                ),
            );
        }
    };
    if crate::machine::command(a, Command::Jog { delta, speed: m.speed }) {
        a.production.feeding = Some(Instant::now());
    } else {
        send(a, Event::Fault(tr("feeder-refused", "the machine did not accept the feed movement").into_owned()));
    }
}
/// Start a repeated run after the operator confirmed the start dialog.
pub fn start(a: &mut App, _plan: Arc<ToolpathPlan>, _job: ControllerJob) {
    if a.production.active() {
        return a.error(tr("batch-active", "A run is already active"));
    }
    if !a.checklist.is_ready() {
        return a.error(tr("checklist-open", "Complete the required points (*) first."));
    }
    let p = a.editor.project().clone();
    let l = a.device().limits;
    let limits = FeederLimits { max_speed: l.max_speed_x.max(l.max_speed_y), ..Default::default() };
    if p.feeder.enabled && matches!(p.feeder.axis, Axis::X | Axis::Y) && p.job.start == taglio_document::StartMode::Absolute {
        return a.error(tr("feeder-axis", "The feeder uses an axis that also draws the job. Choose another axis."));
    }
    let r = BatchRunner::new(&p.repeat, &p.feeder, limits);
    let Some(r) = a.report(r) else { return };
    a.checklist.reset();
    a.production.base = p.variables.clone();
    a.production.run = Some(r);
    a.production.prompt = None;
    send(a, Event::Start);
}
pub fn cancel(a: &mut App) {
    if a.production.active() {
        send(a, Event::Cancel);
    }
}
pub fn job_finished(a: &mut App, o: &JobOutcome) {
    if !a.production.active() {
        return;
    }
    let Some((index, _)) = a.production.item.take() else { return };
    match o {
        JobOutcome::Completed => send(a, Event::ItemCompleted { index }),
        JobOutcome::Stopped => send(a, Event::Cancel),
        JobOutcome::Failed(m) => send(a, Event::Fault(m.clone())),
    }
}
/// Timers and the end of feed movements.
pub fn poll(a: &mut App) {
    if let Some((t, delta, speed)) = a.production.turning {
        let idle = a.machine.snap.as_ref().is_some_and(|s| s.activity.is_none());
        if a.machine.state() != State::Ready {
            a.production.turning = None;
        } else if idle && t.elapsed() > Duration::from_millis(600) {
            a.production.turning = None;
            crate::machine::command(a, Command::Jog { delta, speed });
        }
    }
    if !a.production.active() {
        return;
    }
    a.ctx.request_repaint_after(Duration::from_millis(60));
    if a.production.waiting.is_some_and(|t| Instant::now() >= t) {
        a.production.waiting = None;
        send(a, Event::WaitElapsed);
    }
    if let Some(t) = a.production.feeding {
        let idle = a.machine.snap.as_ref().is_some_and(|s| s.activity.is_none() && s.state == State::Ready);
        if idle && t.elapsed() > Duration::from_millis(400) {
            a.production.feeding = None;
            send(a, Event::FeedCompleted);
        } else if !matches!(a.machine.state(), State::Ready) || t.elapsed() > Duration::from_secs(600) {
            a.production.feeding = None;
            send(a, Event::Fault(tr("feeder-fault", "the feed movement did not finish").into_owned()));
        }
    }
}
pub fn batch_bar(a: &mut App, ui: &mut Ui) {
    ui.separator();
    let p = a.editor.project().repeat.clone();
    let Some(r) = &a.production.run else {
        ui.weak(format!("{} {} ({} {})", tr("batch-ready", "Repeats:"), p.count, tr("counter", "Counter"), p.counter));
        if journal(a).exists() && !a.machine.job_active() {
            recover(a, ui);
        }
        return;
    };
    let (state, done, skipped) = (r.state(), r.completed(), r.skipped());
    let fault = r.fault().map(str::to_owned);
    ui.strong(format!(
        "{} {done} / {}{}",
        tr("batch-parts", "Parts"),
        p.count,
        if skipped > 0 { format!(" ({} {skipped})", tr("batch-skipped", "skipped:")) } else { String::new() }
    ));
    ui.label(match state {
        BatchState::Idle => tr("batch-idle", "Not started"),
        BatchState::WaitingTrigger => tr("batch-waiting", "Waiting for the next part"),
        BatchState::Running => tr("state-running", "Running"),
        BatchState::Feeding => tr("batch-feeding", "Feeding"),
        BatchState::Settling => tr("batch-settling", "Settling"),
        BatchState::Paused => tr("state-paused", "Paused"),
        BatchState::Faulted => tr("batch-fault", "Interrupted"),
        BatchState::Cancelled => tr("batch-cancelled", "Cancelled"),
        BatchState::Done => tr("batch-finished", "Finished"),
    });
    if let Some(f) = fault {
        ui.colored_label(theme::DANGER, f);
    }
    match a.production.prompt.clone() {
        Some(Prompt::LoadPart { index }) => {
            ui.colored_label(theme::EMBER, format!("{} {}", tr("batch-load", "Put in part"), index + 1));
            if ui.button(tr("batch-go", "Part is in place: go")).clicked() {
                a.production.prompt = None;
                send(a, Event::OperatorGo);
            }
        }
        Some(Prompt::Decide { message, options }) => {
            ui.colored_label(theme::WARN, message);
            ui.horizontal(|ui| {
                for d in options {
                    let t = match d {
                        taglio_production::Decision::Retry => tr("batch-retry", "Mark this part again"),
                        taglio_production::Decision::Skip => tr("batch-skip", "Skip this part"),
                        taglio_production::Decision::Abort => tr("batch-abort", "End the run"),
                    };
                    if ui.button(t).clicked() {
                        a.production.prompt = None;
                        send(a, Event::Decide(d));
                    }
                }
            });
        }
        None => {}
    }
    if let Some(n) = a.production.watch.filter(|_| state == BatchState::WaitingTrigger) {
        ui.label(format!("{} {n}", tr("batch-input", "Waiting for controller input")));
        ui.weak(tr("batch-input-hint", "The connected adapter does not report inputs. Confirm the part here instead."));
        if ui.button(tr("batch-go", "Part is in place: go")).clicked() {
            send(a, Event::Input { number: n, high: false });
            send(a, Event::Input { number: n, high: true });
        }
    }
    if a.production.active() {
        ui.horizontal(|ui| {
            let paused = state == BatchState::Paused;
            if ui.button(if paused { tr("resume", "Resume") } else { tr("pause", "Pause") }).clicked() {
                send(a, if paused { Event::Resume } else { Event::Pause });
            }
            if ui.button(tr("batch-end", "Cancel run")).clicked() {
                send(a, Event::Cancel);
            }
        });
    } else if ui.button(tr("close", "Close")).clicked() {
        a.production.run = None;
        let r = std::fs::remove_file(journal(a));
        a.report(r);
    }
}
fn recover(a: &mut App, ui: &mut Ui) {
    ui.colored_label(theme::WARN, tr("batch-found", "An earlier run was interrupted."));
    ui.horizontal(|ui| {
        let ready = crate::machine::why_not_ready(a);
        if ui.add_enabled(ready.is_none(), egui::Button::new(tr("batch-continue", "Look at it and decide"))).clicked() {
            let r = std::fs::read_to_string(journal(a))
                .map_err(|e| e.to_string())
                .and_then(|j| BatchRunner::recover(&j).map_err(|e| e.to_string()));
            if let Some((r, actions)) = a.report(r) {
                a.production.base = a.editor.project().variables.clone();
                a.production.run = Some(r);
                for x in actions {
                    act(a, x);
                }
            }
        }
        if ui.button(tr("discard-run", "Discard")).clicked() {
            let r = std::fs::remove_file(journal(a));
            a.report(r);
        }
    });
}
// ----- game controller
#[derive(Default)]
struct Pad {
    on: bool,
    moving: bool,
    before: PadState,
    #[cfg(not(target_os = "linux"))]
    lib: Option<gilrs::Gilrs>,
}
#[cfg(not(target_os = "linux"))]
fn read(p: &mut Pad) -> Result<PadState, String> {
    use gilrs::{Axis as A, Button as B};
    if p.lib.is_none() {
        p.lib = Some(gilrs::Gilrs::new().map_err(|e| e.to_string())?);
    }
    let Some(g) = &mut p.lib else { return Ok(PadState::default()) };
    while g.next_event().is_some() {}
    Ok(g.gamepads().find(|(_, g)| g.is_connected()).map_or(PadState::default(), |(_, g)| PadState {
        axes: [A::LeftStickX, A::LeftStickY, A::RightStickX, A::RightStickY].map(|x| f64::from(g.value(x))).into(),
        buttons: [B::South, B::East, B::West, B::North, B::LeftTrigger, B::RightTrigger, B::Select, B::Start]
            .map(|b| g.is_pressed(b))
            .into(),
        connected: true,
    }))
}
#[cfg(target_os = "linux")]
fn read(_: &mut Pad) -> Result<PadState, String> {
    Err(tr("pad-linux", "Game controllers are not supported in the Linux version").into_owned())
}
pub fn gamepad(a: &mut App, ui: &mut Ui) {
    let on = a.device().can(taglio_document::device::Capability::ContinuousJog) && !cfg!(target_os = "linux");
    let mut want = a.production.pad.on;
    ui.add_enabled(on, egui::Checkbox::new(&mut want, tr("gamepad", "Game controller")))
        .on_hover_text(tr(
            "gamepad-hint",
            "Hold the left shoulder button and use the left stick. Right shoulder button: slow. B or circle: stop.",
        ))
        .on_disabled_hover_text(if cfg!(target_os = "linux") {
            tr("pad-linux", "Game controllers are not supported in the Linux version")
        } else {
            tr("why-unsupported", "This device does not support it")
        });
    a.production.pad.on = want && on;
}
/// Runs every frame, also when the panel is hidden, so that releasing the dead-man button stops.
pub fn poll_pad(a: &mut App) {
    if !a.production.pad.on {
        if std::mem::take(&mut a.production.pad.moving) {
            crate::machine::command(a, Command::JogCancel);
        }
        return;
    }
    a.ctx.request_repaint_after(Duration::from_millis(30));
    let now = match read(&mut a.production.pad) {
        Ok(s) => s,
        Err(e) => {
            a.production.pad.on = false;
            return a.toast(Level::Warn, e);
        }
    };
    let before = std::mem::replace(&mut a.production.pad.before, now.clone());
    for i in a.production.mapping.map(&before, &now) {
        match i {
            JogIntent::Move { x, y, .. } => {
                let v = x.hypot(y);
                if v > 1e-6 && crate::machine::why_ready_to_jog(a) {
                    let m = a.device().to_machine().as_coeffs();
                    a.production.pad.moving =
                        crate::machine::command(a, Command::JogStart { direction: [m[0] * x / v, m[3] * y / v], speed: v });
                }
            }
            JogIntent::Halt => {
                if std::mem::take(&mut a.production.pad.moving) {
                    crate::machine::command(a, Command::JogCancel);
                }
            }
            JogIntent::Action(p) => match p {
                PadAction::Home => {
                    crate::machine::command(a, Command::Home);
                }
                PadAction::Frame => crate::machine::frame(a, false),
                PadAction::Pause => {
                    crate::machine::command(a, Command::Pause);
                }
                PadAction::Resume => {
                    crate::machine::command(a, Command::Resume);
                }
                PadAction::Stop => crate::machine::stop(a),
                PadAction::SetOrigin => {
                    crate::machine::command(a, Command::SetUserOrigin);
                }
            },
        }
    }
}
/// Settings for repeats and the feeder.
pub fn panel(a: &mut App, ui: &mut Ui) {
    use crate::field::Num;
    let p = a.editor.project().clone();
    let (mut r, mut f) = (p.repeat.clone(), p.feeder.clone());
    ui.add_enabled_ui(!a.production.active(), |ui| {
        ui.checkbox(&mut r.enabled, tr("repeat-on", "Repeat the job"));
        egui::Grid::new("repeat").num_columns(2).show(ui, |ui| {
            let int = |ui: &mut Ui, l: std::borrow::Cow<'static, str>, v: &mut u32, max: f64| {
                ui.label(l.clone());
                let mut x = f64::from(*v);
                if Num::new(&mut x).range(0.0, max).decimals(0).named(&l).show(ui).changed() {
                    *v = x as u32;
                }
                ui.end_row();
            };
            int(ui, tr("repeat-count", "Number of parts"), &mut r.count, 1e6);
            int(ui, tr("counter", "Counter"), &mut r.counter, 1e9);
            ui.label(tr("trigger", "Start of each part"));
            let name = |t: taglio_document::Trigger| match t {
                taglio_document::Trigger::Immediate => tr("trigger-now", "At once"),
                taglio_document::Trigger::Operator => tr("trigger-operator", "Operator confirms"),
                taglio_document::Trigger::Input(_) => tr("trigger-input", "Controller input"),
            };
            egui::ComboBox::from_id_salt("trigger").selected_text(name(r.trigger)).show_ui(ui, |ui| {
                for t in [taglio_document::Trigger::Immediate, taglio_document::Trigger::Operator, taglio_document::Trigger::Input(0)] {
                    ui.selectable_value(&mut r.trigger, t, name(t));
                }
            });
            ui.end_row();
            ui.checkbox(&mut f.enabled, tr("feeder", "Feeder"));
            ui.end_row();
            if f.enabled {
                ui.label(tr("feeder-axis-name", "Axis"));
                egui::ComboBox::from_id_salt("fax").selected_text(format!("{:?}", f.axis)).show_ui(ui, |ui| {
                    for x in [Axis::X, Axis::Y, Axis::Z] {
                        ui.selectable_value(&mut f.axis, x, format!("{x:?}"));
                    }
                });
                ui.end_row();
                ui.label(tr("distance", "Distance"));
                Num::new(&mut f.distance).range(-2000.0, 2000.0).suffix("mm").show(ui);
                ui.end_row();
                ui.label(tr("speed", "Speed"));
                Num::new(&mut f.speed).range(0.1, 500.0).suffix("mm/s").show(ui);
                ui.end_row();
                int(ui, tr("feeder-repeats", "Movements per part"), &mut f.repeats, 1000.0);
                ui.label(tr("feeder-settle", "Settling time"));
                Num::new(&mut f.settle_ms).range(0.0, 600_000.0).suffix("ms").show(ui);
                ui.end_row();
            }
        });
    });
    if r != p.repeat || f != p.feeder {
        a.edit_key("Repeat settings", "repeat", |p, _| {
            (p.repeat, p.feeder) = (r, f);
            Ok(())
        });
    }
    ui.weak(tr("repeat-hint", "Start the run with the Start button in the laser panel."));
    batch_bar(a, ui);
}
/// One full turn forwards and back; the operator checks that the object returns to its place.
pub fn rotary_test(a: &mut App, axis: Axis, distance: f64) {
    let d = |s: f64| match axis {
        Axis::X => Some([distance * s, 0.0, 0.0]),
        Axis::Y => Some([0.0, distance * s, 0.0]),
        Axis::Z => Some([0.0, 0.0, distance * s]),
        Axis::A => None,
    };
    let (Some(there), Some(back)) = (d(1.0), d(-1.0)) else {
        return a.info(tr("rotary-a", "This machine connection cannot move the A axis by itself."));
    };
    let speed = a.device().limits.jog_speed.min(20.0);
    if crate::machine::command(a, Command::Jog { delta: there, speed }) {
        a.production.turning = Some((Instant::now(), back, speed));
    }
}
