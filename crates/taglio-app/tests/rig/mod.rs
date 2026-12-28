//! A machine on a virtual clock, so that jobs of many minutes finish at once.
#![allow(dead_code)]
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use taglio_device::adapters;
use taglio_device::clock::VirtualClock;
use taglio_device::gcode::{EncodeOptions, ProfileSet};
use taglio_device::session::*;
use taglio_device::sim::{FaultPlan, SimConfig, SimDialect, Simulator, trace_matches_plan};
use taglio_document::device::{Connection, DeviceProfile};
use taglio_document::plan::{ControllerJob, ToolpathPlan};
use taglio_document::{Editor, Project, Selection};
use taglio_text::TextEngine;

pub const NOW: &str = "2026-03-14T09:26:53";

pub fn device() -> DeviceProfile {
    let mut d = adapters::new_profile("grbl").unwrap();
    d.connection = Connection::Simulator;
    (d.width, d.height) = (400.0, 400.0);
    d
}
pub fn plan_of(p: &Project, sel: &Selection, d: &DeviceProfile, text: &TextEngine) -> ToolpathPlan {
    let plan = taglio_app::app::make_plan(p, sel, d, text, NOW, None, &mut |_, _| true).unwrap();
    assert!(!plan.has_errors(), "{:#?}", plan.diagnostics);
    plan
}
pub fn plan(e: &Editor, d: &DeviceProfile, text: &TextEngine) -> ToolpathPlan {
    plan_of(e.project(), e.selection(), d, text)
}
pub fn encode(p: &ToolpathPlan, d: &DeviceProfile) -> ControllerJob {
    adapters::encode(p, d, &ProfileSet::builtin(), &EncodeOptions::default()).unwrap()
}
pub struct Rig {
    pub e: Engine,
    pub sim: Simulator,
    rx: Receiver<Event>,
    pub device: DeviceProfile,
    pub events: Vec<Event>,
}
impl Rig {
    pub fn new(device: DeviceProfile, faults: FaultPlan) -> Self {
        let clock = VirtualClock::new();
        let sim = Simulator::new_virtual(SimConfig::for_device(&device, SimDialect::Grbl), faults, clock.clone());
        let profile = adapters::adapter(&device.adapter).unwrap().gcode_profile(&device, &ProfileSet::builtin()).unwrap();
        let (tx, rx) = channel();
        let o = SessionOptions { dialect: Dialect::Grbl, ..Default::default() };
        let e = Engine::new(Box::new(sim.clone()), device.clone(), profile, o, Arc::new(clock), tx);
        let mut r = Self { e, sim, rx, device, events: vec![] };
        r.e.handle(Command::Connect).unwrap();
        r.until("ready", |r| r.e.state() == State::Ready && r.e.snapshot().position.is_some());
        r
    }
    pub fn poll(&mut self) {
        self.e.poll(Duration::from_millis(5));
        self.events.extend(self.rx.try_iter());
        if !self.e.is_open() {
            self.sim.advance(Duration::from_millis(5));
        }
    }
    /// Gives up after three hours of virtual time.
    pub fn until(&mut self, what: &str, f: impl Fn(&Self) -> bool) {
        for _ in 0..3 * 3600 * 200 {
            if f(self) {
                return;
            }
            self.poll();
        }
        panic!("timeout waiting for {what}: {:?}", self.e.snapshot());
    }
    pub fn start(&mut self, p: &ToolpathPlan, project: &Project) {
        let job = encode(p, &self.device);
        self.start_job(p, project, job);
    }
    pub fn start_job(&mut self, p: &ToolpathPlan, project: &Project, job: ControllerJob) {
        self.until("position", |r| r.e.snapshot().position.is_some());
        let s = self.e.snapshot();
        let t = confirm_start(&StartRequest {
            job: &job,
            plan: p,
            current_project_hash: &project.plan_hash(),
            device: &self.device,
            session: &s,
            checklist_done: true,
        })
        .unwrap();
        self.e.handle(Command::StartJob(Box::new(job), t)).unwrap();
    }
    pub fn outcome(&self) -> Option<&JobOutcome> {
        self.events.iter().rev().find_map(|e| if let Event::JobFinished(o) = e { Some(o) } else { None })
    }
    /// Runs the job to its end and compares what the machine did with the plan.
    pub fn complete(&mut self, p: &ToolpathPlan, project: &Project) {
        self.events.clear();
        self.start(p, project);
        self.until("the end of the job", |r| r.outcome().is_some());
        assert!(matches!(self.outcome(), Some(JobOutcome::Completed)), "{:?}", self.outcome());
        assert!(self.sim.problems().is_empty(), "{:?}", self.sim.problems());
        assert!(!self.sim.beam_on());
    }
    pub fn check_trace(&self, p: &ToolpathPlan) {
        trace_matches_plan(&self.sim.trace(), p, 0.02).unwrap();
    }
}
