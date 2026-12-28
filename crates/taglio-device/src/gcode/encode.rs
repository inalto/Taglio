//! Plan to G-code. Lines are produced one at a time so that large rasters are never held twice.
use super::profile::*;
use super::template::{Piece, Template, TemplateDiagnostic, Value, Var, Word, line_uses, render_line};
use crate::{device_hash, hex_sha256, lex};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use taglio_document::device::{Capability, DeviceProfile};
use taglio_document::geometry::{Point, Rect, path::arc_params};
use taglio_document::plan::*;

/// Where the plan's zero lies on the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobOrigin {
    /// Plan coordinates are machine coordinates.
    Machine,
    /// The origin stored in the controller.
    UserOrigin,
    /// The laser stands on the job origin; the output is incremental.
    CurrentPosition,
}
#[derive(Debug, Clone, PartialEq)]
pub struct EncodeOptions {
    /// Needed for relative plans that start at the current position. By default relative plans use
    /// the user origin.
    pub origin: Option<JobOrigin>,
    /// Chord error when arcs have to be converted to lines.
    pub arc_tolerance: f64,
}
impl Default for EncodeOptions {
    fn default() -> Self {
        Self { origin: None, arc_tolerance: 0.01 }
    }
}
/// Everything needed to understand or repeat an encoding; stored in `ControllerJob::profile_snapshot`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobSnapshot {
    pub adapter: String,
    pub profile: GcodeProfile,
    pub origin: JobOrigin,
    pub power_scale: f64,
    /// Bounds of all planned positions in plan coordinates: x0, y0, x1, y1.
    pub bounds: Option<[f64; 4]>,
}
impl JobSnapshot {
    pub fn of(job: &ControllerJob) -> Result<Self, EncodeError> {
        serde_json::from_str(&job.profile_snapshot)
            .map_err(|e| EncodeError::InvalidPlan(format!("the job has no readable profile snapshot: {e}")))
    }
}
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum EncodeError {
    #[error("the plan has errors and cannot be sent: {0}")]
    PlanHasErrors(String),
    #[error("the plan is empty")]
    Empty,
    #[error("the plan is damaged: {0}")]
    InvalidPlan(String),
    #[error("the plan was made for other device settings; plan again")]
    DeviceChanged,
    #[error("the device settings are not usable: {0}")]
    InvalidDevice(String),
    #[error("the job reaches ({x:.3}, {y:.3}), outside of the machine area {width} x {height} mm; move or shrink the design")]
    OutOfBounds { x: f64, y: f64, width: f64, height: f64 },
    #[error("'{operation}' uses {what}, which {reason}; remove the setting or choose another device")]
    Unsupported { operation: String, what: String, reason: String },
    #[error("the line '{line}' is longer than the controller accepts ({max} characters)")]
    LineTooLong { line: String, max: usize },
    #[error("block '{slot}', {source}")]
    Template { slot: String, source: TemplateDiagnostic },
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error("cancelled")]
    Cancelled,
}

/// Encodes with the default options. See [`encode_with`].
pub fn encode(plan: &ToolpathPlan, device: &DeviceProfile, profile: &GcodeProfile) -> Result<ControllerJob, EncodeError> {
    encode_with(plan, device, profile, &EncodeOptions::default(), &mut |_| true)
}
/// Encodes a plan. `progress` receives 0..=1 and returns false to cancel.
pub fn encode_with(
    plan: &ToolpathPlan,
    device: &DeviceProfile,
    profile: &GcodeProfile,
    options: &EncodeOptions,
    progress: &mut dyn FnMut(f64) -> bool,
) -> Result<ControllerJob, EncodeError> {
    let mut lines = GcodeLines::new(plan, device, profile, options)?;
    let mut payload = vec![];
    let mut n = 0u32;
    while let Some(l) = lines.next() {
        payload.extend_from_slice(l?.as_bytes());
        payload.extend_from_slice(lines.line_end().as_bytes());
        n = n.wrapping_add(1);
        if n.is_multiple_of(4096) && !progress(lines.fraction()) {
            return Err(EncodeError::Cancelled);
        }
    }
    let snapshot = lines.snapshot();
    Ok(ControllerJob {
        adapter: device.adapter.clone(),
        file_extension: lines.s.file_extension.clone(),
        sha256: hex_sha256(&payload),
        payload,
        plan_hash: plan.plan_hash.clone(),
        device_hash: device_hash(device),
        profile_snapshot: serde_json::to_string(&snapshot).map_err(|e| EncodeError::InvalidPlan(e.to_string()))?,
        notes: lines.notes,
    })
}

