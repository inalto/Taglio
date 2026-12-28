//! Deterministic toolpath planner.
//!
//! Documented order of processing for every operation layer:
//! 1. collect visible, output-enabled artwork and resolve text, codes and arrays;
//! 2. kerf offset (outer contours grow, holes shrink);
//! 3. overlap removal;
//! 4. ordering (rule list, inner before outer, travel / heat score);
//! 5. direction and start point (explicit start points always win);
//! 6. lead-in, tabs, overcut, lead-out;
//! 7. pass repetition with Z step and fill angle increment;
//! 8. placement into machine space, bounds check, time estimate.
mod collect;
mod fill;
mod image;
mod order;
pub mod preview;
pub mod time;
mod vector;

use collect::Item;
use std::collections::BTreeMap;
use std::result::Result;
use taglio_document::device::{Capability, DeviceProfile};
use taglio_document::geometry::{Affine, Point, Rect, union_bounds};
use taglio_document::plan::*;
use taglio_document::resolve::Resolver;
use taglio_document::*;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PlanError {
    #[error("planning was cancelled")]
    Cancelled,
    #[error("{what} needs too much memory ({count} elements). Increase the line interval or split the job")]
    TooLarge { what: String, count: u64 },
}
/// Receives stage name and progress 0..=1; returning false cancels.
pub type Progress<'a> = &'a mut dyn FnMut(&str, f64) -> bool;

pub struct PlanInput<'a> {
    pub project: &'a Project,
    pub resolver: &'a Resolver<'a>,
    pub device: &'a DeviceProfile,
    pub selection: &'a Selection,
    /// Design-space alignment such as print-and-cut, applied before placement.
    pub alignment: Affine,
    /// Machine position of the job origin when known, for bounds checks of relative jobs.
    pub origin_position: Option<Point>,
}
/// Upper limit of generated moves and raster cells, so that a wrong setting cannot exhaust memory.
pub const MAX_ELEMENTS: u64 = 200_000_000;

pub(crate) struct Builder<'a> {
    pub m: Affine,
    pub flip: bool,
    pub moves: Vec<Move>,
    pub blocks: Vec<Block>,
    pub pos: Point,
    pub diags: Vec<Diagnostic>,
    pub progress: Progress<'a>,
    pub cells: u64,
}
impl Builder<'_> {
    pub fn tick(&mut self, stage: &str, f: f64) -> Result<(), PlanError> {
        if (self.progress)(stage, f.clamp(0.0, 1.0)) { Ok(()) } else { Err(PlanError::Cancelled) }
    }
    pub fn reserve(&mut self, what: &str, n: u64) -> Result<(), PlanError> {
        self.cells = self.cells.saturating_add(n);
        if self.cells > MAX_ELEMENTS { Err(PlanError::TooLarge { what: what.into(), count: self.cells }) } else { Ok(()) }
    }
    /// Current position in design space is tracked by callers; everything here is design space in,
    /// machine space out.
    pub fn go(&mut self, kind: MoveKind, to: Point, shape: Option<ShapeId>) {
        let q = self.m * to;
        let kind = match kind {
            MoveKind::Cut { power, bulge } if self.flip => MoveKind::Cut { power, bulge: -bulge },
            k => k,
        };
        self.moves.push(Move { kind, to: q, block: self.blocks.len().saturating_sub(1) as u32, shape });
        self.pos = to;
    }
    pub fn rapid(&mut self, to: Point, shape: Option<ShapeId>) {
        if self.moves.is_empty() || self.pos.distance(to) > 1e-6 {
            self.go(MoveKind::Rapid, to, shape);
        }
    }
    pub fn diag(
        &mut self,
        severity: Severity,
        code: &str,
        message: String,
        remedy: &str,
        shape: Option<ShapeId>,
        operation: Option<OperationId>,
    ) {
        let d = Diagnostic { severity, code: code.into(), message, remedy: remedy.into(), shape, operation };
        if !self.diags.contains(&d) {
            self.diags.push(d);
        }
    }
}
pub(crate) fn power(p: units::Percent) -> Power {
    (p.0.clamp(0.0, 100.0) * 100.0).round() as Power
}
use taglio_document::geometry::units;

