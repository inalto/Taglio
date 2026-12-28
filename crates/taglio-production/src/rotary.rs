//! Rotary axes: chuck and roller scaling, slicing, tapered objects, cylinder projection, preview.
//!
//! The plan coordinate along the rotary axis is a distance on the surface of the object. For a
//! chuck one turn of the axis moves the surface by π·D (D = object diameter); on a roller it moves
//! by π·d (d = roller diameter), whatever the object. Axis units = surface mm · units_per_turn / (π·D or π·d).
use crate::{ProductionError, Result, invalid};
use std::collections::BTreeMap;
use std::f64::consts::PI;
use taglio_document::plan::{Block, Diagnostic, Move, MoveKind, PlanStats, Power, Severity, ToolpathPlan};
use taglio_document::{Axis, OperationId, RotaryKind, RotarySettings, ShapeId, SourceOverrides};
use taglio_geometry::{Affine, DEFAULT_TOLERANCE, PathData, Point, Rect, Segment, Vec2, union_bounds, warp};

/// Beams flatter than this against the surface normal lose focus and power.
pub const MAX_INCIDENCE_DEG: f64 = 60.0;

fn diag(severity: Severity, code: &str, message: String, remedy: &str) -> Diagnostic {
    Diagnostic { severity, code: code.into(), message, remedy: remedy.into(), shape: None, operation: None }
}
/// Axis units (motor millimetres or degrees) per millimetre of surface.
pub fn units_per_mm(s: &RotarySettings) -> Result<f64> {
    let ok = |v: f64| v.is_finite() && v > 0.0;
    let d = if s.kind == RotaryKind::Chuck { s.object_diameter } else { s.roller_diameter };
    if !ok(d) || !ok(s.units_per_turn) {
        return invalid("the rotary diameter and the distance per turn must be greater than zero");
    }
    Ok(s.units_per_turn / (PI * d))
}
/// Problems and warnings for artwork that is `height` millimetres long around the object.
pub fn validate(s: &RotarySettings, height: f64) -> Vec<Diagnostic> {
    let mut v = vec![];
    let mut err = |bad: bool, m: &str, r: &str| {
        if bad {
            v.push(diag(Severity::Error, "rotary_invalid", m.into(), r))
        }
    };
    let ok = |v: f64| v.is_finite() && v > 0.0;
    err(!ok(s.object_diameter), "the object diameter must be greater than zero", "Measure the object and enter its diameter");
    err(
        s.kind == RotaryKind::Roller && !ok(s.roller_diameter),
        "the roller diameter must be greater than zero",
        "Measure a roller and enter its diameter",
    );
    err(!ok(s.units_per_turn), "the distance per turn must be greater than zero", "Use the rotary calibration to find it");
    err(
        s.taper_diameter.is_some_and(|d| !ok(d)),
        "the second diameter must be greater than zero",
        "Enter the diameter at the other end or switch taper off",
    );
    err(s.slice.is_some_and(|d| !ok(d)), "the slice width must be greater than zero", "Enter a width such as 1 mm or switch slicing off");
    err(
        s.axis == Axis::A,
        "the A axis cannot be driven, because toolpaths carry only X, Y and Z",
        "Choose X, Y or Z as rotary axis and connect the rotary there",
    );
    err(
        s.axis == Axis::Z && s.slice.is_none(),
        "a rotary on the Z axis turns in steps and needs a step width",
        "Switch on turning in steps and enter a width such as 1 mm",
    );
    err(
        s.axis == Axis::Z && s.cylinder_correction && !s.lens_height.is_some_and(ok),
        "cylinder correction needs the distance from the scan head to the object",
        "Measure from the scan head to the top of the object",
    );
    err(!height.is_finite() || height < 0.0, "the artwork size is not a number", "Check the artwork");
    if !v.is_empty() {
        return v;
    }
    let around = PI * s.object_diameter;
    if height > around + 1e-6 {
        v.push(diag(
            Severity::Warning, "rotary_wrap",
            format!("the artwork is {height:.1} mm long but the object measures only {around:.1} mm around; {:.1} mm will be marked over the beginning", height - around),
            "Make the artwork shorter or check the object diameter",
        ));
    }
    if s.slice.is_some_and(|w| w > around / 4.0) {
        v.push(diag(
            Severity::Warning,
            "rotary_slice",
            "a slice covers more than a quarter turn, so its edges are far out of focus".into(),
            "Use narrower slices",
        ));
    }
    if s.kind == RotaryKind::Roller && s.taper_diameter.is_some() {
        v.push(diag(
            Severity::Warning,
            "rotary_taper_roller",
            "tapered objects wander sideways on rollers".into(),
            "Use a chuck, or support the object so that it cannot move",
        ));
    }
    v
}
fn along_y(s: &RotarySettings) -> Result<bool> {
    match s.axis {
        Axis::X => Ok(false),
        // Turned by Z between the steps, the artwork still runs around the object along Y.
        Axis::Y | Axis::Z => Ok(true),
        Axis::A => Err(ProductionError::Unsupported(
            "a rotary on the A axis, because toolpaths carry only X, Y and Z; connect it as one of these".into(),
        )),
    }
}
fn check(s: &RotarySettings) -> Result<f64> {
    if let Some(d) = validate(s, 0.0).into_iter().find(|d| d.severity == Severity::Error) {
        return invalid(format!("{}. {}", d.message, d.remedy));
    }
    units_per_mm(s)
}

