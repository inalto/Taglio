//! Simulated G-code controller. It interprets what is really sent and records what a machine would do.
//!
//! The behaviour follows the public GRBL 1.1 interface description, with the differences needed for
//! Marlin and Smoothieware. Motion has constant speed; acceleration is not simulated.
use crate::SIMULATOR_LABEL;
use crate::clock::VirtualClock;
use crate::lex;
use crate::transport::{ControllerFile, FileError, FileStore, Transport, TransportError};
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use taglio_document::device::DeviceProfile;
use taglio_document::geometry::{Point, Rect, Vec2, path::arc_params};
use taglio_document::plan::{MoveKind, ToolpathPlan};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimDialect {
    Grbl,
    Marlin,
    Smoothie,
    /// Accepts every word this module knows and answers like GRBL.
    Generic,
}
#[derive(Debug, Clone, PartialEq)]
pub struct SimConfig {
    pub dialect: SimDialect,
    /// Reachable machine positions.
    pub area: Rect,
    pub z_range: (f64, f64),
    /// Bytes that fit in the receive buffer.
    pub buffer_size: usize,
    pub planner_blocks: usize,
    /// Delay of every answer.
    pub latency: Duration,
    /// S value for full power (`$30`).
    pub power_scale: f64,
    /// `$32`: G0 switches the beam off.
    pub laser_mode: bool,
    pub soft_limits: bool,
    /// Start in the alarm lock, as machines with homing do.
    pub locked: bool,
    pub rapid_speed: f64,
    pub max_line: usize,
    /// `G4 P` counts milliseconds.
    pub dwell_ms: bool,
    /// The controller restarts whenever the connection is opened.
    pub reset_on_open: bool,
    pub start: [f64; 3],
}
impl Default for SimConfig {
    fn default() -> Self {
        Self {
            dialect: SimDialect::Grbl,
            area: Rect::new(0.0, 0.0, 400.0, 400.0),
            z_range: (-100.0, 100.0),
            buffer_size: 127,
            planner_blocks: 15,
            latency: Duration::from_millis(1),
            power_scale: 1000.0,
            laser_mode: true,
            soft_limits: true,
            locked: false,
            rapid_speed: 150.0,
            max_line: 79,
            dwell_ms: false,
            reset_on_open: false,
            start: [0.0; 3],
        }
    }
}
impl SimConfig {
    pub fn for_device(d: &DeviceProfile, dialect: SimDialect) -> Self {
        Self {
            dialect,
            area: d.machine_bounds(),
            buffer_size: d.buffer_size,
            power_scale: d.power_scale,
            rapid_speed: d.limits.rapid_speed,
            max_line: if dialect == SimDialect::Grbl { 79 } else { 255 },
            dwell_ms: matches!(dialect, SimDialect::Marlin | SimDialect::Smoothie),
            ..Default::default()
        }
    }
}
/// Faults, counted in received lines from 1. Each happens once.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FaultPlan {
    /// The connection breaks after this many lines; the machine finishes what it has.
    pub disconnect_after: Option<u64>,
    pub alarm_at: Option<u64>,
    /// The line is executed but its `ok` never arrives.
    pub drop_ok_at: Option<u64>,
    pub malformed_at: Option<u64>,
    pub error_at: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TraceMove {
    pub from: Point,
    pub to: Point,
    /// Percent of full power that reached the material.
    pub power: f64,
    /// Millimetres per second.
    pub speed: f64,
    pub z: f64,
    pub air: bool,
    pub rapid: bool,
    pub arc_center: Option<Point>,
    pub ccw: bool,
    /// Standing still for this long instead of moving.
    pub dwell_ms: Option<f64>,
}
#[derive(Debug, Clone)]
struct Action {
    trace: TraceMove,
    from_z: f64,
    duration: Duration,
    elapsed: Duration,
    jog: bool,
    home: bool,
}
impl Action {
    /// Position after the elapsed time.
    fn at(&self) -> (Point, f64) {
        let t = if self.duration.is_zero() { 1.0 } else { (self.elapsed.as_secs_f64() / self.duration.as_secs_f64()).min(1.0) };
        let m = &self.trace;
        let z = self.from_z + (m.z - self.from_z) * t;
        let Some(c) = m.arc_center else { return (m.from.lerp(m.to, t), z) };
        let (r, a0, sweep) = sweep(m.from, m.to, c, m.ccw);
        (if t >= 1.0 { m.to } else { c + Vec2::from_angle(a0 + sweep * t) * r }, z)
    }
}
/// Radius, start angle and signed sweep. Equal end points are a full circle.
fn sweep(from: Point, to: Point, c: Point, ccw: bool) -> (f64, f64, f64) {
    use std::f64::consts::TAU;
    let (a0, a1) = ((from - c).atan2(), (to - c).atan2());
    let mut s = (a1 - a0).rem_euclid(TAU);
    if s < 1e-9 {
        s = TAU;
    }
    ((from - c).hypot(), a0, if ccw || s == TAU { if ccw { s } else { -s } } else { s - TAU })
}
#[derive(Debug, Clone)]
struct Modal {
    motion: Option<u8>,
    absolute: bool,
    inch: bool,
    system: usize,
    feed: f64,
    s: f64,
    spindle: u8,
    air: bool,
}
impl Default for Modal {
    fn default() -> Self {
        Self { motion: Some(0), absolute: true, inch: false, system: 0, feed: 0.0, s: 0.0, spindle: 5, air: false }
    }
}
/// Why a line was not accepted, with the GRBL error number.
type Reply = std::result::Result<(), u32>;

struct Core {
    cfg: SimConfig,
    faults: FaultPlan,
    clock: Option<VirtualClock>,
    last_real: Instant,
    now: Duration,
    connected: bool,
    opened_before: bool,
    rx: VecDeque<u8>,
    out: VecDeque<(Duration, String)>,
    last_out: Duration,
    planner: VecDeque<Action>,
    /// Answer that waits until all motion has ended.
    sync: Option<String>,
    pos: [f64; 3],
    planned: [f64; 3],
    modal: Modal,
    systems: [[f64; 3]; 6],
    g92: [f64; 3],
    alarm: Option<u32>,
    held: bool,
    homed: bool,
    lines: u64,
    expected_n: Option<u64>,
    settings: BTreeMap<u16, f64>,
    status_count: u32,
    trace: Vec<TraceMove>,
    log: Vec<String>,
    problems: Vec<String>,
    max_rx: usize,
    idle_beam: Duration,
    files: BTreeMap<String, Vec<u8>>,
    running: Option<VecDeque<String>>,
    /// Marlin: file being written, file chosen with M23, and bytes of the running one.
    saving: Option<(String, Vec<u8>)>,
    selected: Option<String>,
    file_size: usize,
}
/// Clones share one simulated machine, so a test or the UI can look at it while a session uses it.
#[derive(Clone)]
pub struct Simulator(Arc<Mutex<Core>>);

