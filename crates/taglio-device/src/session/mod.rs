//! A connection to one controller.
//!
//! [`Session`] owns a worker thread around [`Engine`], the synchronous state machine that tests drive
//! directly. Every method returns as soon as the request is accepted or refused; results arrive as
//! [`Event`]s.
mod audit;
mod engine;
mod preflight;
mod settings;

pub use audit::*;
pub use engine::Engine;
pub use preflight::*;
pub use settings::*;

use crate::clock::Clock;
use crate::gcode::{GcodeProfile, JobOrigin};
use crate::transport::{ControllerFile, FileError, Transport};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use taglio_document::device::DeviceProfile;
use taglio_document::geometry::Point;
use taglio_document::plan::ControllerJob;

/// Upper bounds that no option can raise.
pub const MAX_TEST_FIRE_POWER: f64 = 20.0;
pub const MAX_TEST_FIRE_MS: f64 = 1000.0;
pub const MAX_POINTER_POWER: f64 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum State {
    Disconnected,
    Connecting,
    Ready,
    Running,
    Paused,
    Stopping,
    /// The controller is locked. Home or unlock it.
    Alarm,
    /// A job or command failed and the machine was stopped. Needs `reconcile`.
    Error,
    /// It is not known what the machine did. Needs `reconcile`.
    Uncertain,
}
/// Short actions that keep the state `Ready` but exclude each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Activity {
    Jog,
    ContinuousJog,
    Frame,
    Home,
    Pointer,
    TestFire,
    Settings,
    Origin,
    Console,
    /// Listing, writing or deleting files on the controller.
    Files,
}
/// How the controller is talked to, independent of the G-code profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Dialect {
    /// GRBL 1.1 interface: real-time characters, `$` commands, status reports.
    Grbl,
    /// Real-time characters and status reports, but no `$J` or `$$`.
    Smoothie,
    /// Lines and `ok`, with M115, M114 and M400.
    Marlin,
    /// Lines and `ok` only. `G4 P0` marks the end of motion.
    Plain,
}
impl Dialect {
    pub fn realtime(self) -> bool {
        matches!(self, Dialect::Grbl | Dialect::Smoothie)
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct SessionOptions {
    pub dialect: Dialect,
    pub connect_timeout: Duration,
    /// Wait for a start-up message before asking for the status.
    pub banner_wait: Duration,
    pub status_interval: Duration,
    /// No status report for this long means that the connection is lost.
    pub status_timeout: Duration,
    /// The machine is idle but a line is still not acknowledged.
    pub ack_timeout: Duration,
    /// Longest silence of a controller without status reports.
    pub silence_timeout: Duration,
    pub home_timeout: Duration,
    /// A continuous jog stops unless `jog_start` is repeated within this time.
    pub jog_keepalive: Duration,
    /// The pointer switches itself off after this time.
    pub pointer_timeout: Duration,
    /// Percent; at most [`MAX_TEST_FIRE_POWER`].
    pub test_fire_power: f64,
    /// At most [`MAX_TEST_FIRE_MS`].
    pub test_fire_ms: f64,
    pub pointer_power: f64,
    /// Let the console and macros send M3, M4 and S.
    pub allow_console_beam: bool,
}
impl Default for SessionOptions {
    fn default() -> Self {
        let s = Duration::from_secs;
        Self {
            dialect: Dialect::Grbl,
            connect_timeout: s(8),
            banner_wait: s(2),
            status_interval: Duration::from_millis(200),
            status_timeout: s(3),
            ack_timeout: s(2),
            silence_timeout: s(30),
            home_timeout: s(180),
            jog_keepalive: s(1),
            pointer_timeout: s(60),
            test_fire_power: MAX_TEST_FIRE_POWER,
            test_fire_ms: MAX_TEST_FIRE_MS,
            pointer_power: MAX_POINTER_POWER,
            allow_console_beam: false,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Position {
    /// In the coordinates of the device profile, millimetres.
    pub machine: [f64; 3],
    /// Millimetres per second and controller power value as reported.
    pub speed: f64,
    pub power: f64,
    pub time: DateTime<Utc>,
    /// Session clock at reception; see `is_fresh`.
    pub at: Duration,
    /// The machine has been homed in this session.
    pub homed: bool,
}
impl Position {
    pub fn is_fresh(&self, now: Duration, max_age: Duration) -> bool {
        now.saturating_sub(self.at) <= max_age
    }
}
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct JobProgress {
    pub lines: usize,
    pub sent: usize,
    pub acknowledged: usize,
    /// Share of acknowledged lines. 1.0 does not mean completed; see `Event::JobFinished`.
    pub fraction: f64,
    pub elapsed: Duration,
    /// Runs from the controller's own storage, so line counts are not known.
    pub from_file: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum JobOutcome {
    /// Every line was acknowledged and the machine reported standing still.
    Completed,
    Stopped,
    Failed(String),
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Event {
    State {
        state: State,
        reason: String,
    },
    Activity(Option<Activity>),
    Position(Position),
    /// A line that was sent outside of a job.
    Sent(String),
    Response(String),
    Progress(JobProgress),
    JobFinished(JobOutcome),
    Alarm {
        code: Option<u32>,
        text: String,
    },
    Warning(String),
    Settings(MachineSettings),
    SettingsRestored(usize),
    UserOrigin(Option<[f64; 2]>),
    Files(Vec<ControllerFile>),
    /// Content of a file read back from the controller.
    FileData {
        name: String,
        data: Vec<u8>,
    },
    Audit(AuditEntry),
}
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SessionError {
    #[error("not possible while the machine is {0:?}")]
    WrongState(State),
    #[error("the machine is busy ({0:?})")]
    Busy(Activity),
    #[error("the connection is not open")]
    NotConnected,
    #[error("this device does not support {0}")]
    Unsupported(&'static str),
    #[error("{0} is not valid")]
    Invalid(&'static str),
    #[error("the movement leaves the machine area")]
    OutOfBounds,
    #[error("the current position is not known")]
    NoPosition,
    #[error("no user origin is set")]
    NoOrigin,
    #[error("{what} is limited to {max}")]
    Limit { what: &'static str, max: f64 },
    #[error("the start permission is no longer valid; check and confirm again")]
    TokenExpired,
    #[error("the job does not fit this connection: {0}")]
    Job(String),
    #[error("'{line}' is blocked: {reason}")]
    ConsoleBlocked { line: String, reason: &'static str },
    #[error("there is no macro '{0}'")]
    NoMacro(String),
    #[error("read the machine settings first")]
    NoSettings,
    #[error(transparent)]
    Settings(#[from] SettingsError),
    #[error(transparent)]
    File(#[from] FileError),
    #[error("the job on the memory card may still be running; press Stop first")]
    CardRunning,
    #[error("too many commands are waiting")]
    QueueFull,
    #[error("the G-code profile has no usable block '{0}'")]
    NoBlock(String),
    #[error("the session has ended or does not answer")]
    Gone,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reconcile {
    /// Trust the controller's report. Only possible if it cannot have lost its position.
    Status,
    Home,
    /// The operator has checked the machine and vouches for its position.
    OperatorConfirm,
}
#[derive(Debug, Clone, PartialEq)]
pub struct FrameRequest {
    /// Corners in plan coordinates, for example the bounds or the hull of the job. Closed automatically.
    pub points: Vec<Point>,
    pub origin: JobOrigin,
    pub speed: f64,
    pub repeats: u32,
}
#[derive(Debug)]
pub enum Command {
    Connect,
    Disconnect,
    StartJob(Box<ControllerJob>, StartToken),
    Pause,
    Resume,
    /// Feed hold, then controller reset.
    Stop,
    /// Controller reset at once; the position may be lost.
    EmergencyStop,
    Reconcile(Reconcile),
    Unlock,
    Home,
    Jog {
        delta: [f64; 3],
        speed: f64,
    },
    /// Starts or keeps alive a continuous jog. The direction is normalised.
    JogStart {
        direction: [f64; 2],
        speed: f64,
    },
    JogCancel,
    GoTo {
        x: f64,
        y: f64,
        speed: f64,
    },
    /// Machine zero, or the user origin.
    GoToOrigin {
        user: bool,
    },
    SetUserOrigin,
    ClearUserOrigin,
    FocusZ(f64),
    Frame(FrameRequest),
    PointerOn {
        power: f64,
    },
    PointerOff,
    TestFire {
        power: f64,
        millis: f64,
    },
    Console(String),
    Macro(String),
    ReadSettings,
    RestoreSettings(MachineSettings),
    ListFiles,
    Upload {
        name: String,
        job: Box<ControllerJob>,
    },
    RunFile {
        name: String,
        job: Box<ControllerJob>,
        token: StartToken,
    },
    DeleteFile(String),
    DownloadFile(String),
}
/// What the session knows, copied at one moment.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionSnapshot {
    pub session: u64,
    /// Changes with every state change, activity and origin change.
    pub epoch: u64,
    pub state: State,
    pub activity: Option<Activity>,
    pub link_open: bool,
    pub needs_reconcile: bool,
    pub simulator: bool,
    pub controller: String,
    pub device_hash: String,
    pub position: Option<Position>,
    pub user_origin: Option<[f64; 2]>,
    /// The origin was set with G92, which also moves machine coordinates.
    pub origin_shifted: bool,
    pub settings: Option<MachineSettings>,
    pub progress: Option<JobProgress>,
    /// File being written to the controller, and the share already written.
    pub transfer: Option<(String, f64)>,
    /// Session clock when this was taken.
    pub taken: Duration,
}

type Reply = Sender<Result<(), SessionError>>;
enum Message {
    Do(Command, Reply),
    Audit(Sender<Vec<AuditEntry>>),
    Quit,
}
pub struct Session {
    tx: Sender<Message>,
    shared: Arc<Mutex<SessionSnapshot>>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Session {
    /// Starts the worker. Nothing is opened or sent before `connect`.
    pub fn spawn(
        transport: Box<dyn Transport>,
        device: DeviceProfile,
        gcode: GcodeProfile,
        options: SessionOptions,
        clock: Arc<dyn Clock>,
    ) -> Result<(Self, Receiver<Event>), SessionError> {
        let (etx, erx) = channel();
        let is_virtual = clock.is_virtual();
        let mut engine = Engine::new(transport, device, gcode, options, clock, etx);
        let shared = Arc::new(Mutex::new(engine.snapshot()));
        let (tx, rx) = channel::<Message>();
        let out = shared.clone();
        let worker = std::thread::Builder::new()
            .name("taglio-device".into())
            .spawn(move || run(&mut engine, &rx, &out, is_virtual))
            .map_err(|_| SessionError::Gone)?;
        Ok((Self { tx, shared, worker: Some(worker) }, erx))
    }
    pub fn snapshot(&self) -> SessionSnapshot {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn state(&self) -> State {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).state
    }
    /// Sends a request and waits until it is accepted or refused.
    pub fn execute(&self, c: Command) -> Result<(), SessionError> {
        let (tx, rx) = channel();
        self.tx.send(Message::Do(c, tx)).map_err(|_| SessionError::Gone)?;
        rx.recv_timeout(Duration::from_secs(10)).map_err(|_| SessionError::Gone)?
    }
    pub fn audit(&self) -> Result<Vec<AuditEntry>, SessionError> {
        let (tx, rx) = channel();
        self.tx.send(Message::Audit(tx)).map_err(|_| SessionError::Gone)?;
        rx.recv_timeout(Duration::from_secs(10)).map_err(|_| SessionError::Gone)
    }
    pub fn connect(&self) -> Result<(), SessionError> {
        self.execute(Command::Connect)
    }
    pub fn disconnect(&self) -> Result<(), SessionError> {
        self.execute(Command::Disconnect)
    }
    pub fn start_job(&self, job: ControllerJob, token: StartToken) -> Result<(), SessionError> {
        self.execute(Command::StartJob(Box::new(job), token))
    }
    pub fn pause(&self) -> Result<(), SessionError> {
        self.execute(Command::Pause)
    }
    pub fn resume(&self) -> Result<(), SessionError> {
        self.execute(Command::Resume)
    }
    pub fn stop(&self) -> Result<(), SessionError> {
        self.execute(Command::Stop)
    }
    pub fn emergency_stop(&self) -> Result<(), SessionError> {
        self.execute(Command::EmergencyStop)
    }
    pub fn reconcile(&self, how: Reconcile) -> Result<(), SessionError> {
        self.execute(Command::Reconcile(how))
    }
    pub fn home(&self) -> Result<(), SessionError> {
        self.execute(Command::Home)
    }
    pub fn unlock(&self) -> Result<(), SessionError> {
        self.execute(Command::Unlock)
    }
    pub fn jog(&self, delta: [f64; 3], speed: f64) -> Result<(), SessionError> {
        self.execute(Command::Jog { delta, speed })
    }
    pub fn frame(&self, r: FrameRequest) -> Result<(), SessionError> {
        self.execute(Command::Frame(r))
    }
    pub fn test_fire(&self, power: f64, millis: f64) -> Result<(), SessionError> {
        self.execute(Command::TestFire { power, millis })
    }
    pub fn console(&self, line: impl Into<String>) -> Result<(), SessionError> {
        self.execute(Command::Console(line.into()))
    }
}
impl Drop for Session {
    /// Stops a running job before the connection goes away.
    fn drop(&mut self) {
        let _ = self.tx.send(Message::Quit);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}
fn run(e: &mut Engine, rx: &Receiver<Message>, out: &Mutex<SessionSnapshot>, is_virtual: bool) {
    let publish = |e: &Engine| *out.lock().unwrap_or_else(|e| e.into_inner()) = e.snapshot();
    loop {
        // Without work, wait for a request instead of the device.
        let nap = match (e.is_open(), e.is_busy()) {
            (false, false) => Duration::from_millis(50),
            (true, false) if is_virtual => Duration::from_millis(2),
            _ => Duration::ZERO,
        };
        let mut waiting = vec![];
        match rx.recv_timeout(nap) {
            Ok(m) => waiting.push(m),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => waiting.push(Message::Quit),
        }
        waiting.extend(rx.try_iter());
        // Stopping overtakes everything else that was requested at the same time.
        waiting.sort_by_key(|m| !matches!(m, Message::Do(Command::Stop | Command::EmergencyStop, _)));
        for m in waiting {
            match m {
                Message::Do(c, reply) => {
                    let r = e.handle(c);
                    publish(e);
                    let _ = reply.send(r);
                }
                Message::Audit(reply) => {
                    let _ = reply.send(e.audit().to_vec());
                }
                Message::Quit => {
                    e.shut_down();
                    publish(e);
                    return;
                }
            }
        }
        e.poll(Duration::from_millis(if e.is_busy() { 5 } else { 20 }));
        publish(e);
    }
}