/// Straight part of a move in surface millimetres.
#[derive(Debug, Clone)]
struct Piece {
    kind: MoveKind,
    from: Point,
    to: Point,
    block: u32,
    shape: Option<ShapeId>,
    secs: f64,
}
impl Piece {
    fn beam(&self) -> bool {
        is_beam(&self.kind)
    }
    /// Part between two fractions. Raster parts must start and end on cell borders.
    fn part(&self, a: f64, b: f64) -> Self {
        let kind = match &self.kind {
            MoveKind::Raster { powers } => {
                let n = powers.len() as f64;
                MoveKind::Raster { powers: powers[(a * n).round() as usize..(b * n).round() as usize].to_vec() }
            }
            k => k.clone(),
        };
        let at = |t: f64| {
            if t <= 0.0 {
                self.from
            } else if t >= 1.0 {
                self.to
            } else {
                self.from.lerp(self.to, t)
            }
        };
        Self { kind, from: at(a), to: at(b), secs: self.secs * (b - a), ..self.clone() }
    }
    fn flip(&mut self, m: Affine) {
        self.from = m * self.from;
        self.to = m * self.to;
    }
}
fn is_beam(k: &MoveKind) -> bool {
    match k {
        MoveKind::Rapid | MoveKind::Coast => false,
        MoveKind::Cut { .. } | MoveKind::Raster { .. } => true,
        MoveKind::Dwell { power, .. } => *power > 0,
    }
}
fn pieces(p: &ToolpathPlan) -> Vec<Piece> {
    let mut out = vec![];
    for (i, m) in p.moves.iter().enumerate() {
        let from = p.from(i);
        let secs = match (p.times.get(i), i) {
            (Some(t), 0) => *t,
            (Some(t), _) => t - p.times[i - 1],
            _ => 0.0,
        }
        .max(0.0);
        let piece = Piece { kind: m.kind.clone(), from, to: m.to, block: m.block, shape: m.shape, secs };
        if let MoveKind::Cut { power, bulge } = m.kind
            && bulge != 0.0
        {
            // Unequal axis scales turn circles into ellipses, so arcs become short lines.
            let mut pts = vec![];
            Segment::Arc { bulge }.flatten_into(from, m.to, DEFAULT_TOLERANCE, &mut pts);
            if pts.last() != Some(&m.to) {
                pts.push(m.to);
            }
            pts.retain(|q| *q != from);
            let n = pts.len().max(1) as f64;
            let mut at = from;
            for q in pts {
                out.push(Piece { kind: MoveKind::Cut { power, bulge: 0.0 }, from: at, to: q, secs: secs / n, ..piece.clone() });
                at = q;
            }
        } else {
            out.push(piece);
        }
    }
    out
}
fn coord(p: Point, y: bool) -> f64 {
    if y { p.y } else { p.x }
}
/// Cut pieces at slice borders and sort them by slice. Rapids disappear; they are planned again.
fn into_slices(src: Vec<Piece>, y: bool, start: f64, width: f64) -> BTreeMap<i64, Vec<Piece>> {
    let index = |v: f64| ((v - start) / width + 1e-9).floor() as i64;
    let mut out: BTreeMap<i64, Vec<Piece>> = BTreeMap::new();
    for p in src {
        if p.kind == MoveKind::Rapid {
            continue;
        }
        let (a, b) = (coord(p.from, y), coord(p.to, y));
        let mut cuts = vec![0.0];
        match &p.kind {
            MoveKind::Raster { powers } => {
                let n = powers.len();
                let cell = |j: usize| index(a + (b - a) * (j as f64 + 0.5) / n as f64);
                cuts.extend((1..n).filter(|&j| cell(j) != cell(j - 1)).map(|j| j as f64 / n as f64));
            }
            MoveKind::Dwell { .. } => {}
            _ if (b - a).abs() > 1e-9 => {
                let (lo, hi) = (index(a.min(b)), index(a.max(b)));
                let mut t: Vec<f64> =
                    (lo..=hi + 1).map(|k| (start + k as f64 * width - a) / (b - a)).filter(|t| *t > 1e-9 && *t < 1.0 - 1e-9).collect();
                t.sort_by(f64::total_cmp);
                cuts.extend(t);
            }
            _ => {}
        }
        cuts.push(1.0);
        for w in cuts.windows(2) {
            let q = p.part(w[0], w[1]);
            let mid = coord(p.from.lerp(p.to, (w[0] + w[1]) / 2.0), y);
            out.entry(index(mid)).or_default().push(q);
        }
    }
    out
}
/// Assemble a plan. Pieces are given in output coordinates together with the length they have on
/// the surface; gaps are bridged with the beam off.
struct Builder {
    start: Point,
    at: Point,
    moves: Vec<Move>,
    times: Vec<f64>,
    stats: PlanStats,
    blocks: Vec<Block>,
    keys: BTreeMap<(u32, i32), u32>,
    rapid_speed: f64,
    now: f64,
}
/// Speed key for moves that need no change.
const PLAIN: i32 = 0;
impl Builder {
    fn new(src: &ToolpathPlan, start: Point) -> Self {
        let s = &src.stats;
        let rapid_speed = if s.rapid_s > 0.0 && s.rapid_mm > 0.0 { s.rapid_mm / s.rapid_s } else { 100.0 };
        Self {
            start,
            at: start,
            moves: vec![],
            times: vec![],
            stats: PlanStats::default(),
            blocks: vec![],
            keys: BTreeMap::new(),
            rapid_speed,
            now: 0.0,
        }
    }
    fn push(&mut self, src: &ToolpathPlan, p: Piece, surface: f64, speed: (i32, f64)) -> Result<()> {
        if p.from.distance(self.at) > 1e-9 {
            let gap = p.from.distance(self.at);
            let bridge = Piece { kind: MoveKind::Rapid, from: self.at, secs: gap / self.rapid_speed, to: p.from, ..p.clone() };
            self.push(src, bridge, gap, (PLAIN, 1.0))?;
        }
        let Some(b) = src.blocks.get(p.block as usize) else { return invalid("the plan refers to missing settings; plan the job again") };
        let blocks = &mut self.blocks;
        let block = *self.keys.entry((p.block, speed.0)).or_insert_with(|| {
            blocks.push(Block { speed: b.speed * speed.1, ..b.clone() });
            blocks.len() as u32 - 1
        });
        let s = &mut self.stats;
        match p.kind {
            MoveKind::Rapid => (s.rapid_mm, s.rapid_s) = (s.rapid_mm + surface, s.rapid_s + p.secs),
            MoveKind::Cut { .. } => (s.cut_mm, s.cut_s) = (s.cut_mm + surface, s.cut_s + p.secs),
            MoveKind::Coast | MoveKind::Raster { .. } => (s.engrave_mm, s.engrave_s) = (s.engrave_mm + surface, s.engrave_s + p.secs),
            MoveKind::Dwell { .. } => s.dwell_s += p.secs,
        }
        self.now += p.secs;
        self.times.push(self.now);
        self.at = p.to;
        self.moves.push(Move { kind: p.kind, to: p.to, block, shape: p.shape });
        Ok(())
    }
    fn finish(self, src: &ToolpathPlan, placement: Affine, notes: Vec<Diagnostic>) -> ToolpathPlan {
        let mut p = ToolpathPlan {
            start: self.start,
            moves: self.moves,
            blocks: self.blocks,
            stats: self.stats,
            times: self.times,
            placement,
            diagnostics: src.diagnostics.iter().cloned().chain(notes).collect(),
            bounds: None,
            travel_bounds: None,
            relative: src.relative,
            project_hash: src.project_hash.clone(),
            device: src.device,
            device_hash: src.device_hash.clone(),
            plan_hash: String::new(),
        };
        refresh(&mut p);
        p
    }
}
/// Recompute bounds and hash after changing moves.
fn refresh(p: &mut ToolpathPlan) {
    let extent = |all: bool| {
        union_bounds(
            p.moves
                .iter()
                .enumerate()
                .filter(|(_, m)| if all { m.kind != MoveKind::Rapid } else { is_beam(&m.kind) })
                .map(|(i, m)| Some(Rect::from_points(p.from(i), m.to))),
        )
    };
    let (b, t) = (extent(false), extent(true));
    p.bounds = b;
    p.travel_bounds = t;
    p.plan_hash = p.compute_hash();
}
/// Mirror around the middle of the artwork, so that it keeps its place on the object.
fn mirror(plan: &ToolpathPlan, s: &RotarySettings, y: bool) -> Affine {
    let Some(b) = plan.bounds.filter(|_| s.mirror) else { return Affine::IDENTITY };
    let c = b.center();
    if y { Affine::new([1., 0., 0., -1., 0., 2. * c.y]) } else { Affine::new([-1., 0., 0., 1., 2. * c.x, 0.]) }
}