impl Simulator {
    /// Runs on `clock`: time advances only while someone waits for an answer.
    pub fn new_virtual(cfg: SimConfig, faults: FaultPlan, clock: VirtualClock) -> Self {
        Self::build(cfg, faults, Some(clock))
    }
    pub fn new_real_time(cfg: SimConfig, faults: FaultPlan) -> Self {
        Self::build(cfg, faults, None)
    }
    fn build(cfg: SimConfig, faults: FaultPlan, clock: Option<VirtualClock>) -> Self {
        let rate = cfg.rapid_speed * 60.0;
        let settings = [
            (0, 10.0),
            (1, 25.0),
            (2, 0.0),
            (3, 0.0),
            (4, 0.0),
            (5, 0.0),
            (6, 0.0),
            (10, 1.0),
            (11, 0.01),
            (12, 0.002),
            (13, 0.0),
            (20, cfg.soft_limits as u8 as f64),
            (21, 0.0),
            (22, 1.0),
            (23, 0.0),
            (24, 25.0),
            (25, 500.0),
            (26, 250.0),
            (27, 1.0),
            (30, cfg.power_scale),
            (31, 0.0),
            (32, cfg.laser_mode as u8 as f64),
            (100, 80.0),
            (101, 80.0),
            (102, 400.0),
            (110, rate),
            (111, rate),
            (112, 1000.0),
            (120, 1000.0),
            (121, 1000.0),
            (122, 100.0),
            (130, cfg.area.width()),
            (131, cfg.area.height()),
            (132, 100.0),
        ];
        let core = Core {
            faults,
            clock,
            last_real: Instant::now(),
            now: Duration::ZERO,
            connected: false,
            opened_before: false,
            rx: VecDeque::new(),
            out: VecDeque::new(),
            last_out: Duration::ZERO,
            planner: VecDeque::new(),
            sync: None,
            pos: cfg.start,
            planned: cfg.start,
            modal: Modal::default(),
            systems: [[0.0; 3]; 6],
            g92: [0.0; 3],
            alarm: cfg.locked.then_some(0),
            held: false,
            homed: false,
            lines: 0,
            expected_n: None,
            settings: settings.into_iter().collect(),
            status_count: 0,
            trace: vec![],
            log: vec![],
            problems: vec![],
            max_rx: 0,
            idle_beam: Duration::ZERO,
            files: BTreeMap::new(),
            running: None,
            saving: None,
            selected: None,
            file_size: 0,
            cfg,
        };
        Self(Arc::new(Mutex::new(core)))
    }
    fn core(&self) -> MutexGuard<'_, Core> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn trace(&self) -> Vec<TraceMove> {
        self.core().trace.clone()
    }
    /// Everything received (`>`) and answered (`<`).
    pub fn log(&self) -> String {
        let c = self.core();
        let mut s = format!("{SIMULATOR_LABEL} command log\n");
        for l in &c.log {
            s.push_str(l);
            s.push('\n');
        }
        s
    }
    pub fn trace_json(&self) -> String {
        #[derive(Serialize)]
        struct Export<'a> {
            label: &'a str,
            problems: &'a [String],
            moves: &'a [TraceMove],
        }
        let c = self.core();
        serde_json::to_string_pretty(&Export { label: SIMULATOR_LABEL, problems: &c.problems, moves: &c.trace }).unwrap_or_default()
    }
    /// Things a real machine would have suffered from, such as a buffer overflow.
    pub fn problems(&self) -> Vec<String> {
        self.core().problems.clone()
    }
    pub fn max_buffer_used(&self) -> usize {
        self.core().max_rx
    }
    pub fn lines_received(&self) -> u64 {
        self.core().lines
    }
    pub fn position(&self) -> [f64; 3] {
        self.core().pos
    }
    pub fn is_moving(&self) -> bool {
        !self.core().planner.is_empty()
    }
    /// True if the beam would burn at this moment.
    pub fn beam_on(&self) -> bool {
        self.core().beam_now()
    }
    /// Total time with the beam on while standing still outside of a dwell.
    pub fn idle_beam_time(&self) -> Duration {
        self.core().idle_beam
    }
    /// Changes or removes a stored file, as if the card had been in another computer.
    pub fn tamper(&self, name: &str, data: Option<Vec<u8>>) {
        let mut c = self.core();
        match data {
            Some(d) => c.files.insert(name.into(), d),
            None => c.files.remove(name),
        };
    }
    pub fn set_faults(&self, f: FaultPlan) {
        self.core().faults = f;
    }
    /// Lets the machine run on its own, for example while disconnected. Virtual time only.
    pub fn advance(&self, d: Duration) {
        self.core().advance(d);
    }
}
impl Core {
    fn say(&mut self, s: impl Into<String>) {
        let s = s.into();
        self.log.push(format!("{:>10.3} < {s}", self.now.as_secs_f64()));
        self.last_out = self.now;
        self.out.push_back((self.now + self.cfg.latency, s));
    }
    fn catch_up(&mut self) {
        if self.clock.is_none() {
            let d = self.last_real.elapsed();
            self.last_real += d;
            self.advance(d);
        }
    }
    fn beam_now(&self) -> bool {
        if self.held || self.alarm.is_some() {
            return false;
        }
        match self.planner.front() {
            Some(a) => a.trace.power > 0.0,
            None => self.standing_power() > 0.0,
        }
    }
    /// Power while not moving: M4 scales with speed, so only M3 burns.
    fn standing_power(&self) -> f64 {
        let laser_off = self.cfg.dialect != SimDialect::Marlin && self.cfg.laser_mode && self.modal.motion == Some(0);
        if self.modal.spindle == 3 && !laser_off { self.percent() } else { 0.0 }
    }
    fn percent(&self) -> f64 {
        (self.modal.s / self.cfg.power_scale * 100.0).clamp(0.0, 100.0)
    }
    fn advance(&mut self, d: Duration) {
        let mut left = d;
        loop {
            self.process();
            let stopped = self.held || self.planner.is_empty();
            if stopped {
                if self.beam_now() {
                    self.idle_beam += left;
                }
                self.pass(left);
                break;
            }
            let Some(a) = self.planner.front_mut() else { break };
            let need = a.duration.saturating_sub(a.elapsed);
            let step = need.min(left);
            a.elapsed += step;
            left -= step;
            let (p, z) = a.at();
            let done = step == need;
            self.pos = [p.x, p.y, z];
            self.pass(step);
            if done {
                self.finish_action();
            } else {
                break;
            }
        }
        self.process();
    }
    fn pass(&mut self, d: Duration) {
        self.now += d;
        if let Some(c) = &self.clock {
            c.advance(d);
        }
    }
    fn finish_action(&mut self) {
        if let Some(a) = self.planner.pop_front() {
            self.pos = [a.trace.to.x, a.trace.to.y, a.trace.z];
            if a.home {
                self.homed = true;
            } else {
                self.trace.push(a.trace);
            }
        }
    }
    /// Stops all motion where it is, keeping the part already done in the trace.
    fn halt(&mut self) -> bool {
        let moving = !self.planner.is_empty();
        if let Some(mut a) = self.planner.pop_front() {
            let (p, z) = a.at();
            self.pos = [p.x, p.y, z];
            if !a.elapsed.is_zero() && !a.home {
                a.trace.to = p;
                a.trace.z = z;
                a.trace.dwell_ms = a.trace.dwell_ms.map(|_| a.elapsed.as_secs_f64() * 1000.0);
                self.trace.push(a.trace);
            }
        }
        self.planner.clear();
        self.planned = self.pos;
        self.sync = None;
        moving
    }
    fn raise(&mut self, n: u32) {
        self.halt();
        self.alarm = Some(n);
        self.modal.spindle = 5;
        self.modal.s = 0.0;
        self.running = None;
        self.rx.clear();
        self.held = false;
        self.say(if self.cfg.dialect == SimDialect::Marlin { format!("Error:Printer halted ({n})") } else { format!("ALARM:{n}") });
    }
    fn banner(&mut self) {
        match self.cfg.dialect {
            SimDialect::Marlin => self.say("start"),
            SimDialect::Smoothie => self.say(format!("Smoothie {SIMULATOR_LABEL}")),
            _ => self.say("Grbl 1.1h ['$' for help]"),
        }
        if self.alarm.is_some() && self.cfg.dialect != SimDialect::Marlin {
            self.say("[MSG:'$H'|'$X' to unlock]");
        }
    }
    fn soft_reset(&mut self) {
        let lost = self.planner.front().is_some() && !self.held;
        self.halt();
        self.rx.clear();
        self.held = false;
        self.running = None;
        self.modal = Modal::default();
        self.g92 = [0.0; 3];
        if lost {
            self.alarm = Some(3);
            self.say("ALARM:3");
        }
        self.banner();
    }
    fn receive(&mut self, data: &[u8]) {
        let realtime = self.cfg.dialect != SimDialect::Marlin;
        for &b in data {
            match b {
                b'?' if realtime => {
                    self.process();
                    self.status();
                }
                b'!' if realtime => {
                    if self.planner.front().is_some_and(|a| a.jog) {
                        self.halt();
                    } else if self.alarm.is_none() {
                        self.held = true;
                    }
                }
                b'~' if realtime => self.held = false,
                0x18 if realtime => self.soft_reset(),
                0x85 if realtime => {
                    if self.planner.front().is_some_and(|a| a.jog) {
                        self.halt();
                    }
                }
                0x80.. if realtime => {}
                b => {
                    if self.rx.len() >= self.cfg.buffer_size {
                        self.problems.push(format!("receive buffer overflow at line {}", self.lines + 1));
                        continue;
                    }
                    self.rx.push_back(b);
                    self.max_rx = self.max_rx.max(self.rx.len());
                    // Marlin's emergency parser acts before the line is queued.
                    if !realtime && b == b'\n' {
                        let v: Vec<u8> = self.rx.iter().copied().collect();
                        let last = v[..v.len() - 1].rsplit(|b| *b == b'\n').next().unwrap_or(&[]);
                        if last == b"M410" {
                            self.halt();
                            if self.running.is_some() || self.saving.is_some() {
                                // Commands behind it still count.
                                self.rx.truncate(self.rx.len() - 5);
                            } else {
                                self.rx.clear();
                            }
                            self.modal.s = 0.0;
                            self.say("ok");
                        }
                    }
                }
            }
        }
    }
    fn status(&mut self) {
        let state = match (self.alarm, self.held, self.planner.front()) {
            (Some(_), ..) => "Alarm",
            (_, true, _) => "Hold:0",
            (_, _, Some(a)) if a.home => "Home",
            (_, _, Some(a)) if a.jog => "Jog",
            // GRBL waits for a dwell outside of its motion system.
            (_, _, Some(a)) if a.trace.dwell_ms.is_some() => "Idle",
            (_, _, Some(_)) => "Run",
            _ => "Idle",
        };
        let [x, y, z] = self.pos;
        let (f, s) = match self.planner.front() {
            Some(a) if !self.held => (a.trace.speed * 60.0, a.trace.power / 100.0 * self.cfg.power_scale),
            _ => (0.0, self.standing_power() / 100.0 * self.cfg.power_scale),
        };
        let mut t = format!("<{state}|MPos:{x:.3},{y:.3},{z:.3}|FS:{f:.0},{s:.0}");
        if self.status_count.is_multiple_of(10) {
            let o = self.offset();
            t.push_str(&format!("|WCO:{:.3},{:.3},{:.3}", o[0], o[1], o[2]));
        }
        self.status_count += 1;
        self.say(t + ">");
    }
    fn offset(&self) -> [f64; 3] {
        let s = self.systems[self.modal.system];
        [s[0] + self.g92[0], s[1] + self.g92[1], s[2] + self.g92[2]]
    }
    fn process(&mut self) {
        loop {
            if let Some(r) = self.sync.take() {
                if !self.planner.is_empty() {
                    self.sync = Some(r);
                    if self.cfg.dialect == SimDialect::Marlin && self.now >= self.last_out + Duration::from_secs(2) {
                        self.say("echo:busy: processing");
                    }
                    return;
                }
                r.lines().filter(|l| !l.is_empty()).for_each(|l| self.say(l));
            }
            if self.planner.len() >= self.cfg.planner_blocks {
                return;
            }
            let marlin = self.cfg.dialect == SimDialect::Marlin;
            // Marlin takes commands from the line before those from the card.
            if let Some(f) = &mut self.running
                && !(marlin && self.rx.contains(&b'\n'))
            {
                match f.pop_front() {
                    Some(l) => {
                        let r = self.execute(&l);
                        if let Err(n @ 1..) = r {
                            self.say(format!("[MSG:error {n} in file line: {l}]"));
                            self.raise(1);
                        } else if let Some(s) = &mut self.sync {
                            *s = s.replace("ok", "");
                        }
                    }
                    None if marlin => {
                        self.running = None;
                        self.say("Done printing file");
                    }
                    None if self.planner.is_empty() => {
                        self.running = None;
                        self.say("[MSG:Pgm End]");
                    }
                    None => return,
                }
                continue;
            }
            let Some(n) = self.rx.iter().position(|b| *b == b'\n') else { return };
            let raw: Vec<u8> = self.rx.drain(..=n).collect();
            let line = String::from_utf8_lossy(&raw).trim().to_owned();
            self.lines += 1;
            self.log.push(format!("{:>10.3} > {line}", self.now.as_secs_f64()));
            let hit = |f: &mut Option<u64>, n: u64| if *f == Some(n) { f.take().is_some() } else { false };
            let n = self.lines;
            if hit(&mut self.faults.alarm_at, n) {
                self.raise(1);
                return;
            }
            let r = if hit(&mut self.faults.error_at, n) { Err(20) } else { self.execute(&line) };
            let answer = match r {
                Ok(()) => "ok".to_owned(),
                Err(0) => String::new(),
                Err(n) if self.cfg.dialect == SimDialect::Marlin => format!("echo:Unknown command: \"{line}\" ({n})\nok"),
                Err(n) => format!("error:{n}"),
            };
            if hit(&mut self.faults.disconnect_after, n) {
                self.connected = false;
                self.log.push(format!("{:>10.3} # connection broken", self.now.as_secs_f64()));
            }
            let answer = if hit(&mut self.faults.drop_ok_at, n) {
                String::new()
            } else if hit(&mut self.faults.malformed_at, n) {
                "\u{fffd}o#\u{fffd}".into()
            } else {
                answer
            };
            if let Some(s) = &mut self.sync {
                *s = s.replace("ok", &answer);
            } else {
                answer.lines().map(str::to_owned).collect::<Vec<_>>().into_iter().for_each(|l| self.say(l));
            }
        }
    }
    /// `Err(0)` means that the answer has already been given.
    fn execute(&mut self, line: &str) -> Reply {
        let grbl = self.cfg.dialect == SimDialect::Grbl;
        if line.len() > self.cfg.max_line {
            return Err(11);
        }
        let mut line = line;
        if let Some((body, sum)) = line.split_once('*') {
            let want = body.bytes().fold(0u8, |a, b| a ^ b);
            let n = body.strip_prefix('N').and_then(|b| b.split(' ').next()).and_then(|n| n.parse::<u64>().ok());
            let restart = body.contains("M110");
            if sum.trim().parse::<u8>() != Ok(want) || n.is_none() || !restart && self.expected_n.is_some_and(|e| Some(e) != n) {
                let e = self.expected_n.unwrap_or(0);
                self.say(format!("Error:checksum mismatch, Last Line: {}", e.saturating_sub(1)));
                self.say(format!("Resend: {e}"));
                self.say("ok");
                return Err(0);
            }
            self.expected_n = n.map(|n| n + 1);
            line = body.split_once(' ').map_or("", |x| x.1);
        }
        if let Some((_, data)) = &mut self.saving
            && !line.contains("M29")
        {
            data.extend_from_slice(line.as_bytes());
            data.extend_from_slice(b"\r\n");
            return Ok(());
        }
        let t = lex::strip(line);
        if t.is_empty() {
            return Ok(());
        }
        if self.cfg.dialect == SimDialect::Marlin && self.card(line.trim()) {
            return Ok(());
        }
        if t.starts_with('$') && self.cfg.dialect != SimDialect::Marlin {
            return self.dollar(&t);
        }
        if self.alarm.is_some() && !(self.cfg.dialect != SimDialect::Grbl && matches!(t.as_str(), "M999" | "M114" | "M115")) {
            return Err(9);
        }
        if self.planner.front().is_some_and(|a| a.jog) && grbl {
            return Err(9);
        }
        let words = lex::words(&t).map_err(|e| if e == lex::LexError::BadNumber { 2u32 } else { 1 })?;
        self.gcode(&words, false)
    }
    /// Marlin's commands for the memory card.
    fn card(&mut self, line: &str) -> bool {
        let (c, name) = line.split_once(' ').unwrap_or((line, ""));
        let name = name.trim().to_owned();
        match c {
            "M20" => {
                self.say("Begin file list");
                let l: Vec<_> = self.files.iter().map(|(n, d)| format!("{n} {}", d.len())).collect();
                l.into_iter().for_each(|l| self.say(l));
                self.say("End file list");
            }
            "M23" => match self.files.get(&name).map(Vec::len) {
                Some(n) => {
                    self.selected = Some(name.clone());
                    self.say(format!("echo:Now fresh file: {name}"));
                    self.say(format!("File opened: {name} Size: {n}"));
                    self.say("File selected");
                }
                None => self.say(format!("echo:open failed, File: {name}.")),
            },
            "M24" => {
                if let Some(d) = self.selected.as_ref().and_then(|n| self.files.get(n)) {
                    self.file_size = d.len();
                    self.running = Some(String::from_utf8_lossy(d).lines().map(str::to_owned).collect());
                }
            }
            "M27" => match &self.running {
                Some(r) => {
                    let left: usize = r.iter().map(|l| l.len() + 2).sum();
                    self.say(format!("SD printing byte {}/{}", self.file_size.saturating_sub(left), self.file_size));
                }
                None => self.say("Not SD printing"),
            },
            "M28" if name.len() <= 12 && !name.is_empty() => {
                self.say(format!("Writing to file: {name}"));
                self.saving = Some((name, vec![]));
            }
            "M28" => self.say(format!("echo:open failed, File: {name}.")),
            "M29" => {
                if let Some((n, d)) = self.saving.take() {
                    self.files.insert(n, d);
                    self.say("Done saving file.");
                }
            }
            "M30" => {
                let t = if self.files.remove(&name).is_some() { "File deleted:" } else { "Deletion failed, File: " };
                self.say(format!("{t}{name}"));
            }
            "M524" => {
                if self.running.take().is_some() {
                    self.halt();
                }
            }
            _ => return false,
        }
        true
    }
    fn dollar(&mut self, t: &str) -> Reply {
        let idle = self.planner.is_empty() && !self.held;
        if let Some(j) = t.strip_prefix("$J=") {
            if self.alarm.is_some() {
                return Err(9);
            }
            if !idle && !self.planner.front().is_some_and(|a| a.jog) {
                return Err(8);
            }
            let words = lex::words(j).map_err(|e| if e == lex::LexError::BadNumber { 2u32 } else { 1 })?;
            let ok = words
                .iter()
                .all(|&(l, v)| "XYZFN".contains(l) || l == 'G' && [20.0, 21.0, 90.0, 91.0, 53.0].iter().any(|&n| lex::is(v, n)));
            if !ok || !words.iter().any(|w| "XYZ".contains(w.0)) {
                return Err(16);
            }
            if !words.iter().any(|w| w.0 == 'F') {
                return Err(22);
            }
            let saved = self.modal.clone();
            self.modal.motion = Some(1);
            let r = self.gcode(&words, true);
            self.modal = saved;
            return r;
        }
        if t == "$X" {
            if self.alarm.take().is_some() {
                self.say("[MSG:Caution: Unlocked]");
            }
            return Ok(());
        }
        if !idle && t != "$G" {
            return Err(8);
        }
        match t {
            "$" => self.say("[HLP:$$ $# $G $I $N $x=val $Nx=line $J=line $SLP $C $X $H ~ ! ? ctrl-x]"),
            "$$" => {
                for (k, v) in self.settings.clone() {
                    self.say(if v.fract() == 0.0 { format!("${k}={v:.0}") } else { format!("${k}={v:.3}") });
                }
            }
            "$I" => {
                self.say(format!("[VER:1.1h.{SIMULATOR_LABEL}:]"));
                self.say(format!("[OPT:V,{},{}]", self.cfg.planner_blocks, self.cfg.buffer_size + 1));
            }
            "$G" => {
                let m = self.modal.clone();
                self.say(format!(
                    "[GC:G{} G{} G17 G{} G{} G94 M{} M{} T0 F{:.0} S{:.0}]",
                    m.motion.unwrap_or(80),
                    54 + m.system,
                    if m.inch { 20 } else { 21 },
                    if m.absolute { 90 } else { 91 },
                    m.spindle,
                    if m.air { 8 } else { 9 },
                    m.feed * 60.0,
                    m.s
                ));
            }
            "$#" => {
                for (i, o) in self.systems.into_iter().enumerate() {
                    self.say(format!("[G{}:{:.3},{:.3},{:.3}]", 54 + i, o[0], o[1], o[2]));
                }
                self.say(format!("[G92:{:.3},{:.3},{:.3}]", self.g92[0], self.g92[1], self.g92[2]));
            }
            "$H" => {
                if self.settings.get(&22) != Some(&1.0) {
                    return Err(5);
                }
                self.home();
            }
            _ => {
                let (k, v) = t[1..].split_once('=').ok_or(3u32)?;
                let k: u16 = k.parse().map_err(|_| 3u32)?;
                let v: f64 = v.parse().map_err(|_| 2u32)?;
                if v < 0.0 {
                    return Err(4);
                }
                *self.settings.get_mut(&k).ok_or(3u32)? = v;
                match k {
                    30 => self.cfg.power_scale = v.max(1e-6),
                    32 => self.cfg.laser_mode = v != 0.0,
                    20 => self.cfg.soft_limits = v != 0.0,
                    110 => self.cfg.rapid_speed = (v / 60.0).max(1e-3),
                    _ => {}
                }
            }
        }
        Ok(())
    }
    fn home(&mut self) {
        self.alarm = None;
        let from = Point::new(self.planned[0], self.planned[1]);
        let to = Point::new(self.cfg.area.x0, self.cfg.area.y0);
        let trace = TraceMove {
            from,
            to,
            power: 0.0,
            speed: self.cfg.rapid_speed,
            z: 0.0,
            air: false,
            rapid: true,
            arc_center: None,
            ccw: false,
            dwell_ms: None,
        };
        self.planner.push_back(Action {
            trace,
            from_z: self.planned[2],
            duration: Duration::from_secs(1),
            elapsed: Duration::ZERO,
            jog: false,
            home: true,
        });
        self.planned = [to.x, to.y, 0.0];
        self.sync = Some("ok".into());
    }
    fn gcode(&mut self, words: &[(char, f64)], jog: bool) -> Reply {
        let grbl = self.cfg.dialect == SimDialect::Grbl;
        let marlin = self.cfg.dialect == SimDialect::Marlin;
        let mut m = self.modal.clone();
        let mut val: BTreeMap<char, f64> = BTreeMap::new();
        // Marlin has letters without a number, for example "M3 I S0" and "G28 X Y".
        if words.iter().any(|w| w.1.is_nan() && (grbl || !"IXYZ".contains(w.0))) {
            return Err(2);
        }
        let words: Vec<_> = words.iter().copied().filter(|w| !w.1.is_nan()).collect();
        let words = words.as_slice();
        for &(l, v) in words {
            if l != 'G' && l != 'M' && val.insert(l, v).is_some() {
                return Err(25);
            }
        }
        let (mut motion_seen, mut machine_coords) = (false, false);
        let mut special = None;
        let mut stop = None;
        for &(l, v) in words {
            let c = (v * 10.0).round() as i64;
            match (l, c) {
                ('G', 0 | 10 | 20 | 30) => {
                    if std::mem::replace(&mut motion_seen, true) {
                        return Err(21);
                    }
                    m.motion = Some((c / 10) as u8);
                }
                ('G', 800) => m.motion = None,
                ('G', 40 | 100 | 280 | 282 | 300 | 382 | 920 | 921) => {
                    if special.replace(c).is_some() {
                        return Err(21);
                    }
                }
                ('G', 200) => m.inch = true,
                ('G', 210) => m.inch = false,
                ('G', 530) => machine_coords = true,
                ('G', 540 | 550 | 560 | 570 | 580 | 590) => m.system = (c / 10 - 54) as usize,
                ('G', 900) => m.absolute = true,
                ('G', 910) => m.absolute = false,
                ('G', 170 | 400 | 490 | 610 | 911 | 940) => {}
                ('G', 640) if !grbl => {}
                ('M', 30 | 40 | 50) => m.spindle = (c / 10) as u8,
                ('M', 70 | 80) => m.air = true,
                ('M', 90) => m.air = false,
                ('M', 0 | 10 | 20 | 300) => stop = Some(c),
                ('M', 170 | 180 | 840 | 1060 | 1070 | 1080 | 1100 | 4000 | 4100 | 9990) if !grbl => {
                    if c == 4000 {
                        self.sync = Some("ok".into());
                    }
                    if c == 9990 {
                        self.alarm = None;
                    }
                }
                ('M', 1050) if !grbl => self.say("T:0.00 /0.00"),
                ('M', 1140) if !grbl => {
                    let (p, o) = (self.planned, self.offset());
                    self.say(format!("X:{:.2} Y:{:.2} Z:{:.2} E:0.00 Count X:0 Y:0 Z:0", p[0] - o[0], p[1] - o[1], p[2] - o[2]));
                }
                ('M', 1150) if !grbl => {
                    self.say(format!("FIRMWARE_NAME:{} {SIMULATOR_LABEL} PROTOCOL_VERSION:1.0", if marlin { "Marlin" } else { "Generic" }))
                }
                ('G' | 'M', _) => return Err(20),
                _ => {}
            }
        }
        let unit = if m.inch { 25.4 } else { 1.0 };
        if let Some(f) = val.get(&'F') {
            if *f < 0.0 {
                return Err(4);
            }
            m.feed = f * unit / 60.0;
        }
        if let Some(s) = val.get(&'S')
            && special != Some(40)
        {
            if *s < 0.0 {
                return Err(4);
            }
            m.s = *s;
        }
        let axes = [val.get(&'X'), val.get(&'Y'), val.get(&'Z')].map(|v| v.map(|v| v * unit));
        let any_axis = axes.iter().any(|a| a.is_some());
        self.modal = m.clone();
        let here = self.planned;
        match special {
            Some(40) => {
                let ms = match (val.get(&'P'), val.get(&'S')) {
                    (Some(p), _) => p * if self.cfg.dwell_ms { 1.0 } else { 1000.0 },
                    (None, Some(s)) if !grbl => s * 1000.0,
                    _ => return Err(28),
                };
                if !(0.0..1e8).contains(&ms) {
                    return Err(4);
                }
                let p = Point::new(here[0], here[1]);
                let trace = TraceMove {
                    from: p,
                    to: p,
                    power: self.standing_power(),
                    speed: 0.0,
                    z: here[2],
                    air: m.air,
                    rapid: false,
                    arc_center: None,
                    ccw: false,
                    dwell_ms: Some(ms),
                };
                // `G4 P0` only waits for the motion to end.
                if ms > 0.0 {
                    self.planner.push_back(Action {
                        trace,
                        from_z: here[2],
                        duration: Duration::from_secs_f64(ms / 1000.0),
                        elapsed: Duration::ZERO,
                        jog: false,
                        home: false,
                    });
                }
                self.sync = Some("ok".into());
            }
            Some(100) => {
                let p = val.get(&'P').copied().unwrap_or(0.0) as usize;
                let i = if p == 0 { m.system } else { p - 1 };
                if i >= 6 {
                    return Err(29);
                }
                for k in 0..3 {
                    if let Some(a) = axes[k] {
                        self.systems[i][k] = match val.get(&'L') {
                            Some(l) if *l == 2.0 => a,
                            Some(l) if *l == 20.0 => here[k] - self.g92[k] - a,
                            _ => return Err(20),
                        };
                    }
                }
            }
            Some(920) => {
                for k in 0..3 {
                    if let Some(a) = axes[k] {
                        self.g92[k] = here[k] - self.systems[m.system][k] - a;
                    }
                }
            }
            Some(921) => self.g92 = [0.0; 3],
            Some(280 | 282) if !grbl => self.home(),
            Some(280 | 300) => self.plan([self.cfg.area.x0, self.cfg.area.y0, here[2]], None, true, false)?,
            Some(382) => {
                let mut t = here;
                if let Some(z) = axes[2] {
                    t[2] = if m.absolute { z + self.offset()[2] } else { here[2] + z };
                }
                self.plan(t, None, false, false)?;
                self.say(format!("[PRB:{:.3},{:.3},{:.3}:1]", t[0], t[1], t[2]));
            }
            _ if any_axis => {
                let Some(g) = m.motion else { return Err(31) };
                let o = self.offset();
                let mut t = here;
                for k in 0..3 {
                    if let Some(a) = axes[k] {
                        t[k] = if machine_coords {
                            a
                        } else if m.absolute {
                            a + o[k]
                        } else {
                            here[k] + a
                        };
                    }
                }
                if g != 0 && m.feed <= 0.0 {
                    return Err(22);
                }
                let arc = if g >= 2 {
                    let (i, j) = (val.get(&'I'), val.get(&'J'));
                    if i.is_none() && j.is_none() {
                        return Err(35);
                    }
                    let c = Point::new(here[0] + i.unwrap_or(&0.0) * unit, here[1] + j.unwrap_or(&0.0) * unit);
                    let (r0, r1) = (c.distance(Point::new(here[0], here[1])), c.distance(Point::new(t[0], t[1])));
                    if (r0 - r1).abs() > 0.5 || (r0 - r1).abs() > 0.005 && (r0 - r1).abs() > 0.001 * r0 {
                        return Err(33);
                    }
                    Some((c, g == 3))
                } else {
                    None
                };
                self.plan(t, arc, g == 0, jog)?;
            }
            _ => {}
        }
        match stop {
            Some(20 | 300) => {
                self.modal = Modal { feed: self.modal.feed, ..Modal::default() };
                self.sync = Some(if grbl { "[MSG:Pgm End]\nok" } else { "ok" }.into());
            }
            Some(_) => self.held = true,
            None => {}
        }
        Ok(())
    }
    fn plan(&mut self, to: [f64; 3], arc: Option<(Point, bool)>, rapid: bool, jog: bool) -> Reply {
        let (a, b) = (Point::new(self.planned[0], self.planned[1]), Point::new(to[0], to[1]));
        let mut length = a.distance(b).hypot(to[2] - self.planned[2]);
        let mut extent = Rect::from_points(b, b);
        if let Some((c, ccw)) = arc {
            let (r, a0, s) = sweep(a, b, c, ccw);
            length = r * s.abs();
            for i in 0..=64 {
                extent = extent.union_pt(c + Vec2::from_angle(a0 + s * i as f64 / 64.0) * r);
            }
        }
        let e = 2e-3;
        let l = self.cfg.area.inflate(e, e);
        if extent.x0 < l.x0
            || extent.y0 < l.y0
            || extent.x1 > l.x1
            || extent.y1 > l.y1
            || to[2] < self.cfg.z_range.0 - e
            || to[2] > self.cfg.z_range.1 + e
        {
            if jog {
                return Err(15);
            }
            self.problems.push(format!("line {} leaves the machine area at {:.3}, {:.3}", self.lines, to[0], to[1]));
            if self.cfg.soft_limits {
                self.raise(2);
                return Err(0);
            }
        }
        let dark = jog || rapid && self.cfg.dialect != SimDialect::Marlin && self.cfg.laser_mode;
        let power = if self.modal.spindle == 5 || dark { 0.0 } else { self.percent() };
        if rapid && power > 0.0 {
            self.problems.push(format!("line {} travels with the beam on", self.lines));
        }
        let speed = if rapid { self.cfg.rapid_speed } else { self.modal.feed };
        if length < 1e-9 {
            return Ok(());
        }
        let trace = TraceMove {
            from: a,
            to: b,
            power,
            speed,
            z: to[2],
            air: self.modal.air,
            rapid: rapid || jog,
            arc_center: arc.map(|a| a.0),
            ccw: arc.is_some_and(|a| a.1),
            dwell_ms: None,
        };
        self.planner.push_back(Action {
            trace,
            from_z: self.planned[2],
            duration: Duration::from_secs_f64(length / speed),
            elapsed: Duration::ZERO,
            jog,
            home: false,
        });
        self.planned = to;
        Ok(())
    }
}
impl Transport for Simulator {
    fn name(&self) -> String {
        SIMULATOR_LABEL.into()
    }
    fn open(&mut self) -> Result<(), TransportError> {
        let mut c = self.core();
        c.catch_up();
        c.connected = true;
        c.out.clear();
        if c.cfg.reset_on_open && c.opened_before {
            c.soft_reset();
        } else if !c.opened_before {
            c.banner();
        }
        c.opened_before = true;
        Ok(())
    }
    fn close(&mut self) {
        self.core().connected = false;
    }
    fn is_open(&self) -> bool {
        self.core().connected
    }
    fn reset(&mut self) -> Result<(), TransportError> {
        self.core().out.clear();
        Ok(())
    }
    fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        let mut c = self.core();
        c.catch_up();
        if !c.connected {
            return Err(TransportError::Disconnected("SIMULATOR fault".into()));
        }
        c.receive(data);
        Ok(())
    }
    fn read_line(&mut self, timeout: Duration) -> Result<Option<String>, TransportError> {
        let start = Instant::now();
        let mut left = timeout;
        loop {
            let mut c = self.core();
            c.catch_up();
            c.process();
            if !c.connected {
                return Err(TransportError::Disconnected("SIMULATOR fault".into()));
            }
            let now = c.now;
            match c.out.front() {
                Some((t, _)) if *t <= now => return Ok(c.out.pop_front().map(|x| x.1)),
                _ if left.is_zero() => return Ok(None),
                _ => {}
            }
            if c.clock.is_none() {
                drop(c);
                std::thread::sleep(Duration::from_millis(1).min(left));
                left = timeout.saturating_sub(start.elapsed());
                continue;
            }
            let mut step = left;
            if let Some((t, _)) = c.out.front() {
                step = step.min(*t - now);
            }
            if let (Some(a), false) = (c.planner.front(), c.held) {
                step = step.min(a.duration.saturating_sub(a.elapsed).max(Duration::from_nanos(1)));
            }
            c.advance(step);
            left -= step;
        }
    }
    fn is_simulator(&self) -> bool {
        true
    }
    fn files(&mut self) -> Option<&mut dyn FileStore> {
        Some(self)
    }
}
const STORAGE: usize = 64 << 20;
impl FileStore for Simulator {
    fn list(&mut self) -> Result<Vec<ControllerFile>, FileError> {
        Ok(self
            .core()
            .files
            .iter()
            .map(|(n, d)| ControllerFile { name: n.clone(), size: Some(d.len()), sha256: Some(crate::hex_sha256(d)) })
            .collect())
    }
    fn upload(&mut self, name: &str, data: &[u8]) -> Result<(), FileError> {
        let ok = !name.is_empty()
            && name.len() <= 64
            && !name.starts_with('.')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
        if !ok {
            return Err(FileError::Name(name.into()));
        }
        let mut c = self.core();
        if c.running.is_some() {
            return Err(FileError::Busy);
        }
        let used: usize = c.files.iter().filter(|(n, _)| *n != name).map(|(_, d)| d.len()).sum();
        if used + data.len() > STORAGE {
            return Err(FileError::Full);
        }
        c.files.insert(name.into(), data.to_vec());
        Ok(())
    }
    fn run(&mut self, name: &str) -> Result<(), FileError> {
        let mut c = self.core();
        if c.running.is_some() || !c.planner.is_empty() || c.alarm.is_some() || c.held {
            return Err(FileError::Busy);
        }
        let lines = c.files.get(name).ok_or_else(|| FileError::NotFound(name.into()))?;
        let lines = String::from_utf8_lossy(lines).lines().map(str::to_owned).collect();
        let entry = format!("{:>10.3} # run file {name}", c.now.as_secs_f64());
        c.log.push(entry);
        c.running = Some(lines);
        Ok(())
    }
    fn delete(&mut self, name: &str) -> Result<(), FileError> {
        let mut c = self.core();
        if c.running.is_some() {
            return Err(FileError::Busy);
        }
        c.files.remove(name).map(|_| ()).ok_or_else(|| FileError::NotFound(name.into()))
    }
    fn download(&mut self, name: &str) -> Result<Vec<u8>, FileError> {
        self.core().files.get(name).cloned().ok_or_else(|| FileError::NotFound(name.into()))
    }
}