#[derive(PartialEq)]
enum Stage {
    Header,
    Moves,
    Footer,
    Done,
}
#[derive(Default)]
struct Ctx {
    target: Option<[i64; 2]>,
    z: Option<i64>,
    ij: Option<[i64; 2]>,
    power: f64,
    speed: f64,
    dwell_ms: Option<f64>,
    block: Option<usize>,
    laser_mode: Option<&'static str>,
}
/// Iterator over the lines of a program, without line endings.
pub struct GcodeLines<'a> {
    plan: &'a ToolpathPlan,
    device: &'a DeviceProfile,
    profile: GcodeProfile,
    s: GcodeSettings,
    templates: BTreeMap<Slot, Template>,
    origin: JobOrigin,
    arc_tolerance: f64,
    bounds: Option<Rect>,
    notes: Vec<String>,
    queue: VecDeque<String>,
    stage: Stage,
    failed: bool,
    index: usize,
    /// Next cell of the current raster move.
    cell: usize,
    line_no: u32,
    // Modal state of the controller as far as it is known; `None` forces a word to be sent.
    cur: [Option<i64>; 2],
    cur_z: Option<i64>,
    incremental: bool,
    last_s: Option<f64>,
    last_f: Option<f64>,
    motion: Option<u8>,
    mode: Option<&'static str>,
    air: bool,
    uses_z: bool,
    block: Option<usize>,
}
impl<'a> GcodeLines<'a> {
    pub fn new(
        plan: &'a ToolpathPlan,
        device: &'a DeviceProfile,
        profile: &GcodeProfile,
        options: &EncodeOptions,
    ) -> Result<Self, EncodeError> {
        let profile = ProfileSet::builtin().resolve_profile(profile)?;
        let s = profile.settings.effective();
        let mut templates = BTreeMap::new();
        for slot in Slot::ALL {
            let t = Template::parse(profile.block(slot)).map_err(|e| EncodeError::Template { slot: slot.name(), source: e[0].clone() })?;
            templates.insert(slot, t);
        }
        let origin = options.origin.unwrap_or(if plan.relative { JobOrigin::UserOrigin } else { JobOrigin::Machine });
        if (origin == JobOrigin::Machine) == plan.relative {
            return Err(EncodeError::InvalidPlan("the start mode does not match the plan; plan again".into()));
        }
        let mut notes = vec![];
        let bounds = check(plan, device, &templates, &mut notes)?;
        let uses_z = plan.blocks.iter().any(|b| b.z != 0.0);
        let incremental = origin == JobOrigin::CurrentPosition;
        if !device.can(Capability::Arcs) && plan.moves.iter().any(|m| matches!(m.kind, MoveKind::Cut { bulge, .. } if bulge != 0.0)) {
            notes.push(format!("The device does not support arcs; they were converted to lines within {} mm.", options.arc_tolerance));
        }
        if !(options.arc_tolerance.is_finite() && options.arc_tolerance > 0.0) {
            return Err(EncodeError::InvalidPlan("the arc tolerance must be greater than zero".into()));
        }
        Ok(Self {
            plan,
            device,
            profile,
            s,
            templates,
            origin,
            arc_tolerance: options.arc_tolerance,
            bounds,
            notes,
            queue: VecDeque::new(),
            stage: Stage::Header,
            failed: false,
            index: 0,
            cell: 0,
            line_no: 0,
            cur: if incremental { [Some(0); 2] } else { [None; 2] },
            cur_z: incremental.then_some(0),
            incremental,
            last_s: None,
            last_f: None,
            motion: None,
            mode: None,
            air: false,
            uses_z,
            block: None,
        })
    }
    pub fn line_end(&self) -> &'static str {
        match self.s.line_ending {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
        }
    }
    pub fn fraction(&self) -> f64 {
        self.index as f64 / self.plan.moves.len().max(1) as f64
    }
    pub fn notes(&self) -> &[String] {
        &self.notes
    }
    pub fn snapshot(&self) -> JobSnapshot {
        JobSnapshot {
            adapter: self.device.adapter.clone(),
            profile: self.profile.clone(),
            origin: self.origin,
            power_scale: self.device.power_scale,
            bounds: self.bounds.map(|r| [r.x0, r.y0, r.x1, r.y1]),
        }
    }
    fn grid(&self, mm: f64) -> i64 {
        let u = if self.s.units == Units::Inch { mm / 25.4 } else { mm };
        (u * 10f64.powi(self.s.decimals as i32)).round() as i64
    }
    fn grid_mm(&self, g: i64) -> f64 {
        let u = g as f64 / 10f64.powi(self.s.decimals as i32);
        if self.s.units == Units::Inch { u * 25.4 } else { u }
    }
    fn grid_point(&self, p: Point) -> [i64; 2] {
        [self.grid(p.x), self.grid(p.y)]
    }
    fn power(&self, p: Power) -> f64 {
        let k = 10f64.powi(self.s.power_decimals as i32);
        (p as f64 / FULL_POWER as f64 * self.device.power_scale * k).round() / k
    }
    fn comment(&self, t: &str) -> Option<String> {
        let mut t: String = t.chars().map(|c| if c.is_ascii_alphanumeric() || " .,:=_-+/".contains(c) { c } else { '_' }).collect();
        t.truncate(self.s.max_line_length - 4);
        match self.s.comments {
            CommentStyle::None => None,
            CommentStyle::Semicolon => Some(format!("; {t}")),
            CommentStyle::Parentheses => Some(format!("({t})")),
        }
    }
    fn push_comment(&mut self, t: &str) {
        self.queue.extend(self.comment(t));
    }
    /// Queues one command line and updates the modal state from what is really in it.
    fn push(&mut self, line: String) -> Result<(), EncodeError> {
        let line = line.trim().to_owned();
        if line.is_empty() {
            return Ok(());
        }
        match lex::words(&line) {
            Ok(words) => {
                for (l, v) in words {
                    match l {
                        'S' => self.last_s = Some(v),
                        'F' => self.last_f = Some(v),
                        'G' if (0.0..=3.0).contains(&v) => self.motion = Some(v as u8),
                        'G' if v >= 28.0 && !(90.0..=91.0).contains(&v) => self.motion = None,
                        'M' if lex::is(v, 5.0) => {
                            self.mode = None;
                            self.last_s = None;
                        }
                        _ => {}
                    }
                }
            }
            // `$H` and similar: nothing is known afterwards.
            Err(_) => (self.last_s, self.last_f, self.motion, self.mode) = (None, None, None, None),
        }
        let line = if self.s.line_numbers {
            let t = format!("N{} {line}", self.line_no);
            self.line_no += 1;
            let sum = t.bytes().fold(0, |a, b| a ^ b);
            format!("{t}*{sum}")
        } else {
            line
        };
        if line.len() > self.s.max_line_length {
            return Err(EncodeError::LineTooLong { line, max: self.s.max_line_length });
        }
        self.queue.push_back(line);
        Ok(())
    }
    fn value(&self, v: Var, c: &Ctx) -> Value {
        let num = |x: f64, d: u8| Value::Set(decimal(x, d));
        let keep = |changed: bool, s: String| if changed || !self.s.modal_suppression { Value::Set(s) } else { Value::Unchanged(s) };
        let axis = |target: Option<i64>, cur: Option<i64>| {
            let Some(t) = target else { return Value::Missing };
            let shown = if self.incremental { t - cur.unwrap_or(0) } else { t };
            keep(cur != Some(t), fixed(shown, self.s.decimals))
        };
        let per_s = if self.s.units == Units::Inch { c.speed / 25.4 } else { c.speed };
        let block = c.block.and_then(|b| self.plan.blocks.get(b));
        match v {
            Var::X => axis(c.target.map(|t| t[0]), self.cur[0]),
            Var::Y => axis(c.target.map(|t| t[1]), self.cur[1]),
            Var::Z => axis(c.z, self.cur_z),
            Var::I => c.ij.map_or(Value::Missing, |p| Value::Set(fixed(p[0], self.s.decimals))),
            Var::J => c.ij.map_or(Value::Missing, |p| Value::Set(fixed(p[1], self.s.decimals))),
            Var::Speed => num(per_s, 3),
            Var::Feedrate => num(per_s * 60.0, 1),
            Var::Feed => {
                let (x, d) = if self.s.feed_unit == FeedUnit::PerMinute { (per_s * 60.0, 1) } else { (per_s, 3) };
                let s = decimal(x, d);
                keep(self.last_f != s.parse().ok(), s)
            }
            Var::Power | Var::Rpm => {
                let s = decimal(c.power, self.s.power_decimals);
                keep(self.last_s != s.parse().ok(), s)
            }
            Var::Dwell => c
                .dwell_ms
                .map_or(Value::Missing, |ms| if self.s.dwell_unit == TimeUnit::Seconds { num(ms / 1000.0, 3) } else { num(ms, 0) }),
            Var::Tool => block.map_or(Value::Missing, |b| Value::Set((b.layer + 1).to_string())),
            Var::Pass => block.map_or(Value::Missing, |b| Value::Set((b.pass + 1).to_string())),
            Var::Frequency => block.and_then(|b| b.source.frequency_khz).map_or(Value::Missing, |x| num(x, 3)),
            Var::QPulse => block.and_then(|b| b.source.q_pulse_ns).map_or(Value::Missing, |x| num(x, 3)),
            Var::OnDelay => block.and_then(|b| b.source.laser_on_delay_us).map_or(Value::Missing, |x| num(x, 3)),
            Var::OffDelay => block.and_then(|b| b.source.laser_off_delay_us).map_or(Value::Missing, |x| num(x, 3)),
            Var::EndDelay => block.and_then(|b| b.source.mark_end_delay_us).map_or(Value::Missing, |x| num(x, 3)),
            Var::CornerDelay => block.and_then(|b| b.source.polygon_delay_us).map_or(Value::Missing, |x| num(x, 3)),
            Var::Operation => block.map_or(Value::Missing, |b| Value::Set(plain(&b.operation_name))),
            Var::LaserMode => c.laser_mode.map_or(Value::Missing, |m| Value::Set(m.into())),
            Var::ProbeX | Var::ProbeY | Var::ProbeZ => Value::Missing,
        }
    }
    fn emit(&mut self, slot: Slot, c: &Ctx) -> Result<(), EncodeError> {
        let Some(t) = self.templates.get(&slot) else { return Ok(()) };
        for l in t.lines.clone() {
            let mut s = render_line(&l, &|v| self.value(v, c)).map_err(|source| EncodeError::Template { slot: slot.name(), source })?;
            if self.s.modal_motion && has_axis(&l) {
                // "G1 X5" after a G1 needs only "X5".
                if let Some((g, rest)) = s.split_once(' ')
                    && let Some(m) = g.strip_prefix('G').and_then(|n| n.parse::<u8>().ok())
                    && m <= 3
                    && self.motion == Some(m)
                {
                    s = rest.to_owned();
                }
            }
            self.push(s)?;
            for (k, v) in [(0, Var::X), (1, Var::Y)] {
                if line_uses(&l, v) {
                    self.cur[k] = c.target.map(|t| t[k]).or(self.cur[k]);
                }
            }
            if line_uses(&l, Var::Z) {
                self.cur_z = c.z.or(self.cur_z);
            }
        }
        Ok(())
    }
    /// Beam off before anything that is not a process move.
    fn beam_off(&mut self) -> Result<(), EncodeError> {
        if self.last_s == Some(0.0) || self.mode.is_none() {
            return Ok(());
        }
        self.emit(Slot::ToolOn, &Ctx { laser_mode: self.mode, block: self.block, ..Default::default() })?;
        if self.last_s != Some(0.0) {
            self.emit(Slot::ToolOff, &Ctx { block: self.block, ..Default::default() })?;
        }
        Ok(())
    }
    /// Selects M3 or M4 for the block, always starting at zero power.
    fn arm(&mut self, b: &Block) -> Result<(), EncodeError> {
        let dynamic = self.s.power_mode == PowerMode::Dynamic && b.variable_power && self.device.can(Capability::VariablePower);
        let mode = if dynamic { "M4" } else { "M3" };
        if self.mode != Some(mode) {
            self.emit(Slot::ToolOn, &Ctx { laser_mode: Some(mode), block: self.block, ..Default::default() })?;
            self.mode = Some(mode);
        }
        Ok(())
    }
    fn rapid(&mut self, to: Point, slot: Slot) -> Result<(), EncodeError> {
        let target = self.grid_point(to);
        if self.cur == [Some(target[0]), Some(target[1])] {
            return Ok(());
        }
        let slot = if self.templates[&slot].is_empty() { Slot::RapidMove } else { slot };
        // "S0" inside the move itself saves the controller a stop.
        if !self.profile.block(slot).split_whitespace().any(|w| w == "S0") {
            self.beam_off()?;
        }
        self.emit(slot, &Ctx { target: Some(target), speed: self.device.limits.rapid_speed, block: self.block, ..Default::default() })
    }
    fn line_to(&mut self, slot: Slot, to: Point, power: f64, block: usize) -> Result<(), EncodeError> {
        let target = self.grid_point(to);
        if self.cur == [Some(target[0]), Some(target[1])] {
            return Ok(());
        }
        let b = &self.plan.blocks[block];
        self.arm(b)?;
        self.emit(slot, &Ctx { target: Some(target), power, speed: b.speed, block: Some(block), ..Default::default() })
    }
    fn arc_to(&mut self, from: Point, to: Point, bulge: f64, power: f64, block: usize) -> Result<(), EncodeError> {
        let Some((c, r, a0, sweep)) = arc_params(from, to, bulge) else {
            return self.line_to(Slot::CutMove, to, power, block);
        };
        let at = |t: f64| if t >= 1.0 { to } else { Point::new(c.x + r * (a0 + sweep * t).cos(), c.y + r * (a0 + sweep * t).sin()) };
        let slot = if sweep > 0.0 { Slot::ArcCcw } else { Slot::ArcCw };
        // Arcs of up to a half turn: equal rounded end points can never be read as a full circle.
        let parts = (sweep.abs() / (std::f64::consts::PI * 0.999)).ceil().max(1.0) as u32;
        let native = self.device.can(Capability::Arcs) && !self.templates[&slot].is_empty() && r < 10_000.0;
        for k in 0..parts {
            let (t0, t1) = (k as f64 / parts as f64, (k + 1) as f64 / parts as f64);
            let end = at(t1);
            let g = self.grid_point(end);
            let start = [self.cur[0].unwrap_or(g[0]), self.cur[1].unwrap_or(g[1])];
            let ij = [self.grid(c.x) - start[0], self.grid(c.y) - start[1]];
            // Controllers reject arcs whose two radii differ; rounding causes that for tiny arcs.
            let (r0, r1) = (hyp(ij), hyp([self.grid(c.x) - g[0], self.grid(c.y) - g[1]]));
            let fits = self.grid_mm((r0 - r1).abs().ceil() as i64) <= 0.004 && r0 > 2.0;
            let moved = hyp([g[0] - start[0], g[1] - start[1]]) >= 3.0;
            if native && fits && moved {
                let b = &self.plan.blocks[block];
                self.arm(b)?;
                self.emit(slot, &Ctx { target: Some(g), ij: Some(ij), power, speed: b.speed, block: Some(block), ..Default::default() })?;
            } else {
                let step = 2.0 * (1.0 - (self.arc_tolerance / r).min(1.0)).acos();
                let n = (sweep.abs() * (t1 - t0) / step.max(1e-3)).ceil().max(1.0) as u32;
                for i in 1..=n {
                    self.line_to(Slot::CutMove, at(if i == n { t1 } else { t0 + (t1 - t0) * i as f64 / n as f64 }), power, block)?;
                }
            }
        }
        Ok(())
    }
    fn header(&mut self) -> Result<(), EncodeError> {
        let p = self.plan;
        if self.s.line_numbers {
            self.push("M110 N0".into())?;
        }
        self.push_comment(&format!("Taglio job for {}", self.device.adapter));
        self.push_comment(&format!("Profile: {}", self.profile.name));
        self.push_comment(&format!("Plan: {}", p.plan_hash));
        self.push_comment(&format!("Estimated time, not measured: {:.1} s", p.stats.total_s()));
        if let Some(b) = self.bounds {
            self.push_comment(&format!("Bounds mm: {:.3},{:.3} to {:.3},{:.3}", b.x0, b.y0, b.x1, b.y1));
        }
        self.push(if self.s.units == Units::Inch { "G20" } else { "G21" }.into())?;
        self.push("G90".into())?;
        self.push(self.s.preamble.clone())?;
        self.push(if self.origin == JobOrigin::Machine { self.s.machine_system.clone() } else { self.s.user_system.clone() })?;
        // Known safe state whatever was active before.
        self.emit(Slot::ToolOff, &Ctx::default())?;
        if !self.templates[&Slot::UserStart].is_empty() {
            self.emit(Slot::UserStart, &Ctx::default())?;
            self.emit(Slot::ToolOff, &Ctx::default())?;
        }
        if self.incremental {
            self.push("G91".into())?;
        }
        let first_is_rapid = matches!(p.moves.first(), Some(Move { kind: MoveKind::Rapid, .. }));
        if !first_is_rapid {
            self.rapid(p.start, Slot::SafeRapid)?;
        }
        Ok(())
    }
    fn enter_block(&mut self, i: usize) -> Result<(), EncodeError> {
        if self.block == Some(i) {
            return Ok(());
        }
        let b = &self.plan.blocks[i];
        let old = self.block.map(|o| &self.plan.blocks[o]);
        let ctx = Ctx { block: Some(i), speed: b.speed, ..Default::default() };
        let new_layer = old.is_none_or(|o| (o.operation, o.layer) != (b.operation, b.layer));
        let new_pass = new_layer || old.is_some_and(|o| o.pass != b.pass);
        let z = self.uses_z.then(|| self.grid(b.z)).filter(|z| self.cur_z != Some(*z));
        if new_pass || z.is_some() || self.air != b.air_assist {
            self.beam_off()?;
        }
        if new_pass && old.is_some() {
            self.emit(Slot::LayerEnd, &Ctx { block: self.block, ..Default::default() })?;
        }
        self.block = Some(i);
        if new_layer {
            self.emit(Slot::ToolChange, &ctx)?;
        }
        if let Some(z) = z {
            self.emit(Slot::FocusZ, &Ctx { z: Some(z), speed: self.device.limits.rapid_speed, block: Some(i), ..Default::default() })?;
        }
        if self.air != b.air_assist && self.device.can(Capability::AirAssist) {
            self.emit(if b.air_assist { Slot::AirOn } else { Slot::AirOff }, &ctx)?;
        }
        self.air = b.air_assist;
        if new_pass {
            self.emit(Slot::LayerStart, &ctx)?;
        }
        Ok(())
    }
    /// One move, or one run of equal cells of a raster move.
    fn step(&mut self) -> Result<(), EncodeError> {
        let i = self.index;
        let m = &self.plan.moves[i];
        let bi = m.block as usize;
        let from = self.plan.from(i);
        if m.kind == MoveKind::Rapid && i == 0 {
            self.rapid(m.to, Slot::SafeRapid)?;
        }
        self.enter_block(bi)?;
        match &m.kind {
            MoveKind::Rapid => self.rapid(m.to, Slot::RapidMove)?,
            MoveKind::Coast => self.line_to(Slot::CutMove, m.to, 0.0, bi)?,
            MoveKind::Cut { power, bulge } if *bulge == 0.0 => self.line_to(Slot::CutMove, m.to, self.power(*power), bi)?,
            MoveKind::Cut { power, bulge } => self.arc_to(from, m.to, *bulge, self.power(*power), bi)?,
            MoveKind::Raster { powers } => {
                let p = self.power(powers[self.cell]);
                while self.cell < powers.len() && self.power(powers[self.cell]) == p {
                    self.cell += 1;
                }
                let end = if self.cell == powers.len() { m.to } else { from.lerp(m.to, self.cell as f64 / powers.len() as f64) };
                self.line_to(Slot::RasterMove, end, p, bi)?;
                if self.cell < powers.len() {
                    return Ok(());
                }
                self.cell = 0;
            }
            MoveKind::Dwell { power, millis } => {
                self.beam_off()?;
                let b = &self.plan.blocks[bi];
                let ctx = Ctx { power: self.power(*power), dwell_ms: Some(*millis), speed: b.speed, block: Some(bi), ..Default::default() };
                if *millis > 0.0 && *power > 0 {
                    if self.templates[&Slot::Pierce].is_empty() {
                        return Err(EncodeError::Unsupported {
                            operation: b.operation_name.clone(),
                            what: "a pierce time".into(),
                            reason: "the G-code profile has no block for".into(),
                        });
                    }
                    self.emit(Slot::Pierce, &ctx)?;
                    self.beam_off()?;
                    // The block may have used another laser mode; select it again.
                    self.mode = None;
                } else if *millis > 0.0 {
                    if self.templates[&Slot::Dwell].is_empty() {
                        return Err(EncodeError::Unsupported {
                            operation: b.operation_name.clone(),
                            what: "a dwell".into(),
                            reason: "the G-code profile has no block for".into(),
                        });
                    }
                    self.emit(Slot::Dwell, &ctx)?;
                }
            }
        }
        self.index += 1;
        Ok(())
    }
    fn footer(&mut self) -> Result<(), EncodeError> {
        self.beam_off()?;
        self.emit(Slot::LayerEnd, &Ctx { block: self.block, ..Default::default() })?;
        self.emit(Slot::ToolOff, &Ctx::default())?;
        if self.device.can(Capability::AirAssist) {
            self.emit(Slot::AirOff, &Ctx::default())?;
        }
        if self.uses_z {
            self.emit(Slot::FocusZ, &Ctx { z: Some(0), speed: self.device.limits.rapid_speed, ..Default::default() })?;
        }
        if !self.templates[&Slot::UserEnd].is_empty() {
            self.emit(Slot::UserEnd, &Ctx::default())?;
            self.emit(Slot::ToolOff, &Ctx::default())?;
        }
        self.push("G90".into())?;
        if self.s.units == Units::Inch {
            self.push("G21".into())?;
        }
        self.push(self.s.machine_system.clone())?;
        self.emit(Slot::JobEnd, &Ctx::default())
    }
    fn advance(&mut self) -> Result<(), EncodeError> {
        match self.stage {
            Stage::Header => {
                self.header()?;
                self.stage = Stage::Moves;
            }
            Stage::Moves if self.index < self.plan.moves.len() => {
                self.step()?;
                // The first position has to be reached in absolute coordinates.
                if self.s.relative && !self.incremental && self.cur.iter().all(|c| c.is_some()) && (!self.uses_z || self.cur_z.is_some()) {
                    self.push("G91".into())?;
                    self.incremental = true;
                }
            }
            Stage::Moves => self.stage = Stage::Footer,
            Stage::Footer => {
                self.footer()?;
                self.stage = Stage::Done;
            }
            Stage::Done => {}
        }
        Ok(())
    }
}
impl Iterator for GcodeLines<'_> {
    type Item = Result<String, EncodeError>;
    fn next(&mut self) -> Option<Self::Item> {
        while !self.failed {
            if let Some(l) = self.queue.pop_front() {
                return Some(Ok(l));
            }
            if self.stage == Stage::Done {
                return None;
            }
            if let Err(e) = self.advance() {
                self.failed = true;
                return Some(Err(e));
            }
        }
        None
    }
}
fn has_axis(l: &[Word]) -> bool {
    line_uses(l, Var::X)
        || line_uses(l, Var::Y)
        || l.iter().any(|w| matches!(w.pieces.first(), Some(Piece::Text(t)) if t.starts_with(['X', 'Y'])))
}
fn hyp(v: [i64; 2]) -> f64 {
    (v[0] as f64).hypot(v[1] as f64)
}
/// Integer grid value as a decimal number without trailing zeros.
fn fixed(v: i64, decimals: u8) -> String {
    let k = 10u64.pow(decimals as u32);
    let (a, sign) = (v.unsigned_abs(), if v < 0 { "-" } else { "" });
    trim(format!("{sign}{}.{:0w$}", a / k, a % k, w = decimals as usize))
}
fn decimal(v: f64, decimals: u8) -> String {
    let s = trim(format!("{v:.*}", decimals as usize));
    if s == "-0" { "0".into() } else { s }
}
fn trim(s: String) -> String {
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
}
/// Names from the design must not be able to add commands.
fn plain(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).take(24).collect()
}