/// Convert a plan in surface millimetres to one whose rotary coordinate is in axis units.
///
/// * The speed of each move is adjusted so that the *surface* speed stays as planned; moves in
///   different directions therefore end up in different blocks (within 0.5 %).
/// * Arcs become short lines, because the two axes no longer share a scale.
/// * With `slice` set, the job is marked strip by strip around the object.
/// * Statistics and times still describe the surface.
///
/// Cylinder correction needs the lens height: use [`slice_plan`] for galvo heads.
pub fn apply_to_plan(plan: &ToolpathPlan, s: &RotarySettings) -> Result<ToolpathPlan> {
    if !s.enabled {
        return Ok(plan.clone());
    }
    let (k, y) = (check(s)?, along_y(s)?);
    if s.axis == Axis::Z {
        return Err(ProductionError::Unsupported("a continuously turning rotary on the Z axis; it turns in steps".into()));
    }
    if s.cylinder_correction {
        return Err(ProductionError::Unsupported("cylinder correction together with a continuously turning rotary, where the beam always hits the top of the object; it applies to galvo heads that mark in slices".into()));
    }
    let flip = mirror(plan, s, y);
    let scale = if y { Affine::scale_non_uniform(1.0, k) } else { Affine::scale_non_uniform(k, 1.0) };
    let mut src = pieces(plan);
    src.iter_mut().for_each(|p| p.flip(flip));
    if let Some(w) = s.slice {
        let from = src.iter().filter(|p| p.beam()).map(|p| coord(p.from, y).min(coord(p.to, y))).fold(f64::INFINITY, f64::min);
        if from.is_finite() {
            src = into_slices(src, y, from, w).into_values().flatten().collect();
        }
    }
    let mut b = Builder::new(plan, scale * flip * plan.start);
    let mut compensated = false;
    for p in src {
        let d = p.to - p.from;
        let surface = d.hypot();
        let speed = if surface < 1e-12 || matches!(p.kind, MoveKind::Rapid | MoveKind::Dwell { .. }) || (k - 1.0).abs() < 1e-9 {
            (PLAIN, 1.0)
        } else {
            let (across, around) = if y { (d.x, d.y) } else { (d.y, d.x) };
            let f = across.hypot(around * k) / surface;
            if around.abs() < 1e-9 {
                (PLAIN, 1.0)
            } else if across.abs() < 1e-9 {
                (i32::MAX, k)
            } else {
                let q = (f.ln() * 100.0).round();
                (q as i32, (q / 100.0).exp())
            }
        };
        compensated |= speed.0 != PLAIN;
        // Bridging happens in output units; the distance on the surface is what counts for time.
        let q = Piece { from: scale * p.from, to: scale * p.to, ..p };
        b.push(plan, q, surface, speed)?;
    }
    let extent = plan.bounds.map_or(0.0, |r| if y { r.height() } else { r.width() });
    let mut notes = validate(s, extent);
    if compensated {
        notes.push(diag(
            Severity::Info,
            "rotary_speed",
            format!("speeds along the rotary axis are multiplied by {k:.4} so that the surface moves at the planned speed"),
            "Nothing to do; check that the axis allows this speed",
        ));
    }
    Ok(b.finish(plan, scale * flip * plan.placement, notes))
}

/// Part of a job that a galvo head marks while the object stands still.
#[derive(Debug, Clone, PartialEq)]
pub struct RotarySlice {
    pub index: i64,
    /// Surface position under the middle of the lens, in plan millimetres.
    pub center: f64,
    /// Rotary position in axis units, counted from plan coordinate zero.
    pub rotary_position: f64,
    /// Moves in lens millimetres; the rotary coordinate is relative to `center`.
    pub plan: ToolpathPlan,
}
/// Split a job for a galvo head: turn to `rotary_position`, mark `plan`, go on with the next
/// slice. Without `slice` the whole job is one slice on the standing object.
///
/// `lens_height` is the distance from the scanning mirrors to the top of the object; it is needed
/// for cylinder correction, see [`Projection`].
pub fn slice_plan(plan: &ToolpathPlan, s: &RotarySettings, lens_height: Option<f64>) -> Result<Vec<RotarySlice>> {
    let (k, y) = (check(s)?, along_y(s)?);
    let projection = match (s.cylinder_correction, lens_height) {
        (false, _) => None,
        (true, Some(h)) => Some(Projection::new(s.object_diameter, h)?),
        (true, None) => return invalid("cylinder correction needs the distance from the scan head to the object"),
    };
    let flip = mirror(plan, s, y);
    let mut src = pieces(plan);
    src.iter_mut().for_each(|p| p.flip(flip));
    let (lo, hi) = src
        .iter()
        .filter(|p| p.beam())
        .flat_map(|p| [coord(p.from, y), coord(p.to, y)])
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(v), b.max(v)));
    if !lo.is_finite() {
        return Ok(vec![]);
    }
    let width = s.slice.unwrap_or(f64::INFINITY);
    let parts = if width.is_finite() {
        into_slices(src, y, lo, width)
    } else {
        BTreeMap::from([(0, src.into_iter().filter(|p| p.kind != MoveKind::Rapid).collect())])
    };
    let mut notes = validate(s, hi - lo);
    let mut out = vec![];
    for (index, list) in parts {
        let center = if width.is_finite() { lo + (index as f64 + 0.5) * width } else { (lo + hi) / 2.0 };
        let shift = if y { Vec2::new(0.0, -center) } else { Vec2::new(-center, 0.0) };
        let place = |p: Point| -> Result<Point> {
            let q = p + shift;
            let Some(pr) = &projection else { return Ok(q) };
            let (x, v) = if y { (q.x, q.y) } else { (q.y, q.x) };
            let (x, v) = pr.to_lens(x, v)?;
            Ok(if y { Point::new(x, v) } else { Point::new(v, x) })
        };
        let start = match list.first() {
            Some(p) => place(p.from)?,
            None => continue,
        };
        let mut b = Builder::new(plan, start);
        for p in list {
            let len = p.from.distance(p.to);
            // The projection bends lines, so follow it in short steps.
            let want = if projection.is_some() { (len / 0.5).ceil().max(1.0) as usize } else { 1 };
            let n = if let MoveKind::Raster { powers } = &p.kind { want.min(powers.len()).max(1) } else { want };
            let cells = if let MoveKind::Raster { powers } = &p.kind { powers.len().max(1) } else { n };
            for i in 0..n {
                let q = p.part((i * cells / n) as f64 / cells as f64, ((i + 1) * cells / n) as f64 / cells as f64);
                let surface = q.from.distance(q.to);
                b.push(plan, Piece { from: place(q.from)?, to: place(q.to)?, ..q }, surface, (PLAIN, 1.0))?;
            }
        }
        let mut p = b.finish(plan, Affine::translate(shift) * flip * plan.placement, std::mem::take(&mut notes));
        p.relative = true;
        refresh(&mut p);
        out.push(RotarySlice { index, center, rotary_position: center * k, plan: p });
    }
    Ok(out)
}

