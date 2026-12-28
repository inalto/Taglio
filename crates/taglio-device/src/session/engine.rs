use super::*;
use crate::gcode::template::Template;
use crate::gcode::{GcodeSettings, JobSnapshot, Slot, TimeUnit, Value, Var};
use crate::lex::{self, LineClass};
use crate::transport::TransportError;
use crate::{SIMULATOR_LABEL, device_hash};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use taglio_document::device::{Capability, TransferMode};

mod card;
use card::Card;

const QUEUE: usize = 1024;
const AUDIT_LIMIT: usize = 20_000;
const RESET: u8 = 0x18;
const JOG_CANCEL: u8 = 0x85;
/// Idle reports needed in a row, because GRBL can report idle just before it starts a new move.
const IDLE_REPORTS: u32 = 2;
/// A file may contain dwells, during which GRBL reports idle.
const FILE_IDLE: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Job,
    Command,
    /// Reads only, so it may be repeated.
    Query,
}
#[derive(Debug, Clone)]
struct Line {
    text: String,
    kind: Kind,
    tries: u8,
}
impl Line {
    fn size(&self) -> usize {
        self.text.len() + 1
    }
    /// GRBL loses serial data while it writes these to its EEPROM.
    fn alone(&self) -> bool {
        self.text.starts_with("G10") || self.text.starts_with('$') && !self.text.starts_with("$J")
    }
}
/// Waits for the machine to stand still after the last acknowledgement.
#[derive(Default)]
struct Settle {
    /// Number of the first status request that counts.
    from: Option<u64>,
    idle: u32,
}
struct Job {
    payload: Vec<u8>,
    cursor: usize,
    progress: JobProgress,
    started: Duration,
    /// Last M3/M4 line, repeated when a controller without feed hold resumes.
    arm: Option<String>,
    /// The controller announced the end of the file.
    file_end: bool,
}
struct JogDrive {
    direction: [f64; 2],
    speed: f64,
    refreshed: Duration,
    /// Motion is queued up to this time.
    until: Duration,
}
enum Phase {
    None,
    Connecting {
        deadline: Duration,
        asked: Option<Duration>,
        start: Duration,
        opened: bool,
    },
    /// Reading identity and settings.
    Greeting,
    /// Feed hold sent, reset follows.
    Holding {
        since: Duration,
        next: State,
    },
    /// Reset sent, waiting for a report.
    Resetting {
        since: Duration,
        next: State,
    },
}
pub struct Engine {
    transport: Box<dyn Transport>,
    device: DeviceProfile,
    device_hash: String,
    gcode: GcodeProfile,
    set: GcodeSettings,
    opt: SessionOptions,
    clock: Arc<dyn Clock>,
    events: Sender<Event>,
    id: u64,
    epoch: u64,
    state: State,
    activity: Option<Activity>,
    activity_since: Duration,
    phase: Phase,
    needs_reconcile: bool,
    reconciling: bool,
    /// The controller restarted or raised an alarm since the position was last known to be good.
    position_lost: bool,
    controller: String,
    identified: bool,
    pending: VecDeque<Line>,
    inflight: VecDeque<Line>,
    /// Late acknowledgements after an abort are ignored until then.
    deaf_until: Duration,
    job: Option<Job>,
    settle: Settle,
    status_sent: u64,
    status_seen: u64,
    last_status: Duration,
    unanswered: Option<Duration>,
    last_received: Duration,
    last_exchange: Duration,
    idle_since: Option<Duration>,
    position: Option<Position>,
    homed: bool,
    /// Work offset while no job is active: machine position minus this is the profile's position.
    base: [f64; 3],
    wco: [f64; 3],
    user_origin: Option<[f64; 2]>,
    origin_shifted: bool,
    systems: BTreeMap<String, [f64; 3]>,
    settings: Option<MachineSettings>,
    collecting: BTreeMap<u16, String>,
    restoring: Option<(MachineSettings, usize)>,
    jog: Option<JogDrive>,
    /// Repeat the jog cancel while lines from the receive buffer still start new jogs.
    cancelling: bool,
    /// Lines that must leave in a single write.
    burst: Option<Vec<String>>,
    audit: Vec<AuditEntry>,
    last_progress: f64,
    /// Work on the memory card of a Marlin board.
    card: Option<Card>,
    /// The controller may be running a program from its card. Outlives the connection.
    card_job: bool,
    /// Files this session wrote completely.
    stored: BTreeMap<String, card::Stored>,
    /// Progress reports in a row that said that nothing is running.
    not_running: u32,
}
type Done = Result<(), SessionError>;