fn check(
    plan: &ToolpathPlan,
    d: &DeviceProfile,
    templates: &BTreeMap<Slot, Template>,
    notes: &mut Vec<String>,
) -> Result<Option<Rect>, EncodeError> {
    let errors: Vec<_> = plan.diagnostics.iter().filter(|d| d.severity == Severity::Error).map(|d| d.message.as_str()).collect();
    if !errors.is_empty() {
        return Err(EncodeError::PlanHasErrors(errors.join("; ")));
    }
    let bad = |m: &str| Err(EncodeError::InvalidPlan(m.into()));
    if plan.moves.is_empty() {
        return Err(EncodeError::Empty);
    }
    if plan.plan_hash.is_empty() {
        return bad("it has no hash");
    }
    if !plan.device_hash.is_empty() && plan.device_hash != device_hash(d) {
        return Err(EncodeError::DeviceChanged);
    }
    if !(d.power_scale.is_finite() && d.power_scale > 0.0) {
        return Err(EncodeError::InvalidDevice("the power scale must be greater than zero".into()));
    }
    if !(d.limits.rapid_speed.is_finite() && d.limits.rapid_speed > 0.0) {
        return Err(EncodeError::InvalidDevice("the rapid speed must be greater than zero".into()));
    }
    for b in &plan.blocks {
        let refuse = |what: &str, reason: &str| {
            Err(EncodeError::Unsupported { operation: b.operation_name.clone(), what: what.into(), reason: reason.into() })
        };
        if !(b.speed.is_finite() && b.speed > 0.0) || !b.z.is_finite() {
            return bad("a block has no valid speed or height");
        }
        if b.z != 0.0 && (!d.can(Capability::ZAxis) || templates[&Slot::FocusZ].is_empty()) {
            return refuse("a Z offset", "this device cannot move to");
        }
        let used = |v: Var| [Slot::LayerStart, Slot::ToolOn, Slot::ToolChange, Slot::CutMove].iter().any(|s| templates[s].uses(v));
        if b.source.frequency_khz.is_some() && !(d.can(Capability::Frequency) && used(Var::Frequency)) {
            return refuse("a laser frequency", "this device and G-code profile cannot set");
        }
        if b.source.q_pulse_ns.is_some() && !(d.can(Capability::QPulse) && used(Var::QPulse)) {
            return refuse("a pulse width", "this device and G-code profile cannot set");
        }
        if [b.source.frequency_khz, b.source.q_pulse_ns].into_iter().flatten().any(|v| !(v.is_finite() && v > 0.0)) {
            return bad("a laser source setting is not a positive number");
        }
        let s = &b.source;
        for (value, var) in [
            (s.laser_on_delay_us, Var::OnDelay),
            (s.laser_off_delay_us, Var::OffDelay),
            (s.mark_end_delay_us, Var::EndDelay),
            (s.polygon_delay_us, Var::CornerDelay),
        ] {
            let Some(value) = value else { continue };
            if !(d.can(Capability::GalvoTiming) && used(var)) {
                return refuse("galvo timing", "this device and G-code profile cannot set");
            }
            if !value.is_finite() {
                return bad("a galvo delay is not a number");
            }
        }
        let mut note = |t: String| {
            if !notes.contains(&t) {
                notes.push(t);
            }
        };
        if b.air_assist && !d.can(Capability::AirAssist) {
            note(format!("'{}' asks for air assist, which this device does not control; switch it on by hand.", b.operation_name));
        }
        if b.variable_power && !d.can(Capability::VariablePower) {
            note(format!(
                "'{}' asks for speed-dependent power, which this device does not support; constant power is used.",
                b.operation_name
            ));
        }
    }
    let mut bounds: Option<Rect> = None;
    let mut add = |p: Point| bounds = Some(bounds.map_or(Rect::from_points(p, p), |r| r.union_pt(p)));
    if !(plan.start.x.is_finite() && plan.start.y.is_finite()) {
        return bad("a coordinate is not a number");
    }
    add(if matches!(plan.moves[0].kind, MoveKind::Rapid) { plan.moves[0].to } else { plan.start });
    for (i, m) in plan.moves.iter().enumerate() {
        if !(m.to.x.abs() < 1e6 && m.to.y.abs() < 1e6) {
            return bad("a coordinate is not a usable number");
        }
        if m.block as usize >= plan.blocks.len() {
            return bad("a move refers to a missing block");
        }
        add(m.to);
        match &m.kind {
            MoveKind::Cut { power, .. } | MoveKind::Dwell { power, .. } if *power > FULL_POWER => return bad("a power is above 100 %"),
            MoveKind::Cut { bulge, .. } if !bulge.is_finite() => return bad("an arc is not valid"),
            MoveKind::Cut { bulge, .. } if *bulge != 0.0 => {
                if let Some((c, r, a0, sweep)) = arc_params(plan.from(i), m.to, *bulge) {
                    for q in -8..=8 {
                        let a = q as f64 * std::f64::consts::FRAC_PI_2;
                        let t = (a - a0) / sweep;
                        if (0.0..=1.0).contains(&t) {
                            add(Point::new(c.x + r * a.cos(), c.y + r * a.sin()));
                        }
                    }
                }
            }
            MoveKind::Raster { powers } if powers.is_empty() || powers.iter().any(|p| *p > FULL_POWER) => {
                return bad("a raster line has no or invalid power values");
            }
            MoveKind::Dwell { millis, .. } if !(0.0..=600_000.0).contains(millis) => {
                return bad("a dwell time is not between 0 and 10 minutes");
            }
            _ => {}
        }
    }
    if let (Some(b), false) = (bounds, plan.relative) {
        let m = d.machine_bounds();
        let e = 1e-3;
        for (x, y) in [(b.x0, b.y0), (b.x1, b.y1)] {
            if x < m.x0 - e || x > m.x1 + e || y < m.y0 - e || y > m.y1 + e {
                return Err(EncodeError::OutOfBounds { x, y, width: d.width, height: d.height });
            }
        }
    }
    Ok(bounds)
}