/// Plan for a head that marks standing objects, with the rotary connected as Z: mark a strip, turn
/// with the beam off, mark the next one. `lens` is the middle of the field in plan coordinates; what
/// lies there in the design is marked without turning. The Z values of the result are rotary
/// positions, and the machine turns back to the start at the end of the job.
pub fn step_plan(plan: &ToolpathPlan, s: &RotarySettings, lens: Point) -> Result<ToolpathPlan> {
    if s.axis != Axis::Z {
        return Err(ProductionError::Unsupported("turning in steps on another axis than Z".into()));
    }
    let k = check(s)?;
    if plan.relative {
        return Err(ProductionError::Rejected(
            "a rotary on the Z axis needs absolute coordinates, because the artwork must lie under the middle of the lens".into(),
        ));
    }
    if plan.blocks.iter().any(|b| b.z != 0.0) {
        return Err(ProductionError::Rejected("Z offsets cannot be used while the Z axis turns the object; set them to zero".into()));
    }
    let shift = lens.to_vec2();
    let mut src = plan.clone();
    src.start -= shift;
    src.moves.iter_mut().for_each(|m| m.to -= shift);
    refresh(&mut src);
    // Only the turning direction is reversed; the head marks every strip as designed.
    let sign = if s.mirror { -1.0 } else { 1.0 };
    let slices = slice_plan(&src, &RotarySettings { mirror: false, ..s.clone() }, s.lens_height)?;
    let speed = Builder::new(plan, Point::ZERO).rapid_speed;
    let mut out: Option<ToolpathPlan> = None;
    let (mut now, mut turned) = (0.0, 0.0f64);
    for mut slice in slices {
        // A micrometre or millidegree is finer than any rotary.
        let z = (slice.center * k * sign * 1000.0).round() / 1000.0 + 0.0;
        let p = &mut slice.plan;
        p.start += shift;
        p.moves.iter_mut().for_each(|m| m.to += shift);
        p.blocks.iter_mut().for_each(|b| b.z = z);
        let turn = (z - turned).abs() / speed;
        turned = z;
        let Some(o) = &mut out else {
            now = turn + p.times.last().copied().unwrap_or(0.0);
            p.times.iter_mut().for_each(|t| *t += turn);
            p.stats.rapid_s += turn;
            p.placement = plan.placement;
            p.relative = false;
            out = Some(slice.plan);
            continue;
        };
        let base = o.blocks.len() as u32;
        let from = o.moves.last().map_or(o.start, |m| m.to);
        let gap = from.distance(p.start);
        let secs = turn + gap / speed;
        now += secs;
        // Also marks the turn when the head itself need not move.
        o.moves.push(Move { kind: MoveKind::Rapid, to: p.start, block: base, shape: None });
        o.times.push(now);
        o.moves.extend(p.moves.drain(..).map(|m| Move { block: m.block + base, ..m }));
        o.times.extend(p.times.iter().map(|t| t + now));
        now = o.times.last().copied().unwrap_or(now);
        o.blocks.append(&mut p.blocks);
        let (a, b) = (&mut o.stats, &p.stats);
        a.rapid_mm += gap + b.rapid_mm;
        a.rapid_s += secs + b.rapid_s;
        a.cut_mm += b.cut_mm;
        a.cut_s += b.cut_s;
        a.engrave_mm += b.engrave_mm;
        a.engrave_s += b.engrave_s;
        a.dwell_s += b.dwell_s;
    }
    let mut out = out.unwrap_or_else(|| plan.clone());
    refresh(&mut out);
    Ok(out)
}
/// Correct the distortion of a galvo field in a finished plan. `to_field` leads from plan
/// coordinates to those of the correction.
pub fn correct_field(plan: &ToolpathPlan, c: &crate::galvo::GalvoCorrection, to_field: Affine) -> Result<ToolpathPlan> {
    if plan.relative {
        return Err(ProductionError::Rejected(
            "the lens correction needs absolute coordinates, because it depends on the place in the field".into(),
        ));
    }
    let back = to_field.inverse();
    let place =
        |p: Point, beam: bool| Ok::<_, ProductionError>(back * if beam { c.apply(to_field * p)? } else { c.apply_near(to_field * p) });
    let mut b = Builder::new(plan, place(plan.start, false)?);
    for p in pieces(plan) {
        let len = p.from.distance(p.to);
        let want = if p.beam() { (len / 1.0).ceil().max(1.0) as usize } else { 1 };
        let cells = if let MoveKind::Raster { powers } = &p.kind { powers.len().max(1) } else { want };
        let n = want.min(cells);
        for i in 0..n {
            let q = p.part((i * cells / n) as f64 / cells as f64, ((i + 1) * cells / n) as f64 / cells as f64);
            let (surface, beam) = (q.from.distance(q.to), q.beam());
            b.push(plan, Piece { from: place(q.from, beam)?, to: place(q.to, beam)?, ..q }, surface, (PLAIN, 1.0))?;
        }
    }
    let mut out = b.finish(plan, plan.placement, vec![]);
    refresh(&mut out);
    Ok(out)
}