/// Compile the document into an immutable plan. Problems in the artwork are reported as
/// diagnostics; a plan with errors must not be output.
pub fn plan(input: &PlanInput, progress: Progress) -> Result<ToolpathPlan, PlanError> {
    let p = input.project;
    let dev = input.device;
    let mut b =
        Builder { m: Affine::IDENTITY, flip: false, moves: vec![], blocks: vec![], pos: Point::ZERO, diags: vec![], progress, cells: 0 };
    b.tick("Collecting artwork", 0.0)?;
    let collected = collect::collect(input, &mut b)?;
    // Placement.
    let bounds = |items: &[Item]| union_bounds(items.iter().map(|i| i.bounds));
    let all = bounds(&collected.items);
    let origin_bounds = if p.job.selection_only && !p.job.selection_origin { collected.whole_bounds.or(all) } else { all };
    let relative = p.job.start != StartMode::Absolute;
    b.m = if relative {
        // Keep the axis directions of the machine, drop its offsets.
        let c = dev.to_machine().as_coeffs();
        let a = p.job.origin.of(origin_bounds.unwrap_or(Rect::ZERO));
        Affine::new([c[0], c[1], c[2], c[3], 0.0, 0.0]) * Affine::translate(-a.to_vec2()) * input.alignment
    } else {
        dev.to_machine() * input.alignment
    };
    b.flip = b.m.determinant() < 0.0;
    let start = if relative { Point::ZERO } else { dev.to_machine() * home_corner(dev) };
    b.pos = b.m.inverse() * start;
    // Buckets in execution order.
    let mut buckets: BTreeMap<Vec<i64>, Vec<usize>> = BTreeMap::new();
    let mut groups: Vec<ShapeId> = vec![];
    for (i, it) in collected.items.iter().enumerate() {
        let mut key = vec![i64::from(it.cut_last)];
        for r in &p.optimization.order {
            key.push(match r {
                OrderRule::Operation => it.op as i64,
                OrderRule::Priority => -i64::from(it.priority) - i64::from(p.operations[it.op].priority) * 100_000,
                OrderRule::Group => match groups.iter().position(|g| *g == it.root) {
                    Some(g) => g as i64,
                    None => {
                        groups.push(it.root);
                        groups.len() as i64 - 1
                    }
                },
            });
        }
        key.push(it.op as i64);
        buckets.entry(key).or_default().push(i);
    }
    let total = buckets.len().max(1) as f64;
    for (n, items) in buckets.values().enumerate() {
        let items: Vec<&Item> = items.iter().map(|&i| &collected.items[i]).collect();
        let op = &p.operations[items[0].op];
        for (li, layer) in op.layers.iter().enumerate().filter(|l| l.1.enabled) {
            check_layer(&mut b, dev, op, layer);
            if !layer.problems().is_empty() {
                continue;
            }
            b.tick(&format!("Planning {}", op.name), n as f64 / total)?;
            let block = |pass: u32| Block {
                operation: op.id,
                operation_name: op.name.clone(),
                color: op.color,
                layer: li,
                pass,
                speed: layer.speed.0,
                z: layer.z_offset.0 - layer.z_step.0 * pass as f64,
                air_assist: layer.air_assist,
                // Also for images: with constant power a lost connection would leave the beam on while
                // the machine stands still.
                variable_power: dev.can(Capability::VariablePower),
                source: layer.source.clone(),
            };
            match layer.mode {
                ProcessMode::Line => vector::cut(&mut b, p, dev, op, layer, &items, &block)?,
                ProcessMode::Fill => fill::scan(&mut b, op, layer, &items, &block)?,
                ProcessMode::OffsetFill => fill::rings(&mut b, p, dev, op, layer, &items, &block)?,
                ProcessMode::Image => image::raster(&mut b, p, dev, op, layer, &items, &block)?,
            }
        }
    }
    b.tick("Checking bounds", 0.97)?;
    // Blocks without moves (nothing generated) would only confuse statistics.
    let mut beam: Option<Rect> = None;
    let mut travel: Option<Rect> = None;
    let mut from = start;
    for m in &b.moves {
        let r = match m.kind {
            MoveKind::Cut { bulge, .. } if bulge != 0.0 => {
                let mut c = taglio_geometry::Contour::default();
                c.push(from, taglio_geometry::Segment::Arc { bulge });
                c.push(m.to, taglio_geometry::Segment::Line);
                c.bounds().unwrap_or(Rect::from_points(from, m.to))
            }
            _ => Rect::from_points(from, m.to),
        };
        let first_rapid = travel.is_none() && matches!(m.kind, MoveKind::Rapid);
        let r = if first_rapid { Rect::from_points(m.to, m.to) } else { r };
        travel = union_bounds([travel, Some(r)]);
        if matches!(m.kind, MoveKind::Cut { .. } | MoveKind::Raster { .. }) {
            beam = union_bounds([beam, Some(r)]);
        }
        from = m.to;
    }
    let shift = if relative { input.origin_position } else { Some(Point::ZERO) };
    match (shift, beam, travel) {
        (Some(o), Some(bb), Some(tb)) => {
            let area = dev.machine_bounds().inflate(1e-6, 1e-6);
            let inside = |r: Rect| {
                let r = r + o.to_vec2();
                r.x0 >= area.x0 && r.y0 >= area.y0 && r.x1 <= area.x1 && r.y1 <= area.y1
            };
            if !inside(bb) {
                b.diag(
                    Severity::Error,
                    "out_of_bounds",
                    "Artwork lies outside the machine's working area".into(),
                    "Move or resize the artwork, or change the job origin",
                    None,
                    None,
                );
            } else if !inside(tb) {
                b.diag(
                    Severity::Error,
                    "travel_out_of_bounds",
                    "Overscan or lead moves leave the working area".into(),
                    "Move the artwork away from the edge or reduce the overscan",
                    None,
                    None,
                );
            }
        }
        (None, Some(_), _) => b.diag(
            Severity::Warning,
            "origin_unknown",
            "The laser position is unknown, so the working area could not be checked".into(),
            "Connect and home the machine, or frame the job before starting",
            None,
            None,
        ),
        _ => b.diag(
            Severity::Error,
            "empty",
            "There is nothing to output".into(),
            "Assign visible artwork to an enabled operation",
            None,
            None,
        ),
    }
    b.tick("Estimating time", 0.98)?;
    let (times, stats) = time::estimate(start, &b.moves, &b.blocks, &dev.limits);
    b.diags.sort_by_key(|d| std::cmp::Reverse(d.severity));
    let mut out = ToolpathPlan {
        start,
        moves: b.moves,
        blocks: b.blocks,
        diagnostics: b.diags,
        stats,
        times,
        bounds: beam,
        travel_bounds: travel,
        placement: b.m,
        relative,
        project_hash: p.plan_hash(),
        device: Some(dev.id),
        device_hash: content_hash(dev),
        plan_hash: String::new(),
    };
    out.plan_hash = out.compute_hash();
    if !(b.progress)("Done", 1.0) {
        return Err(PlanError::Cancelled);
    }
    Ok(out)
}
fn home_corner(d: &DeviceProfile) -> Point {
    use taglio_document::device::OriginCorner::*;
    match d.origin {
        BottomLeft => Point::new(0., 0.),
        BottomRight => Point::new(d.width, 0.),
        TopLeft => Point::new(0., d.height),
        TopRight => Point::new(d.width, d.height),
        Center => Point::new(d.width / 2., d.height / 2.),
    }
}
fn check_layer(b: &mut Builder, dev: &DeviceProfile, op: &Operation, l: &ProcessSettings) {
    let id = Some(op.id);
    for m in l.problems() {
        b.diag(Severity::Error, "invalid_settings", format!("{}: {m}", op.name), "Correct the operation settings", None, id);
    }
    if dev.adapter == "offline" {
        return;
    }
    let top = dev.limits.max_speed_x.min(dev.limits.max_speed_y);
    if l.speed.0 > top {
        b.diag(
            Severity::Warning,
            "speed_limit",
            format!("{}: {} mm/s is above the machine limit of {top} mm/s", op.name, l.speed.0),
            "The controller will run slower than planned; lower the speed",
            None,
            id,
        );
    }
    let mut need = |on: bool, c: Capability, what: &str| {
        if on && !dev.can(c) {
            b.diag(
                Severity::Warning,
                "unsupported_setting",
                format!("{}: {what} is not supported by {} and stays inactive", op.name, dev.name),
                "Remove the setting or choose a device that supports it",
                None,
                id,
            );
        }
    };
    need(l.air_assist, Capability::AirAssist, "air assist");
    need(l.z_offset.0 != 0.0 || l.z_step.0 != 0.0, Capability::ZAxis, "Z movement");
    need(l.source.frequency_khz.is_some(), Capability::Frequency, "frequency");
    need(l.source.q_pulse_ns.is_some(), Capability::QPulse, "Q-pulse width");
    let s = &l.source;
    need(
        s.laser_on_delay_us.or(s.laser_off_delay_us).or(s.mark_end_delay_us).or(s.polygon_delay_us).is_some(),
        Capability::GalvoTiming,
        "galvo timing",
    );
}