impl Engine {
    pub fn new(
        transport: Box<dyn Transport>,
        device: DeviceProfile,
        gcode: GcodeProfile,
        opt: SessionOptions,
        clock: Arc<dyn Clock>,
        events: Sender<Event>,
    ) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let now = clock.elapsed();
        Self {
            transport,
            device_hash: device_hash(&device),
            device,
            set: gcode.settings.effective(),
            gcode,
            opt,
            clock,
            events,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            epoch: 0,
            state: State::Disconnected,
            activity: None,
            activity_since: now,
            phase: Phase::None,
            needs_reconcile: false,
            reconciling: false,
            position_lost: false,
            controller: String::new(),
            identified: false,
            pending: VecDeque::new(),
            inflight: VecDeque::new(),
            deaf_until: Duration::ZERO,
            job: None,
            settle: Settle::default(),
            status_sent: 0,
            status_seen: 0,
            last_status: now,
            unanswered: None,
            last_received: now,
            last_exchange: now,
            idle_since: None,
            position: None,
            homed: false,
            base: [0.0; 3],
            wco: [0.0; 3],
            user_origin: None,
            origin_shifted: false,
            systems: BTreeMap::new(),
            settings: None,
            collecting: BTreeMap::new(),
            restoring: None,
            jog: None,
            cancelling: false,
            burst: None,
            audit: vec![],
            last_progress: 0.0,
            card: None,
            card_job: false,
            stored: BTreeMap::new(),
            not_running: 0,
        }
    }
    pub fn snapshot(&self) -> SessionSnapshot {
        SessionSnapshot {
            session: self.id,
            epoch: self.epoch,
            state: self.state,
            activity: self.activity,
            link_open: self.transport.is_open(),
            needs_reconcile: self.needs_reconcile,
            simulator: self.transport.is_simulator(),
            controller: self.controller.clone(),
            device_hash: self.device_hash.clone(),
            position: self.position.clone(),
            user_origin: self.user_origin,
            origin_shifted: self.origin_shifted,
            settings: self.settings.clone(),
            progress: self.job.as_ref().map(|j| j.progress.clone()),
            transfer: self.card.as_ref().and_then(Card::transfer),
            taken: self.now(),
        }
    }
    pub fn state(&self) -> State {
        self.state
    }
    pub fn audit(&self) -> &[AuditEntry] {
        &self.audit
    }
    pub fn is_open(&self) -> bool {
        self.transport.is_open()
    }
    pub fn is_busy(&self) -> bool {
        self.job.is_some()
            || self.activity.is_some()
            || !matches!(self.phase, Phase::None)
            || self.reconciling
            || !self.inflight.is_empty()
            || !self.pending.is_empty()
    }
    fn now(&self) -> Duration {
        self.clock.elapsed()
    }
    fn emit(&self, e: Event) {
        // Nobody has to listen.
        let _ = self.events.send(e);
    }
    fn note(&mut self, kind: AuditKind, detail: impl AsRef<str>) {
        let d = redact(detail.as_ref());
        let detail = if self.transport.is_simulator() { format!("{SIMULATOR_LABEL} {d}") } else { d };
        tracing::info!("{detail}");
        let e = AuditEntry { time: self.clock.now(), kind, detail };
        if self.audit.len() >= AUDIT_LIMIT {
            self.audit.drain(..AUDIT_LIMIT / 10);
        }
        self.audit.push(e.clone());
        self.emit(Event::Audit(e));
    }
    fn warn(&mut self, m: impl Into<String>) {
        let m = m.into();
        self.note(AuditKind::Error, &m);
        self.emit(Event::Warning(m));
    }
    fn set_state(&mut self, s: State, reason: impl Into<String>) {
        if self.state != s {
            let reason = reason.into();
            self.note(AuditKind::State, format!("{:?} -> {s:?}: {reason}", self.state));
            self.state = s;
            self.epoch += 1;
            self.emit(Event::State { state: s, reason });
        }
    }
    fn set_activity(&mut self, a: Option<Activity>) {
        if self.activity != a {
            self.activity = a;
            self.cancelling = false;
            self.activity_since = self.now();
            self.epoch += 1;
            self.settle = Settle::default();
            self.emit(Event::Activity(a));
        }
    }
    fn set_origin(&mut self, o: Option<[f64; 2]>) {
        self.user_origin = o;
        self.epoch += 1;
        self.emit(Event::UserOrigin(o));
    }

    // ---- requests ----

    pub fn handle(&mut self, c: Command) -> Done {
        let r = self.dispatch(c);
        if let Err(e) = &r {
            self.note(AuditKind::Command, format!("refused: {e}"));
        }
        r
    }
    fn dispatch(&mut self, c: Command) -> Done {
        use Command::*;
        match c {
            Connect => self.connect(),
            Disconnect => {
                if self.job.is_some() || self.activity.is_some() {
                    return Err(self.activity.map_or(SessionError::WrongState(self.state), SessionError::Busy));
                }
                self.close_link();
                self.set_state(if self.needs_reconcile { State::Uncertain } else { State::Disconnected }, "disconnected by the operator");
                Ok(())
            }
            StartJob(job, token) => self.start_job(*job, token),
            Pause => self.pause(),
            Resume => self.resume(),
            Stop => self.stop(false),
            EmergencyStop => self.stop(true),
            Reconcile(how) => self.reconcile(how),
            Unlock => {
                if self.state != State::Alarm {
                    return Err(SessionError::WrongState(self.state));
                }
                self.note(AuditKind::Safety, "alarm unlocked by the operator");
                self.position_lost = true;
                self.queue("$X", Kind::Command)?;
                self.set_activity(Some(Activity::Console));
                Ok(())
            }
            Home => {
                if self.state != State::Alarm {
                    self.idle()?;
                }
                self.start_home()
            }
            Jog { delta, speed } => self.jog(delta, speed),
            JogStart { direction, speed } => self.jog_start(direction, speed),
            JogCancel => self.jog_cancel(),
            GoTo { x, y, speed } => self.go_to([x, y], speed),
            GoToOrigin { user } => {
                let p = if user { self.user_origin.ok_or(SessionError::NoOrigin)? } else { [0.0, 0.0] };
                self.go_to(p, self.device.limits.jog_speed)
            }
            SetUserOrigin => self.set_user_origin(),
            ClearUserOrigin => self.clear_user_origin(),
            FocusZ(z) => {
                self.idle()?;
                self.need(Capability::ZAxis, "a Z axis")?;
                if !z.is_finite() || z.abs() > 1000.0 {
                    return Err(SessionError::Invalid("the height"));
                }
                self.begin(Activity::Jog, format!("focus to Z {z:.3}"))?;
                self.slot(Slot::ToolOff, &|_| Value::Missing)?;
                self.queue("G90", Kind::Command)?;
                self.slot(Slot::FocusZ, &|v| if v == Var::Z { Value::Set(format!("{z:.3}")) } else { Value::Missing })
            }
            Frame(r) => self.frame(r),
            PointerOn { power } => self.pointer_on(power),
            PointerOff => {
                if self.activity != Some(Activity::Pointer) {
                    return Ok(());
                }
                self.pointer_off()
            }
            TestFire { power, millis } => self.test_fire(power, millis),
            Console(l) => self.console(&l),
            Macro(n) => {
                let m = self.device.macros.iter().find(|m| m.name == n).ok_or_else(|| SessionError::NoMacro(n.clone()))?;
                let body = m.body.clone();
                self.idle()?;
                self.note(AuditKind::Command, format!("macro {n}"));
                self.send_checked(&body.lines().map(str::to_owned).collect::<Vec<_>>())
            }
            ReadSettings => {
                self.idle()?;
                self.need_settings()?;
                self.begin(Activity::Settings, "read settings")?;
                self.queue("$$", Kind::Query)
            }
            RestoreSettings(target) => self.restore(target),
            ListFiles | Upload { .. } | RunFile { .. } | DeleteFile(_) | DownloadFile(_) if self.opt.dialect == Dialect::Marlin => {
                self.card_command(c)
            }
            ListFiles => {
                self.idle()?;
                let l = self.files()?.list()?;
                self.emit(Event::Files(l));
                Ok(())
            }
            Upload { name, job } => {
                self.idle()?;
                self.check_job(&job)?;
                self.files()?.upload(&name, &job.payload)?;
                self.note(AuditKind::Job, format!("uploaded {name} ({})", job.sha256));
                self.dispatch(ListFiles)
            }
            RunFile { name, job, token } => {
                self.redeem(&job, &token)?;
                let stored = self.files()?.list()?.into_iter().find(|f| f.name == name).ok_or_else(|| FileError::NotFound(name.clone()))?;
                if stored.sha256.as_ref() != Some(&job.sha256) {
                    return Err(SessionError::Job("the file on the controller is not this job; upload it again".into()));
                }
                self.files()?.run(&name)?;
                self.note(AuditKind::Job, format!("started file {name} {} plan {}", job.sha256, job.plan_hash));
                self.begin_job(vec![], true);
                Ok(())
            }
            DeleteFile(name) => {
                self.idle()?;
                self.files()?.delete(&name)?;
                self.note(AuditKind::Command, format!("deleted file {name}"));
                self.dispatch(ListFiles)
            }
            DownloadFile(name) => {
                self.idle()?;
                let data = self.files()?.download(&name)?;
                self.emit(Event::FileData { name, data });
                Ok(())
            }
        }
    }
    fn files(&mut self) -> Result<&mut dyn crate::transport::FileStore, SessionError> {
        self.need(Capability::ControllerFiles, "files on the controller")?;
        self.transport.files().ok_or(SessionError::Unsupported("files over this connection"))
    }
    fn need(&self, c: Capability, what: &'static str) -> Done {
        if self.device.can(c) { Ok(()) } else { Err(SessionError::Unsupported(what)) }
    }
    fn need_settings(&self) -> Done {
        self.need(Capability::Settings, "machine settings")?;
        if self.opt.dialect == Dialect::Grbl { Ok(()) } else { Err(SessionError::Unsupported("machine settings")) }
    }
    /// Ready, connected and nothing else going on.
    fn idle(&self) -> Done {
        if self.state != State::Ready {
            return Err(SessionError::WrongState(self.state));
        }
        if let Some(a) = self.activity {
            return Err(SessionError::Busy(a));
        }
        if !self.transport.is_open() {
            return Err(SessionError::NotConnected);
        }
        Ok(())
    }
    fn begin(&mut self, a: Activity, what: impl AsRef<str>) -> Done {
        self.note(AuditKind::Command, what);
        self.set_activity(Some(a));
        Ok(())
    }
    fn queue(&mut self, text: impl Into<String>, kind: Kind) -> Done {
        if self.pending.len() >= QUEUE {
            return Err(SessionError::QueueFull);
        }
        let text = text.into();
        if !text.is_empty() {
            self.pending.push_back(Line { text, kind, tries: 0 });
        }
        Ok(())
    }
    fn render(&self, s: Slot, f: &dyn Fn(Var) -> Value) -> Result<Vec<String>, SessionError> {
        let t = Template::parse(self.gcode.block(s)).map_err(|_| SessionError::NoBlock(s.name()))?;
        t.render(f).map_err(|_| SessionError::NoBlock(s.name()))
    }
    fn slot(&mut self, s: Slot, f: &dyn Fn(Var) -> Value) -> Done {
        for l in self.render(s, f)? {
            self.queue(l, Kind::Command)?;
        }
        Ok(())
    }
    fn speed(&self, v: f64) -> Result<f64, SessionError> {
        if !(v.is_finite() && v > 0.0) {
            return Err(SessionError::Invalid("the speed"));
        }
        Ok(v.min(self.device.limits.max_speed_x.min(self.device.limits.max_speed_y).max(0.1)))
    }
    fn inside(&self, p: [f64; 2]) -> bool {
        let b = self.device.machine_bounds();
        let e = 0.01;
        p[0] >= b.x0 - e && p[0] <= b.x1 + e && p[1] >= b.y0 - e && p[1] <= b.y1 + e
    }
    fn here(&self) -> Result<[f64; 3], SessionError> {
        self.position.as_ref().filter(|p| p.is_fresh(self.now(), POSITION_LIFETIME)).map(|p| p.machine).ok_or(SessionError::NoPosition)
    }

    // ---- connection ----

    fn connect(&mut self) -> Done {
        if self.transport.is_open() || matches!(self.phase, Phase::Connecting { .. }) {
            return Err(SessionError::WrongState(self.state));
        }
        let now = self.now();
        self.note(AuditKind::Connection, format!("connecting to {}", self.transport.name()));
        self.clear_queues();
        self.controller.clear();
        self.identified = false;
        (self.position, self.settings, self.homed) = (None, None, false);
        self.phase = Phase::Connecting { deadline: now + self.opt.connect_timeout, asked: None, start: now, opened: false };
        self.set_state(State::Connecting, "connecting");
        Ok(())
    }
    fn close_link(&mut self) {
        self.transport.close();
        self.clear_queues();
        self.phase = Phase::None;
        self.reconciling = false;
        self.position = None;
        self.jog = None;
        self.restoring = None;
        self.card = None;
        self.set_activity(None);
        self.note(AuditKind::Connection, "connection closed");
    }
    fn clear_queues(&mut self) {
        self.pending.clear();
        self.inflight.clear();
        self.burst = None;
        self.unanswered = None;
        self.status_seen = self.status_sent;
        self.settle = Settle::default();
        self.collecting.clear();
    }
    /// The link broke, or it is no longer known what the controller did.
    fn lose(&mut self, reason: &str, link_broken: bool) {
        let moving = self.job.is_some()
            || self.activity.is_some_and(|a| a != Activity::Files)
            || matches!(self.phase, Phase::Holding { .. } | Phase::Resetting { .. });
        self.note(AuditKind::Error, reason);
        self.needs_reconcile |= moving;
        if !link_broken {
            self.kill();
        }
        self.finish_job(JobOutcome::Failed(reason.into()));
        self.close_link_if(link_broken);
        let s = if self.needs_reconcile {
            State::Uncertain
        } else if link_broken {
            State::Disconnected
        } else {
            State::Error
        };
        self.needs_reconcile |= s == State::Error;
        self.emit(Event::Warning(reason.into()));
        self.set_state(s, reason);
    }
    fn close_link_if(&mut self, broken: bool) {
        if broken {
            self.close_link();
        } else {
            self.clear_queues();
            self.phase = Phase::None;
            self.reconciling = false;
            self.jog = None;
            self.restoring = None;
            self.card = None;
            self.set_activity(None);
        }
    }
    /// Beam and motion off as fast as the controller allows. Errors are reported by the next read.
    fn kill(&mut self) {
        self.note(AuditKind::Safety, "controller reset, beam off");
        self.clear_queues();
        self.deaf_until = self.now() + Duration::from_millis(300);
        let r = if self.opt.dialect.realtime() {
            self.transport.write_realtime(RESET)
        } else {
            self.position_lost = true;
            let mut lines = self.render(Slot::Abort, &|_| Value::Missing).unwrap_or_else(|_| vec!["M5".into()]);
            lines.splice(0..0, self.card_abort());
            self.transport.write((lines.join("\n") + "\n").as_bytes())
        };
        if let Err(e) = r {
            self.note(AuditKind::Error, format!("the reset could not be sent: {e}"));
        }
    }

    // ---- jobs ----

    fn check_job(&self, job: &ControllerJob) -> Done {
        let bad = |m: String| Err(SessionError::Job(m));
        if job.device_hash != self.device_hash || job.adapter != self.device.adapter {
            return bad("it was made for other device settings".into());
        }
        if crate::hex_sha256(&job.payload) != job.sha256 {
            return bad("the output is damaged".into());
        }
        JobSnapshot::of(job).map_err(|e| SessionError::Job(e.to_string()))?;
        let max = self.device.buffer_size.min(self.set.max_line_length + 1);
        for (i, l) in job.payload.split(|b| *b == b'\n').enumerate() {
            let l = l.strip_suffix(b"\r").unwrap_or(l);
            if l.len() + 1 > max && !matches!(l.first(), Some(b';' | b'(')) {
                return bad(format!("line {} is longer than the receive buffer", i + 1));
            }
            if l.iter().any(|b| *b >= 0x80 || *b < 0x20 && *b != b'\t' || self.opt.dialect.realtime() && matches!(b, b'?' | b'!' | b'~')) {
                return bad(format!("line {} contains a character that the controller would execute at once", i + 1));
            }
        }
        Ok(())
    }
    fn redeem(&mut self, job: &ControllerJob, t: &StartToken) -> Done {
        self.idle()?;
        self.need(Capability::Stream, "sending jobs")?;
        if t.session != self.id || t.epoch != self.epoch || t.job != job.sha256 || self.now().saturating_sub(t.issued) > TOKEN_LIFETIME {
            return Err(SessionError::TokenExpired);
        }
        self.check_job(job)
    }
    fn start_job(&mut self, job: ControllerJob, t: StartToken) -> Done {
        self.redeem(&job, &t)?;
        self.note(AuditKind::Job, format!("started {} plan {}", job.sha256, job.plan_hash));
        self.begin_job(job.payload, false);
        Ok(())
    }
    fn begin_job(&mut self, payload: Vec<u8>, from_file: bool) {
        let lines = payload.split(|b| *b == b'\n').filter(|l| job_line(l).is_some()).count();
        let now = self.now();
        self.settle = Settle::default();
        self.last_exchange = now;
        self.last_progress = 0.0;
        self.idle_since = None;
        self.job = Some(Job {
            payload,
            cursor: 0,
            progress: JobProgress { lines, from_file, ..Default::default() },
            started: now,
            arm: None,
            file_end: false,
        });
        self.set_state(State::Running, "job started");
    }
    fn finish_job(&mut self, o: JobOutcome) {
        if let Some(j) = self.job.take() {
            self.note(AuditKind::Job, format!("{o:?} after {} of {} lines", j.progress.acknowledged, j.progress.lines));
            self.emit(Event::Progress(j.progress));
            self.emit(Event::JobFinished(o));
        }
    }
    fn pause(&mut self) -> Done {
        if self.state != State::Running {
            return Err(SessionError::WrongState(self.state));
        }
        self.need(Capability::PauseResume, "pausing")?;
        if self.card_job {
            // The laser state could not be restored reliably afterwards.
            return Err(SessionError::Unsupported("pausing a job on the memory card; stop it instead"));
        }
        if self.opt.dialect.realtime() {
            self.realtime(b'!')?;
        }
        // Without feed hold the queue runs empty first, then `fill` sends the pause block.
        self.set_state(State::Paused, "paused by the operator");
        if !self.opt.dialect.realtime() {
            self.slot(Slot::Pause, &|_| Value::Missing)?;
        }
        Ok(())
    }
    fn resume(&mut self) -> Done {
        if self.state != State::Paused {
            return Err(SessionError::WrongState(self.state));
        }
        if self.opt.dialect.realtime() {
            self.realtime(b'~')?;
        } else {
            self.slot(Slot::Resume, &|_| Value::Missing)?;
            if let Some(a) = self.job.as_ref().and_then(|j| j.arm.clone()) {
                self.queue(a, Kind::Command)?;
            }
        }
        self.settle = Settle::default();
        self.last_exchange = self.now();
        self.set_state(State::Running, "resumed by the operator");
        Ok(())
    }
    fn stop(&mut self, now: bool) -> Done {
        if !self.transport.is_open() {
            return Err(SessionError::NotConnected);
        }
        self.note(AuditKind::Safety, if now { "emergency stop" } else { "stop" });
        let hold = !now && self.activity != Some(Activity::Home);
        self.halt(hold, JobOutcome::Stopped, State::Ready);
        Ok(())
    }
    /// Stops everything. With `hold` the machine brakes first, which keeps its position.
    fn halt(&mut self, hold: bool, o: JobOutcome, next: State) {
        let since = self.now();
        let moving = self.job.is_some() || self.card_job || self.activity.is_some_and(|a| a != Activity::Files);
        self.finish_job(o);
        self.pending.clear();
        self.burst = None;
        self.jog = None;
        self.restoring = None;
        self.reconciling = false;
        self.set_activity(None);
        self.set_state(State::Stopping, "stopping");
        if hold && self.opt.dialect.realtime() {
            if self.realtime(b'!').is_ok() {
                self.phase = Phase::Holding { since, next };
            }
        } else {
            let lost = self.position_lost;
            self.kill();
            self.card = None;
            if self.opt.dialect.realtime() {
                self.phase = Phase::Resetting { since, next };
            } else {
                self.needs_reconcile |= moving;
                self.position_lost = lost || moving;
                let s = if self.needs_reconcile && next == State::Ready { State::Uncertain } else { next };
                self.set_state(s, if moving { "stopped; the controller does not report where" } else { "stopped" });
            }
        }
    }
    fn realtime(&mut self, b: u8) -> Done {
        if let Err(e) = self.transport.write_realtime(b) {
            self.lose(&e.to_string(), true);
            return Err(SessionError::NotConnected);
        }
        Ok(())
    }
    fn reconcile(&mut self, how: Reconcile) -> Done {
        if !matches!(self.state, State::Uncertain | State::Error | State::Alarm) {
            return Err(SessionError::WrongState(self.state));
        }
        if !self.transport.is_open() {
            return Err(SessionError::NotConnected);
        }
        if self.reconciling || self.activity.is_some() {
            return Err(SessionError::Busy(self.activity.unwrap_or(Activity::Console)));
        }
        if self.card_job {
            return Err(SessionError::CardRunning);
        }
        match how {
            Reconcile::Home => {
                self.note(AuditKind::Safety, "reconcile by homing");
                return self.start_home();
            }
            Reconcile::Status if self.position_lost || !self.opt.dialect.realtime() || self.state == State::Alarm => {
                return Err(SessionError::Unsupported("trusting the position here; home the machine or confirm it yourself"));
            }
            Reconcile::Status => self.note(AuditKind::Safety, "reconcile by status"),
            Reconcile::OperatorConfirm => {
                self.note(AuditKind::Safety, "the operator confirmed the machine position");
                self.position_lost = false;
                if self.state == State::Alarm || self.opt.dialect == Dialect::Smoothie {
                    self.queue("$X", Kind::Command)?;
                }
            }
        }
        self.slot(Slot::ToolOff, &|_| Value::Missing)?;
        self.reconciling = true;
        self.settle = Settle::default();
        self.last_exchange = self.now();
        Ok(())
    }

    // ---- motion without a job ----

    fn start_home(&mut self) -> Done {
        self.need(Capability::Home, "homing")?;
        if !self.transport.is_open() {
            return Err(SessionError::NotConnected);
        }
        let lines = self.render(Slot::Home, &|_| Value::Missing)?;
        if lines.is_empty() {
            return Err(SessionError::NoBlock(Slot::Home.name()));
        }
        self.begin(Activity::Home, "home")?;
        for l in lines {
            self.queue(l, Kind::Command)?;
        }
        Ok(())
    }
    fn feed(&self, v: f64) -> String {
        format!("{:.1}", v * 60.0)
    }
    /// Beam-free move. GRBL's `$J` never switches the beam on and can be cancelled.
    fn queue_move(&mut self, absolute: bool, axes: &[(char, f64)], speed: f64) -> Done {
        let mut t = String::new();
        for (l, v) in axes {
            let shift = if absolute && self.origin_shifted { self.base["XYZ".find(*l).unwrap_or(0)] } else { 0.0 };
            t.push_str(&format!(" {l}{:.3}", v + shift));
        }
        let mode = if absolute { "G90" } else { "G91" };
        let f = self.feed(speed);
        if self.opt.dialect == Dialect::Grbl {
            self.queue(format!("$J={mode} G21{t} F{f}"), Kind::Command)
        } else {
            self.queue("G21", Kind::Command)?;
            self.queue(mode, Kind::Command)?;
            self.queue(format!("G0{t} F{f} S0"), Kind::Command)?;
            self.queue("G90", Kind::Command)
        }
    }
    fn jog(&mut self, d: [f64; 3], speed: f64) -> Done {
        self.idle()?;
        self.need(Capability::Jog, "jogging")?;
        let speed = self.speed(speed)?;
        if d.iter().any(|v| !v.is_finite())
            || d == [0.0; 3]
            || d[0].abs() > self.device.width
            || d[1].abs() > self.device.height
            || d[2].abs() > 200.0
        {
            return Err(SessionError::Invalid("the jog distance"));
        }
        if d[2] != 0.0 {
            self.need(Capability::ZAxis, "a Z axis")?;
        }
        if self.homed
            && let Ok(p) = self.here()
            && !self.inside([p[0] + d[0], p[1] + d[1]])
        {
            return Err(SessionError::OutOfBounds);
        }
        self.begin(Activity::Jog, format!("jog {d:?} at {speed} mm/s"))?;
        let axes: Vec<_> = "XYZ".chars().zip(d).filter(|a| a.1 != 0.0).collect();
        self.queue_move(false, &axes, speed)
    }
    fn jog_start(&mut self, dir: [f64; 2], speed: f64) -> Done {
        let now = self.now();
        let len = dir[0].hypot(dir[1]);
        if !(len.is_finite() && len > 0.0) {
            return Err(SessionError::Invalid("the direction"));
        }
        let dir = [dir[0] / len, dir[1] / len];
        let speed = self.speed(speed)?;
        if self.activity == Some(Activity::ContinuousJog) {
            if let Some(j) = &mut self.jog {
                (j.direction, j.speed, j.refreshed) = (dir, speed, now);
                return Ok(());
            }
            return Err(SessionError::Busy(Activity::ContinuousJog));
        }
        self.idle()?;
        self.need(Capability::ContinuousJog, "continuous jogging")?;
        self.begin(Activity::ContinuousJog, format!("continuous jog {dir:?} at {speed} mm/s"))?;
        self.jog = Some(JogDrive { direction: dir, speed, refreshed: now, until: now });
        Ok(())
    }
    fn jog_cancel(&mut self) -> Done {
        if !matches!(self.activity, Some(Activity::Jog | Activity::ContinuousJog | Activity::Frame)) {
            return Ok(());
        }
        self.jog = None;
        self.pending.clear();
        if self.opt.dialect == Dialect::Grbl {
            self.realtime(JOG_CANCEL)?;
            self.cancelling = true;
        } else {
            self.queue("G90", Kind::Command)?;
        }
        self.settle = Settle::default();
        Ok(())
    }
    /// Queues short moves just in time, so that little motion remains if this program stops working.
    fn feed_jog(&mut self) {
        const STEP: Duration = Duration::from_millis(150);
        let now = self.now();
        let Some(j) = &mut self.jog else { return };
        if now.saturating_sub(j.refreshed) > self.opt.jog_keepalive {
            let _ = self.jog_cancel();
            return;
        }
        if !self.pending.is_empty() || self.inflight.len() > 4 || j.until > now + STEP * 2 {
            return;
        }
        j.until = j.until.max(now) + STEP;
        let (dir, speed) = (j.direction, j.speed);
        let step = (speed * STEP.as_secs_f64()).max(0.02);
        if self.homed
            && let Ok(p) = self.here()
            && !self.inside([p[0] + dir[0] * step * 3.0, p[1] + dir[1] * step * 3.0])
        {
            self.jog = None;
            self.emit(Event::Warning("the edge of the machine area is reached".into()));
            return;
        }
        let axes: Vec<_> = [('X', dir[0] * step), ('Y', dir[1] * step)].into_iter().filter(|a| a.1.abs() >= 0.0005).collect();
        if self.queue_move(false, &axes, speed).is_err() {
            self.jog = None;
        }
    }
    fn go_to(&mut self, p: [f64; 2], speed: f64) -> Done {
        self.idle()?;
        self.need(Capability::Jog, "jogging")?;
        let speed = self.speed(speed)?;
        if !self.inside(p) {
            return Err(SessionError::OutOfBounds);
        }
        self.begin(Activity::Jog, format!("go to {:.3}, {:.3}", p[0], p[1]))?;
        self.queue_move(true, &[('X', p[0]), ('Y', p[1])], speed)
    }
    fn frame(&mut self, r: FrameRequest) -> Done {
        self.idle()?;
        self.need(Capability::Frame, "framing")?;
        let speed = self.speed(r.speed)?;
        if r.points.len() < 2 || r.points.len() > 200 || r.repeats == 0 || (r.points.len() + 1) * r.repeats as usize * 4 > QUEUE {
            return Err(SessionError::Invalid("the number of frame points or repeats"));
        }
        let o = match r.origin {
            JobOrigin::Machine => [0.0, 0.0],
            JobOrigin::UserOrigin => self.user_origin.ok_or(SessionError::NoOrigin)?,
            JobOrigin::CurrentPosition => self.here().map(|p| [p[0], p[1]])?,
        };
        let pts: Vec<_> = r.points.iter().map(|p| [p.x + o[0], p.y + o[1]]).collect();
        if !pts.iter().all(|p| self.inside(*p)) {
            return Err(SessionError::OutOfBounds);
        }
        self.begin(Activity::Frame, format!("frame with {} points, beam off", pts.len()))?;
        self.slot(Slot::ToolOff, &|_| Value::Missing)?;
        for _ in 0..r.repeats {
            for p in pts.iter().chain(pts.first()) {
                self.queue_move(true, &[('X', p[0]), ('Y', p[1])], speed)?;
            }
        }
        if r.origin == JobOrigin::CurrentPosition {
            self.queue_move(true, &[('X', o[0]), ('Y', o[1])], speed)?;
        }
        Ok(())
    }
    fn set_user_origin(&mut self) -> Done {
        self.idle()?;
        self.need(Capability::UserOrigin, "a user origin")?;
        let p = self.here()?;
        let lines = self.render(Slot::ZeroAll, &|_| Value::Missing)?;
        if lines.is_empty() {
            return Err(SessionError::NoBlock(Slot::ZeroAll.name()));
        }
        self.begin(Activity::Origin, format!("user origin set to {:.3}, {:.3}", p[0], p[1]))?;
        for l in lines {
            self.queue(l, Kind::Command)?;
        }
        if self.set.user_system.is_empty() {
            self.origin_shifted = true;
            (self.base[0], self.base[1]) = (-p[0], -p[1]);
        }
        self.set_origin(Some([p[0], p[1]]));
        Ok(())
    }
    fn clear_user_origin(&mut self) -> Done {
        self.idle()?;
        self.need(Capability::UserOrigin, "a user origin")?;
        if self.set.user_system.is_empty() {
            let p = self.here()?;
            if self.origin_shifted {
                self.begin(Activity::Origin, "user origin cleared")?;
                self.queue(format!("G92 X{:.3} Y{:.3}", p[0], p[1]), Kind::Command)?;
                self.origin_shifted = false;
                (self.base[0], self.base[1]) = (0.0, 0.0);
            }
        } else {
            let n = self
                .set
                .user_system
                .trim_start_matches('G')
                .parse::<u32>()
                .ok()
                .filter(|n| (54..=59).contains(n))
                .ok_or(SessionError::Unsupported("clearing this coordinate system"))?;
            self.begin(Activity::Origin, "user origin cleared")?;
            self.queue(format!("G10 L2 P{} X0 Y0", n - 53), Kind::Command)?;
        }
        self.set_origin(None);
        Ok(())
    }

    // ---- beam without a job ----

    fn fire_values(&self, power: f64, ms: f64) -> impl Fn(Var) -> Value + use<> {
        let (d, scale) = (self.set.power_decimals as usize, self.device.power_scale);
        let seconds = self.set.dwell_unit == TimeUnit::Seconds;
        move |v| match v {
            Var::Power | Var::Rpm => Value::Set(format!("{:.d$}", power / 100.0 * scale)),
            Var::Feed | Var::Feedrate | Var::Speed => Value::Set("600".into()),
            Var::Dwell => Value::Set(if seconds { format!("{:.3}", ms / 1000.0) } else { format!("{ms:.0}") }),
            Var::LaserMode => Value::Set("M3".into()),
            _ => Value::Missing,
        }
    }
    fn test_fire(&mut self, power: f64, ms: f64) -> Done {
        self.idle()?;
        self.need(Capability::TestFire, "test firing")?;
        let max_p = self.opt.test_fire_power.min(MAX_TEST_FIRE_POWER);
        let max_ms = self.opt.test_fire_ms.min(MAX_TEST_FIRE_MS);
        if !(power > 0.0 && ms > 0.0) {
            return Err(SessionError::Invalid("the power or duration"));
        }
        if power > max_p {
            return Err(SessionError::Limit { what: "test fire power in percent", max: max_p });
        }
        if ms > max_ms {
            return Err(SessionError::Limit { what: "test fire duration in milliseconds", max: max_ms });
        }
        let f = self.fire_values(power, ms);
        let mut lines = self.render(Slot::FireOn, &f)?;
        let (dwell, off) = (self.render(Slot::Dwell, &f)?, self.render(Slot::FireOff, &f)?);
        if lines.is_empty() || dwell.is_empty() || off.is_empty() {
            return Err(SessionError::NoBlock("fire_on, dwell and fire_off".into()));
        }
        lines.extend(dwell);
        lines.extend(off);
        // Everything goes out in one piece, so the controller itself ends the pulse even if this
        // program stops working.
        let text = lines.join("\n") + "\n";
        if text.len() > self.device.buffer_size {
            return Err(SessionError::Job("the test fire commands do not fit the receive buffer".into()));
        }
        self.begin(Activity::TestFire, format!("test fire {power} % for {ms} ms"))?;
        self.burst = Some(lines);
        Ok(())
    }
    fn pointer_on(&mut self, power: f64) -> Done {
        self.idle()?;
        self.need(Capability::Pointer, "a pointer")?;
        let max = self.opt.pointer_power.min(MAX_POINTER_POWER);
        if !(power > 0.0 && power.is_finite()) {
            return Err(SessionError::Invalid("the power"));
        }
        if power > max {
            return Err(SessionError::Limit { what: "pointer power in percent", max });
        }
        let lines = self.render(Slot::FireOn, &self.fire_values(power, 0.0))?;
        if lines.is_empty() || self.render(Slot::FireOff, &|_| Value::Missing)?.is_empty() {
            return Err(SessionError::NoBlock("fire_on and fire_off".into()));
        }
        self.begin(Activity::Pointer, format!("pointer on at {power} %"))?;
        for l in lines {
            self.queue(l, Kind::Command)?;
        }
        Ok(())
    }
    fn pointer_off(&mut self) -> Done {
        self.set_activity(Some(Activity::Console));
        self.note(AuditKind::Command, "pointer off");
        self.slot(Slot::FireOff, &|_| Value::Missing)
    }

    // ---- console and settings ----

    fn console(&mut self, l: &str) -> Done {
        let l = l.trim();
        let blocked = |reason| Err(SessionError::ConsoleBlocked { line: l.into(), reason });
        if l.chars().any(|c| c.is_control() || !c.is_ascii()) || l.len() >= self.device.buffer_size {
            return blocked("it contains control characters or is too long");
        }
        if !self.transport.is_open() {
            return Err(SessionError::NotConnected);
        }
        if l == "?" && self.opt.dialect.realtime() {
            return self.ask_status().map_err(|_| SessionError::NotConnected);
        }
        let class = lex::classify(l);
        if self.job.is_some() || self.activity.is_some() || matches!(self.state, State::Stopping | State::Connecting) {
            if class != LineClass::Query {
                return blocked("only queries are possible while the machine is busy");
            }
            self.note(AuditKind::Command, format!("console: {l}"));
            return self.queue(l, Kind::Query);
        }
        match lex::strip(l).as_str() {
            "$H" => return self.dispatch(Command::Home),
            "$X" if self.state == State::Alarm => return self.dispatch(Command::Unlock),
            _ => {}
        }
        if self.state != State::Ready
            && !(matches!(self.state, State::Alarm | State::Uncertain | State::Error)
                && (class == LineClass::Query || matches!(l, "$$" | "$I" | "$#")))
        {
            return Err(SessionError::WrongState(self.state));
        }
        self.note(AuditKind::Command, format!("console: {l}"));
        self.send_checked(&[l.to_owned()])
    }
    /// Sends lines from the console or a macro. All are checked before the first is sent.
    fn send_checked(&mut self, lines: &[String]) -> Done {
        let realtime = self.opt.dialect.realtime();
        let (mut moves, mut modal, mut changed) = (false, false, false);
        for l in lines {
            let l = l.trim();
            let blocked = |reason| Err(SessionError::ConsoleBlocked { line: l.into(), reason });
            if realtime && l.contains(['?', '!', '~'])
                || l.chars().any(|c| c.is_control() || !c.is_ascii())
                || l.len() >= self.device.buffer_size
            {
                return blocked("it contains characters with an immediate effect or is too long");
            }
            let words = if l.starts_with('$') { vec![] } else { lex::words(l).unwrap_or_default() };
            if words.iter().any(|&(c, v)| c == 'G' && (lex::is(v, 10.0) || lex::is(v.trunc(), 92.0))) {
                return blocked("use the origin functions, so that the position stays known");
            }
            let c = lex::classify(l);
            if c == LineClass::Beam && !self.opt.allow_console_beam {
                return blocked("it could switch the laser on or is not understood; use a job or test fire");
            }
            if self.set.realtime_characters && l.starts_with('$') && l.contains('=') && c == LineClass::Other {
                // The known settings are no longer right.
                changed = true;
            }
            moves |= c >= LineClass::Motion;
            modal |= !l.starts_with('$') && c != LineClass::Query;
        }
        if lines.len() + 4 > QUEUE - self.pending.len() {
            return Err(SessionError::QueueFull);
        }
        for l in lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()) {
            self.queue(l, if lex::classify(l) == LineClass::Query { Kind::Query } else { Kind::Command })?;
        }
        if modal {
            // Everything else in this program relies on these.
            for l in ["G21".to_owned(), "G90".into(), self.set.machine_system.clone()] {
                self.queue(l, Kind::Command)?;
            }
        }
        if moves || modal {
            self.slot(Slot::ToolOff, &|_| Value::Missing)?;
        }
        if changed {
            self.settings = None;
            self.epoch += 1;
            self.queue("$$", Kind::Query)?;
        }
        if self.state == State::Ready {
            self.set_activity(Some(Activity::Console));
        }
        Ok(())
    }
    fn restore(&mut self, target: MachineSettings) -> Done {
        self.idle()?;
        self.need_settings()?;
        let current = self.settings.as_ref().ok_or(SessionError::NoSettings)?;
        let changes = current.check_restore(&target)?;
        self.begin(Activity::Settings, format!("restore {} settings", changes.len()))?;
        for c in &changes {
            self.queue(format!("${}={}", c.id, c.to), Kind::Command)?;
        }
        self.restoring = Some((target, changes.len()));
        self.queue("$$", Kind::Query)
    }

    // ---- the loop ----

    /// One round: requests status, sends what fits, reads what arrived within `wait`, checks timers.
    pub fn poll(&mut self, wait: Duration) {
        if let Phase::Connecting { opened: false, .. } = self.phase {
            self.open_link();
            return;
        }
        if !self.transport.is_open() {
            return;
        }
        if let Err(e) = self.exchange(wait) {
            let broken = !matches!(e, TransportError::Malformed);
            if e == TransportError::WriteTimeout {
                // The link may still pass a single byte.
                self.kill();
            }
            self.lose(&e.to_string(), broken);
            return;
        }
        self.timers();
    }
    fn open_link(&mut self) {
        match self.transport.open() {
            Ok(()) => {
                let now = self.now();
                self.last_received = now;
                self.phase = Phase::Connecting { deadline: now + self.opt.connect_timeout, asked: None, start: now, opened: true };
            }
            Err(e) => self.connect_failed(&e.to_string()),
        }
    }
    fn connect_failed(&mut self, why: &str) {
        self.close_link();
        self.warn(format!("cannot connect: {why}"));
        self.set_state(if self.needs_reconcile { State::Uncertain } else { State::Disconnected }, why);
    }
    fn exchange(&mut self, wait: Duration) -> Result<(), TransportError> {
        let now = self.now();
        let connected = !matches!(self.phase, Phase::Connecting { .. });
        // GRBL does not answer status requests while it homes.
        let homing = self.activity == Some(Activity::Home) && !self.inflight.is_empty();
        if connected && !homing {
            let fast = self.settle.from.is_some() || !matches!(self.phase, Phase::None) || self.reconciling;
            let every = if fast { self.opt.status_interval / 4 } else { self.opt.status_interval };
            if self.opt.dialect.realtime() {
                if now.saturating_sub(self.last_status) >= every {
                    self.ask_status()?;
                }
            } else if !self.is_busy() && now.saturating_sub(self.last_status) >= Duration::from_secs(1) {
                self.last_status = now;
                self.ask_position();
            }
        }
        self.feed_jog();
        self.feed_card();
        self.fill()?;
        let mut wait = wait;
        for _ in 0..256 {
            let Some(l) = self.transport.read_line(wait)? else { break };
            wait = Duration::ZERO;
            self.last_received = self.now();
            self.receive(l.trim());
            if !self.transport.is_open() {
                return Ok(());
            }
        }
        Ok(())
    }
    fn ask_position(&mut self) {
        for text in self.render(Slot::GetPosition, &|_| Value::Missing).unwrap_or_default() {
            self.pending.push_back(Line { text, kind: Kind::Query, tries: 0 });
        }
    }
    fn ask_status(&mut self) -> Result<(), TransportError> {
        self.transport.write_realtime(b'?')?;
        self.status_sent += 1;
        self.last_status = self.now();
        self.unanswered.get_or_insert(self.last_status);
        Ok(())
    }
    /// Sends as many lines as the controller has room for.
    fn fill(&mut self) -> Result<(), TransportError> {
        if matches!(self.phase, Phase::Holding { .. } | Phase::Resetting { .. } | Phase::Connecting { .. }) || self.now() < self.deaf_until
        {
            return Ok(());
        }
        // In a feed hold nothing would be executed, so nothing is sent.
        if self.state == State::Paused && self.opt.dialect.realtime() {
            return Ok(());
        }
        if self.burst.is_some() {
            if !self.inflight.is_empty() {
                return Ok(());
            }
            let lines = self.burst.take().unwrap_or_default();
            let text = lines.join("\n") + "\n";
            for text in lines {
                self.emit(Event::Sent(text.clone()));
                self.inflight.push_back(Line { text, kind: Kind::Command, tries: 0 });
            }
            self.last_exchange = self.now();
            self.settle = Settle::default();
            return self.transport.write(text.as_bytes());
        }
        let (mut data, mut used) = (vec![], self.inflight.iter().map(Line::size).sum::<usize>());
        loop {
            let (line, from_job) = match self.pending.front() {
                Some(l) => (l.clone(), None),
                None if self.state == State::Running => match self.job.as_ref().and_then(|j| next_job_line(&j.payload, j.cursor)) {
                    Some((text, next)) => (Line { text, kind: Kind::Job, tries: 0 }, Some(next)),
                    None => break,
                },
                None => break,
            };
            let busy = !self.inflight.is_empty();
            let alone = line.alone() || self.inflight.iter().any(Line::alone);
            if busy && (alone || self.device.transfer == TransferMode::PingPong || used + line.size() > self.device.buffer_size) {
                break;
            }
            data.extend_from_slice(line.text.as_bytes());
            data.push(b'\n');
            used += line.size();
            match (from_job, &mut self.job) {
                (Some(next), Some(j)) => {
                    j.cursor = next;
                    j.progress.sent += 1;
                    if lex::classify(&line.text) == LineClass::Beam
                        && lex::words(&line.text).is_ok_and(|w| w.iter().any(|&(l, v)| l == 'M' && (lex::is(v, 3.0) || lex::is(v, 4.0))))
                    {
                        j.arm = Some(line.text.clone());
                    }
                }
                _ => {
                    self.pending.pop_front();
                    if !matches!(self.card, Some(Card::Write(_))) {
                        self.emit(Event::Sent(redact(&line.text)));
                    }
                }
            }
            self.inflight.push_back(line);
        }
        if !data.is_empty() {
            self.last_exchange = self.now();
            // The position query after a final M400 does not start anything new.
            if self.opt.dialect.realtime() || self.inflight.iter().any(|l| l.kind != Kind::Query) {
                self.settle = Settle::default();
            }
            self.transport.write(&data)?;
        }
        Ok(())
    }
    fn receive(&mut self, l: &str) {
        if l.is_empty() {
            return;
        }
        let low = l.to_ascii_lowercase();
        if l.starts_with('<') && l.ends_with('>') {
            self.status(l);
            return;
        }
        let banner =
            l.starts_with("Grbl ") || l.starts_with("Smoothie") || l == "start" || l.starts_with("GrblHAL") || low.contains("fluidnc");
        if banner && !l.starts_with('[') {
            self.emit(Event::Response(l.into()));
            self.banner(l);
            return;
        }
        if self.card_line(l) {
            return;
        }
        let quiet = self.job.is_some() || matches!(self.card, Some(Card::Write(_)));
        if !quiet || !(low == "ok" || low.starts_with("ok ")) {
            self.emit(Event::Response(redact(l)));
        }
        if low == "ok" || low.starts_with("ok ") {
            self.acknowledged(None);
        } else if l.starts_with("error:") {
            self.acknowledged(Some(l));
        } else if let Some(n) = l.strip_prefix("ALARM:") {
            self.alarmed(n.trim().parse().ok(), l);
        } else if l.starts_with("Error:") || l.starts_with("Resend:") || l == "!!" {
            self.failed(&format!("the controller reports: {l}"));
        } else if l.starts_with("echo:Unknown command") {
            self.warn(format!("the controller does not know a command: {l}"));
        } else if let Some((k, v)) = l.strip_prefix('$').and_then(|r| r.split_once('='))
            && let Ok(k) = k.parse::<u16>()
        {
            let v = v.split_whitespace().next().unwrap_or_default();
            self.collecting.insert(k, v.to_owned());
        } else if let Some(v) = l.strip_prefix("[VER:") {
            self.controller = v.trim_end_matches(']').trim_end_matches(':').to_owned();
        } else if let Some((k, v)) = l.strip_prefix("[G").and_then(|r| r.trim_end_matches(']').split_once(':')) {
            if let Some(v) = triple(v) {
                self.systems.insert(format!("G{k}"), v);
            }
        } else if l.starts_with("[MSG:Pgm End") {
            if let Some(j) = &mut self.job {
                j.file_end = true;
            }
        } else if low.contains("firmware_name:") {
            self.controller = l.split_once(':').map_or(l, |x| x.1).trim().to_owned();
            self.identified = true;
        } else if l.starts_with("X:") {
            self.position_line(l);
        }
    }
    fn banner(&mut self, l: &str) {
        self.note(AuditKind::Connection, format!("controller started: {l}"));
        if self.controller.is_empty() {
            self.controller = l.split(" [").next().unwrap_or(l).to_owned();
        }
        self.homed = false;
        match self.phase {
            Phase::Connecting { deadline, start, .. } => {
                // A restarted controller does not know where it stands.
                self.position_lost = true;
                self.phase = Phase::Connecting {
                    deadline,
                    asked: None,
                    start: start.min(self.now().saturating_sub(self.opt.banner_wait)),
                    opened: true,
                };
            }
            Phase::Resetting { .. } | Phase::Holding { .. } => {}
            _ if self.now() < self.deaf_until => {}
            _ => {
                self.card_job = false;
                self.position_lost = true;
                self.needs_reconcile = true;
                self.finish_job(JobOutcome::Failed("the controller restarted".into()));
                self.close_link_if(false);
                self.set_state(State::Uncertain, "the controller restarted unexpectedly");
            }
        }
    }
    fn acknowledged(&mut self, error: Option<&str>) {
        let now = self.now();
        if self.opt.dialect == Dialect::Plain && matches!(self.phase, Phase::Connecting { .. }) {
            self.identified = true;
            return;
        }
        if now < self.deaf_until || matches!(self.phase, Phase::Holding { .. } | Phase::Resetting { .. }) {
            return;
        }
        let Some(line) = self.inflight.pop_front() else {
            // A stray answer means that the count is wrong and the buffer could overflow.
            if self.job.is_some() {
                self.lose("the controller acknowledged more than was sent", false);
            }
            return;
        };
        self.last_exchange = now;
        if self.opt.dialect.realtime() {
            self.settle = Settle::default();
        }
        if let Some(e) = error {
            if line.kind == Kind::Job {
                self.failed(&format!("the controller refused '{}' with {e}", line.text));
            } else if matches!(self.phase, Phase::Greeting) || line.kind == Kind::Query {
                self.warn(format!("'{}' was refused with {e}", redact(&line.text)));
            } else {
                self.pending.clear();
                self.jog = None;
                self.restoring = None;
                self.warn(format!("'{}' was refused with {e}", redact(&line.text)));
                if self.activity == Some(Activity::Origin) {
                    self.needs_reconcile = true;
                    self.position_lost = true;
                    self.set_origin(None);
                }
                if self.activity == Some(Activity::Pointer) || self.activity == Some(Activity::TestFire) || self.reconciling {
                    self.lose("a laser command was refused", false);
                }
            }
            return;
        }
        match line.kind {
            Kind::Job => {
                if let Some(j) = &mut self.job {
                    j.progress.acknowledged += 1;
                    j.progress.elapsed = now.saturating_sub(j.started);
                    j.progress.fraction = j.progress.acknowledged as f64 / j.progress.lines.max(1) as f64;
                    let p = j.progress.clone();
                    if p.fraction - self.last_progress >= 0.005 || p.acknowledged == p.lines {
                        self.last_progress = p.fraction;
                        self.emit(Event::Progress(p));
                    }
                }
            }
            _ if self.card.is_some() => self.card_acknowledged(),
            _ if line.text == "$$" => self.settings_read(),
            _ if line.text == "$#" => {
                if let (Some(b), Some(u)) = (self.systems.get(&self.set.machine_system), self.systems.get(&self.set.user_system)) {
                    // All zero is how a controller looks whose origin was never set.
                    let o = (*u != [0.0; 3]).then(|| [u[0] - b[0], u[1] - b[1]]);
                    self.set_origin(o);
                }
            }
            _ if self.activity == Some(Activity::Home) && !self.pending.iter().any(|l| l.kind == Kind::Command) => {
                self.homed = true;
                self.position_lost = false;
                self.needs_reconcile = false;
            }
            _ => {}
        }
    }
    fn settings_read(&mut self) {
        let values = std::mem::take(&mut self.collecting);
        if values.is_empty() {
            self.warn("the controller sent no settings");
            return;
        }
        let s = MachineSettings {
            version: SETTINGS_VERSION,
            controller: self.controller.clone(),
            simulator: self.transport.is_simulator(),
            values,
        };
        if let Some((target, n)) = self.restoring.take() {
            let left = s.diff(&target);
            if left.is_empty() {
                self.note(AuditKind::Command, format!("{n} settings restored and verified"));
                self.emit(Event::SettingsRestored(n));
            } else {
                let ids: Vec<_> = left.iter().map(|c| format!("${}", c.id)).collect();
                self.warn(format!("these settings were not taken over: {}", ids.join(", ")));
            }
        }
        self.settings = Some(s.clone());
        self.epoch += 1;
        self.emit(Event::Settings(s));
    }
    /// A job or command went wrong while the controller still runs.
    fn failed(&mut self, why: &str) {
        self.note(AuditKind::Error, why);
        self.emit(Event::Warning(why.into()));
        self.needs_reconcile = true;
        self.halt(true, JobOutcome::Failed(why.into()), State::Error);
    }
    fn alarmed(&mut self, code: Option<u32>, text: &str) {
        self.note(AuditKind::Safety, format!("alarm: {text}"));
        self.emit(Event::Alarm { code, text: alarm_text(code).into() });
        self.position_lost = true;
        self.homed = false;
        if self.job.is_some()
            || self.activity.is_some()
            || self.reconciling
            || matches!(self.phase, Phase::Holding { .. } | Phase::Resetting { .. })
        {
            self.needs_reconcile = true;
        }
        if matches!(self.phase, Phase::Connecting { .. } | Phase::Greeting) {
            return;
        }
        self.finish_job(JobOutcome::Failed(format!("{text}: {}", alarm_text(code))));
        self.close_link_if(false);
        self.set_state(State::Alarm, alarm_text(code));
    }
    fn status(&mut self, l: &str) {
        self.status_seen = (self.status_seen + 1).min(self.status_sent);
        self.unanswered = if self.status_seen == self.status_sent { None } else { Some(self.now()) };
        let mut fields = l[1..l.len() - 1].split('|');
        let state = fields.next().unwrap_or_default().to_owned();
        let (mut mpos, mut wpos, mut fs) = (None, None, [0.0; 2]);
        for f in fields {
            match f.split_once(':') {
                Some(("MPos", v)) => mpos = triple(v),
                Some(("WPos", v)) => wpos = triple(v),
                Some(("WCO", v)) => {
                    if let Some(v) = triple(v) {
                        self.wco = v;
                        // While a job runs, its own coordinate system may be active.
                        if self.job.is_none() {
                            self.base = v;
                        }
                    }
                }
                Some(("FS", v)) => {
                    let mut n = v.split(',').map(|x| x.parse().unwrap_or(0.0));
                    fs = [n.next().unwrap_or(0.0), n.next().unwrap_or(0.0)];
                }
                _ => {}
            }
        }
        let mpos = mpos.or(wpos.map(|w| [0, 1, 2].map(|k| w[k] + self.wco[k])));
        if let Some(m) = mpos {
            self.moved([0, 1, 2].map(|k| m[k] - self.base[k]), fs[0] / 60.0, fs[1]);
        }
        self.machine_is(&state);
    }
    fn position_line(&mut self, l: &str) {
        let mut p = [0.0; 3];
        for (k, a) in ["X:", "Y:", "Z:"].iter().enumerate() {
            match l.find(a).and_then(|i| l[i + 2..].split_whitespace().next()).and_then(|v| v.parse().ok()) {
                Some(v) => p[k] = v,
                None => return,
            }
        }
        self.moved([0, 1, 2].map(|k| p[k] - self.base[k]), 0.0, 0.0);
    }
    fn moved(&mut self, machine: [f64; 3], speed: f64, power: f64) {
        let p = Position { machine, speed, power, time: self.clock.now(), at: self.now(), homed: self.homed };
        self.position = Some(p.clone());
        self.emit(Event::Position(p));
    }
    /// Reacts to the state word of a report.
    fn machine_is(&mut self, word: &str) {
        let main = word.split(':').next().unwrap_or(word);
        let idle = main == "Idle";
        self.idle_since = if idle { self.idle_since.or(Some(self.now())) } else { None };
        match self.phase {
            Phase::Connecting { .. } => {
                self.phase = Phase::Greeting;
                if !idle && main != "Alarm" {
                    // Something is still running from before.
                    self.needs_reconcile = true;
                }
                if main == "Alarm" {
                    self.position_lost = true;
                }
                if (idle || main == "Alarm") && self.opt.dialect == Dialect::Grbl {
                    for q in ["$I", "$$", "$#"] {
                        let _ = self.queue(q, Kind::Query);
                    }
                }
                return;
            }
            Phase::Greeting => {
                if self.inflight.is_empty() && self.pending.is_empty() {
                    self.connected(main);
                }
                return;
            }
            Phase::Holding { next, .. } => {
                // "Hold:1" is still braking.
                if word == "Hold:0" || idle || main == "Alarm" {
                    self.reset_after_hold(next);
                }
                return;
            }
            Phase::Resetting { next, .. } => {
                if self.now() < self.deaf_until {
                    return;
                }
                if idle {
                    self.phase = Phase::None;
                    self.last_exchange = self.now();
                    let s = if self.needs_reconcile && next == State::Ready { State::Uncertain } else { next };
                    self.set_state(s, "the machine stands still");
                } else if main == "Alarm" {
                    self.phase = Phase::None;
                    (self.needs_reconcile, self.position_lost) = (true, true);
                    self.set_state(State::Alarm, "the controller is locked after the stop");
                }
                return;
            }
            Phase::None => {}
        }
        if main == "Alarm" && self.state != State::Alarm && self.activity != Some(Activity::Home) && !self.reconciling {
            self.alarmed(None, "the controller reports an alarm");
            return;
        }
        if self.cancelling && main == "Jog" {
            let _ = self.realtime(JOG_CANCEL);
            return;
        }
        self.count_idle(idle);
    }
    /// Looks for the end of whatever is going on.
    fn count_idle(&mut self, idle: bool) {
        let job_sent =
            self.job.as_ref().is_none_or(|j| if j.progress.from_file { j.file_end } else { next_job_line(&j.payload, j.cursor).is_none() });
        if !self.inflight.is_empty()
            || !self.pending.is_empty()
            || self.burst.is_some()
            || !job_sent
            || self.jog.is_some()
            || self.state == State::Paused
        {
            self.settle = Settle::default();
            return;
        }
        let Some(from) = self.settle.from else {
            // Only reports requested from now on count.
            self.settle = Settle { from: Some(self.status_sent + 1), idle: 0 };
            return;
        };
        if self.opt.dialect.realtime() && self.status_seen < from {
            return;
        }
        self.settle.idle = if idle { self.settle.idle + 1 } else { 0 };
        if self.settle.idle >= IDLE_REPORTS {
            self.settled();
        }
    }
    fn settled(&mut self) {
        self.settle = Settle::default();
        if self.job.is_some() {
            self.finish_job(JobOutcome::Completed);
            self.set_state(State::Ready, "job completed");
        } else if self.reconciling {
            self.reconciling = false;
            self.needs_reconcile = false;
            self.set_state(State::Ready, "machine state confirmed");
        } else if let Some(a) = self.activity.filter(|a| *a != Activity::Pointer) {
            self.set_activity(None);
            if a == Activity::Home || self.state == State::Alarm {
                let s = if self.needs_reconcile { State::Uncertain } else { State::Ready };
                self.set_state(s, if a == Activity::Home { "homed" } else { "unlocked" });
            } else if self.needs_reconcile && self.state == State::Ready {
                self.set_state(State::Uncertain, "the last command failed");
            }
        }
    }
    fn connected(&mut self, machine: &str) {
        self.phase = Phase::None;
        self.note(AuditKind::Connection, format!("connected, controller {}", self.controller));
        if self.card_job {
            self.warn("the job on the memory card may still be running; press Stop before anything else");
        }
        if machine == "Alarm" {
            self.set_state(State::Alarm, "the controller is locked; home or unlock it");
        } else if self.needs_reconcile {
            self.set_state(State::Uncertain, "connected again; the machine has to be checked");
            return;
        } else {
            // From here on a restart or alarm is news.
            self.position_lost = false;
            self.set_state(State::Ready, "connected");
            match self.render(Slot::OnConnect, &|_| Value::Missing) {
                Ok(l) if !l.is_empty() => {
                    if let Err(e) = self.send_checked(&l) {
                        self.warn(format!("the on_connect block was not sent: {e}"));
                    }
                }
                _ => {}
            }
        }
        if self.device.home_on_connect && !self.needs_reconcile && self.activity.is_none() {
            // The operator asked for this in the device settings.
            if let Err(e) = self.start_home() {
                self.warn(format!("cannot home: {e}"));
            }
        }
    }
    fn reset_after_hold(&mut self, next: State) {
        self.kill();
        self.phase = Phase::Resetting { since: self.now(), next };
    }
    fn timers(&mut self) {
        let now = self.now();
        match self.phase {
            Phase::Connecting { deadline, asked, start, opened } => {
                if now > deadline {
                    self.connect_failed("the device does not answer");
                    return;
                }
                let due = now >= start + self.opt.banner_wait && asked.is_none_or(|a| now >= a + Duration::from_millis(500));
                if due {
                    self.phase = Phase::Connecting { deadline, asked: Some(now), start, opened };
                    // Reading the status or the version is safe to repeat.
                    let r = if self.opt.dialect.realtime() {
                        self.ask_status()
                    } else {
                        self.transport.write(if self.opt.dialect == Dialect::Marlin { b"M115\n" } else { b"G21\n" })
                    };
                    if let Err(e) = r {
                        self.connect_failed(&e.to_string());
                    }
                } else if !self.opt.dialect.realtime() && self.identified {
                    self.deaf_until = now + Duration::from_millis(200);
                    self.connected("Idle");
                }
                return;
            }
            Phase::Holding { since, next } if now >= since + Duration::from_millis(500) => return self.reset_after_hold(next),
            Phase::Resetting { since, .. } if now >= since + self.opt.status_timeout => {
                return self.lose("the controller did not come back after the stop", false);
            }
            _ => {}
        }
        if self.reconciling
            && self.inflight.is_empty()
            && self.pending.is_empty()
            && self.opt.dialect.realtime()
            && now >= self.last_exchange + self.opt.ack_timeout * 3
        {
            self.reconciling = false;
            self.warn("the machine is still moving or locked; wait and check again");
        }
        let homing = self.activity == Some(Activity::Home);
        if homing && now >= self.activity_since + self.opt.home_timeout {
            return self.lose("homing took too long", false);
        }
        if self.activity == Some(Activity::Pointer) && now >= self.activity_since + self.opt.pointer_timeout {
            let _ = self.pointer_off();
        }
        if self.activity == Some(Activity::TestFire)
            && now
                >= self.activity_since
                    + Duration::from_secs_f64(self.opt.test_fire_ms.min(MAX_TEST_FIRE_MS) / 1000.0)
                    + self.opt.ack_timeout
        {
            return self.lose("the end of the test fire was not confirmed", false);
        }
        if self.opt.dialect.realtime() {
            if !homing && self.unanswered.is_some_and(|t| now >= t + self.opt.status_timeout) {
                return self.lose("the controller does not answer any more", false);
            }
            let quiet = now >= self.last_exchange + self.opt.ack_timeout + self.dwell_time();
            if quiet && self.idle_since.is_some() && !self.inflight.is_empty() && !homing && self.state != State::Paused {
                self.ack_lost();
            } else if self.idle_since.is_some_and(|t| now >= t + FILE_IDLE)
                && self.job.as_ref().is_some_and(|j| j.progress.from_file && !j.file_end)
                && self.state == State::Running
            {
                self.lose("the machine stands still but never reported the end of the file", false);
            }
        } else {
            if !self.inflight.is_empty() && now >= self.last_received.max(self.last_exchange) + self.opt.silence_timeout {
                return self.lose("the controller does not answer any more", false);
            }
            if self.inflight.is_empty() && self.pending.is_empty() && self.burst.is_none() && now >= self.deaf_until {
                self.finish_without_status();
            }
        }
    }
    /// GRBL reports idle during `G4` and acknowledges it only afterwards.
    fn dwell_time(&self) -> Duration {
        let dwells = self.inflight.iter().filter(|l| l.text.starts_with("G4") && !l.text.starts_with("G40") && !l.text.starts_with("G49"));
        let p: f64 = dwells.filter_map(|l| lex::words(&l.text).ok()).flatten().filter(|w| w.0 == 'P').map(|w| w.1).sum();
        let s = if self.set.dwell_unit == TimeUnit::Seconds { p } else { p / 1000.0 };
        Duration::from_secs_f64(s.clamp(0.0, 86_400.0))
    }
    /// Without status reports, an acknowledged M400 or dwell proves that all motion has ended.
    fn finish_without_status(&mut self) {
        let working = self.job.is_some() || self.reconciling || self.activity.is_some_and(|a| a != Activity::Pointer);
        if self.card.is_some() {
            return;
        }
        let job_open = self
            .job
            .as_ref()
            .is_some_and(|j| if j.progress.from_file { !j.file_end } else { next_job_line(&j.payload, j.cursor).is_some() });
        if job_open && self.card_job {
            return self.ask_card_progress();
        }
        if !working || job_open || self.jog.is_some() || self.state == State::Paused {
            return;
        }
        if self.settle.from.is_none() {
            let sync = if self.opt.dialect == Dialect::Marlin { "M400" } else { "G4 P0" };
            self.pending.push_back(Line { text: sync.into(), kind: Kind::Command, tries: 0 });
            self.ask_position();
            if let Err(e) = self.fill() {
                return self.lose(&e.to_string(), true);
            }
            self.settle.from = Some(0);
        } else {
            self.settled();
        }
    }
    fn ack_lost(&mut self) {
        let harmless = self.job.is_none() && self.inflight.iter().all(|l| l.kind == Kind::Query && l.tries < 2);
        if harmless {
            // Reading twice does no harm.
            self.note(AuditKind::Error, "no answer to a query; asking again");
            self.collecting.clear();
            for mut l in std::mem::take(&mut self.inflight).into_iter().rev() {
                l.tries += 1;
                self.pending.push_front(l);
            }
            self.last_exchange = self.now();
            return;
        }
        self.lose("the machine stands still but a command was never acknowledged", false);
    }
    /// Ends the session. A running machine is stopped first.
    pub fn shut_down(&mut self) {
        if self.transport.is_open() {
            if self.job.is_some() || self.activity.is_some() {
                self.kill();
                self.finish_job(JobOutcome::Stopped);
            }
            self.close_link();
        }
        self.set_state(State::Disconnected, "session ended");
    }
}
fn triple(v: &str) -> Option<[f64; 3]> {
    let mut n = v.split(',').map(|x| x.trim().parse::<f64>().ok().filter(|v| v.is_finite()));
    Some([n.next()??, n.next()??, n.next().unwrap_or(Some(0.0))?])
}
/// The part of a program line that has to be sent, or `None` for blanks and comments.
fn job_line(l: &[u8]) -> Option<String> {
    let s = String::from_utf8_lossy(l);
    let mut out = String::with_capacity(s.len());
    let mut paren = false;
    for c in s.chars() {
        match c {
            '(' => paren = true,
            ')' => paren = false,
            _ if paren => {}
            ';' => break,
            c => out.push(c),
        }
    }
    let t = out.trim();
    if t.is_empty() { None } else { Some(t.to_owned()) }
}
fn next_job_line(p: &[u8], mut at: usize) -> Option<(String, usize)> {
    while at < p.len() {
        let end = p[at..].iter().position(|b| *b == b'\n').map_or(p.len(), |n| at + n);
        let next = (end + 1).min(p.len());
        if let Some(l) = job_line(&p[at..end]) {
            return Some((l, next));
        }
        at = next;
    }
    None
}
/// Meaning of the GRBL alarm codes in the public documentation.
fn alarm_text(n: Option<u32>) -> &'static str {
    match n {
        Some(1) => "a limit switch was hit; the position is probably lost",
        Some(2) => "the target is outside of the machine",
        Some(3) => "reset during motion; the position is lost",
        Some(4 | 5) => "the probe failed",
        Some(6..=9) => "homing failed",
        _ => "the controller is locked",
    }
}