/// Projection between the surface of a standing cylinder and the flat field of a galvo head.
///
/// The scan mirrors act as a point at height H above the top line of a cylinder of radius R. A
/// surface point at arc length s from the top has the angle φ = s / R, the sideways position
/// R·sin φ and lies R·(1 − cos φ) below the top. The straight beam through it crosses the focal
/// plane (touching the top) at
///
/// v' = R·sin φ · H / (H + R·(1 − cos φ)),  x' = x · H / (H + R·(1 − cos φ)).
///
/// The angle ι between beam and surface normal follows from
/// cos ι = ((H + R)·cos φ − R) / sqrt((R·sin φ)² + (H + R·(1 − cos φ))²); positions beyond
/// [`MAX_INCIDENCE_DEG`] are refused.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projection {
    r: f64,
    h: f64,
}
impl Projection {
    pub fn new(diameter: f64, lens_height: f64) -> Result<Self> {
        if !(diameter > 0.0 && diameter.is_finite() && lens_height > 0.0 && lens_height.is_finite()) {
            return invalid("the object diameter and the scan head distance must be greater than zero");
        }
        Ok(Self { r: diameter / 2.0, h: lens_height })
    }
    fn incidence(&self, a: f64) -> f64 {
        let (s, c) = a.sin_cos();
        (((self.h + self.r) * c - self.r) / (self.r * s).hypot(self.h + self.r * (1.0 - c))).clamp(-1.0, 1.0).acos()
    }
    /// Largest usable distance from the top line, measured on the surface.
    pub fn reach(&self) -> f64 {
        let limit = MAX_INCIDENCE_DEG.to_radians();
        // The incidence grows steadily from 0 at the top.
        let (mut lo, mut hi) = (0.0, PI / 2.0);
        for _ in 0..60 {
            let m = (lo + hi) / 2.0;
            if self.incidence(m) <= limit { lo = m } else { hi = m }
        }
        lo * self.r
    }
    /// Surface position (along the axis, around the object from the top) to the lens field.
    pub fn to_lens(&self, x: f64, s: f64) -> Result<(f64, f64)> {
        if !(s.abs() <= self.reach() + 1e-9) {
            return Err(ProductionError::Rejected(format!(
                "a point {:.1} mm from the top line cannot be marked; the beam reaches {:.1} mm. Use narrower slices",
                s.abs(),
                self.reach()
            )));
        }
        let (sin, cos) = (s / self.r).sin_cos();
        let k = self.h / (self.h + self.r * (1.0 - cos));
        Ok((x * k, self.r * sin * k))
    }
    /// Where a lens position lands on the surface; `None` if it misses the usable part.
    pub fn to_surface(&self, x: f64, v: f64) -> Option<(f64, f64)> {
        let reach = self.reach();
        let edge = self.to_lens(0.0, reach).ok()?.1;
        if !(v.abs() <= edge) {
            return None;
        }
        let (mut lo, mut hi) = (0.0, reach);
        for _ in 0..60 {
            let m = (lo + hi) / 2.0;
            if self.to_lens(0.0, m).ok()?.1 < v.abs() { lo = m } else { hi = m }
        }
        let s = (lo + hi) / 2.0;
        let k = self.to_lens(1.0, s).ok()?.0;
        Some((x / k, s * v.signum()))
    }
}

/// Pre-distort artwork for a conical object. `bounds` is the part of the surface between the two
/// measured diameters: `object_diameter` at its low end along the axis of the object,
/// `taper_diameter` at its high end. Lengths along the axis are slant lengths.
pub fn taper_path(p: &PathData, bounds: Rect, s: &RotarySettings, step: f64) -> Result<PathData> {
    let Some(d2) = s.taper_diameter else { return Ok(p.clone()) };
    if !along_y(s)? {
        return Ok(warp::taper(p, bounds, s.object_diameter, d2, step)?);
    }
    // The warp wraps X around the cone; a rotary on Y wraps Y.
    let swap = Affine::new([0., 1., 1., 0., 0., 0.]);
    let b = Rect::new(bounds.y0, bounds.x0, bounds.y1, bounds.x1);
    Ok(warp::taper(&p.transformed(swap), b, s.object_diameter, d2, step)?.transformed(swap))
}

/// Flat artwork wrapped around the object for a 3-D preview. In 3-D, X runs along the axis of the
/// object and Z points up; surface coordinate `top` lies on the top line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RotaryView {
    around_y: bool,
    r0: f64,
    /// Change of the radius per millimetre along the slope.
    slope: f64,
    start: f64,
    pub top: f64,
    mean: f64,
}
impl RotaryView {
    /// `area` is the visible part of the surface, for tapered objects the part between the two
    /// measured diameters.
    pub fn new(s: &RotarySettings, area: Rect) -> Result<Self> {
        check(s)?;
        let y = along_y(s)?;
        let (start, len, top) = if y { (area.x0, area.width(), area.center().y) } else { (area.y0, area.height(), area.center().x) };
        let (r0, r1) = (s.object_diameter / 2.0, s.taper_diameter.unwrap_or(s.object_diameter) / 2.0);
        if !(len > (r1 - r0).abs()) {
            return invalid("the object is too short for this difference in diameter");
        }
        Ok(Self { around_y: y, r0, slope: (r1 - r0) / len, start, top, mean: (r0 + r1) / 2.0 })
    }
    pub fn wrap(&self, p: Point) -> [f64; 3] {
        let (u, v) = if self.around_y { (p.x, p.y) } else { (p.y, p.x) };
        let r = self.r0 + self.slope * (u - self.start);
        let a = (v - self.top) / self.mean;
        [self.start + (u - self.start) * (1.0 - self.slope * self.slope).sqrt(), r * a.sin(), r * a.cos()]
    }
    /// Inverse of [`Self::wrap`]; the result lies within half a turn of the top line.
    pub fn unwrap(&self, q: [f64; 3]) -> Point {
        let u = self.start + (q[0] - self.start) / (1.0 - self.slope * self.slope).sqrt();
        let v = self.top + q[1].atan2(q[2]) * self.mean;
        if self.around_y { Point::new(u, v) } else { Point::new(v, u) }
    }
}

