#![allow(dead_code)]
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use taglio_device::adapters;
use taglio_device::clock::VirtualClock;
use taglio_device::device_hash;
use taglio_device::document::device::{Capability, Connection, DeviceProfile, TransferMode};
use taglio_device::document::geometry::{Affine, Point};
use taglio_device::document::plan::*;
use taglio_device::document::{OperationId, SourceOverrides};
use taglio_device::gcode::{EncodeOptions, ProfileSet};
use taglio_device::session::*;
use taglio_device::sim::{FaultPlan, SimConfig, SimDialect, Simulator};

pub const PROJECT: &str = "project-1";

pub fn block(speed: f64, variable: bool) -> Block {
    Block {
        operation: OperationId::from_name("op"),
        operation_name: "Cut; M3 S1000\n!".into(),
        color: [0; 3],
        layer: 0,
        pass: 0,
        speed,
        z: 0.0,
        air_assist: false,
        variable_power: variable,
        source: SourceOverrides::default(),
    }
}
pub fn mv(kind: MoveKind, x: f64, y: f64, block: u32) -> Move {
    Move { kind, to: Point::new(x, y), block, shape: None }
}
pub fn cut(power: u16, x: f64, y: f64) -> Move {
    mv(MoveKind::Cut { power, bulge: 0.0 }, x, y, 0)
}
pub fn rapid(x: f64, y: f64) -> Move {
    mv(MoveKind::Rapid, x, y, 0)
}
pub fn plan(device: &DeviceProfile, moves: Vec<Move>, blocks: Vec<Block>, relative: bool) -> ToolpathPlan {
    let mut p = ToolpathPlan {
        start: Point::ZERO,
        moves,
        blocks,
        diagnostics: vec![],
        stats: PlanStats { cut_s: 12.3, ..Default::default() },
        times: vec![],
        bounds: None,
        travel_bounds: None,
        placement: Affine::IDENTITY,
        relative,
        project_hash: PROJECT.into(),
        device: Some(device.id),
        device_hash: device_hash(device),
        plan_hash: String::new(),
    };
    p.plan_hash = p.compute_hash();
    p
}
/// Everything at once: air, Z, two passes, arcs, raster with overscan, pierce and pauses.
pub fn rich_moves() -> (Vec<Move>, Vec<Block>) {
    let mut second = block(20.0, true);
    second.pass = 1;
    second.air_assist = true;
    let mut raster = block(100.0, true);
    raster.layer = 1;
    let mut constant = block(5.0, false);
    constant.layer = 2;
    let bulge = |b| MoveKind::Cut { power: 4000, bulge: b };
    let m = vec![
        rapid(10.0, 10.0),
        cut(5000, 30.0, 10.0),
        cut(5000, 30.0, 30.0),
        mv(bulge(0.4142135623730951), 20.0, 40.0, 0),
        mv(bulge(-1.0), 10.0, 40.0, 0),
        mv(bulge(3.0), 10.5, 40.0, 0),
        mv(MoveKind::Rapid, 10.0, 10.0, 1),
        mv(MoveKind::Dwell { power: 3000, millis: 120.0 }, 10.0, 10.0, 1),
        mv(MoveKind::Cut { power: 6000, bulge: 0.0 }, 12.345, 11.111, 1),
        mv(MoveKind::Rapid, 50.0, 60.0, 2),
        mv(MoveKind::Coast, 52.5, 60.0, 2),
        mv(MoveKind::Raster { powers: vec![0, 0, 1000, 1000, 1000, 9999, 10000, 0, 33, 0] }, 62.5, 60.0, 2),
        mv(MoveKind::Coast, 65.0, 60.0, 2),
        mv(MoveKind::Coast, 65.0, 60.1, 2),
        mv(MoveKind::Coast, 62.5, 60.1, 2),
        mv(MoveKind::Raster { powers: (0..200).map(|i| (i * 50) as u16).collect() }, 52.5, 60.1, 2),
        mv(MoveKind::Rapid, 80.0, 80.0, 3),
        mv(MoveKind::Cut { power: 10000, bulge: 0.0 }, 81.0, 80.0, 3),
        mv(MoveKind::Dwell { power: 0, millis: 50.0 }, 81.0, 80.0, 3),
        mv(MoveKind::Cut { power: 10000, bulge: 0.0 }, 81.0, 82.0, 3),
    ];
    (m, vec![block(20.0, true), second, raster, constant])
}
pub fn device(adapter: &str) -> DeviceProfile {
    let mut d = adapters::new_profile(adapter).unwrap();
    d.connection = Connection::Simulator;
    d.capabilities.insert(Capability::ZAxis);
    d
}
pub fn sim_dialect(adapter: &str) -> (Dialect, SimDialect) {
    match adapter {
        "marlin" => (Dialect::Marlin, SimDialect::Marlin),
        "smoothieware" => (Dialect::Smoothie, SimDialect::Smoothie),
        "custom-gcode" => (Dialect::Plain, SimDialect::Generic),
        _ => (Dialect::Grbl, SimDialect::Grbl),
    }
}
pub struct Rig {
    pub e: Engine,
    pub sim: Simulator,
    pub rx: Receiver<Event>,
    pub clock: VirtualClock,
    pub device: DeviceProfile,
    pub events: Vec<Event>,
}
impl Rig {
    pub fn new(device: DeviceProfile, faults: FaultPlan) -> Self {
        Self::with(device, faults, |_| {}, |_| {})
    }
    pub fn with(device: DeviceProfile, faults: FaultPlan, cfg: impl Fn(&mut SimConfig), opt: impl Fn(&mut SessionOptions)) -> Self {
        let (dialect, sd) = sim_dialect(&device.adapter);
        let clock = VirtualClock::new();
        let mut c = SimConfig::for_device(&device, sd);
        cfg(&mut c);
        let sim = Simulator::new_virtual(c, faults, clock.clone());
        let mut o = SessionOptions { dialect, ..Default::default() };
        opt(&mut o);
        let profile = adapters::adapter(&device.adapter).unwrap().gcode_profile(&device, &ProfileSet::builtin()).unwrap();
        let (tx, rx) = channel();
        let e = Engine::new(Box::new(sim.clone()), device.clone(), profile, o, Arc::new(clock.clone()), tx);
        Self { e, sim, rx, clock, device, events: vec![] }
    }
    pub fn poll(&mut self) {
        self.e.poll(Duration::from_millis(5));
        self.events.extend(self.rx.try_iter());
        // An idle or closed connection does not pass time by itself.
        if !self.e.is_open() {
            self.sim.advance(Duration::from_millis(5));
        }
    }
    /// Polls until `f` holds; panics after `seconds` of virtual time.
    pub fn until(&mut self, seconds: u64, what: &str, f: impl Fn(&Self) -> bool) {
        for _ in 0..seconds * 200 {
            if f(self) {
                return;
            }
            self.poll();
        }
        panic!(
            "timeout waiting for {what}; state {:?}\n{}\n{:#?}",
            self.e.snapshot(),
            self.sim.log(),
            self.e.audit().iter().map(|a| &a.detail).collect::<Vec<_>>()
        );
    }
    pub fn state(&mut self, s: State) {
        self.until(60, &format!("{s:?}"), |r| r.e.state() == s);
    }
    pub fn quiet(&mut self) {
        self.until(60, "quiet", |r| r.e.snapshot().activity.is_none());
    }
    pub fn connect(&mut self) {
        self.e.handle(Command::Connect).unwrap();
        self.state(State::Ready);
        self.until(5, "position", |r| r.e.snapshot().position.is_some() || r.device.adapter == "custom-gcode");
    }
    pub fn encode(&self, p: &ToolpathPlan) -> ControllerJob {
        adapters::encode(p, &self.device, &ProfileSet::builtin(), &EncodeOptions::default()).unwrap()
    }
    pub fn token(&self, p: &ToolpathPlan, job: &ControllerJob) -> Result<StartToken, PreflightError> {
        let s = self.e.snapshot();
        confirm_start(&StartRequest {
            job,
            plan: p,
            current_project_hash: PROJECT,
            device: &self.device,
            session: &s,
            checklist_done: true,
        })
    }
    pub fn start(&mut self, p: &ToolpathPlan) {
        let job = self.encode(p);
        let t = self.token(p, &job).unwrap();
        self.e.handle(Command::StartJob(Box::new(job), t)).unwrap();
    }
    pub fn outcome(&self) -> Option<&JobOutcome> {
        self.events.iter().rev().find_map(|e| if let Event::JobFinished(o) = e { Some(o) } else { None })
    }
    pub fn audited(&self, t: &str) -> bool {
        self.e.audit().iter().any(|a| a.detail.contains(t))
    }
}
pub fn raster_plan(d: &DeviceProfile) -> ToolpathPlan {
    let mut m = vec![];
    for row in 0..20 {
        let y = 20.0 + row as f64 * 0.1;
        m.push(rapid(20.0, y));
        m.push(mv(MoveKind::Raster { powers: (0..150).map(|i| ((i * 7 + row) % 10 * 1000) as u16).collect() }, 50.0, y, 0));
    }
    plan(d, m, vec![block(60.0, true)], false)
}
pub fn grbl() -> DeviceProfile {
    let mut d = device("grbl");
    d.transfer = TransferMode::Buffered;
    d.capabilities.extend(BTreeSet::from([Capability::Pointer]));
    d
}