/// Feeds a program line by line and waits for each answer. Returns the answers that were not `ok`.
pub fn run_program(sim: &mut Simulator, program: &str) -> Result<Vec<String>, TransportError> {
    sim.open()?;
    let mut bad = vec![];
    let virtual_time = sim.core().clock.is_some();
    // In virtual time a missing answer costs nothing; in real time it would hang.
    let limit = Duration::from_secs(if virtual_time { 24 * 3600 } else { 60 });
    for (i, l) in program.lines().enumerate().filter(|(_, l)| !lex::strip(l).is_empty()) {
        sim.write(l.trim().as_bytes())?;
        sim.write(b"\n")?;
        loop {
            match sim.read_line(limit)? {
                Some(r) if r == "ok" => break,
                Some(r)
                    if r.starts_with("error:") || r.starts_with("ALARM:") || r.starts_with("Error:") || r.starts_with("echo:Unknown") =>
                {
                    bad.push(format!("line {}: {} -> {r}", i + 1, l.trim()));
                    if r.starts_with("ALARM") || r.starts_with("Error:Printer") {
                        return Ok(bad);
                    }
                    if !r.starts_with("echo:") {
                        break;
                    }
                }
                Some(_) => {}
                None => {
                    bad.push(format!("line {}: {} -> no answer", i + 1, l.trim()));
                    return Ok(bad);
                }
            }
        }
    }
    while sim.is_moving() {
        if virtual_time {
            sim.advance(Duration::from_millis(100));
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
        sim.core().catch_up();
    }
    Ok(bad)
}

/// Piece of a path in one straight line, used for comparing.
#[derive(Clone)]
struct Piece {
    a: Point,
    b: Point,
    power: f64,
    speed: f64,
    z: f64,
    air: bool,
    dwell: Option<f64>,
}
fn arc_points(a: Point, b: Point, c: Point, ccw: bool, tol: f64) -> Vec<Point> {
    let (r, a0, s) = sweep(a, b, c, ccw);
    let step = 2.0 * (1.0 - (tol / r).min(1.0)).acos();
    let n = (s.abs() / step.max(1e-3)).ceil().max(1.0) as usize;
    (1..=n).map(|i| if i == n { b } else { c + Vec2::from_angle(a0 + s * i as f64 / n as f64) * r }).collect()
}
/// Checks that a machine did exactly what was planned: same path, power, speed, height and air, in the
/// same order. Rapids are only checked for a dark beam. Positions of relative plans are compared
/// after aligning the first process move.
pub fn trace_matches_plan(trace: &[TraceMove], plan: &ToolpathPlan, tol: f64) -> Result<(), String> {
    let fine = tol / 10.0;
    let mut want: Vec<Piece> = vec![];
    for (i, m) in plan.moves.iter().enumerate() {
        let b = plan.blocks.get(m.block as usize).ok_or("the plan is damaged")?;
        let from = plan.from(i);
        let pct = |p: u16| p as f64 / 100.0;
        let mut add = |a, to, power, dwell| want.push(Piece { a, b: to, power, speed: b.speed, z: b.z, air: b.air_assist, dwell });
        match &m.kind {
            MoveKind::Rapid => {}
            MoveKind::Coast => add(from, m.to, 0.0, None),
            MoveKind::Cut { power, bulge } => match arc_params(from, m.to, *bulge) {
                Some((c, ..)) => {
                    let mut a = from;
                    for p in arc_points(from, m.to, c, *bulge > 0.0, fine) {
                        add(a, p, pct(*power), None);
                        a = p;
                    }
                }
                None => add(from, m.to, pct(*power), None),
            },
            MoveKind::Raster { powers } => {
                let n = powers.len() as f64;
                for (k, p) in powers.iter().enumerate() {
                    add(from.lerp(m.to, k as f64 / n), from.lerp(m.to, (k + 1) as f64 / n), pct(*p), None);
                }
            }
            MoveKind::Dwell { power, millis } if *millis > 0.0 => add(from, m.to, pct(*power), Some(*millis)),
            MoveKind::Dwell { .. } => {}
        }
    }
    let mut got: Vec<Piece> = vec![];
    for m in trace {
        if m.rapid {
            if m.power > 0.0 {
                return Err(format!("the beam was on during a rapid move to {:.3}, {:.3}", m.to.x, m.to.y));
            }
            continue;
        }
        let mut a = m.from;
        let pts = m.arc_center.map_or(vec![m.to], |c| arc_points(m.from, m.to, c, m.ccw, fine));
        for p in pts {
            got.push(Piece { a, b: p, power: m.power, speed: m.speed, z: m.z, air: m.air, dwell: m.dwell_ms });
            a = p;
        }
    }
    let real = |p: &Piece| p.dwell.is_some() || p.a.distance(p.b) > 1e-9;
    want.retain(real);
    got.retain(real);
    let shift = match (plan.relative, want.first(), got.first()) {
        (true, Some(w), Some(g)) => g.a - w.a,
        _ => Vec2::ZERO,
    };
    let (mut wi, mut gi) = (
        want.into_iter()
            .map(|mut p| {
                p.a += shift;
                p.b += shift;
                p
            })
            .peekable(),
        got.into_iter().peekable(),
    );
    let place = |p: Point| format!("{:.3}, {:.3}", p.x, p.y);
    loop {
        // Pieces below the tolerance can vanish through rounding.
        while wi.peek().is_some_and(|w| w.dwell.is_none() && w.a.distance(w.b) <= fine) {
            wi.next();
        }
        while gi.peek().is_some_and(|g| g.dwell.is_none() && g.a.distance(g.b) <= fine) {
            gi.next();
        }
        let (Some(w), Some(g)) = (wi.peek_mut(), gi.peek_mut()) else { break };
        if w.a.distance(g.a) > tol {
            // Skip slivers left over at a boundary between moves.
            if w.dwell.is_none() && w.a.distance(w.b) <= tol {
                wi.next();
                continue;
            }
            if g.dwell.is_none() && g.a.distance(g.b) <= tol {
                gi.next();
                continue;
            }
            return Err(format!("the machine was at {} instead of {}", place(g.a), place(w.a)));
        }
        if w.dwell.is_some() || g.dwell.is_some() {
            match (w.dwell, g.dwell) {
                (Some(x), Some(y)) if (x - y).abs() <= 1.0 && (w.power - g.power).abs() <= 0.25 => {}
                _ => return Err(format!("different dwell at {}", place(w.a))),
            }
            wi.next();
            gi.next();
            continue;
        }
        let (lw, lg) = (w.a.distance(w.b), g.a.distance(g.b));
        let len = lw.min(lg);
        let (pw, pg) = (w.a.lerp(w.b, len / lw), g.a.lerp(g.b, len / lg));
        if len > tol {
            if pw.distance(pg) > 2.0 * tol {
                return Err(format!("the path passes {} instead of {}", place(pg), place(pw)));
            }
            if (w.power - g.power).abs() > 0.25 {
                return Err(format!("power {:.2} % instead of {:.2} % at {}", g.power, w.power, place(w.a)));
            }
            if (w.speed - g.speed).abs() > 0.01 + w.speed * 1e-3 {
                return Err(format!("speed {:.3} instead of {:.3} mm/s at {}", g.speed, w.speed, place(w.a)));
            }
            if (w.z - g.z).abs() > tol || w.air != g.air {
                return Err(format!("different height or air assist at {}", place(w.a)));
            }
        }
        (w.a, g.a) = (pw, pg);
        let (dw, dg) = (lw - len <= fine, lg - len <= fine);
        if dw {
            wi.next();
        }
        if dg {
            gi.next();
        }
    }
    if wi.any(|w| w.dwell.is_some() || w.a.distance(w.b) > tol) {
        return Err("the machine stopped before the end of the plan".into());
    }
    if gi.any(|g| g.dwell.is_some() || g.a.distance(g.b) > tol) {
        return Err("the machine did more than was planned".into());
    }
    Ok(())
}

/// Makes a real-time simulator reachable over TCP, one client at a time, until `stop` is set.
pub fn serve(listener: std::net::TcpListener, sim: Simulator, stop: &AtomicBool) -> std::io::Result<()> {
    listener.set_nonblocking(true)?;
    while !stop.load(Ordering::SeqCst) {
        let mut s = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            Err(e) => return Err(e),
        };
        s.set_nonblocking(true)?;
        s.set_nodelay(true)?;
        attend(&mut s, sim.clone(), stop);
    }
    Ok(())
}
fn write_waiting(s: &mut impl std::io::Write, mut d: &[u8], stop: &AtomicBool) -> bool {
    while !d.is_empty() && !stop.load(Ordering::SeqCst) {
        match s.write(d) {
            Ok(n) if n > 0 => d = &d[n..],
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                std::thread::sleep(Duration::from_millis(1));
            }
            _ => return false,
        }
    }
    d.is_empty()
}
/// Lets the simulated machine answer on a stream whose reads return at once or soon, until the stream or `stop` ends it.
pub fn attend(s: &mut (impl std::io::Read + std::io::Write), mut sim: Simulator, stop: &AtomicBool) {
    let mut buf = [0u8; 1024];
    if sim.open().is_err() {
        return;
    }
    while !stop.load(Ordering::SeqCst) {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if sim.write(&buf[..n]).is_err() {
                    break;
                }
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(_) => break,
        }
        let mut lost = false;
        loop {
            match sim.read_line(Duration::ZERO) {
                Ok(Some(l)) => lost |= !write_waiting(s, format!("{l}\r\n").as_bytes(), stop),
                Ok(None) => break,
                Err(_) => {
                    lost = true;
                    break;
                }
            }
        }
        if lost {
            break;
        }
    }
    sim.close();
}