/// Beam-off plan through the given points in surface millimetres.
fn coast_plan(name: &str, pts: &[Point], speed: f64) -> Result<ToolpathPlan> {
    if !(speed > 0.0 && speed.is_finite()) || pts.is_empty() || !pts.iter().all(|p| p.is_finite()) {
        return invalid("the test speed must be greater than zero");
    }
    let mut p = ToolpathPlan {
        start: pts[0],
        moves: pts[1..].iter().map(|p| Move { kind: MoveKind::Coast, to: *p, block: 0, shape: None }).collect(),
        blocks: vec![Block {
            operation: OperationId::from_name(name),
            operation_name: name.into(),
            color: [0, 140, 150],
            layer: 0,
            pass: 0,
            speed,
            z: 0.0,
            air_assist: false,
            variable_power: false,
            source: SourceOverrides::default(),
        }],
        diagnostics: vec![],
        stats: PlanStats::default(),
        times: vec![],
        bounds: None,
        travel_bounds: None,
        placement: Affine::IDENTITY,
        relative: true,
        project_hash: String::new(),
        device: None,
        device_hash: String::new(),
        plan_hash: String::new(),
    };
    let mut t = 0.0;
    for w in pts.windows(2) {
        t += w[0].distance(w[1]) / speed;
        p.times.push(t);
    }
    p.stats = PlanStats { engrave_mm: t * speed, engrave_s: t, ..Default::default() };
    refresh(&mut p);
    Ok(p)
}
fn beam_off(s: &RotarySettings) -> RotarySettings {
    RotarySettings { enabled: true, slice: None, cylinder_correction: false, mirror: false, ..s.clone() }
}
/// Turn the object once and back with the beam off, relative to the current position. If a mark
/// on the object does not return to the top after the first half, calibrate the axis.
pub fn turn_test_plan(s: &RotarySettings, speed: f64) -> Result<ToolpathPlan> {
    let around = PI * s.object_diameter;
    let far = if along_y(s)? { Point::new(0.0, around) } else { Point::new(around, 0.0) };
    apply_to_plan(&coast_plan("Rotary test", &[Point::ZERO, far, Point::ZERO], speed)?, &beam_off(s))
}
/// Trace the outline of the artwork with the beam off. `bounds` is in surface millimetres.
pub fn frame_plan(s: &RotarySettings, bounds: Rect, speed: f64, relative: bool) -> Result<ToolpathPlan> {
    let c = [(bounds.x0, bounds.y0), (bounds.x1, bounds.y0), (bounds.x1, bounds.y1), (bounds.x0, bounds.y1), (bounds.x0, bounds.y0)]
        .map(Point::from);
    let mut p = apply_to_plan(&coast_plan("Rotary frame", &c, speed)?, &beam_off(s))?;
    p.relative = relative;
    refresh(&mut p);
    Ok(p)
}
/// Corrected `units_per_turn` after a test in which the surface should have moved by
/// `commanded_mm` but moved by `measured_mm`.
pub fn calibrate_axis(units_per_turn: f64, commanded_mm: f64, measured_mm: f64) -> Result<f64> {
    let ok = |v: f64| v.is_finite() && v > 0.0;
    if !ok(units_per_turn) || !ok(commanded_mm) || !ok(measured_mm) {
        return invalid("all three values must be greater than zero");
    }
    if commanded_mm < 5.0 {
        return invalid("use a test distance of at least 5 mm; shorter ones cannot be measured well enough");
    }
    let k = commanded_mm / measured_mm;
    if !(0.05..=20.0).contains(&k) {
        return Err(ProductionError::Rejected(format!(
            "the surface moved {:.2} times the commanded distance; check the settings of the controller first",
            1.0 / k
        )));
    }
    Ok(units_per_turn * k)
}

