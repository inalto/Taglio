//! Protocol-neutral device for user interface tests. Its output is JSON lines, not G-code, and it
//! never leaves this process. Everything it says is labelled SIMULATOR.
use crate::adapters::*;
use crate::clock::Clock;
use crate::gcode::{EncodeError, EncodeOptions, GcodeProfile, JobOrigin, JobSnapshot, ProfileSet};
use crate::session::{Dialect, Event, Session, SessionOptions};
use crate::transport::{Transport, TransportError};
use crate::{SIMULATOR_LABEL, device_hash, hex_sha256, lex};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;
use taglio_document::device::{Capability, DeviceProfile};
use taglio_document::plan::*;

pub struct FakeAdapter(DeviceDescriptor);
impl FakeAdapter {
    pub fn new() -> Self {
        use Capability::*;
        Self(DeviceDescriptor {
            id: "fake".into(),
            name: format!("Neutral test device ({SIMULATOR_LABEL})"),
            capabilities: [
                Stream,
                Home,
                Jog,
                ContinuousJog,
                Frame,
                PositionReport,
                PauseResume,
                AirAssist,
                Arcs,
                VariablePower,
                GrayscaleRaster,
                TestFire,
            ]
            .into(),
            transports: vec![TransportKind::Simulator],
            support: OperationKind::ALL
                .iter()
                .map(|k| {
                    (
                        *k,
                        match k {
                            OperationKind::Encode
                            | OperationKind::Raster
                            | OperationKind::Stream
                            | OperationKind::Home
                            | OperationKind::Jog
                            | OperationKind::Frame
                            | OperationKind::PauseResume
                            | OperationKind::TestFire => SupportLevel::SimulatorTested,
                            _ => SupportLevel::Unsupported("not part of the test device".into()),
                        },
                    )
                })
                .collect(),
            notes: "For tests of the user interface. It accepts everything and moves nothing.".into(),
        })
    }
}
impl Default for FakeAdapter {
    fn default() -> Self {
        Self::new()
    }
}
impl Adapter for FakeAdapter {
    fn descriptor(&self) -> &DeviceDescriptor {
        &self.0
    }
    fn gcode_profile(&self, _: &DeviceProfile, p: &ProfileSet) -> Result<GcodeProfile, AdapterError> {
        // Only for the manual controls of the session; jobs are JSON.
        Ok(p.resolve(crate::gcode::GRBL_DYNAMIC)?)
    }
    fn encode(
        &self,
        plan: &ToolpathPlan,
        device: &DeviceProfile,
        profiles: &ProfileSet,
        _: &EncodeOptions,
    ) -> Result<ControllerJob, AdapterError> {
        if plan.has_errors() {
            return Err(EncodeError::PlanHasErrors("see the plan diagnostics".into()).into());
        }
        if plan.moves.is_empty() {
            return Err(EncodeError::Empty.into());
        }
        let mut out = String::new();
        for m in &plan.moves {
            let b = plan.blocks.get(m.block as usize).ok_or_else(|| EncodeError::InvalidPlan("a move refers to a missing block".into()))?;
            let (op, power) = match &m.kind {
                MoveKind::Rapid => ("rapid", 0),
                MoveKind::Coast => ("coast", 0),
                MoveKind::Cut { power, .. } => ("cut", *power),
                MoveKind::Raster { powers } => ("raster", powers.iter().copied().max().unwrap_or(0)),
                MoveKind::Dwell { power, .. } => ("dwell", *power),
            };
            // Short keys, because a line has to fit the receive buffer.
            let l = serde_json::json!({ "op": op, "x": round(m.to.x), "y": round(m.to.y), "p": power, "v": round(b.speed) });
            out.push_str(&format!("{l}\n"));
        }
        let snapshot = JobSnapshot {
            adapter: device.adapter.clone(),
            profile: self.gcode_profile(device, profiles)?,
            origin: if plan.relative { JobOrigin::UserOrigin } else { JobOrigin::Machine },
            power_scale: device.power_scale,
            bounds: plan.travel_bounds.map(|r| [r.x0, r.y0, r.x1, r.y1]),
        };
        Ok(ControllerJob {
            adapter: device.adapter.clone(),
            file_extension: "json".into(),
            sha256: hex_sha256(out.as_bytes()),
            payload: out.into_bytes(),
            plan_hash: plan.plan_hash.clone(),
            device_hash: device_hash(device),
            profile_snapshot: serde_json::to_string(&snapshot).map_err(|e| EncodeError::InvalidPlan(e.to_string()))?,
            notes: vec![format!("{SIMULATOR_LABEL}: this output is for tests only.")],
        })
    }
    fn session(
        &self,
        device: &DeviceProfile,
        profiles: &ProfileSet,
        options: SessionOptions,
        clock: Arc<dyn Clock>,
    ) -> Result<(Session, Receiver<Event>), AdapterError> {
        let options = SessionOptions { dialect: Dialect::Smoothie, banner_wait: Duration::ZERO, ..options };
        Ok(Session::spawn(
            Box::new(FakeTransport::new(clock.clone())),
            device.clone(),
            self.gcode_profile(device, profiles)?,
            options,
            clock,
        )?)
    }
}
fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}
/// Answers every line with `ok` after a fixed time and jumps to the positions it reads.
pub struct FakeTransport {
    clock: Arc<dyn Clock>,
    open: bool,
    held: bool,
    pos: [f64; 2],
    absolute: bool,
    partial: Vec<u8>,
    queue: VecDeque<String>,
    ready: Duration,
    out: VecDeque<String>,
}
const LINE_TIME: Duration = Duration::from_millis(5);
impl FakeTransport {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            open: false,
            held: false,
            pos: [0.0; 2],
            absolute: true,
            partial: vec![],
            queue: VecDeque::new(),
            ready: Duration::ZERO,
            out: VecDeque::new(),
        }
    }
    fn run(&mut self) {
        let now = self.clock.elapsed();
        while !self.held
            && now >= self.ready
            && let Some(l) = self.queue.pop_front()
        {
            self.ready = now + LINE_TIME;
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&l) {
                for (k, a) in ["x", "y"].iter().enumerate() {
                    self.pos[k] = v[*a].as_f64().unwrap_or(self.pos[k]);
                }
            } else if let Ok(w) = lex::words(&l) {
                for (c, v) in w {
                    match c {
                        'G' if lex::is(v, 90.0) => self.absolute = true,
                        'G' if lex::is(v, 91.0) => self.absolute = false,
                        'G' if lex::is(v, 28.0) => self.pos = [0.0; 2],
                        'X' | 'Y' => {
                            let k = (c == 'Y') as usize;
                            self.pos[k] = if self.absolute { v } else { self.pos[k] + v };
                        }
                        _ => {}
                    }
                }
            } else if l == "$H" {
                self.pos = [0.0; 2];
            }
            self.out.push_back("ok".into());
        }
    }
}
impl Transport for FakeTransport {
    fn name(&self) -> String {
        format!("{SIMULATOR_LABEL} test device")
    }
    fn open(&mut self) -> Result<(), TransportError> {
        self.open = true;
        Ok(())
    }
    fn close(&mut self) {
        self.open = false;
    }
    fn is_open(&self) -> bool {
        self.open
    }
    fn reset(&mut self) -> Result<(), TransportError> {
        self.out.clear();
        Ok(())
    }
    fn write(&mut self, data: &[u8]) -> Result<(), TransportError> {
        if !self.open {
            return Err(TransportError::NotOpen);
        }
        for &b in data {
            match b {
                b'?' => {
                    self.run();
                    let s = if self.held {
                        "Hold:0"
                    } else if self.queue.is_empty() {
                        "Idle"
                    } else {
                        "Run"
                    };
                    self.out.push_back(format!("<{s}|MPos:{:.3},{:.3},0.000|FS:0,0>", self.pos[0], self.pos[1]));
                }
                b'!' => self.held = true,
                b'~' => self.held = false,
                0x18 => {
                    self.queue.clear();
                    self.partial.clear();
                    self.held = false;
                    self.absolute = true;
                }
                b'\n' => self.queue.push_back(String::from_utf8_lossy(&std::mem::take(&mut self.partial)).into_owned()),
                b => self.partial.push(b),
            }
        }
        Ok(())
    }
    fn read_line(&mut self, timeout: Duration) -> Result<Option<String>, TransportError> {
        if !self.open {
            return Err(TransportError::NotOpen);
        }
        self.run();
        if self.out.is_empty() && !timeout.is_zero() {
            std::thread::sleep(timeout.min(LINE_TIME));
            self.run();
        }
        Ok(self.out.pop_front())
    }
    fn is_simulator(&self) -> bool {
        true
    }
}
