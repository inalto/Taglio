//! Everything that talks to a machine. The session crate enforces the safety rules; this module
//! only turns clicks into requests and shows what came back.
use crate::app::{App, Level, clock};
use crate::dialogs::Dialog;
use crate::field::Num;
use crate::i18n::tr;
use crate::theme;
use eframe::egui::{self, Color32, RichText, Ui};
use std::borrow::Cow;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;
use taglio_device::adapters::{self, PROFILE_OPTION};
use taglio_device::gcode::{EncodeOptions, JobOrigin, ProfileSet};
use taglio_device::session::*;
use taglio_document::StartMode;
use taglio_document::device::{Capability, Connection, DeviceProfile};
use taglio_document::geometry::Point;
use taglio_document::plan::{ControllerJob, MoveKind, ToolpathPlan};
use taglio_library::machine_backups::{BackupOrigin, MachineBackup, MachineBackups};

type Why = Option<Cow<'static, str>>;
pub struct Machine {
    session: Option<Arc<Session>>,
    rx: Option<Receiver<Event>>,
    pub snap: Option<SessionSnapshot>,
    pub console: Vec<(char, String)>,
    history: Vec<String>,
    history_at: usize,
    input: String,
    pub files: Vec<taglio_device::transport::ControllerFile>,
    pub job_label: String,
    step: f64,
    speed: f64,
    continuous: bool,
    jogging: bool,
    goto: (f64, f64),
    fire: (f64, f64),
    arm_fire: bool,
    pub edited: std::collections::BTreeMap<u16, String>,
    last_error: Option<String>,
    pub restore: Option<MachineSettings>,
    upload_name: String,
    pub last_outcome: Option<JobOutcome>,
    /// Stored machine positions, by name.
    pub stored_name: String,
}
impl Default for Machine {
    fn default() -> Self {
        Self {
            session: None,
            rx: None,
            snap: None,
            console: vec![],
            history: vec![],
            history_at: 0,
            input: String::new(),
            files: vec![],
            job_label: String::new(),
            step: 10.0,
            speed: 50.0,
            continuous: false,
            jogging: false,
            goto: (0.0, 0.0),
            fire: (1.0, 50.0),
            arm_fire: false,
            edited: Default::default(),
            last_error: None,
            restore: None,
            upload_name: "JOB".into(),
            last_outcome: None,
            stored_name: String::new(),
        }
    }
}
impl Machine {
    pub fn state(&self) -> State {
        self.snap.as_ref().map_or(State::Disconnected, |s| s.state)
    }
    pub fn job_active(&self) -> bool {
        matches!(self.state(), State::Running | State::Paused | State::Stopping)
    }
    pub fn is_simulator(&self) -> bool {
        self.session.is_some() && self.snap.as_ref().is_some_and(|s| s.simulator)
    }
    pub fn connected(&self) -> bool {
        self.session.is_some() && !matches!(self.state(), State::Disconnected | State::Connecting)
    }
    pub fn session(&self) -> Option<Arc<Session>> {
        self.session.clone()
    }
    fn fresh(&self) -> bool {
        self.snap.as_ref().is_some_and(|s| s.position.as_ref().is_some_and(|p| p.is_fresh(s.taken, POSITION_LIFETIME)))
    }
    /// Machine position and whether it is recent.
    pub fn position_xy(&self) -> Option<(Point, bool)> {
        let p = self.snap.as_ref()?.position.as_ref()?;
        Some((Point::new(p.machine[0], p.machine[1]), self.fresh() && self.connected()))
    }
    pub fn origin_for(&self, m: StartMode) -> Option<Point> {
        match m {
            StartMode::Absolute => None,
            StartMode::CurrentPosition => self.position_xy().filter(|p| p.1).map(|p| p.0),
            StartMode::UserOrigin => self.snap.as_ref()?.user_origin.map(|o| Point::new(o[0], o[1])),
        }
    }
    fn log(&mut self, dir: char, s: impl Into<String>) {
        self.console.push((dir, s.into()));
        if self.console.len() > 5000 {
            self.console.drain(..1000);
        }
    }
}
pub fn profiles(a: &App) -> ProfileSet {
    let mut set = ProfileSet::builtin();
    // Children may come before their parents in the map, so try until nothing changes.
    let mut left: Vec<_> =
        a.prefs.gcode_profiles.values().filter_map(|v| taglio_device::gcode::GcodeProfile::import(&v.to_string()).ok()).collect();
    loop {
        let n = left.len();
        left.retain(|p| set.insert(p.clone()).is_err());
        if left.len() == n || left.is_empty() {
            return set;
        }
    }
}
pub fn state_text(s: State) -> Cow<'static, str> {
    match s {
        State::Disconnected => tr("state-disconnected", "Not connected"),
        State::Connecting => tr("state-connecting", "Connecting…"),
        State::Ready => tr("state-ready", "Ready"),
        State::Running => tr("state-running", "Running"),
        State::Paused => tr("state-paused", "Paused"),
        State::Stopping => tr("state-stopping", "Stopping…"),
        State::Alarm => tr("state-alarm", "Alarm: home or unlock the machine"),
        State::Error => tr("state-error", "Stopped after an error"),
        State::Uncertain => tr("state-uncertain", "Unknown: check the machine"),
    }
}
pub fn connect(a: &mut App) {
    let dev = a.device();
    let set = profiles(a);
    let dialect_options = SessionOptions { allow_console_beam: false, ..Default::default() };
    match adapters::session(&dev, &set, dialect_options) {
        Ok((s, rx)) => {
            let s = Arc::new(s);
            a.machine = Machine {
                step: a.machine.step,
                speed: dev.limits.jog_speed,
                history: std::mem::take(&mut a.machine.history),
                ..Default::default()
            };
            a.machine.session = Some(s.clone());
            a.machine.rx = Some(rx);
            a.spawn(&tr("job-connect", "Connecting"), "connect", move |_| {
                let r = s.connect();
                Box::new(move |a| {
                    if let Err(e) = r {
                        a.error(e.to_string())
                    }
                })
            });
        }
        Err(e) => a.error(e.to_string()),
    }
}
pub fn disconnect(a: &mut App) {
    if let Some(s) = a.machine.session.take() {
        a.spawn(&tr("job-disconnect", "Disconnecting"), "connect", move |_| {
            let _ = s.disconnect();
            drop(s);
            Box::new(|a| {
                a.machine.snap = None;
                a.machine.rx = None;
            })
        });
    }
}
/// Ready, or already jogging.
pub fn why_ready_to_jog(a: &App) -> bool {
    a.machine.state() == State::Ready
}
pub fn poll(a: &mut App) {
    crate::production::poll(a);
    crate::production::poll_pad(a);
    let Some(s) = a.machine.session.clone() else { return };
    a.machine.snap = Some(s.snapshot());
    let events: Vec<Event> = a.machine.rx.as_ref().map(|r| r.try_iter().collect()).unwrap_or_default();
    for e in events {
        match e {
            Event::State { state, reason } => {
                a.machine.log('·', format!("{} {reason}", state_text(state)));
                match state {
                    State::Alarm | State::Error | State::Uncertain => a.toast(Level::Error, format!("{}\n{reason}", state_text(state))),
                    _ => {}
                }
            }
            Event::Sent(l) => a.machine.log('>', l),
            Event::Response(l) => a.machine.log('<', l),
            Event::Alarm { code, text } => {
                let t = format!("{} {}: {text}", tr("alarm", "Alarm"), code.map(|c| c.to_string()).unwrap_or_default());
                a.machine.log('!', t.clone());
                a.toast(Level::Error, t);
            }
            Event::Warning(w) => {
                a.machine.log('!', w.clone());
                a.toast(Level::Warn, w);
            }
            Event::Settings(v) => {
                a.machine.edited = v.values.clone();
                store_backup(a, &v, BackupOrigin::OnConnect);
            }
            Event::SettingsRestored(n) => a.info(format!("{n} {}", tr("settings-written", "machine settings written and read back"))),
            Event::Files(f) => a.machine.files = f,
            Event::FileData { name, data } => {
                if let Some(p) = rfd::FileDialog::new().set_file_name(&name).save_file() {
                    let r = std::fs::write(p, data);
                    a.report(r);
                }
            }
            Event::JobFinished(o) => finished(a, o),
            Event::Activity(_) | Event::Position(_) | Event::Progress(_) | Event::UserOrigin(_) | Event::Audit(_) => {}
        }
    }
    let wait = if a.machine.job_active() || a.machine.jogging { 60 } else { 200 };
    a.ctx.request_repaint_after(Duration::from_millis(wait));
}
fn finished(a: &mut App, o: JobOutcome) {
    let sim = if a.machine.is_simulator() { format!("{}: ", taglio_device::SIMULATOR_LABEL) } else { String::new() };
    match &o {
        JobOutcome::Completed => {
            a.info(format!("{sim}{}", tr("job-completed", "The job is finished.")));
            // Serial numbers move on only after real, complete production.
            if a.editor.project().variables.auto_advance && !a.production.active() {
                if a.machine.is_simulator() {
                    a.info(tr("serial-sim", "Serial numbers are not advanced after a simulated job."));
                } else {
                    a.edit("Advance serial numbers", |p, _| {
                        p.variables = taglio_text::variables::advance(&p.variables, 1);
                        Ok(())
                    });
                }
            }
        }
        JobOutcome::Stopped => {
            a.toast(Level::Warn, format!("{sim}{}", tr("job-stopped", "The job was stopped. The workpiece is not finished.")))
        }
        JobOutcome::Failed(m) => a.error(format!("{sim}{}: {m}", tr("job-failed", "The job failed"))),
    }
    a.machine.last_outcome = Some(o.clone());
    crate::production::job_finished(a, &o);
}
/// Send a request to the machine and show a refusal.
pub fn command(a: &mut App, c: Command) -> bool {
    let Some(s) = a.machine.session.clone() else {
        a.info(tr("why-connect", "Connect to a machine first"));
        return false;
    };
    match s.execute(c) {
        Ok(()) => {
            a.machine.last_error = None;
            true
        }
        Err(e) => {
            // Held jog buttons repeat; show each reason once.
            let t = e.to_string();
            if a.machine.last_error.as_ref() != Some(&t) {
                a.error(t.clone());
            }
            a.machine.last_error = Some(t);
            false
        }
    }
}
// ----- availability
pub fn why_not_ready(a: &App) -> Why {
    match a.machine.state() {
        State::Ready if a.machine.snap.as_ref().is_some_and(|s| s.activity.is_some()) => Some(tr("why-busy", "The machine is moving")),
        State::Ready => None,
        State::Disconnected => Some(tr("why-connect", "Connect to a machine first")),
        s => Some(state_text(s)),
    }
}
pub fn why_not_start(a: &App) -> Why {
    if a.editor.project().shapes.is_empty() {
        return Some(tr("why-empty", "The project is empty"));
    }
    why_not_ready(a)
}
pub fn why_not_pause(a: &App) -> Why {
    if matches!(a.machine.state(), State::Running | State::Paused) { None } else { Some(tr("why-no-job", "No job is running")) }
}
pub fn why_not_stop(a: &App) -> Why {
    let moving = a.machine.snap.as_ref().is_some_and(|s| s.activity.is_some());
    if a.machine.job_active() || moving { None } else { Some(tr("why-no-job", "No job is running")) }
}
pub fn why_not_home(a: &App) -> Why {
    if !a.device().can(Capability::Home) {
        return Some(tr("why-no-homing", "This device has no homing switches"));
    }
    match a.machine.state() {
        State::Alarm | State::Error | State::Uncertain => None,
        _ => why_not_ready(a),
    }
}
fn cannot(a: &App, c: Capability) -> Why {
    if a.device().can(c) { why_not_ready(a) } else { Some(tr("why-unsupported", "This device does not support it")) }
}
// ----- jobs
pub fn origin_of(m: StartMode) -> JobOrigin {
    match m {
        StartMode::Absolute => JobOrigin::Machine,
        StartMode::CurrentPosition => JobOrigin::CurrentPosition,
        StartMode::UserOrigin => JobOrigin::UserOrigin,
    }
}
/// Plan (if needed) and encode in the background, then call `then` with both.
pub fn with_job(a: &mut App, then: impl FnOnce(&mut App, Arc<ToolpathPlan>, ControllerJob) + Send + 'static) {
    let (p, sel, dev, text, now) = (a.editor.project().clone(), a.editor.selection().clone(), a.device(), a.text.clone(), a.now());
    let rev = (a.editor.revision(), taglio_device::device_hash(&dev));
    let have = a.plan.clone().filter(|_| a.plan_is_current() && p.job.start == StartMode::Absolute);
    let origin = a.machine.origin_for(p.job.start);
    let set = profiles(a);
    a.spawn(&tr("job-prepare", "Preparing job"), "plan", move |rep| {
        let r = (|| {
            let fresh = have.is_none();
            let plan = match have {
                Some(p) => p,
                None => Arc::new(crate::app::make_plan(&p, &sel, &dev, &text, &now, origin, &mut |s, f| rep.tick(s, f))?),
            };
            if plan.has_errors() {
                return Ok((plan, None, fresh));
            }
            let o = EncodeOptions { origin: Some(origin_of(p.job.start)), arc_tolerance: p.optimization.curve_tolerance };
            let job = adapters::encode(&plan, &dev, &set, &o).map_err(|e| e.to_string())?;
            Ok::<_, String>((plan, Some(job), fresh))
        })();
        Box::new(move |a| match r {
            Ok((plan, job, fresh)) => {
                if fresh {
                    a.preview.reset(&plan);
                    a.plan = Some(plan.clone());
                    a.plan_revision = Some(rev);
                }
                match job {
                    Some(j) => then(a, plan, j),
                    None => a.dialog = Some(Dialog::Problems),
                }
            }
            Err(e) => a.error(e),
        })
    });
}
pub fn ask_start(a: &mut App) {
    a.checklist.sync(&a.editor.project().checklist.clone());
    with_job(a, |a, plan, job| a.dialog = Some(Dialog::Start { plan, job: Box::new(job), file: None }));
}
/// Called only by the confirmation button of the start dialog.
pub fn start(a: &mut App, plan: &ToolpathPlan, job: ControllerJob, file: Option<String>) -> bool {
    let Some(s) = a.machine.session.clone() else { return false };
    let dev = a.device();
    let hash = a.editor.project().plan_hash();
    let r = confirm_start(&StartRequest {
        job: &job,
        plan,
        current_project_hash: &hash,
        device: &dev,
        session: &s.snapshot(),
        checklist_done: a.checklist.is_ready(),
    });
    let r = r
        .map_err(|e| e.0.iter().map(|f| format!("• {}", crate::messages::localize(&f.message))).collect::<Vec<_>>().join("\n"))
        .and_then(|token| {
            match file {
                Some(name) => s.execute(Command::RunFile { name, job: Box::new(job), token }),
                None => s.start_job(job, token),
            }
            .map_err(|e| e.to_string())
        });
    match r {
        Ok(()) => {
            a.checklist.reset();
            a.machine.last_outcome = None;
            true
        }
        Err(e) => {
            a.error(format!("{}\n{e}", tr("start-refused", "The job was not started:")));
            false
        }
    }
}
pub fn pause_resume(a: &mut App) {
    let c = if a.machine.state() == State::Paused { Command::Resume } else { Command::Pause };
    command(a, c);
}
pub fn stop(a: &mut App) {
    crate::production::cancel(a);
    command(a, Command::Stop);
}
pub fn export_job(a: &mut App) {
    with_job(a, |a, plan, job| {
        let name = format!("{}.{}", crate::app::file_stem(a.file.as_deref()), job.file_extension);
        let mut d = rfd::FileDialog::new().set_file_name(name).add_filter("G-code", &[job.file_extension.as_str()]);
        if let Some(p) = &a.prefs.paths.job_files {
            d = d.set_directory(p);
        }
        let Some(path) = d.save_file() else { return };
        let r = taglio_library::store::write_atomic(&path, &job.payload, taglio_library::store::Previous::Discard).and_then(|_| {
            taglio_library::store::write_atomic(
                &path.with_extension(format!("{}.json", job.file_extension)),
                metadata(&plan, &job).as_bytes(),
                taglio_library::store::Previous::Discard,
            )
        });
        if a.report(r).is_some() {
            a.info(format!("{} {}\nSHA-256 {}", tr("exported", "Written:"), path.display(), &job.sha256[..16]));
            job.notes.iter().for_each(|n| a.toast(Level::Info, n.clone()));
        }
    });
}
/// Side file documenting how the output came about.
pub fn metadata(plan: &ToolpathPlan, job: &ControllerJob) -> String {
    let snapshot: serde_json::Value = serde_json::from_str(&job.profile_snapshot).unwrap_or_default();
    let v = serde_json::json!({
        "format": "taglio-job-info", "version": 1, "sha256": job.sha256, "bytes": job.payload.len(), "adapter": job.adapter, "plan_hash": job.plan_hash, "device_hash": job.device_hash,
        "estimated_seconds": plan.stats.total_s(), "relative": plan.relative, "notes": job.notes, "profile": snapshot,
    });
    serde_json::to_string_pretty(&v).unwrap_or_default()
}
fn hull(mut p: Vec<Point>) -> Vec<Point> {
    p.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    p.dedup();
    if p.len() < 3 {
        return p;
    }
    let cross = |o: Point, a: Point, b: Point| (a - o).cross(b - o);
    let half = |it: &mut dyn Iterator<Item = &Point>| {
        let mut h: Vec<Point> = vec![];
        for q in it {
            while h.len() > 1 && cross(h[h.len() - 2], h[h.len() - 1], *q) <= 0.0 {
                h.pop();
            }
            h.push(*q);
        }
        h.pop();
        h
    };
    let mut l = half(&mut p.iter());
    l.extend(half(&mut p.iter().rev()));
    l
}
/// Corners of the area the job touches, in plan coordinates.
pub fn frame_points(plan: &ToolpathPlan, rubber_band: bool) -> Vec<Point> {
    if !rubber_band {
        return plan
            .bounds
            .map(|b| vec![Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x1, b.y1), Point::new(b.x0, b.y1)])
            .unwrap_or_default();
    }
    let mut v = vec![];
    for (i, m) in plan.moves.iter().enumerate() {
        match m.kind {
            MoveKind::Cut { bulge, .. } => {
                v.push(plan.from(i));
                v.push(m.to);
                if bulge != 0.0 {
                    v.extend((1..8).map(|k| taglio_planner::preview::point_on(plan, i, k as f64 / 8.0)));
                }
            }
            MoveKind::Raster { .. } => v.extend([plan.from(i), m.to]),
            _ => {}
        }
    }
    hull(v)
}
pub fn frame(a: &mut App, rubber_band: bool) {
    with_job(a, move |a, plan, _| {
        let points = frame_points(&plan, rubber_band);
        let speed = a.device().limits.frame_speed;
        let origin = origin_of(a.editor.project().job.start);
        command(a, Command::Frame(FrameRequest { points, origin, speed, repeats: 1 }));
    });
}
pub fn move_to_design(a: &mut App, at: Point) {
    let d = a.device();
    if let Some(w) = cannot(a, Capability::Jog) {
        return a.info(w);
    }
    if !a.machine.snap.as_ref().is_some_and(|s| s.position.as_ref().is_some_and(|p| p.homed)) && d.can(Capability::Home) {
        return a.info(tr("why-not-homed", "Home the machine first; otherwise the position is not reliable"));
    }
    let q = d.to_machine() * at;
    command(a, Command::GoTo { x: q.x, y: q.y, speed: d.limits.jog_speed });
}
fn store_backup(a: &mut App, v: &MachineSettings, origin: BackupOrigin) {
    let d = a.device();
    let b = MachineBackup {
        device: d.id,
        device_name: d.name,
        controller: v.controller.clone(),
        taken: clock(),
        origin,
        note: if v.simulator { taglio_device::SIMULATOR_LABEL.into() } else { String::new() },
        settings: v.values.iter().map(|(k, v)| (format!("${k}"), v.clone())).collect(),
    };
    let r = MachineBackups::new(a.dirs.machine_backups(), 50).create(&b);
    a.report(r);
}
// ----- panels
pub fn status_line(a: &App, ui: &mut Ui) {
    let s = a.machine.state();
    let c = match s {
        State::Ready => theme::SAFE,
        State::Running | State::Connecting | State::Stopping => theme::EMBER,
        State::Paused => theme::WARN,
        State::Alarm | State::Error | State::Uncertain => theme::DANGER,
        State::Disconnected => Color32::GRAY,
    };
    let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
    ui.painter().circle_filled(r.center(), 5.0, c);
    ui.label(state_text(s));
    if a.machine.is_simulator() {
        ui.label(RichText::new(taglio_device::SIMULATOR_LABEL).color(theme::SIM).strong());
    }
}
pub fn laser_panel(a: &mut App, ui: &mut Ui) {
    let dev = a.device();
    ui.horizontal(|ui| {
        let names: Vec<_> = a.prefs.devices.iter().map(|d| (d.id, d.name.clone())).collect();
        ui.add_enabled_ui(a.machine.session.is_none(), |ui| {
            egui::ComboBox::from_id_salt("device")
                .width(150.0)
                .selected_text(if names.is_empty() { tr("no-device", "No device").into_owned() } else { dev.name.clone() })
                .show_ui(ui, |ui| {
                    for (id, n) in &names {
                        if ui.selectable_label(dev.id == *id, n).clicked() {
                            select_device(a, *id);
                        }
                    }
                });
        })
        .response
        .on_disabled_hover_text(tr("device-locked", "Disconnect to choose another device"));
        crate::commands::tool_button(a, ui, "devices");
    });
    ui.horizontal(|ui| {
        status_line(a, ui);
        if a.machine.session.is_some() {
            if ui
                .add_enabled(!a.machine.job_active(), egui::Button::new(tr("disconnect", "Disconnect")))
                .on_disabled_hover_text(tr("why-running", "A job is running"))
                .clicked()
            {
                disconnect(a);
            }
        } else {
            let offline = dev.connection == Connection::Offline;
            if ui
                .add_enabled(!offline && !a.busy("connect"), egui::Button::new(tr("connect", "Connect")))
                .on_disabled_hover_text(tr("why-offline", "This profile has no connection. Edit the device to add one."))
                .clicked()
            {
                connect(a);
            }
        }
    });
    recovery(a, ui);
    ui.separator();
    let mut job = a.editor.project().job.clone();
    let before = job.clone();
    egui::Grid::new("job").num_columns(2).show(ui, |ui| {
        ui.label(tr("start-from", "Start from"));
        egui::ComboBox::from_id_salt("start").selected_text(start_name(job.start)).show_ui(ui, |ui| {
            for m in [StartMode::Absolute, StartMode::CurrentPosition, StartMode::UserOrigin] {
                ui.selectable_value(&mut job.start, m, start_name(m));
            }
        });
        ui.end_row();
        if job.start != StartMode::Absolute {
            ui.label(tr("job-origin", "Job origin"));
            anchor(ui, &mut job.origin);
            ui.end_row();
        }
    });
    ui.checkbox(&mut job.selection_only, tr("selection-only", "Only selected shapes"));
    ui.add_enabled_ui(job.selection_only, |ui| ui.checkbox(&mut job.selection_origin, tr("selection-origin", "Origin from the selection")));
    if job != before {
        a.edit_key("Job settings", "job", |p, _| {
            p.job = job;
            Ok(())
        });
    }
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        big(a, ui, "job-start", theme::SAFE);
        big(a, ui, "job-pause", theme::WARN);
        big(a, ui, "job-stop", theme::DANGER);
    });
    ui.horizontal_wrapped(|ui| {
        for id in ["frame", "home", "preview"] {
            crate::commands::tool_button(a, ui, id);
        }
        if !a.prefs.general.beginner_mode && ui.button(tr("frame-hull", "Frame with rubber band")).clicked() {
            crate::commands::run(a, "frame-hull");
        }
        if ui.button(tr("export-gcode", "Export G-code…")).clicked() {
            crate::commands::run(a, "export-gcode");
        }
    });
    if let Some(p) = a.machine.snap.as_ref().and_then(|s| s.progress.clone()).filter(|_| a.machine.job_active()) {
        ui.add(egui::ProgressBar::new(p.fraction as f32).text(if p.from_file {
            tr("running-file", "Running from the controller").into_owned()
        } else {
            format!("{} / {}", p.acknowledged, p.lines)
        }));
        ui.weak(format!("{} {}", tr("elapsed", "Elapsed"), crate::preview::time(p.elapsed.as_secs_f64())));
    }
    if a.editor.project().repeat.enabled {
        crate::production::batch_bar(a, ui);
    }
    emergency(a, ui);
}
fn emergency(a: &mut App, ui: &mut Ui) {
    if a.machine.session.is_none() {
        return;
    }
    ui.add_space(6.0);
    let b =
        egui::Button::new(RichText::new(tr("reset-controller", "RESET CONTROLLER NOW")).color(Color32::WHITE).strong()).fill(theme::DANGER);
    if ui
        .add_sized([ui.available_width(), 30.0], b)
        .on_hover_text(tr(
            "reset-hint",
            "Stops at once and loses the position. This is software: use the emergency stop on the machine in danger.",
        ))
        .clicked()
    {
        crate::production::cancel(a);
        command(a, Command::EmergencyStop);
    }
}
fn recovery(a: &mut App, ui: &mut Ui) {
    let Some(s) = a.machine.snap.clone() else { return };
    if s.state == State::Alarm {
        ui.horizontal(|ui| {
            crate::commands::tool_button(a, ui, "home");
            if ui
                .button(tr("unlock", "Unlock without homing"))
                .on_hover_text(tr("unlock-hint", "Only when you are sure that the head can move freely"))
                .clicked()
            {
                command(a, Command::Unlock);
            }
        });
    }
    if s.needs_reconcile {
        ui.colored_label(
            theme::DANGER,
            tr("reconcile", "Look at the machine before you go on. The interrupted job is never continued by itself."),
        );
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("reconcile-status", "Ask the controller")).clicked() {
                command(a, Command::Reconcile(Reconcile::Status));
            }
            if ui.button(tr("home", "Home")).clicked() {
                command(a, Command::Reconcile(Reconcile::Home));
            }
            if ui.button(tr("reconcile-operator", "I checked: machine stands still, position is right")).clicked() {
                command(a, Command::Reconcile(Reconcile::OperatorConfirm));
            }
        });
    }
}
fn big(a: &mut App, ui: &mut Ui, id: &str, c: Color32) {
    let Some(cmd) = crate::commands::get(id) else { return };
    let why = (cmd.why)(a);
    let label = match id {
        "job-start" => tr("start", "Start"),
        "job-pause" if a.machine.state() == State::Paused => tr("resume", "Resume"),
        "job-pause" => tr("pause", "Pause"),
        _ => tr("stop", "Stop"),
    };
    let mut b = egui::Button::new(RichText::new(label).size(15.0)).min_size(egui::vec2(82.0, 34.0));
    if why.is_none() {
        b = b.stroke(egui::Stroke::new(1.5, c));
    }
    let r = ui.add_enabled(why.is_none(), b);
    if let Some(w) = why {
        r.on_disabled_hover_text(w);
    } else if r.clicked() {
        crate::commands::run(a, id)
    }
}
fn start_name(m: StartMode) -> Cow<'static, str> {
    match m {
        StartMode::Absolute => tr("start-absolute", "Design position"),
        StartMode::CurrentPosition => tr("start-current", "Current laser position"),
        StartMode::UserOrigin => tr("start-user", "User origin"),
    }
}
/// Nine-point selector.
pub fn anchor(ui: &mut Ui, v: &mut taglio_document::Anchor) -> bool {
    let mut hit = false;
    egui::Grid::new(ui.next_auto_id()).spacing([2.0, 2.0]).show(ui, |ui| {
        for row in (0..3u8).rev() {
            for col in 0..3u8 {
                let me = taglio_document::Anchor { col, row };
                if ui
                    .radio(*v == me, "")
                    .on_hover_text(format!("{}, {}", ["←", "·", "→"][col as usize], ["↓", "·", "↑"][row as usize]))
                    .clicked()
                {
                    *v = me;
                    hit = true;
                }
            }
            ui.end_row();
        }
    });
    hit
}
pub fn select_device(a: &mut App, id: taglio_document::DeviceId) {
    let r = a.prefs.select_device(id);
    a.report(r);
    let d = a.device();
    if a.editor.project().shapes.is_empty() || a.editor.project().device.is_none() {
        a.edit("Choose device", |p, _| {
            p.device = Some(d.id);
            p.workspace = (d.width, d.height);
            Ok(())
        });
    } else if a.editor.project().device != Some(d.id) || a.editor.project().workspace != (d.width, d.height) {
        a.edit("Choose device", |p, _| {
            p.device = Some(d.id);
            p.workspace = (d.width, d.height);
            Ok(())
        });
        a.info(tr("workspace-changed", "The workspace now has the size of the device. Check the position of your artwork."));
    }
    a.frame_page = true;
}
pub fn jog_panel(a: &mut App, ui: &mut Ui) {
    let dev = a.device();
    let u = a.editor.project().units;
    let why = cannot(a, Capability::Jog);
    match a.machine.snap.as_ref().and_then(|s| s.position.clone()) {
        Some(p) => {
            let age = a.machine.snap.as_ref().map_or(0.0, |s| s.taken.saturating_sub(p.at).as_secs_f64());
            let t = format!(
                "X {:.2}   Y {:.2}   Z {:.2} {}",
                u.from_mm(p.machine[0]),
                u.from_mm(p.machine[1]),
                u.from_mm(p.machine[2]),
                u.suffix()
            );
            ui.label(RichText::new(t).monospace().size(14.0));
            if !a.machine.fresh() || !a.machine.connected() {
                ui.colored_label(theme::WARN, format!("{} {age:.0} s", tr("position-old", "Last known position, age")));
            } else if !p.homed && dev.can(Capability::Home) {
                ui.colored_label(theme::WARN, tr("not-homed", "Not homed: the position may be wrong"));
            }
        }
        None => {
            ui.weak(tr("position-unknown", "Position unknown"));
        }
    }
    ui.horizontal(|ui| {
        ui.label(tr("jog-step", "Step"));
        Num::new(&mut a.machine.step).range(0.01, 1000.0).length(u).named("step").show(ui);
        ui.label(tr("speed", "Speed"));
        Num::new(&mut a.machine.speed)
            .range(0.1, dev.limits.max_speed_x.max(dev.limits.max_speed_y))
            .speed(a.editor.project().speed_units)
            .named("jog speed")
            .show(ui);
    });
    ui.horizontal(|ui| {
        for s in [0.1, 1.0, 10.0, 50.0] {
            if ui.small_button(format!("{s} mm")).clicked() {
                a.machine.step = s
            }
        }
    });
    let cont = dev.can(Capability::ContinuousJog);
    ui.add_enabled(cont, egui::Checkbox::new(&mut a.machine.continuous, tr("jog-continuous", "Move while pressed")))
        .on_disabled_hover_text(tr("why-unsupported", "This device does not support it"));
    let m = dev.to_machine().as_coeffs();
    let mut held = None;
    let mut step = None;
    egui::Grid::new("jog").spacing([4.0, 4.0]).show(ui, |ui| {
        for y in [1.0f64, 0.0, -1.0] {
            for x in [-1.0f64, 0.0, 1.0] {
                if (x, y) == (0.0, 0.0) {
                    crate::commands::tool_button(a, ui, "home");
                    continue;
                }
                let rot = (y.atan2(x).to_degrees() + 360.0) % 360.0;
                let name = ["→", "↗", "↑", "↖", "←", "↙", "↓", "↘"][(rot / 45.0) as usize % 8];
                let b =
                    egui::Button::new(RichText::new(name).size(18.0)).min_size(egui::vec2(36.0, 32.0)).sense(egui::Sense::click_and_drag());
                let r = ui.add_enabled(why.is_none() || a.machine.jogging, b);
                let r = if let Some(w) = &why { r.on_disabled_hover_text(w.clone()) } else { r };
                // Screen directions become machine directions.
                let d = [m[0] * x, m[3] * y];
                if a.machine.continuous && cont {
                    if r.is_pointer_button_down_on() {
                        held = Some(d)
                    }
                } else if r.clicked() {
                    step = Some(d)
                }
            }
            ui.end_row();
        }
    });
    if let Some(d) = step {
        let s = a.machine.step;
        command(a, Command::Jog { delta: [d[0] * s, d[1] * s, 0.0], speed: a.machine.speed });
    }
    match held {
        Some(direction) => {
            a.machine.jogging = command(a, Command::JogStart { direction, speed: a.machine.speed });
        }
        None if a.machine.jogging => {
            command(a, Command::JogCancel);
            a.machine.jogging = false;
        }
        None => {}
    }
    crate::production::gamepad(a, ui);
    if dev.can(Capability::ZAxis) {
        ui.horizontal(|ui| {
            ui.label("Z");
            for (n, s) in [("Z +", 1.0), ("Z −", -1.0)] {
                if ui.add_enabled(why.is_none(), egui::Button::new(n)).clicked() {
                    command(a, Command::Jog { delta: [0.0, 0.0, s * a.machine.step], speed: a.machine.speed.min(10.0) });
                }
            }
            let h = a.editor.project().material_height;
            if ui.add_enabled(why.is_none(), egui::Button::new(tr("focus", "Focus on material"))).clicked() {
                command(a, Command::FocusZ(h));
            }
        });
    }
    ui.separator();
    ui.horizontal(|ui| {
        Num::new(&mut a.machine.goto.0).length(u).named("X").show(ui);
        Num::new(&mut a.machine.goto.1).length(u).named("Y").show(ui);
        if ui.add_enabled(why.is_none(), egui::Button::new(tr("go", "Go"))).clicked() {
            let (x, y) = a.machine.goto;
            command(a, Command::GoTo { x, y, speed: a.machine.speed });
        }
    });
    let org = cannot(a, Capability::UserOrigin);
    ui.horizontal_wrapped(|ui| {
        for (key, en, c) in [
            ("set-origin", "Set user origin here", 0),
            ("clear-origin", "Clear user origin", 1),
            ("go-origin", "Go to user origin", 2),
            ("go-zero", "Go to machine zero", 3),
        ] {
            let w = if c == 3 { why.clone() } else { org.clone() };
            let r = ui.add_enabled(w.is_none(), egui::Button::new(tr(key, en)));
            if let Some(w) = w {
                r.on_disabled_hover_text(w);
            } else if r.clicked() {
                command(
                    a,
                    match c {
                        0 => Command::SetUserOrigin,
                        1 => Command::ClearUserOrigin,
                        2 => Command::GoToOrigin { user: true },
                        _ => Command::GoToOrigin { user: false },
                    },
                );
            }
        }
    });
    ui.menu_button(tr("laser-to-selection", "Move laser to selection…"), |ui| {
        let Some(b) = a.scene.bounds(a.editor.selection().iter().copied()) else {
            ui.weak(tr("why-select", "Select something first"));
            return;
        };
        let mut v = taglio_document::Anchor { col: 9, row: 9 };
        if anchor(ui, &mut v) {
            move_to_design(a, v.of(b));
            ui.close();
        }
    });
    stored_positions(a, ui);
    pointer(a, ui);
}
/// Named positions are kept in the device profile.
fn stored_positions(a: &mut App, ui: &mut Ui) {
    let mut dev = a.device();
    let key = "position:";
    let list: Vec<(String, f64, f64)> = dev
        .options
        .iter()
        .filter_map(|(k, v)| {
            let (x, y) = v.split_once(' ')?;
            Some((k.strip_prefix(key)?.to_owned(), x.parse().ok()?, y.parse().ok()?))
        })
        .collect();
    egui::CollapsingHeader::new(tr("stored-positions", "Stored positions")).show(ui, |ui| {
        let mut changed = false;
        for (n, x, y) in &list {
            ui.horizontal(|ui| {
                ui.label(format!("{n}  ({x:.2}, {y:.2})"));
                if ui.small_button(tr("go", "Go")).clicked() {
                    command(a, Command::GoTo { x: *x, y: *y, speed: a.machine.speed });
                }
                if ui.small_button("×").clicked() {
                    dev.options.remove(&format!("{key}{n}"));
                    changed = true;
                }
            });
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut a.machine.stored_name).hint_text(tr("name", "Name")).desired_width(100.0));
            let pos = a.machine.position_xy().filter(|p| p.1);
            if ui
                .add_enabled(
                    pos.is_some() && !a.machine.stored_name.trim().is_empty(),
                    egui::Button::new(tr("store-here", "Store current position")),
                )
                .clicked()
                && let Some((p, _)) = pos
            {
                dev.options.insert(format!("{key}{}", a.machine.stored_name.trim()), format!("{:.4} {:.4}", p.x, p.y));
                changed = true;
            }
        });
        // The connection was opened with the old profile; storing a position must not invalidate it.
        if changed && a.machine.session.is_some() {
            a.info(tr("positions-reconnect", "The device profile changed; connect again before the next job."));
        }
        if changed {
            let r = a.prefs.put_device(dev);
            a.report(r);
        }
    });
}
fn pointer(a: &mut App, ui: &mut Ui) {
    let dev = a.device();
    if dev.can(Capability::Pointer) {
        let on = a.machine.snap.as_ref().is_some_and(|s| s.activity == Some(Activity::Pointer));
        if ui
            .selectable_label(on, tr("pointer", "Pointer light"))
            .on_hover_text(tr("pointer-hint", "Low power beam or red light, switches off after a minute"))
            .clicked()
        {
            command(a, if on { Command::PointerOff } else { Command::PointerOn { power: 1.0 } });
        }
    }
    if dev.can(Capability::TestFire) {
        egui::CollapsingHeader::new(tr("test-fire", "Test fire")).show(ui, |ui| {
            ui.colored_label(theme::DANGER, tr("test-fire-warning", "This switches the beam on. Wear eye protection."));
            ui.horizontal(|ui| {
                Num::new(&mut a.machine.fire.0).range(0.0, MAX_TEST_FIRE_POWER).suffix("%").named("power").show(ui);
                Num::new(&mut a.machine.fire.1).range(1.0, MAX_TEST_FIRE_MS).suffix("ms").named("duration").show(ui);
            });
            ui.checkbox(&mut a.machine.arm_fire, tr("armed", "Armed"));
            let why = cannot(a, Capability::TestFire);
            if ui.add_enabled(why.is_none() && a.machine.arm_fire, egui::Button::new(tr("fire", "Fire once"))).clicked() {
                a.machine.arm_fire = false;
                let (power, millis) = a.machine.fire;
                command(a, Command::TestFire { power, millis });
            }
        });
    }
}
pub fn console_panel(a: &mut App, ui: &mut Ui) {
    let dev = a.device();
    let why = why_not_ready(a);
    ui.horizontal_wrapped(|ui| {
        for m in dev.macros.clone() {
            if ui.add_enabled(why.is_none(), egui::Button::new(&m.name)).on_hover_text(&m.body).clicked() {
                command(a, Command::Macro(m.name));
            }
        }
        if ui.small_button(tr("clear", "Clear")).clicked() {
            a.machine.console.clear();
        }
        if ui.small_button(tr("save-log", "Save log…")).clicked() {
            save_audit(a);
        }
    });
    let h = (ui.available_height() - 30.0).max(60.0);
    let row = ui.text_style_height(&egui::TextStyle::Monospace);
    let n = a.machine.console.len();
    egui::ScrollArea::vertical().max_height(h).min_scrolled_height(h).auto_shrink([false, false]).stick_to_bottom(true).show_rows(
        ui,
        row,
        n,
        |ui, range| {
            for (d, l) in &a.machine.console[range] {
                let c = match d {
                    '>' => theme::EMBER,
                    '!' => theme::DANGER,
                    '·' => ui.visuals().weak_text_color(),
                    _ => ui.visuals().text_color(),
                };
                ui.label(RichText::new(format!("{d} {l}")).monospace().color(c));
            }
        },
    );
    ui.horizontal(|ui| {
        let r = ui.add(
            egui::TextEdit::singleline(&mut a.machine.input)
                .hint_text(tr("console-hint", "Command"))
                .font(egui::TextStyle::Monospace)
                .desired_width(ui.available_width() - 70.0),
        );
        if r.has_focus() {
            let d = ui.input(|i| i32::from(i.key_pressed(egui::Key::ArrowUp)) - i32::from(i.key_pressed(egui::Key::ArrowDown)));
            if d != 0 && !a.machine.history.is_empty() {
                let n = a.machine.history.len();
                a.machine.history_at = (a.machine.history_at as i32 + d).clamp(0, n as i32) as usize;
                a.machine.input =
                    if a.machine.history_at == 0 { String::new() } else { a.machine.history[n - a.machine.history_at].clone() };
            }
        }
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let b = ui.add_enabled(why.is_none() && !a.machine.input.trim().is_empty(), egui::Button::new(tr("send", "Send")));
        let b = if let Some(w) = why.clone() { b.on_disabled_hover_text(w) } else { b };
        if b.clicked() || (enter && why.is_none() && !a.machine.input.trim().is_empty()) {
            let line = std::mem::take(&mut a.machine.input);
            if a.machine.history.last() != Some(&line) {
                a.machine.history.push(line.clone());
            }
            a.machine.history_at = 0;
            command(a, Command::Console(line));
            r.request_focus();
        }
    });
}
fn save_audit(a: &mut App) {
    let entries = a.machine.session.as_ref().and_then(|s| s.audit().ok()).unwrap_or_default();
    let text = if entries.is_empty() {
        a.machine.console.iter().map(|(d, l)| format!("{d} {l}\n")).collect()
    } else {
        entries.iter().filter_map(|e| serde_json::to_string(e).ok()).map(|l| l + "\n").collect::<String>()
    };
    if let Some(p) = rfd::FileDialog::new().set_file_name("taglio-machine-log.jsonl").save_file() {
        let r = std::fs::write(p, text);
        a.report(r);
    }
}
pub fn files_panel(a: &mut App, ui: &mut Ui) {
    if !a.device().can(Capability::ControllerFiles) {
        ui.label(tr("files-unsupported", "This device cannot store jobs, or Taglio has no verified way to transfer them."));
        return;
    }
    let why = why_not_ready(a);
    ui.horizontal(|ui| {
        if ui.add_enabled(why.is_none(), egui::Button::new(tr("refresh", "Refresh"))).clicked() {
            command(a, Command::ListFiles);
        }
        ui.add(egui::TextEdit::singleline(&mut a.machine.upload_name).desired_width(100.0));
        if ui
            .add_enabled(why.is_none() && !a.editor.project().shapes.is_empty(), egui::Button::new(tr("upload", "Upload current job")))
            .clicked()
        {
            let name = a.machine.upload_name.clone();
            with_job(a, move |a, _, job| {
                command(a, Command::Upload { name, job: Box::new(job) });
            });
        }
    });
    if let Some((name, done)) = a.machine.snap.as_ref().and_then(|s| s.transfer.clone()) {
        ui.add(egui::ProgressBar::new(done as f32).text(format!("{name}  {:.0} %", done * 100.0)));
    }
    let card = a.device().adapter == "marlin";
    if card {
        ui.weak(tr(
            "card-hint",
            "Names have up to eight letters or digits. Writing over the serial port is slow, because every line of the job is confirmed. A job from the card can be stopped, but not paused.",
        ));
    }
    for f in a.machine.files.clone() {
        ui.horizontal(|ui| {
            ui.label(f.size.map_or(f.name.clone(), |n| format!("{}  {:.1} kB", f.name, n as f64 / 1000.0)));
            if !card && ui.add_enabled(why.is_none(), egui::Button::new(tr("save-copy", "Save copy…")).small()).clicked() {
                command(a, Command::DownloadFile(f.name.clone()));
            }
            if ui
                .add_enabled(why.is_none() && f.sha256.is_some(), egui::Button::new(tr("run-file", "Run…")).small())
                .on_disabled_hover_text(tr("run-file-unknown", "Only files written in this session can be started from here"))
                .on_hover_text(tr("run-file-hint", "Runs only if the file is identical to the current job"))
                .clicked()
            {
                let name = f.name.clone();
                with_job(a, |a, plan, job| a.dialog = Some(Dialog::Start { plan, job: Box::new(job), file: Some(name) }));
            }
            if ui.add_enabled(why.is_none(), egui::Button::new(tr("delete", "Delete")).small()).clicked() {
                a.dialog = Some(Dialog::DeleteFile(f.name.clone()));
            }
        });
    }
}
/// Controller settings with backup, comparison and confirmed writing.
pub fn settings_panel(a: &mut App, ui: &mut Ui) {
    if !a.device().can(Capability::Settings) {
        ui.label(tr("machine-settings-unsupported", "Reading and writing machine settings is not supported for this device."));
        return;
    }
    let why = why_not_ready(a);
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(why.is_none(), egui::Button::new(tr("read", "Read from machine"))).clicked() {
            command(a, Command::ReadSettings);
        }
        if ui.button(tr("load-backup", "Load backup…")).clicked()
            && let Some(p) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file()
        {
            let r =
                std::fs::read_to_string(p).map_err(|e| e.to_string()).and_then(|t| MachineSettings::import(&t).map_err(|e| e.to_string()));
            if let Some(s) = a.report(r) {
                a.machine.edited = s.values;
            }
        }
        let cur = a.machine.snap.as_ref().and_then(|s| s.settings.clone());
        if let Some(cur) = cur {
            if ui.button(tr("save-backup", "Save backup…")).clicked()
                && let Some(p) = rfd::FileDialog::new().set_file_name("machine-settings.json").save_file()
            {
                let r = std::fs::write(p, cur.export());
                a.report(r);
            }
            let target = MachineSettings { values: a.machine.edited.clone(), ..cur.clone() };
            let diff = cur.diff(&target);
            if ui
                .add_enabled(
                    !diff.is_empty() && why.is_none(),
                    egui::Button::new(format!("{} ({})", tr("write", "Write changes…"), diff.len())),
                )
                .clicked()
            {
                let r = cur.check_restore(&target);
                if a.report(r).is_some() {
                    a.machine.restore = Some(target);
                    a.dialog = Some(Dialog::WriteSettings(diff));
                }
            }
        }
    });
    if a.machine.edited.is_empty() {
        ui.weak(tr("settings-not-read", "Not read yet"));
        return;
    }
    egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
        egui::Grid::new("machine-settings").striped(true).num_columns(4).show(ui, |ui| {
            for (id, v) in &mut a.machine.edited {
                let info = setting_info(*id);
                ui.monospace(format!("${id}"));
                ui.label(info.map_or("", |i| i.name));
                ui.add(egui::TextEdit::singleline(v).desired_width(80.0));
                ui.weak(info.map_or("", |i| i.unit));
                ui.end_row();
            }
        });
    });
}
pub fn write_settings(a: &mut App) {
    if let Some(cur) = a.machine.snap.as_ref().and_then(|s| s.settings.clone()) {
        store_backup(a, &cur, BackupOrigin::BeforeWrite);
    }
    if let Some(t) = a.machine.restore.take() {
        command(a, Command::RestoreSettings(t));
    }
}
/// The G-code profile a device uses.
pub fn profile_name(d: &DeviceProfile) -> String {
    d.options.get(PROFILE_OPTION).cloned().unwrap_or_default()
}