/// Strongest beam in a plan; zero for test and frame plans.
pub fn peak_power(p: &ToolpathPlan) -> Power {
    let of = |k: &MoveKind| match k {
        MoveKind::Cut { power, .. } | MoveKind::Dwell { power, .. } => *power,
        MoveKind::Raster { powers } => powers.iter().copied().max().unwrap_or(0),
        MoveKind::Rapid | MoveKind::Coast => 0,
    };
    p.moves.iter().map(|m| of(&m.kind)).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn settings() -> RotarySettings {
        RotarySettings { enabled: true, object_diameter: 100.0 / PI, units_per_turn: 200.0, ..Default::default() }
    }
    fn plan(start: Point, moves: Vec<(MoveKind, Point)>) -> ToolpathPlan {
        let mut p = coast_plan("t", &[start], 10.0).unwrap();
        let (mut t, mut at) = (0.0, start);
        for (kind, to) in moves {
            t += at.distance(to) / 10.0;
            at = to;
            p.times.push(t);
            p.moves.push(Move { kind, to, block: 0, shape: None });
        }
        p.relative = false;
        refresh(&mut p);
        p
    }
    fn cut(power: Power) -> MoveKind {
        MoveKind::Cut { power, bulge: 0.0 }
    }
    fn square() -> ToolpathPlan {
        let q = |x: f64, y: f64| Point::new(x, y);
        plan(
            Point::ZERO,
            vec![(MoveKind::Rapid, q(10., 10.)), (cut(5000), q(30., 10.)), (cut(5000), q(30., 30.)), (cut(5000), q(10., 10.))],
        )
    }
    #[test]
    fn chuck_and_roller_scale() {
        let s = settings();
        assert!((units_per_mm(&s).unwrap() - 2.0).abs() < 1e-12);
        let r = RotarySettings { kind: RotaryKind::Roller, roller_diameter: 200.0 / PI, ..s.clone() };
        assert!((units_per_mm(&r).unwrap() - 1.0).abs() < 1e-12);
        let p = apply_to_plan(&square(), &s).unwrap();
        assert_eq!(p.bounds, Some(Rect::new(10., 20., 30., 60.)));
        assert_eq!(p.plan_hash, p.compute_hash());
        assert_ne!(p.plan_hash, square().plan_hash);
        let speeds: Vec<f64> = p.moves[1..].iter().map(|m| p.blocks[m.block as usize].speed).collect();
        // Across: unchanged. Around: doubled. Diagonal: sqrt(5/2).
        assert!(
            (speeds[0] - 10.0).abs() < 1e-9 && (speeds[1] - 20.0).abs() < 1e-9 && (speeds[2] / 15.811 - 1.0).abs() < 0.006,
            "{speeds:?}"
        );
        assert!(p.diagnostics.iter().any(|d| d.code == "rotary_speed"));
        assert!((p.times.last().unwrap() - square().times.last().unwrap()).abs() < 1e-9);
        assert!((p.placement * Point::new(1.0, 1.0)).distance(Point::new(1.0, 2.0)) < 1e-12);
        let x = apply_to_plan(&square(), &RotarySettings { axis: Axis::X, ..s.clone() }).unwrap();
        assert_eq!(x.bounds, Some(Rect::new(20., 10., 60., 30.)));
        assert_eq!(apply_to_plan(&square(), &RotarySettings { enabled: false, ..s.clone() }).unwrap(), square());
        for bad in [
            RotarySettings { axis: Axis::A, ..s.clone() },
            RotarySettings { object_diameter: 0.0, ..s.clone() },
            RotarySettings { axis: Axis::Z, ..s.clone() },
            RotarySettings { axis: Axis::Z, slice: Some(1.0), ..s.clone() },
            RotarySettings { cylinder_correction: true, ..s },
        ] {
            assert!(apply_to_plan(&square(), &bad).is_err());
        }
    }
    #[test]
    fn mirror_keeps_the_place() {
        let s = RotarySettings { mirror: true, ..settings() };
        let p = apply_to_plan(&square(), &s).unwrap();
        assert_eq!(p.bounds, Some(Rect::new(10., 20., 30., 60.)));
        assert_eq!((p.moves[1].to, p.moves[2].to), (Point::new(30., 60.), Point::new(30., 20.)));
        assert!(p.placement.determinant() < 0.0);
    }
    #[test]
    fn arcs_become_ellipses() {
        let c = plan(
            Point::ZERO,
            vec![
                (MoveKind::Cut { power: 100, bulge: 1.0 }, Point::new(20.0, 0.0)),
                (MoveKind::Cut { power: 100, bulge: 1.0 }, Point::ZERO),
            ],
        );
        let p = apply_to_plan(&c, &settings()).unwrap();
        let b = p.bounds.unwrap();
        assert!((b.width() - 20.0).abs() < 0.05 && (b.height() - 40.0).abs() < 0.1, "{b:?}");
        assert!(p.moves.iter().all(|m| ((m.to.x - 10.0) / 10.0).hypot(m.to.y / 20.0) - 1.0 < 1e-6));
        assert!(p.blocks.len() < 80);
    }
    #[test]
    fn wrap_warning() {
        let s = settings();
        assert!(validate(&s, 99.9).is_empty());
        let w = validate(&s, 110.0);
        assert!(w.len() == 1 && w[0].severity == Severity::Warning && w[0].message.contains("10.0 mm will be marked over"));
        assert!(validate(&RotarySettings { units_per_turn: f64::NAN, ..s.clone() }, 1.0).iter().any(|d| d.severity == Severity::Error));
        let long = plan(Point::ZERO, vec![(cut(10), Point::new(0.0, 120.0))]);
        assert!(apply_to_plan(&long, &s).unwrap().diagnostics.iter().any(|d| d.code == "rotary_wrap"));
    }
    /// Total burnt length and energy-like sum over raster cells.
    fn burn(p: &ToolpathPlan, k: f64) -> (f64, u64) {
        let mut o = (0.0, 0);
        for (i, m) in p.moves.iter().enumerate() {
            let d = m.to - p.from(i);
            match &m.kind {
                MoveKind::Cut { .. } => o.0 += d.x.hypot(d.y / k),
                MoveKind::Raster { powers } => o.1 += powers.iter().map(|p| *p as u64).sum::<u64>(),
                _ => {}
            }
        }
        o
    }
    #[test]
    fn slices_mark_everything_once_and_in_order() {
        let q = |x: f64, y: f64| Point::new(x, y);
        let powers: Vec<Power> = (0..40).map(|i| i * 10).collect();
        let p = plan(
            Point::ZERO,
            vec![
                (MoveKind::Rapid, q(5., 2.)),
                (cut(500), q(5., 22.)),
                (cut(500), q(9., 2.)),
                (MoveKind::Coast, q(10., 2.)),
                (MoveKind::Raster { powers }, q(10., 22.)),
            ],
        );
        let s = RotarySettings { slice: Some(3.0), ..settings() };
        let o = apply_to_plan(&p, &s).unwrap();
        let (a, b) = (burn(&p, 1.0), burn(&o, 2.0));
        assert!((a.0 - b.0).abs() < 1e-6 && a.1 == b.1, "{a:?} {b:?}");
        let mut last = 0;
        for (i, m) in o.moves.iter().enumerate().filter(|(_, m)| matches!(m.kind, MoveKind::Cut { .. })) {
            let mid = o.from(i).midpoint(m.to).y / 2.0;
            let k = ((mid - 2.0) / 3.0).floor() as i64;
            assert!(k >= last);
            last = k;
        }
        assert_eq!(last, 6);
        let v = slice_plan(&p, &s, None).unwrap();
        assert_eq!(v.len(), 7);
        assert!((v[1].center - 6.5).abs() < 1e-9 && (v[1].rotary_position - 13.0).abs() < 1e-9);
        assert!(v.iter().all(|s| {
            let b = s.plan.bounds.unwrap();
            b.y0 > -1.76 && b.y1 < 1.76
        }));
        let sum = v.iter().map(|s| burn(&s.plan, 1.0)).fold((0.0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        assert!((sum.0 - a.0).abs() < 1e-6 && sum.1 == a.1);
    }
    #[test]
    fn steps_on_z_put_everything_back_in_place() {
        let s = RotarySettings { axis: Axis::Z, slice: Some(3.0), ..settings() };
        let lens = Point::new(20.0, 25.0);
        let src = square();
        let o = step_plan(&src, &s, lens).unwrap();
        assert!(!o.relative && o.plan_hash == o.compute_hash() && o.times.len() == o.moves.len() && o.times.is_sorted());
        assert!((o.times.last().unwrap() - o.stats.total_s()).abs() < 1e-6);
        let (mut len, mut area) = (0.0, None);
        for (i, m) in o.moves.iter().enumerate().filter(|(_, m)| is_beam(&m.kind)) {
            // Every strip lies in the middle of the lens; turning back gives the design again.
            let back = o.blocks[m.block as usize].z / 2.0;
            for p in [o.from(i), m.to] {
                assert!((p.y - lens.y).abs() <= 1.5 + 1e-6);
                let r = Rect::from_points(p, p) + Vec2::new(0.0, back);
                area = Some(area.map_or(r, |a: Rect| a.union(r)));
            }
            len += o.from(i).distance(m.to);
        }
        assert!((len - src.stats.engrave_mm - burn(&src, 1.0).0).abs() < 1e-6);
        let (a, b) = (area.unwrap(), src.bounds.unwrap());
        assert!((a.y0 - b.y0).abs() < 1e-3 && (a.y1 - b.y1).abs() < 1e-3 && (a.x1 - b.x1).abs() < 1e-9, "{a:?}");
        // Reversing turns the other way but does not mirror the strips.
        let r = step_plan(&src, &RotarySettings { mirror: true, ..s.clone() }, lens).unwrap();
        assert_eq!(r.moves, o.moves);
        assert!(r.blocks.iter().zip(&o.blocks).all(|(a, b)| a.z == -b.z));
        let mut lifted = src.clone();
        lifted.blocks[0].z = 1.0;
        assert!(step_plan(&lifted, &s, lens).is_err());
        assert!(step_plan(&ToolpathPlan { relative: true, ..src.clone() }, &s, lens).is_err());
        assert!(step_plan(&src, &RotarySettings { cylinder_correction: true, ..s.clone() }, lens).is_err());
        let c = RotarySettings { cylinder_correction: true, lens_height: Some(150.0), ..s };
        assert!(step_plan(&src, &c, lens).unwrap().bounds.unwrap().height() < o.bounds.unwrap().height());
    }
    #[test]
    fn a_corrected_plan_lands_where_it_was_designed() {
        use crate::galvo::{CorrectionKind, GalvoCorrection};
        let bend = |p: Point| p + Vec2::new(-1e-6 * p.x * p.x * p.x, 8e-7 * p.y * p.x * p.x + 0.004 * p.y);
        let nominal: Vec<Point> = (0..49).map(|i| Point::new((i % 7) as f64 * 15.0 - 45.0, (i / 7) as f64 * 15.0 - 45.0)).collect();
        let measured: Vec<Point> = nominal.iter().map(|p| bend(*p)).collect();
        let c = GalvoCorrection::fit(&nominal, &measured, CorrectionKind::Polynomial(3)).unwrap();
        let to_field = Affine::translate((-50.0, -50.0));
        let q = |x: f64, y: f64| Point::new(x, y);
        let powers: Vec<Power> = (0..300).map(|i| i as Power * 10).collect();
        let src = plan(
            q(10., 10.),
            vec![(MoveKind::Raster { powers: powers.clone() }, q(90., 10.)), (cut(500), q(90., 90.)), (MoveKind::Coast, q(140., 90.))],
        );
        let o = correct_field(&src, &c, to_field).unwrap();
        let mut cells = vec![];
        for (i, m) in o.moves.iter().enumerate() {
            let land = to_field.inverse() * bend(to_field * m.to);
            match &m.kind {
                MoveKind::Raster { powers } => {
                    cells.extend(powers.iter().copied());
                    assert!((land.y - 10.0).abs() < 0.02, "{land:?}");
                }
                MoveKind::Cut { .. } => assert!((land.x - 90.0).abs() < 0.02 && o.from(i).distance(m.to) < 1.1, "{land:?}"),
                _ => {}
            }
        }
        assert_eq!(cells, powers);
        assert!((o.times.last().unwrap() - src.times.last().unwrap()).abs() < 1.0);
        let far = plan(q(10., 10.), vec![(cut(500), q(140., 10.))]);
        assert!(correct_field(&far, &c, to_field).is_err());
        assert!(correct_field(&ToolpathPlan { relative: true, ..src }, &c, to_field).is_err());
    }
    #[test]
    fn cylinder_projection() {
        let pr = Projection::new(40.0, 150.0).unwrap();
        // Check against a ray traced by hand: 30 degrees around a radius of 20.
        let s = 20.0 * PI / 6.0;
        let (y, z) = (10.0, 20.0 * (PI / 6.0).cos() - 20.0);
        let (x1, v) = pr.to_lens(7.0, s).unwrap();
        assert!((v - y * 150.0 / (150.0 - z)).abs() < 1e-12 && (x1 / 7.0 - 150.0 / (150.0 - z)).abs() < 1e-12);
        let (x, b) = pr.to_surface(x1, v).unwrap();
        assert!((x - 7.0).abs() < 1e-9 && (b - s).abs() < 1e-9);
        assert!(pr.reach() < 20.0 * PI / 3.0 && pr.reach() > 15.0);
        assert!(pr.to_lens(0.0, pr.reach() + 0.1).is_err() && pr.to_surface(0.0, 19.9).is_none());
        // Whole job on a standing cylinder.
        let p = plan(Point::ZERO, vec![(cut(5), Point::new(0.0, 20.0)), (cut(5), Point::new(10.0, 20.0))]);
        let c = RotarySettings { cylinder_correction: true, object_diameter: 40.0, ..settings() };
        let v = slice_plan(&p, &c, Some(150.0)).unwrap();
        assert_eq!(v.len(), 1);
        let b = v[0].plan.bounds.unwrap();
        assert!((b.y1 - pr.to_lens(0.0, 10.0).unwrap().1).abs() < 1e-9 && b.y0 == -b.y1);
        assert!(slice_plan(&p, &c, None).is_err() && slice_plan(&p, &RotarySettings { object_diameter: 10.0, ..c }, Some(150.0)).is_err());
    }
    #[test]
    fn taper_keeps_the_middle_and_opens_towards_the_wide_end() {
        let b = Rect::new(0.0, 0.0, 80.0, 60.0);
        let s = RotarySettings { object_diameter: 60.0, taper_diameter: Some(40.0), axis: Axis::Y, ..settings() };
        let art = PathData::rect(b, 0.0);
        // Around is Y, so the low X end (diameter 60) is wider than the high X end (40).
        let len = |x: f64| taper_path(&PathData::line(Point::new(x, b.y0), Point::new(x, b.y1)), b, &s, 0.5).unwrap().length();
        // 60 mm at the mean diameter of 50 cover the same angle as 72 at 60 and 48 at 40.
        assert!((len(b.x0) - 72.0).abs() < 0.02 && (len(b.x1) - 48.0).abs() < 0.02, "{} {}", len(b.x0), len(b.x1));
        assert_eq!(taper_path(&art, b, &RotarySettings { taper_diameter: None, ..s.clone() }, 0.5).unwrap(), art);
        assert!(taper_path(&art, Rect::new(0., 0., 5., 60.), &s, 0.5).is_err());
    }
    #[test]
    fn preview_round_trip() {
        for (axis, taper) in [(Axis::Y, None), (Axis::X, None), (Axis::Y, Some(20.0))] {
            let s = RotarySettings { axis, taper_diameter: taper, ..settings() };
            let v = RotaryView::new(&s, Rect::new(0.0, 0.0, 60.0, 60.0)).unwrap();
            for p in [Point::new(3.0, 7.0), Point::new(30.0, 30.0), Point::new(50.0, 58.0)] {
                assert!(v.unwrap(v.wrap(p)).distance(p) < 1e-9);
            }
            let top = v.wrap(Point::new(30.0, 30.0));
            assert!(top[1].abs() < 1e-12 && top[2] > 0.0);
        }
        let v = RotaryView::new(&settings(), Rect::new(0.0, 0.0, 60.0, 60.0)).unwrap();
        // A quarter of the 100 mm circumference is at the side.
        let q = v.wrap(Point::new(10.0, 55.0));
        assert!((q[0] - 10.0).abs() < 1e-9 && (q[1] - 50.0 / PI).abs() < 1e-9 && q[2].abs() < 1e-9);
    }
    #[test]
    fn test_plans_never_burn() {
        let s = RotarySettings { mirror: true, slice: Some(1.0), ..settings() };
        let t = turn_test_plan(&s, 20.0).unwrap();
        assert_eq!((t.moves[0].to, t.moves[1].to), (Point::new(0.0, 200.0), Point::ZERO));
        let f = frame_plan(&s, Rect::new(5., 10., 25., 30.), 20.0, false).unwrap();
        assert_eq!(f.travel_bounds, Some(Rect::new(5., 20., 25., 60.)));
        for p in [t, f] {
            assert!(p.bounds.is_none() && peak_power(&p) == 0 && p.moves.iter().all(|m| m.kind == MoveKind::Coast));
        }
        assert!(turn_test_plan(&s, 0.0).is_err());
        assert!((calibrate_axis(200.0, 100.0, 98.0).unwrap() - 204.0816).abs() < 1e-3);
        assert!(
            calibrate_axis(200.0, 100.0, 0.0).is_err()
                && calibrate_axis(200.0, 1.0, 1.0).is_err()
                && calibrate_axis(200.0, 100.0, 1.0).is_err()
        );
    }
}
